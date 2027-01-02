//! A coordinator routes verified fields, never individual search spans.
//! Each worker keeps its own DFS continuations. An idle peer may take a
//! new field at any depth without waiting for a still-running sibling.
use super::*;
use std::sync::mpsc;

const VERSION: &[u8] = b"NAGA/BRANCH1/SRS+Sonic1/P7-IOTSZJL-lex1/40\n";
const QUANTUM: u64 = 8192;

// Only confirmed fields are candidates for dispatch. Resolve equal depths
// by the still-possible goal, the last confirmed gain, then total progress.
// Never use the discovery order of a parent as an estimate of its future.
fn priority(nodes: &[Node], j: &Job) -> (usize, usize, usize, usize) {
    let n = &nodes[j.node];
    let gain = n.parent.map_or(0, |p| n.at.progress - nodes[p].at.progress);
    (n.depth, j.lines, gain, n.at.progress)
}

pub struct Branch {
    arena: Hybrid,
    list: bool,
    picked: usize,
    descents: u64,
    returns: u64,
    max_return: usize,
    peer_hits: u64,
    archived: u64,
}

fn permitted(n: &Node, d: usize) -> bool {
    d != 1 || n.at.progress == GOAL-1 || (n.depth == 0 && n.at.progress == 0)
}

impl Branch {
    fn wrap(arena: Hybrid) -> Self {
        Self { arena, list: false, picked: 0, descents: 0, returns: 0, max_return: 0,
               peer_hits: 0, archived: 0 }
    }

    pub fn new(progress: usize, entry: Modes, guides: Vec<Plan>, examples: &[Board]) -> R<Self> {
        let arena = Hybrid::arena(progress, entry, guides, examples)?;
        if arena.guides[0].lines == 1 && !permitted(&arena.nodes[0], 1) {
            return Err("one single is reserved for the opening or the fortieth".into());
        }
        let mut state = Self::wrap(arena);
        state.schedule(0);
        Ok(state)
    }

    pub fn view(&self) -> &Hybrid { &self.arena }
    pub fn list_fields(&mut self, list: bool) { self.list = list; }
    pub fn print_tree(&self) -> R<()> { self.arena.print_tree() }
    pub fn matches(data: &[u8]) -> bool { data.starts_with(VERSION) }

    pub fn snapshot(&self) -> R<Vec<u8>> {
        let mut data = VERSION.to_vec();
        data.extend(self.arena.snapshot()?);
        Ok(data)
    }

    pub fn restore(data: &[u8]) -> R<Self> {
        let a = Hybrid::restore(data.strip_prefix(VERSION).ok_or("incompatible branch version")?)?;
        if !a.links.is_empty() || !a.later.is_empty() { return Err("unexpected branch edges".into()); }
        for n in a.nodes.iter().skip(1) {
            let p = n.parent.ok_or("orphan branch")?;
            let d = n.at.progress - a.nodes[p].at.progress;
            if !permitted(&a.nodes[p], d) || !a.matches_guide(p,d) {
                return Err("invalid branch transition".into());
            }
        }
        let mut unique = HashSet::new();
        for j in &a.current {
            if !unique.insert(j.node) || !permitted(&a.nodes[j.node], j.lines)
                || !a.matches_guide(j.node,j.lines) {
                return Err("invalid or duplicate branch owner".into());
            }
        }
        Ok(Self::wrap(a))
    }

    // Import only a drained, unconstrained opening. MIXED1 cannot advance
    // to a third-bag 1 until all 3/2 jobs in bags 2 and 3 (including parked
    // siblings) have drained. Neither the old third-bag 1s nor their scans
    // are admissible here. The opening 1 listing was NOT exhaustive.
    pub fn from_completed_opening(data: &[u8], examples: &[Board]) -> R<Self> {
        let prev = Bfs::restore(data)?;
        let cut = prev.sources.start;
        let a = &prev.arena;
        let root = a.nodes[0].at;
        if !prev.mixed || prev.returns != 0 || prev.reserve.is_some() || prev.tested != 0 ||
            prev.back.is_some() || prev.source().depth != 3 || prev.source().at.progress != 4 ||
            root.progress != 0 || root.board != [0; HEIGHT] || root.entry != Modes::Empty ||
            a.guides.len() != 1 || a.guides[0].lines != 0 ||
            a.guides[0].slots.iter().any(Option::is_some) ||
            a.nodes[..cut].iter().any(|n| !matches!((n.depth,n.at.progress), (0,0)|(1,1)|(2,3))) {
            return Err("expected a drained, unpinned empty-root MIXED1 opening at 1/2/1".into());
        }
        // Keep the proved prefix and its index. Only the first bag is open.
        let mut a = prev.arena;
        a.nodes.truncate(cut);
        for n in &mut a.nodes { n.children.retain(|&child|child < cut); }
        a.index.retain(|_, i| *i < cut);
        a.current.clear();
        a.queued = 0;
        a.best = a.nodes.iter().position(|n| n.at.progress == 3).ok_or("missing second bag")?;
        a.stats.best = 3;
        let mut from = root.board;
        for &end in examples {
            validate_board(&end)?;
            if !a.examples.contains(&(from,end)) { a.examples.push((from,end)); }
            from = end;
        }
        let mut s = Self::wrap(a);
        let j = s.next(0,1).ok_or("missing opening job")?;
        s.push(j);
        Ok(s)
    }

    fn next(&self, i: usize, max: usize) -> Option<Job> {
        let a = &self.arena;
        let n = &a.nodes[i];
        let lines = (1..=max).rev().find(|&d| permitted(n,d) && a.matches_guide(i,d))?;
        let pinned = a.guides.len() > n.depth+1;
        let terminal = n.at.progress + lines == GOAL;
        let suggest = pinned || (!terminal && (lines < 3 || !a.examples.is_empty()));
        Some(Job { node: i, lines, kind: if suggest { Work::Suggest } else { Work::Scan(vec![]) } })
    }

    fn push(&mut self, job: Job) {
        let a = &mut self.arena;
        // Stable FIFO within a priority. Do this once per discovery or
        // completed goal, never rescan the frontier for a worker quantum.
        let rank = priority(&a.nodes, &job);
        let pos = a.current.partition_point(|j| priority(&a.nodes, j) >= rank);
        a.current.insert(pos, job);
        a.queued += 1;
        a.stats.queue_peak = a.stats.queue_peak.max(a.queued);
    }

    fn schedule(&mut self, i: usize) {
        if let Some(j) = self.next(i,3) { self.push(j); }
    }

    fn accept(&mut self, parent: usize, at: Boundary) -> R<()> {
        let a = &mut self.arena;
        let p = &a.nodes[parent];
        let d = at.progress.checked_sub(p.at.progress).ok_or("invalid progress")?;
        if !(1..=3).contains(&d) || !permitted(p,d) || !a.matches_guide(parent,d) {
            return Err("invalid branch result".into());
        }
        // Same depth, end field, progress and required hold entry imply
        // the same future, including pins. Keep the first parent stable.
        if a.index.contains_key(&(p.depth + 1, at)) {
            a.stats.seen += 1;
            return Ok(());
        }
        let best = a.best;
        let id = a.register(Some(parent), at).ok_or("unexpected branch endpoint")?;
        a.stats.hits[d-1] += 1;
        // Rank alone can prefer a shorter prefix. Report furthest progress.
        if a.nodes[best].at.progress > at.progress { a.best = best; }
        else if a.nodes[best].at.progress < at.progress { a.best = id; }
        if self.list { a.print_field(id,0); }
        if at.progress != GOAL { self.schedule(id); }
        Ok(())
    }
}

struct Packet {
    owner: Owner,
    target: Option<Board>,
    credits: u64,
}

struct Reply {
    slot: usize,
    owner: Owner,
}

struct Slot {
    // A running field retains the same slot across all quanta, including
    // checkpoint drains and the move from targets to the general scan.
    active: Option<(usize,u64)>,
    stack: Vec<Job>,
    depth: Option<usize>,
}

impl Slot {
    fn new() -> Self { Self { active: None, stack: Vec::new(), depth: None } }
}

// Stop at each verified endpoint, even for opening singles. Limit means
// yield, not exhaustion. No worker borrows a sibling's remaining intervals.
fn compute(mut packet: Packet, cache: &mut Cache, ctrl: &ExecutionControl,
           examples: &[(Board,Board)], root: &mut Option<(usize, Arc<Openings>)>) -> R<Owner> {
    let o = &mut packet.owner;
    std::mem::swap(&mut o.cache, cache);
    // A node fixes both starting occupancy and pins for this run. Hold
    // one physical opening catalog per worker across hits and goals.
    let node = o.job.node;
    if root.as_ref().is_some_and(|(i,_)| *i != node) { *root = None; }
    if matches!(o.job.kind, Work::Suggest | Work::Direct(_)) {
        o.openings = root.take().map(|(_,r)| r);
        o.probe(packet.target, examples, ctrl, packet.credits)?;
        *root = o.openings.take().map(|r| (node,r));
    } else {
        o.prepare()?;
        if let Work::Resident(s) = &mut o.job.kind {
            if s.frames[0].root.is_none() {
                s.frames[0].root = root.as_ref().map(|(_,r)| r.clone());
            }
        }
        o.scan(ctrl, packet.credits, None)?;
        if let Work::Resident(s) = &o.job.kind {
            if let Some(r) = s.frames.first().and_then(|f| f.root.as_ref()) {
                *root = Some((node,r.clone()));
            }
        }
    }
    std::mem::swap(&mut o.cache, cache);
    Ok(packet.owner)
}

impl Branch {
    fn choose(&mut self, slot: &mut Slot) -> R<Option<Job>> {
        let a = &mut self.arena;
        let first = a.current.front().map(|j| priority(&a.nodes, j));
        let held = slot.stack.last().map(|j| priority(&a.nodes, j));
        let job = if first > held {
            // Strictly increasing priority bounds the private stack. Its
            // top outranks all its predecessors. An equal live job keeps
            // its owner and memo. Other workers never take these intervals.
            if let Some(parent) = slot.stack.last_mut() {
                if let Work::Resident(s) = &parent.kind {
                    parent.kind = Work::Scan(s.snapshot()?);
                    self.archived += 1;
                }
            }
            self.picked += 1;
            a.queued -= 1;
            a.current.pop_front().unwrap()
        } else {
            let Some(job) = slot.stack.pop() else { return Ok(None) };
            job
        };
        let next = self.arena.nodes[job.node].depth;
        if let Some(prev) = slot.depth {
            if next > prev { self.descents += 1; }
            if next < prev {
                self.returns += 1;
                self.max_return = self.max_return.max(prev-next);
            }
        }
        slot.depth = Some(next);
        Ok(Some(job))
    }

    fn receive(&mut self, reply: Reply, slot: &mut Slot, concurrent: bool) -> R<u64> {
        let o = reply.owner;
        let (node,credits) = slot.active.take().ok_or("unleased branch result")?;
        if node != o.job.node || o.used > credits { return Err("branch lease mismatch".into()); }
        let d = o.job.lines;
        let direct = matches!(o.job.kind, Work::Suggest | Work::Direct(_));
        let m = &mut self.arena.stats;
        m.steps += o.used;
        m.spin_order_cuts += o.cuts;
        if direct { m.probes += o.used; }
        else {
            m.live_scans += 1;
            m.scan_steps[d-1] += o.used;
            m.scan_busy += o.busy;
            m.exhausted[d-1] += u64::from(o.exhausted);
        }
        if o.splits != 0 { return Err("branch node unexpectedly split".into()); }
        for at in o.hits {
            if concurrent { self.peer_hits += 1; }
            self.accept(node, at)?;
        }
        if !o.complete {
            slot.stack.push(o.job);
        } else if direct && self.arena.nodes[node].depth + 1 >= self.arena.guides.len() {
            // Direct suggestions cover only part of this very same goal.
            slot.stack.push(Job {node, lines:d, kind:Work::Scan(vec![])});
        } else if let Some(lower) = self.next(node, d-1) {
            // A completed (field, goal) is never reopened. Its strictly
            // weaker alternative competes with ALL other confirmed work.
            self.push(lower);
        }
        Ok(credits)
    }
}

impl Branch {
    // At equal priority, a continuation precedes an unstarted peer.
    // Otherwise every checkpoint could silently rotate the tied owners.
    fn park(&mut self, slots: &mut [Slot]) {
        for slot in slots.iter_mut().rev() {
            debug_assert!(slot.active.is_none());
            for j in slot.stack.drain(..) { self.arena.current.push_front(j); }
        }
        self.arena.queued = self.arena.current.len();
        self.arena.stats.queue_peak = self.arena.stats.queue_peak.max(self.arena.queued);
    }

    // Save only after all dispatched credits have returned. Slots remain
    // pinned in a live process. A resumed process may use a different width.
    fn save(&mut self, path: &Path, slots: &mut [Slot]) -> R<()> {
        let sizes: Vec<_> = slots.iter().map(|s| s.stack.len()).collect();
        self.park(slots);
        let data = self.snapshot();
        for (slot,n) in slots.iter_mut().zip(sizes) {
            slot.stack.extend(self.arena.current.drain(..n).rev());
        }
        self.arena.queued = self.arena.current.len();
        save_atomic(path, &data?)
    }

    fn report(&self, slots: &[Slot]) {
        let s = &self.arena;
        let mut depths = BTreeMap::<usize,[usize;3]>::new();
        for j in s.current.iter().chain(slots.iter().flat_map(|slot| slot.stack.iter())) {
            depths.entry(s.nodes[j.node].depth+1).or_default()[j.lines-1] += 1;
        }
        eprintln!("branch steps={} progress={} fields={} pending_by_bag={:?} peak_workers={} \
                   picked={} descents={} returns={} max_return={} peer_hits={} suspended={} splits={}",
            s.stats.steps, s.progress(), s.nodes.len()-1, depths, s.stats.peak_active,
            self.picked, self.descents, self.returns, self.max_return, self.peer_hits,
            self.archived, s.stats.scan_splits);
    }

    fn route(&mut self, ctrl: &ExecutionControl, budget: Option<u64>,
             checkpoint: Option<(&Path,u64)>, until: Option<usize>,
             slots: &mut [Slot], senders: &[mpsc::Sender<Packet>],
             replies: &mpsc::Receiver<R<Reply>>, peak: &AtomicUsize) -> R<Outcome> {
        let end = self.arena.stats.steps.saturating_add(budget.unwrap_or(u64::MAX));
        let interval = checkpoint.map_or(u64::MAX, |(_,n)| n);
        let mut save = self.arena.stats.steps.saturating_add(interval);
        let mut reserved = 0;
        let mut active = 0;
        let mut reached = until.is_some_and(|n| self.arena.nodes.iter().any(|v|v.depth >= n));
        loop {
            let steps = self.arena.stats.steps;
            let solved = self.arena.progress() == GOAL;
            let pause = ctrl.is_cancelled() || reached || steps >= end;
            if active == 0 {
                let empty = self.arena.current.is_empty() && slots.iter().all(|s| s.stack.is_empty());
                if solved || pause || empty || steps >= save {
                    self.arena.stats.peak_active = self.arena.stats.peak_active.max(peak.load(Ordering::Relaxed));
                    self.report(slots);
                    if let Some((path,_)) = checkpoint { self.save(path,slots)?; }
                    if solved { return Ok(Outcome::Limit); } // prove after releasing the pool
                    if empty { return Ok(Outcome::Exhausted); }
                    if pause { return Ok(Outcome::Pending); }
                    save = steps.saturating_add(interval);
                }
            }
            if !pause && !solved {
                // Offer new fields to genuinely idle peers before allowing
                // busy owners to suspend and descend on their own stacks.
                // A small remaining budget belongs to all runnable nodes;
                // don't give the entire checkpoint tail to the first slot.
                let owned = slots.iter().filter(|s| s.active.is_none() && !s.stack.is_empty()).count();
                let mut ready = (owned + self.arena.queued).min(slots.len() - active);
                for free in [true, false] {
                    for (i,slot) in slots.iter_mut().enumerate() {
                        if ready == 0 { break; }
                        let left = (save.min(end)-steps).saturating_sub(reserved);
                        if left == 0 { break; }
                        if slot.active.is_some() || slot.stack.is_empty() != free { continue; }
                        let Some(job) = self.choose(slot)? else { continue; };
                        let credit = left.div_ceil(ready as u64).min(QUANTUM);
                        ready -= 1;
                        let node = job.node;
                        let a = &mut self.arena;
                        let target = a.guides.get(a.nodes[node].depth+1).map(|p|p.start);
                        match &job.kind {
                            Work::Suggest => a.stats.goals[job.lines-1] += 1,
                            Work::Scan(data) if !data.is_empty() => a.stats.cold_resumes += 1,
                            Work::Resident(_) => a.stats.warm_resumes += 1,
                            _ => {}
                        }
                        let owner = Owner::new(job, &a.nodes, &a.guides, Cache::default(), true);
                        senders[i].send(Packet { owner, target, credits:credit })
                            .map_err(|_|"branch worker disconnected")?;
                        slot.active = Some((node,credit));
                        active += 1;
                        reserved += credit;
                        a.stats.dispatches += 1;
                    }
                }
            }
            if active == 0 { return Err("no dispatchable branch job".into()); }
            let reply = replies.recv().map_err(|_|"branch result channel closed")??;
            let i = reply.slot;
            let before = self.arena.nodes.len();
            reserved -= self.receive(reply, &mut slots[i], active > 1)?;
            active -= 1;
            if let Some(n) = until {
                reached |= self.arena.nodes[before..].iter().any(|v| v.depth >= n);
            }
        }
    }

    pub fn run(&mut self, workers: usize, budget: Option<u64>, cancel: CancellationToken,
               checkpoint: Option<(&Path,u64)>, until: Option<usize>) -> R<Outcome> {
        if workers == 0 || checkpoint.is_some_and(|(_,n)| n==0) {
            return Err("workers and save interval must be positive".into());
        }
        // Restores and width changes put suspended jobs back into the
        // global queue. Re-rank those too, even for older BRANCH1 states.
        let a = &mut self.arena;
        if budget != Some(0) && !cancel.is_cancelled() {
            a.current.make_contiguous().sort_by_key(|j| std::cmp::Reverse(priority(&a.nodes, j)));
        }
        let ctrl = ExecutionControl::new(cancel).with_parallelism(workers);
        let examples = self.arena.examples.clone();
        let mut slots: Vec<_> = (0..workers).map(|_| Slot::new()).collect();
        let busy = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let (done, replies) = mpsc::channel();
        let result = std::thread::scope(|scope| -> R<Outcome> {
            let mut pool = Vec::new();
            let mut senders = Vec::new();
            for slot in 0..workers {
                let permit = ctrl.compute_budget().try_acquire_worker().ok_or("branch permit unavailable")?;
                let (tx,rx) = mpsc::channel();
                let done = done.clone();
                let (busy,peak,ctrl,examples) = (&busy,&peak,&ctrl,&examples);
                let mut cache = self.arena.worker_caches.pop().unwrap_or_else(Cache::reusable);
                let handle = std::thread::Builder::new().name(format!("naga-field-{slot}"))
                    .stack_size(4 << 20).spawn_scoped(scope,move || with_compute_worker(permit,|| {
                        let mut root = None;
                        while let Ok(packet) = rx.recv() {
                            peak.fetch_max(busy.fetch_add(1,Ordering::Relaxed)+1,Ordering::Relaxed);
                            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
                                compute(packet,&mut cache,ctrl,examples,&mut root)))
                                .unwrap_or_else(|_| Err("branch worker panicked".into()));
                            busy.fetch_sub(1,Ordering::Relaxed);
                            if done.send(result.map(|owner|Reply{slot,owner})).is_err() { break; }
                        }
                        cache
                    })).map_err(|e| e.to_string())?;
                pool.push(handle);
                senders.push(tx);
            }
            drop(done);
            let outcome = self.route(&ctrl,budget,checkpoint,until,&mut slots,&senders,&replies,&peak);
            drop(senders);
            for h in pool {
                self.arena.worker_caches.push(h.join().map_err(|_|"branch worker join failed")?);
            }
            outcome
        })?;
        self.park(&mut slots);
        if result == Outcome::Limit { self.arena.solved(workers) } else { Ok(result) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> Branch {
        Branch::new(0, Modes::Empty, vec![Plan::default()], &[]).unwrap()
    }

    fn end(tag: u16, progress: usize) -> Boundary {
        let mut board = [0; HEIGHT];
        board[0] = tag;
        Boundary {board, progress, entry: Modes::Held}
    }

    // Synthetic oracle replies isolate scheduling from physical feasibility.
    fn hand_out(s: &mut Branch, slot: &mut Slot, node: usize, lines: usize) -> Owner {
        assert!(slot.active.is_none());
        let j = s.choose(slot).unwrap().unwrap();
        assert_eq!((j.node, j.lines), (node, lines));
        slot.active = Some((node, 10));
        Owner::new(j, &s.arena.nodes, &s.arena.guides, Cache::default(), true)
    }

    fn finish(s: &mut Branch, slot: &mut Slot, mut owner: Owner, hits: Vec<Boundary>) {
        owner.job.kind = Work::Scan(vec![]);
        owner.complete = true;
        owner.hits = hits;
        s.receive(Reply {slot: 0,owner}, slot, true).unwrap();
    }

    #[test]
    fn deepest_beats_local_fallback_then_highest_goal_then_previous_gain() {
        let mut s = blank();
        let mut a = Slot::new();
        let root = hand_out(&mut s, &mut a, 0,3);
        finish(&mut s, &mut a, root, vec![]);
        let root = hand_out(&mut s, &mut a, 0,2);
        finish(&mut s, &mut a, root, vec![end(1,2),end(2,2)]);
        let j = hand_out(&mut s, &mut a, 1,3);
        finish(&mut s, &mut a, j, vec![end(3,5)]);
        // Deeper work beats both the same-depth sibling and the just
        // completed node's fallback. Even a deeper 2 beats a shallower 3.
        let j = hand_out(&mut s, &mut a, 3,3);
        finish(&mut s, &mut a, j, vec![]);
        let j = hand_out(&mut s, &mut a, 3,2);
        finish(&mut s, &mut a, j, vec![]);
        let j = hand_out(&mut s, &mut a, 2,3);
        finish(&mut s, &mut a, j, vec![]);
        let j = hand_out(&mut s, &mut a, 1,2);
        finish(&mut s, &mut a, j, vec![end(4,4)]);
        s.accept(2, end(5,5)).unwrap();
        let j = hand_out(&mut s, &mut a, 5,3);
        finish(&mut s, &mut a, j, vec![]);
        hand_out(&mut s, &mut a, 4,3);
        assert_eq!(s.max_return, 1);
    }

    #[test]
    fn no_wait_for_sibling_and_no_loss_when_it_answers_late() {
        let mut s = blank();
        let (mut a,mut b) = (Slot::new(),Slot::new());
        let root = hand_out(&mut s, &mut a, 0,3);
        finish(&mut s, &mut a, root, vec![end(1,3),end(2,3)]);
        let mut late = hand_out(&mut s, &mut b, 1,3);
        let j = hand_out(&mut s, &mut a, 2,3);
        finish(&mut s, &mut a, j, vec![end(3,6)]);
        let j = hand_out(&mut s, &mut a, 3,3);
        finish(&mut s, &mut a, j, vec![end(4,9)]);
        let j = hand_out(&mut s, &mut a, 4,3);
        finish(&mut s, &mut a, j, vec![]);
        for i in [4,3,2] {
            let j = hand_out(&mut s, &mut a, i,2);
            finish(&mut s, &mut a, j, vec![]);
        }
        let j = hand_out(&mut s, &mut a, 0,2);
        finish(&mut s, &mut a, j, vec![]);
        let j = hand_out(&mut s, &mut a, 0,1);
        finish(&mut s, &mut a, j, vec![]);
        assert!(s.choose(&mut a).unwrap().is_none());
        assert_eq!(b.active, Some((1,10)));
        late.hits = vec![end(5,6),end(5,6)];
        s.receive(Reply {slot:1, owner:late}, &mut b, false).unwrap();
        hand_out(&mut s, &mut a, 5,3);
        assert_eq!(s.arena.stats.seen, 1);
        assert!(s.choose(&mut Slot::new()).unwrap().is_none());
        hand_out(&mut s, &mut b, 1,3);
    }

    #[test]
    fn checkpoint_does_not_rotate_tied_continuations() {
        let mut s = blank();
        let mut a = Slot::new();
        let root = hand_out(&mut s, &mut a, 0,3);
        finish(&mut s, &mut a, root, vec![end(1,3),end(2,3)]);
        let j = hand_out(&mut s, &mut a, 1,3);
        s.receive(Reply {slot:0, owner:j},&mut a,false).unwrap();
        s.park(std::slice::from_mut(&mut a));
        let data = s.snapshot().unwrap();
        let mut t = Branch::restore(&data).unwrap();
        t.run(2,Some(0),CancellationToken::new(),None,None).unwrap();
        assert_eq!(data,t.snapshot().unwrap());
        hand_out(&mut t,&mut a,1,3);
        hand_out(&mut t,&mut Slot::new(),2,3);
    }

    #[test]
    fn resume_changes_width_keeps_exclusive_owners_and_no_middle_single() {
        let mut s = Branch::new(0, Modes::Empty,
            vec![Plan { lines: 1, ..Plan::default() }], &[]).unwrap();
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/research").join(format!("branch-{}.chk",std::process::id()));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut steps = 0;
        for (width,n) in [(1,2),(9,4000),(2,200)] {
            let status = s.run(width,Some(n),CancellationToken::new(),Some((&path,113)),None).unwrap();
            assert_eq!(status, Outcome::Pending);
            steps += n;
            let restored = Branch::restore(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(restored.arena.stats.steps, steps);
            assert_eq!(restored.arena.current.len(), s.arena.current.len());
            assert_eq!(restored.arena.nodes.len(), s.arena.nodes.len());
            assert_eq!(s.arena.stats.scan_splits, 0);
            assert!(s.arena.current.iter().all(|j| j.node == 0 || j.lines >= 2));
            s = restored;
        }
        assert!(s.arena.nodes.len() >= 9);
        let stop = CancellationToken::new();
        stop.handle().cancel();
        assert_eq!(s.run(2,None,stop,None,None).unwrap(),Outcome::Pending);
        assert_eq!(s.arena.stats.steps,steps);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn all_physical_siblings_survive_repeated_early_yields_and_restore() {
        let mut p = fixture(include_str!("../../../../../../fixtures/two.txt"), 5);
        p.lines = 2;
        p.slots[PIECES.iter().position(|&v| v == b'J').unwrap()] = None;
        let mut ordered = Search::fields(5,Modes::Held,vec![p.clone()]).unwrap();
        let mut expected = HashSet::new();
        ordered.execute(1,None,CancellationToken::new(),None,Some(&mut |hit| {
            let mut hits = vec![];
            record(&mut hits,hit)?;
            expected.extend(hits);
            Ok(false)
        })).unwrap();
        assert_eq!(expected.len(),3);
        let mut s = Branch::new(5,Modes::Held,vec![p],&[]).unwrap();
        // Remove only child work so we can compare this one full bag
        // against the regular enumerator after every yield.
        let ctrl = ExecutionControl::new(CancellationToken::new()).with_parallelism(1);
        let mut cache = Cache::reusable();
        let mut root = None;
        let mut slot = Slot::new();
        while !s.arena.current.is_empty() {
            let owner = hand_out(&mut s,&mut slot,0,2);
            let packet = Packet {owner,target:None,credits:10};
            let permit = ctrl.compute_budget().try_acquire_worker().unwrap();
            let owner = with_compute_worker(permit, ||
                compute(packet,&mut cache,&ctrl,&[],&mut root)).unwrap();
            s.receive(Reply {slot:0,owner}, &mut slot,false).unwrap();
            s.arena.current.clear();
            s.arena.queued = 0;
            if let Some(job) = slot.stack.pop() { s.push(job); }
            s = Branch::restore(&s.snapshot().unwrap()).unwrap();
            assert!(s.arena.stats.steps < 10000);
        }
        let actual: HashSet<_> = s.arena.nodes.iter().skip(1).map(|n|n.at).collect();
        assert_eq!(expected,actual);
    }
}
