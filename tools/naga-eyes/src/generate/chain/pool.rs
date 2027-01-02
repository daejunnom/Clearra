use super::*;
use clearra_core_domain::parallel_work::with_compute_worker;
use std::{
    sync::{atomic::{AtomicBool, AtomicUsize, Ordering}, mpsc, Mutex},
    time::Instant,
};

struct Job {
    id: u64,
    work: Box<Generator>,
    ticks: usize,
}

struct Report {
    job: Job,
    result: Advance,
    stats: Stats,
    busy: Duration,
}

fn compute(mut job: Job, cache: &mut Cache, ctrl: &ExecutionControl, yield_early: &AtomicBool) -> Report {
    // Retain bounded physical data across leases, even on a child transition.
    // Mutable prefix proofs stay local to their disjoint interval.
    std::mem::swap(&mut job.work.cache, cache);
    let start = Instant::now();
    let mut remaining = job.ticks;
    let result = loop {
        if ctrl.is_cancelled() { break Advance::Pending }
        let ticks = remaining.min(32);
        remaining -= ticks;
        match job.work.advance(ticks) {
            Advance::Pending if remaining != 0 && !yield_early.load(Ordering::Relaxed) => (),
            other => break other,
        }
    };
    let stats = std::mem::take(&mut job.work.cache.stats);
    std::mem::swap(&mut job.work.cache, cache);
    Report { job, result, stats, busy: start.elapsed() }
}

// Only pay for scattering short suffixes when at least half of the
// team would idle. A single early reply should not interrupt a wave.
fn underfilled(active: usize, workers: usize) -> bool {
    active <= workers / 2
}

impl Search {
    // A frontier worker already owns a compute permit and the entire node.
    // Keep even a restored multi-span frontier local to this worker. Only
    // the coordinator can switch a remaining tail to the splitting driver.
    pub(super) fn owned_listing(
        &mut self, ctrl: &ExecutionControl, limit: u64, cache: &mut Cache,
        visit: &mut dyn FnMut(&Candidate) -> Result<bool, String>,
    ) -> Result<Outcome, String> {
        debug_assert!(self.first_ready && self.fields);
        self.parallel = false;
        let mut visitor: Visitor<'_> = Some(visit);
        let mut remaining = limit;
        let yield_early = AtomicBool::new(false);
        // Earlier direct probes on this worker are not scanner steps.
        cache.stats = Stats::default();
        loop {
            if let Some(done) = self.resolve(&mut visitor)? { return Ok(done); }
            if remaining == 0 || ctrl.is_cancelled() { return Ok(Outcome::Pending); }
            let job = self.lease(remaining, 1, true).ok_or("no runnable owned interval")?;
            self.metrics.peak_active = self.metrics.peak_active.max(1);
            let report = compute(job, cache, ctrl, &yield_early);
            remaining -= report.stats.steps;
            self.receive(report);
        }
    }

    fn receive(&mut self, report: Report) {
        let Report { job, result, stats: s, busy } = report;
        let Job { id, mut work, .. } = job;
        let m = &mut self.metrics;
        m.steps += s.steps;
        m.seeds += s.seeds;
        m.extensions += s.extensions;
        m.budget_cuts += s.budget_cuts;
        m.opening_cuts += s.opening_cuts;
        m.row_cuts += s.row_cuts;
        m.packing_cuts += s.packing_cuts;
        m.wait_cuts += s.wait_cuts;
        m.incidence_cuts += s.incidence_cuts;
        m.order_cuts += s.order_cuts;
        m.spin_order_cuts += s.spin_order_cuts;
        m.list_builds += s.list_builds;
        m.list_hits += s.list_hits;
        m.witness_queries += s.witness_queries;
        m.witness_hits += s.witness_hits;
        m.replays += s.replays;
        m.proof_hits += s.proof_hits;
        m.busy += busy;
        m.verified += s.verified;
        m.duplicate_prefixes += s.repeated;
        let last = self.frames.len() - 1;
        for (level, frame) in self.frames.iter_mut().enumerate().rev() {
            let Some(i) = frame.spans.iter().position(|p| p.id == id) else { continue };
            frame.ticks += s.steps;
            if frame.root.is_none() { frame.root = work.root.clone(); }
            if i != 0 { m.returned_out_of_order += 1; }
            if matches!(result, Advance::Exhausted) {
                frame.spans.remove(i);
                return;
            }
            if level != last { work.cool(); }
            if let Advance::Found(c) = result {
                m.visits += 1;
                frame.spans[i].hit = Some(c);
            }
            frame.spans[i].work = Some(work);
            return;
        }
        unreachable!("unknown interval")
    }

    fn lease(&mut self, remaining: u64, workers: usize, listing: bool) -> Option<Job> {
        let f = self.frames.last_mut()?;
        // Only work before the first parked result can move a chain forward.
        // A listing may run past that result. Keep the memory bound separate
        // from the number of immediately useful intervals in either case.
        let mut runnable = f.spans.iter().take_while(|p| listing || p.hit.is_none())
            .filter(|p| p.hit.is_none()).count();
        let i = f.spans.iter().take_while(|p| listing || p.hit.is_none())
            .position(|p| p.work.is_some() && p.hit.is_none())?;
        let field = f.spans[i].work.as_ref().unwrap().fields.is_some();
        let mut pos = i;
        // Keep one reserve wave to absorb short leases and slow replies.
        let nearby = f.ticks < (workers as u64).saturating_mul(2048);
        let desired = if !field && workers > 1 && !nearby { workers.saturating_mul(2) } else { workers };
        while runnable < desired && f.spans.len() < workers.saturating_mul(9) {
            let Some(other) = f.spans[pos].work.as_mut()?.split(nearby, underfilled(runnable, workers)) else { break };
            self.serial += 1;
            self.metrics.splits += 1;
            f.spans.insert(pos + 1, Span {
                work: Some(other), hit: None, next_exit: 0, id: self.serial,
            });
            runnable += 1;
            if runnable % 2 == 0 { pos += 1; }
        }
        let growing = runnable < workers;
        // Finer quanta at startup and on the tail. Never reserve more than
        // the caller's remaining budget. Unused credits return on receipt.
        let size = if field && growing && !nearby {
            192
        } else if field && !growing && !nearby {
            if listing { 2048 } else { 512 }
        } else if workers > 1 && growing {
            16
        } else if nearby {
            if i == 0 { 512 } else { 128 }
        } else if listing && self.metrics.visits != 0 {
            256
        } else {
            1024
        };
        // During a checkpoint or budget drain, distribute the last wave
        // instead of lending the entire remaining credit to one worker.
        let size = if workers > 1 {
            size.min((remaining / workers as u64).max(48))
        } else { size };
        let p = &mut f.spans[i];
        self.metrics.dispatched += 1;
        Some(Job { id: p.id, work: p.work.take().unwrap(), ticks: remaining.min(size) as usize })
    }
}

pub(super) fn drive(
    s: &mut Search, ctrl: &ExecutionControl, steps: Option<u64>,
    checkpoint: Option<(&std::path::Path, u64)>, visitor: &mut Visitor<'_>,
) -> Result<Outcome, String> {
    let workers = ctrl.parallelism();
    let (dispatch, queue) = mpsc::channel::<Job>();
    let queue = Mutex::new(queue);
    let (complete, replies) = mpsc::channel();
    let active = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let yield_early = AtomicBool::new(false);
    let mut budget = steps.unwrap_or(u64::MAX);
    let mut until_save = checkpoint.map_or(u64::MAX, |(_, n)| n);
    let mut leases = 0;
    let busy_before = s.metrics.busy;
    let mut last_solo = Duration::ZERO;
    std::thread::scope(|scope| {
        let mut pool = Vec::new();
        let queue = &queue;
        let yield_early = &yield_early;
        let (active, peak) = (&active, &peak);
        // Queue the first interval before starting the first worker.
        if let Some(done) = s.resolve(visitor)? { return Ok(done) }
        if budget != 0 && !ctrl.is_cancelled() {
            let job = s.lease(budget.min(until_save), workers, visitor.is_some()).expect("live head");
            budget -= job.ticks as u64;
            until_save -= job.ticks as u64;
            leases += 1;
            dispatch.send(job).map_err(|_| "queue closed")?;
        }
        for _ in 0..workers {
            if leases == 0 { break; }
            let tx = complete.clone();
            let mut cache = if s.first_ready {
                s.worker_caches.pop().unwrap_or_else(Cache::reusable)
            } else { Cache::default() };
            let permit = ctrl.compute_budget().try_acquire_worker().ok_or("compute slot unavailable")?;
            let handle = std::thread::Builder::new().stack_size(4 << 20)
                .spawn_scoped(scope, move || with_compute_worker(permit, || {
                    let since = Instant::now();
                    while let Ok(job) = { let recv = queue.lock().unwrap(); recv.recv() } {
                        peak.fetch_max(active.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            compute(job, &mut cache, ctrl, yield_early)
                        })).map_err(|_| "search worker panicked");
                        active.fetch_sub(1, Ordering::Relaxed);
                        if tx.send(result).is_err() { break; }
                    }
                    (since.elapsed(), cache)
                }));
            match handle {
                Ok(h) => pool.push(h),
                Err(e) => {
                    drop(dispatch);
                    return Err(format!("worker creation failed: {e}"));
                }
            }
        }
        drop(complete);
        let run = || -> Result<Outcome, String> {
            let mut done = None;
            loop {
                if done.is_none() {
                    done = s.resolve(visitor)?;
                }
                let stop = ctrl.is_cancelled() || done.is_some();
                if !stop {
                    while leases < workers && budget != 0 && until_save != 0 {
                        let Some(job) = s.lease(budget.min(until_save), workers, visitor.is_some()) else { break };
                        budget -= job.ticks as u64;
                        until_save -= job.ticks as u64;
                        leases += 1;
                        dispatch.send(job).map_err(|_| "queue closed")?;
                    }
                }
                if leases == 0 {
                    if let Some(result) = done { return Ok(result) }
                    if let Some((path, interval)) = checkpoint {
                        s.save(path)?;
                        until_save = interval;
                    }
                    if stop || budget == 0 { return Ok(Outcome::Pending) }
                    continue;
                }
                // Reclaim leases at safe task boundaries, preserving
                // parked answers and refunding every unspent tick. This
                // flag is local to one drive. Never cancel the caller.
                yield_early.store(stop || underfilled(leases, workers), Ordering::Relaxed);
                let solo = workers > 1 && leases == 1;
                let then = solo.then(Instant::now);
                let report = replies.recv().map_err(|_| "worker channel closed")??;
                if let Some(then) = then {
                    let waited = then.elapsed();
                    s.metrics.solo_wait += waited;
                    last_solo += waited;
                } else {
                    last_solo = Duration::ZERO;
                }
                leases -= 1;
                let refund = report.job.ticks as u64 - report.stats.steps;
                budget += refund;
                until_save += refund;
                s.receive(report);
            }
        };
        let result = { let mut run = run; run() };
        drop(dispatch);
        let mut lifetime = Duration::ZERO;
        for h in pool {
            let (age, cache) = h.join().map_err(|_| "worker join failed")?;
            lifetime += age;
            if s.first_ready { s.worker_caches.push(cache); }
        }
        s.metrics.peak_active = s.metrics.peak_active.max(peak.load(Ordering::Relaxed));
        s.metrics.solo_tail += last_solo;
        s.metrics.max_tail = s.metrics.max_tail.max(last_solo);
        s.metrics.idle += lifetime.saturating_sub(s.metrics.busy - busy_before);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_reuses_one_slot_across_pauses_and_lists_the_same_fields() {
        let mut plan = fixture(include_str!("../../../fixtures/spin-cycle.txt"), 5);
        plan.lines = 3;
        for piece in [b'O', b'J'] {
            plan.slots[PIECES.iter().position(|&p| p == piece).unwrap()] = None;
        }
        let node = || {
            let mut s = Search::fields(5, Modes::Held, vec![plan.clone()]).unwrap();
            s.first_ready = true;
            s
        };
        let mut expected = Vec::new();
        let mut reference = node();
        assert_eq!(reference.execute(1, None, CancellationToken::new(), None, Some(&mut |c| {
            expected.push((c.end_board, c.exits.clone()));
            Ok(false)
        })).unwrap(), Outcome::Exhausted);
        assert_eq!(expected.len(), 10);

        let token = CancellationToken::new();
        let ctrl = ExecutionControl::new(token.clone()).with_parallelism(1);
        let permit = ctrl.compute_budget().try_acquire_worker().unwrap();
        with_compute_worker(permit, || {
            let mut cache = Cache::reusable();
            let mut s = node();
            assert_eq!(s.owned_listing(&ctrl, 1, &mut cache, &mut |_| Ok(false)).unwrap(), Outcome::Pending);
            assert_eq!(s.metrics.steps, 1);
            let mut found = Vec::new();
            let owner = std::thread::current().id();
            let mut visit = |c: &Candidate| {
                assert_eq!(owner, std::thread::current().id());
                assert!(ctrl.compute_budget().try_acquire_worker().is_none());
                found.push((c.end_board, c.exits.clone()));
                Ok(found.len() == 1)
            };
            assert_eq!(s.owned_listing(&ctrl, u64::MAX, &mut cache, &mut visit).unwrap(), Outcome::Limit);
            assert_eq!(s.owned_listing(&ctrl, u64::MAX, &mut cache, &mut visit).unwrap(), Outcome::Exhausted);
            assert_eq!(s.metrics.steps, reference.metrics.steps);
            assert_eq!(s.metrics.splits, 0);
            assert_eq!(s.metrics.peak_active, 1);
            token.handle().cancel();
            let mut paused = node();
            assert_eq!(paused.owned_listing(&ctrl, 100, &mut cache, &mut visit).unwrap(), Outcome::Pending);
            assert_eq!(paused.metrics.dispatched, 0);
            assert_eq!(found, expected);
        });
    }

    #[test]
    fn parked_result_does_not_hide_a_splittable_prefix() {
        let mut s = Search::new(0, Modes::Empty, vec![Plan::default()]).unwrap();
        assert!(s.resolve(&mut None).unwrap().is_none());
        let head = s.frames[0].spans[0].work.as_mut().unwrap();
        assert!(matches!(head.advance(1), Advance::Exhausted)); // 3 > 28 / 10
        s.frames[0].spans.clear();
        assert!(s.resolve(&mut None).unwrap().is_none());
        let head = s.frames[0].spans[0].work.as_mut().unwrap();
        assert!(matches!(head.advance(2), Advance::Pending));
        let g = head.split(false, true).unwrap();
        let mut parked = s.span(g);
        let barrier = parked.id;
        parked.hit = Some(Box::new(Candidate {
            variants: Vec::new(), plan: Plan::default(), exits: vec![], end_board: None,
            coverage: [[[0; WORDS]; 2]; 2], stops: None,
        }));
        s.frames[0].spans.push(parked);
        for _ in 0..3 {
            let g = s.frames[0].spans[1].work.as_mut().unwrap().split(false, true).unwrap();
            let span = s.span(g);
            s.frames[0].spans.push(span);
        }
        let leased = s.lease(10000, 4, false).unwrap();
        assert_eq!(leased.id, s.frames[0].spans[0].id);
        assert!(s.frames[0].spans.iter().position(|p| p.id == barrier).unwrap() >= 4);
        assert!(s.frames[0].spans.len() <= 36);
    }
}
