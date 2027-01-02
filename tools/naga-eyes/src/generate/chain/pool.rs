use super::*;
use clearra_core_domain::parallel_work::with_compute_worker;
use std::{
    sync::{atomic::{AtomicUsize, Ordering}, mpsc, Mutex},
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

fn compute(mut job: Job, cache: &mut Cache, ctrl: &ExecutionControl) -> Report {
    // Retain bounded physical data across leases, even on a child transition.
    // Mutable prefix proofs stay local to their disjoint interval.
    std::mem::swap(&mut job.work.cache, cache);
    let start = Instant::now();
    let mut remaining = job.ticks;
    let result = loop {
        if ctrl.is_cancelled() { break Advance::Pending }
        let ticks = remaining.min(64);
        remaining -= ticks;
        match job.work.advance(ticks) {
            Advance::Pending if remaining != 0 => (),
            other => break other,
        }
    };
    let stats = std::mem::take(&mut job.work.cache.stats);
    std::mem::swap(&mut job.work.cache, cache);
    Report { job, result, stats, busy: start.elapsed() }
}

impl Search {
    fn receive(&mut self, report: Report, width: usize) {
        let Report { job, result, stats: s, busy } = report;
        let Job { id, mut work, .. } = job;
        let m = &mut self.metrics;
        m.steps += s.steps;
        m.seeds += s.seeds;
        m.extensions += s.extensions;
        m.budget_cuts += s.budget_cuts;
        m.opening_cuts += s.opening_cuts;
        m.row_cuts += s.row_cuts;
        m.incidence_cuts += s.incidence_cuts;
        m.order_cuts += s.order_cuts;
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
            // A later result can be buffered even while the child is active.
            // Never fork a waiting parent or a lower line goal.
            let broad = m.visits != 0 && width > 1;
            let waiting = frame.spans.iter().filter(|p| p.hit.is_some()).count();
            // A waiting answer occupies memory but cannot supply a worker.
            // Keep at most 8 parked answers per slot, plus the active wave.
            let window = if broad { width + waiting.min(width.saturating_mul(8)) } else { width };
            if last == level && frame.spans.len() < window {
                let mut pos = i;
                while frame.spans.len() < window {
                    let Some(other) = frame.spans[pos].work.as_mut().unwrap().split(broad) else { break };
                    self.serial += 1;
                    m.splits += 1;
                    frame.spans.insert(pos + 1, Span {
                        work: Some(other), hit: None, next_exit: 0, id: self.serial,
                    });
                    // Alternate splitting the early and late ranges.
                    if frame.spans.len() % 2 == 0 { pos += 1; }
                }
            }
            return;
        }
        unreachable!("unknown interval")
    }

    fn lease(&mut self, remaining: u64, workers: usize, listing: bool) -> Option<Job> {
        let f = self.frames.last_mut()?;
        let growing = f.spans.iter().filter(|s| s.hit.is_none()).count() < workers;
        let i = f.spans.iter().take_while(|p| listing || p.hit.is_none()).position(|p| p.work.is_some() && p.hit.is_none())?;
        // Finer quanta at startup and on the tail. Never reserve more than
        // the caller's remaining budget. Unused credits return on receipt.
        let size = if workers > 1 && growing { 16 } else if i == 0 { 512 } else { 256 };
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
    let width = workers;
    let (dispatch, queue) = mpsc::channel::<Job>();
    let queue = Mutex::new(queue);
    let (complete, replies) = mpsc::channel();
    let active = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let mut budget = steps.unwrap_or(u64::MAX);
    let mut until_save = checkpoint.map_or(u64::MAX, |(_, n)| n);
    let mut leases = 0;
    let busy_before = s.metrics.busy;
    std::thread::scope(|scope| {
        let mut pool = Vec::new();
        let queue = &queue;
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
            let permit = ctrl.compute_budget().try_acquire_worker().ok_or("compute slot unavailable")?;
            let handle = std::thread::Builder::new().stack_size(4 << 20)
                .spawn_scoped(scope, move || with_compute_worker(permit, || {
                    let since = Instant::now();
                    let mut cache = Cache::default();
                    while let Ok(job) = { let recv = queue.lock().unwrap(); recv.recv() } {
                        peak.fetch_max(active.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            compute(job, &mut cache, ctrl)
                        })).map_err(|_| "search worker panicked");
                        active.fetch_sub(1, Ordering::Relaxed);
                        if tx.send(result).is_err() { break; }
                    }
                    since.elapsed()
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
                let report = replies.recv().map_err(|_| "worker channel closed")??;
                leases -= 1;
                let refund = report.job.ticks as u64 - report.stats.steps;
                budget += refund;
                until_save += refund;
                s.receive(report, width);
            }
        };
        let result = { let mut run = run; run() };
        drop(dispatch);
        let mut lifetime = Duration::ZERO;
        for h in pool {
            lifetime += h.join().map_err(|_| "worker join failed")?;
        }
        s.metrics.peak_active = s.metrics.peak_active.max(peak.load(Ordering::Relaxed));
        s.metrics.idle += lifetime.saturating_sub(s.metrics.busy - busy_before);
        result
    })
}
