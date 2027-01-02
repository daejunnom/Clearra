//! Bag-synchronous bootstrap. A level is one contiguous range of equal
//! depth and progress. The suffix after that range consists exclusively
//! of verified children of the active tier. Mixed mode can suspend a
//! two-single listing to try newly verified siblings as one BFS cohort.
use super::*;
mod branch;
pub use branch::Branch;
use std::ops::Range;

const HEADER: &[u8] = b"NAGA/BFS1/SRS+Sonic1/P7-IOTSZJL-lex1/40\n";

const MIXED: &[u8] = b"NAGA/MIXED1/SRS+Sonic1/P7-IOTSZJL-lex1/40\n";

// The parent's remaining two-single jobs are stored using the existing
// Hybrid.later queue format. All these jobs have the same spin word.
struct Reserve {
    parents: Range<usize>,
    direct: bool,
}

pub struct Bfs {
    mixed: bool,
    reserve: Option<Reserve>,
    // Child IDs below this boundary were already tried as siblings.
    tested: usize,
    arena: Hybrid,
    sources: Range<usize>,
    // Only the immediately preceding 3 tier is reversible.
    back: Option<usize>,
    tier: usize,
    direct: bool,
    returns: usize,
    owners: u64,
    donations: u64,
    peak_nodes: usize,
    list: bool,
}

impl Hybrid {
    fn print_field(&self, id: usize, generation: usize) {
        let n = &self.nodes[id];
        let parent = n.parent.expect("non-root candidate");
        let d = n.at.progress - self.nodes[parent].at.progress;
        println!("candidate bag={} generation={generation} lines={d} parent={parent} node={id} progress={} entry={:?} rows={:?}",
            n.depth, n.at.progress, n.at.entry, &n.at.board[..height(&n.at.board)]);
    }

    // Materialize a coherent tree from a single atomic checkpoint. Logs
    // can be ahead of that checkpoint after an interrupted invocation.
    pub fn print_tree(&self) -> R<()> {
        let root = self.nodes[0].at;
        if root.progress != 0 || root.entry != Modes::Empty || root.board != [0; HEIGHT] {
            return Err("tree export requires the empty opener root".into());
        }
        for id in 1..self.nodes.len() { self.print_field(id, 0); }
        Ok(())
    }

}

impl Bfs {
    pub fn new(progress: usize, entry: Modes, guides: Vec<Plan>, examples: &[Board]) -> R<Self> {
        let arena = Hybrid::arena(progress, entry, guides, examples)?;
        let mut state = Self {
            mixed: false, reserve: None, tested: 0,
            arena, sources: 0..1, back: None, tier: 0, direct: false,
            returns: 0, owners: 0, donations: 0, peak_nodes: 0, list: false,
        };
        state.begin(3);
        Ok(state)
    }

    pub fn enable_mixed(&mut self) { self.mixed = true; }
    pub fn mode(&self) -> &'static str { if self.mixed { "mixed" } else { "bfs" } }

    pub fn view(&self) -> &Hybrid { &self.arena }
    pub fn list_fields(&mut self, list: bool) { self.list = list; }

    fn source(&self) -> &Node { &self.arena.nodes[self.sources.start] }
    fn fresh(&self) -> usize { self.sources.end + self.tested }
    fn children(&self) -> usize { self.arena.nodes.len() - self.fresh() }
    fn pinned(&self) -> bool { self.arena.guides.len() > self.source().depth + 1 }

    fn begin(&mut self, d: usize) {
        self.tier = d.min(GOAL - self.source().at.progress);
        let terminal = self.source().at.progress + self.tier == GOAL;
        let hints = self.arena.examples.iter().any(|(a,b)| blocks(a)+28 == blocks(b)+10*self.tier);
        self.queue(self.pinned() || (!terminal && (self.tier < 3 || hints)));
    }

    fn queue(&mut self, direct: bool) {
        let s = &mut self.arena;
        debug_assert!(s.current.is_empty());
        self.direct = direct;
        s.stats.waves += 1;
        for node in self.sources.clone() {
            if !s.matches_guide(node, self.tier) { continue; }
            let kind = if direct { Work::Suggest } else { Work::Scan(vec![]) };
            s.current.push_back(Job { node, lines: self.tier, kind });
        }
        s.queued = s.current.len() + s.later.values().map(VecDeque::len).sum::<usize>();
        s.stats.queue_peak = s.stats.queue_peak.max(s.queued);
    }

    // A successful exit is a field plus the child's required hold modes.
    // All parents of a duplicate have the same spin word, so the first
    // proof is sufficient. No lower rank or pending DFS edge is retained.
    fn accept(&mut self, parent: usize, at: Boundary) {
        let s = &mut self.arena;
        let depth = s.nodes[parent].depth + 1;
        if s.index.contains_key(&(depth, at)) {
            s.stats.seen += 1;
            return;
        }
        let Some(id) = s.register(Some(parent), at) else { return };
        s.stats.hits[self.tier-1] += 1;
        if self.list { self.arena.print_field(id, self.returns); }
    }

    pub fn print_tree(&self) -> R<()> { self.arena.print_tree() }

    fn status(&self, event: &str) {
        let s = &self.arena;
        eprintln!("bfs={event} bag={} progress={} tier={} phase={} sources={} pending={} children={} \
                   steps={} owners={} tail_batches={} peak_nodes={} peak_workers={} returns={} parked={} tested={}",
            self.source().depth + 1, self.source().at.progress, self.tier,
            if self.direct { "targets" } else { "scan" }, self.sources.len(), s.current.len(),
            self.children(), s.stats.steps, self.owners, self.donations, self.peak_nodes,
            s.stats.peak_active, self.returns, s.queued-s.current.len(), self.tested);
    }

    // Only unfinished work for the immediately adjacent sibling group
    // may be revisited. Never retain a stack of earlier depth choices.
    fn descend(&mut self) -> R<()> {
        let first = self.fresh();
        let free = !self.pinned() && self.arena.guides.get(self.source().depth)
            .is_none_or(|p| p.lines == 0);
        let early = self.mixed && self.tier == 2;
        let s = &mut self.arena;
        self.reserve = None;
        s.later.clear();
        s.queued = 0;
        if early && (!s.current.is_empty() || self.tested != 0) {
            self.reserve = Some(Reserve { parents: self.sources.clone(), direct: self.direct });
            while let Some(mut job) = s.current.pop_front() {
                // Freeze intervals, not all physical caches of a suspended field.
                if let Work::Resident(scanner) = &job.kind {
                    job.kind = Work::Scan(scanner.snapshot()?);
                }
                s.enqueue(job);
            }
        }
        debug_assert!(s.current.is_empty());
        for n in &s.nodes[first..] {
            if s.examples.len() >= 128 { break; }
            let edge = (s.nodes[n.parent.unwrap()].at.board, n.at.board);
            if !s.examples.contains(&edge) { s.examples.push(edge); }
        }
        self.back = (self.tier == 3 && free).then_some(self.sources.start);
        self.sources = first..s.nodes.len();
        self.tested = 0;
        s.best = first;
        self.begin(3);
        Ok(())
    }

    fn resume_siblings(&mut self, prev: Reserve) {
        let s = &mut self.arena;
        self.sources = prev.parents;
        self.tested = s.nodes.len() - self.sources.end;
        self.tier = 2;
        self.direct = prev.direct;
        s.current = std::mem::take(&mut s.later).into_values().flatten().collect();
        s.queued = s.current.len();
        self.status("siblings");
    }

    // Called at exhaustion or at a safe pause after new two-single hits.
    // False means this bootstrap is stuck, not a proof of impossibility.
    fn transition(&mut self) -> R<bool> {
        let d = self.tier;
        let early = self.mixed && d == 2 && self.children() != 0;
        debug_assert!(early || self.arena.current.is_empty());
        if self.direct && self.arena.current.is_empty() && !self.pinned()
            && (d != 1 || self.children() == 0) {
            self.queue(false);
            if !early { return Ok(true); }
        }
        if self.children() != 0 {
            self.descend()?;
            return Ok(true);
        }
        if d == 2 && self.tested != 0 {
            // All known two-single siblings have now failed on 3 and 2.
            // Their combined set gets the single fallback, not their parents.
            if self.source().at.progress + 3 == GOAL {
                // Every sibling already tried its only remaining single.
                return Ok(false);
            }
            self.sources = self.sources.end..self.arena.nodes.len();
            self.tested = 0;
            self.arena.best = self.sources.start;
            self.begin(1);
        } else if d <= 2 && self.reserve.is_some() {
            let prev = self.reserve.take().unwrap();
            self.resume_siblings(prev);
        } else if d == 3 {
            self.begin(2);
        } else if self.back.is_some() && (d == 1 || !self.pinned()) {
            // The 3 successors have no continuation worth keeping.
            // Forget them, including indexes, before trying the previous 2.
            let from = self.back.take().unwrap();
            let end = self.sources.start;
            let s = &mut self.arena;
            for n in s.nodes.drain(end..) { s.index.remove(&(n.depth, n.at)); }
            for n in &mut s.nodes[from..] { n.children.clear(); }
            s.best = from;
            s.stats.best = s.nodes[from].at.progress;
            self.sources = from..end;
            if self.list {
                println!("rollback generation={} discard_from={end}", self.returns);
            }
            self.returns += 1;
            self.begin(2);
        } else if d == 2 {
            self.begin(1);
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    #[cfg(test)]
    fn finish(&mut self) -> bool { self.transition().unwrap() }

    pub fn run(
        &mut self, workers: usize, budget: Option<u64>, cancel: CancellationToken,
        checkpoint: Option<(&Path,u64)>, until: Option<usize>,
    ) -> R<Outcome> {
        if workers == 0 || checkpoint.is_some_and(|(_,n)| n == 0) {
            return Err("workers and save interval must be positive".into());
        }
        let stop = self.arena.stats.steps.saturating_add(budget.unwrap_or(u64::MAX));
        let interval = checkpoint.map_or(u64::MAX, |(_,n)| n);
        let mut save = self.arena.stats.steps.saturating_add(interval);
        let ctrl = ExecutionControl::new(cancel.clone()).with_parallelism(workers);
        loop {
            if self.arena.progress() == GOAL {
                if let Some((p,_)) = checkpoint { save_atomic(p, &self.snapshot()?)?; }
                return self.arena.solved(workers);
            }
            // Resolve the barrier even on the last available step. This
            // makes a checkpoint at exactly the boundary unambiguous.
            let reached = until.is_some_and(|n| self.source().depth >= n);
            let early = self.mixed && self.tier == 2 && self.children() != 0;
            if !reached && (early || self.arena.current.is_empty()) {
                self.status(if early { "descend" } else { "drained" });
                let previous_depth = self.source().depth;
                if !self.transition()? {
                    if let Some((p,_)) = checkpoint { save_atomic(p, &self.snapshot()?)?; }
                    return Ok(Outcome::Exhausted);
                }
                if self.mixed && previous_depth != self.source().depth {
                    // Persist new candidates and the parked parent together,
                    // even when the regular save interval is still far away.
                    if let Some((p,_)) = checkpoint { save_atomic(p, &self.snapshot()?)?; }
                }
                continue;
            }
            let steps = self.arena.stats.steps;
            let paused = reached || steps >= stop || cancel.is_cancelled();
            if paused || steps >= save {
                self.status(if paused { "paused" } else { "checkpoint" });
                if let Some((p,_)) = checkpoint { save_atomic(p, &self.snapshot()?)?; }
                if paused { return Ok(Outcome::Pending); }
                save = steps.saturating_add(interval);
            }
            self.batch(&ctrl, &cancel, stop.min(save) - steps)?;
            // General fallback for a missing 1-target proposal only.
            // Do not enumerate the enormous remainder once a batch hits.
            if self.tier == 1 && !self.direct && self.children() > 0 {
                self.arena.current.clear();
                self.arena.queued = self.arena.later.values().map(VecDeque::len).sum();
            }
        }
    }

    pub fn matches(data: &[u8]) -> bool { data.starts_with(HEADER) || data.starts_with(MIXED) }

    pub fn snapshot(&self) -> R<Vec<u8>> {
        let mut w = Output(if self.mixed { MIXED } else { HEADER }.to_vec());
        if self.mixed {
            w.n(self.tested);
            w.n(self.reserve.is_some() as usize);
            if let Some(prev) = &self.reserve {
                w.n(prev.parents.start);
                w.n(prev.parents.end);
                w.n(prev.direct as usize);
            }
        }
        w.n(self.sources.start);
        w.n(self.sources.end);
        w.n(self.back.map_or(0, |i| i+1));
        w.n(self.tier);
        w.n(self.direct as usize);
        w.n(self.returns);
        w.0.extend(self.arena.snapshot()?);
        w.0.extend(checksum(&w.0).to_le_bytes());
        Ok(w.0)
    }

    pub fn restore(data: &[u8]) -> R<Self> {
        let (payload, tail) = data.split_at(data.len().saturating_sub(8));
        if checksum(payload).to_le_bytes() != tail { return Err("BFS checksum mismatch".into()); }
        let mixed = payload.starts_with(MIXED);
        let mut r = Input(payload.strip_prefix(if mixed { MIXED } else { HEADER })
            .ok_or("incompatible BFS version")?);
        let tested = if mixed { r.n(payload.len())? } else { 0 };
        let reserve = if mixed && r.n(1)? != 0 {
            Some(Reserve { parents: r.n(payload.len())?..r.n(payload.len())?, direct: r.n(1)? == 1 })
        } else { None };
        let sources = r.n(payload.len())?..r.n(payload.len())?;
        let back = r.n(payload.len())?.checked_sub(1);
        let tier = r.n(3)?;
        let direct = r.n(1)? == 1;
        let returns = r.n(GOAL)?;
        let arena = Hybrid::restore(r.0)?;
        if sources.is_empty() || sources.end > arena.nodes.len() || tier == 0 ||
            !arena.links.is_empty() || arena.best < sources.start ||
            tested > arena.nodes.len()-sources.end || (tested > 0 && (tier != 2 || reserve.is_some())) ||
            (reserve.is_none() && !arena.later.is_empty()) {
            return Err("invalid BFS frontier".into());
        }
        let src = &arena.nodes[sources.start];
        if src.at.progress + tier > GOAL ||
            arena.nodes[sources.clone()].iter().any(|n| n.depth != src.depth || n.rank != src.rank) ||
            arena.nodes[sources.end..].iter().any(|n| !n.parent.is_some_and(|p| sources.contains(&p))
                || n.at.progress != src.at.progress + tier) ||
            back.is_some_and(|i| i >= sources.start || arena.nodes[i..sources.start].iter().any(|p|
                p.depth + 1 != src.depth || p.at.progress + 3 != src.at.progress)) {
            return Err("mixed BFS levels".into());
        }
        let mut seen = HashSet::new();
        for j in &arena.current {
            if !sources.contains(&j.node) || !seen.insert(j.node) || j.lines != tier ||
                matches!(j.kind, Work::Scan(_)) == direct {
                return Err("invalid BFS node assignment".into());
            }
        }
        if let Some(prev) = &reserve {
            if prev.parents.is_empty() || prev.parents.end > sources.start || back.is_some() ||
                arena.nodes[prev.parents.clone()].iter().any(|n| n.depth+1 != src.depth ||
                    n.at.progress+2 != src.at.progress) ||
                arena.nodes[prev.parents.end..sources.end].iter().any(|n| n.rank != src.rank ||
                    !n.parent.is_some_and(|p| prev.parents.contains(&p))) {
                return Err("invalid suspended sibling range".into());
            }
            for j in arena.later.values().flatten() {
                if !prev.parents.contains(&j.node) || j.lines != 2 || !seen.insert(j.node) ||
                    matches!(j.kind, Work::Scan(_)) == prev.direct {
                    return Err("invalid suspended sibling job".into());
                }
            }
        }
        Ok(Self { mixed, reserve, tested, arena, sources, back, tier, direct, returns,
            owners: 0, donations: 0, peak_nodes: 0, list: false })
    }
}

// A job owns its entire field. Only compact verified boundaries cross
// the worker boundary, not coverage masks or lists of placement variants.
struct Owner {
    job: Job,
    plan: Plan,
    entry: Modes,
    cache: Cache,
    hits: Vec<Boundary>,
    yield_on_hit: bool,
    openings: Option<Arc<Openings>>,
    used: u64,
    complete: bool,
    exhausted: bool,
    cuts: u64,
    busy: Duration,
    splits: u64,
    peak: usize,
}

fn record(hits: &mut Vec<Boundary>, hit: &Candidate) -> R<bool> {
    let board = hit.end_board.ok_or("missing BFS endpoint")?;
    let progress = hit.plan.progress + hit.plan.lines;
    if progress == GOAL {
        hits.push(Boundary { board, entry: Modes::Both, progress });
        return Ok(true);
    }
    for &entry in &hit.exits { hits.push(Boundary { board, entry, progress }); }
    Ok(hit.plan.lines == 1)
}

impl Owner {
    fn new(job: Job, nodes: &[Node], guides: &[Plan], cache: Cache, yield_on_hit: bool) -> Self {
        let n = &nodes[job.node];
        let plan = n.plan(guides, job.lines);
        Self { job, plan, entry: n.at.entry, cache, yield_on_hit, openings: None, hits: vec![], used: 0,
            complete: false, exhausted: false, cuts: 0, busy: Duration::ZERO, peak: 0, splits: 0 }
    }

    fn probe(&mut self, target: Option<Board>, examples: &[(Board,Board)],
             ctrl: &ExecutionControl, credit: u64) -> R<()> {
        let p = &self.plan;
        if !bounds::feasible(&p.start, ALL, p.lines, p.terminal()) {
            self.complete = true;
            return Ok(());
        }
        let mut g = Generator::new(p.start, p.slots, p.progress, self.entry, Some(p.lines))?;
        std::mem::swap(&mut g.cache, &mut self.cache);
        g.cache.stats = Stats::default();
        g.exits_only = true;
        g.root = Some(self.openings.get_or_insert_with(||
            Arc::new(Openings::new(p.start, p.slots, &mut g.cache))).clone());
        if matches!(self.job.kind, Work::Suggest) {
            let mut targets = match target {
                Some(t) => vec![t],
                None => Hybrid::targets(p.start, p.lines, examples, g.root.as_deref()),
            };
            targets.reverse();
            self.job.kind = Work::Direct(targets);
        }
        let Work::Direct(todo) = &mut self.job.kind else { unreachable!() };
        while self.used < credit && !ctrl.is_cancelled() {
            let Some(t) = todo.pop() else { break };
            self.used += 1;
            if let Some(hit) = g.certify_field(t) {
                record(&mut self.hits, &hit)?;
                if self.yield_on_hit { break; }
            }
        }
        self.complete = todo.is_empty();
        self.cuts = std::mem::take(&mut g.cache.stats).spin_order_cuts;
        self.cache = g.cache;
        Ok(())
    }

    fn prepare(&mut self) -> R<()> {
        let s = match &mut self.job.kind {
            Work::Resident(s) => s,
            Work::Scan(bytes) => {
                let mut s = if bytes.is_empty() {
                    Search::fields(self.plan.progress, self.entry, vec![self.plan.clone()])?
                } else {
                    Search::restore(bytes)?
                };
                if !s.fields || s.frames.len() != 1 || s.guides.len() != 1 ||
                    s.frames[0].at != (Boundary { board: self.plan.start, progress: self.plan.progress, entry: self.entry }) ||
                    s.guides[0].slots != self.plan.slots || s.guides[0].lines != self.plan.lines {
                    return Err("BFS scanner and owner disagree".into());
                }
                s.first_ready = true;
                for span in &mut s.frames[0].spans {
                    if let Some(g) = &mut span.work { g.exits_only = true; }
                }
                self.job.kind = Work::Resident(Box::new(s));
                return Ok(());
            }
            _ => return Err("not a BFS scan".into()),
        };
        debug_assert!(s.first_ready);
        Ok(())
    }

    fn scan(&mut self, ctrl: &ExecutionControl, credit: u64,
            tail: Option<(&CancellationToken, &mut Vec<Cache>)>) -> R<()> {
        let Work::Resident(s) = &mut self.job.kind else { unreachable!() };
        let before = s.metrics;
        let mut visit = |c: &Candidate| -> R<bool> {
            Ok(record(&mut self.hits, c)? || self.yield_on_hit)
        };
        let status = if let Some((cancel, caches)) = tail {
            // All independent owners have returned. Only now can spare
            // permits take disjoint, unvisited intervals of the final node.
            caches.push(std::mem::take(&mut self.cache));
            std::mem::swap(caches, &mut s.worker_caches);
            let outcome = s.execute(ctrl.parallelism(), Some(credit), cancel.clone(), None, Some(&mut visit));
            std::mem::swap(caches, &mut s.worker_caches);
            self.cache = caches.pop().unwrap_or_else(Cache::reusable);
            outcome?
        } else {
            s.owned_listing(ctrl, credit, &mut self.cache, &mut visit)?
        };
        // A first positive two pauses the listing. The unvisited spans
        // (including parked results from peers) must remain resumable.
        self.complete = status != Outcome::Pending && !(self.yield_on_hit && status == Outcome::Limit);
        self.exhausted = status == Outcome::Exhausted;
        self.used += s.metrics.steps - before.steps;
        self.busy += s.metrics.busy - before.busy;
        self.splits += s.metrics.splits - before.splits;
        self.peak = s.metrics.peak_active;
        self.cuts += s.metrics.spin_order_cuts - before.spin_order_cuts;
        Ok(())
    }
}

impl Bfs {
    fn batch(&mut self, ctrl: &ExecutionControl, cancel: &CancellationToken, credit: u64) -> R<()> {
        let width = ctrl.parallelism();
        let yield_on_hit = self.mixed && self.tier == 2 && !self.pinned() &&
            self.source().at.progress + 2 < GOAL;
        let s = &mut self.arena;
        s.worker_caches.truncate(width);
        // An unsplit node always gets an owner first. Even a restored
        // scanner is rebuilt on that worker, never on the coordinator.
        let tail = width > 1 && s.current.len() == 1 &&
            matches!(s.current[0].kind, Work::Resident(_));
        let mut jobs = if tail {
            self.donations += 1;
            let cache = s.worker_caches.pop().unwrap_or_else(Cache::reusable);
            let mut owner = Owner::new(s.current.pop_front().unwrap(), &s.nodes, &s.guides, cache, yield_on_hit);
            owner.scan(ctrl, credit.min(SLICE * 8), Some((cancel, &mut s.worker_caches)))?;
            s.worker_caches.push(std::mem::take(&mut owner.cache));
            vec![owner]
        } else {
            self.dispatch(ctrl, credit, yield_on_hit)?
        };
        jobs.sort_unstable_by_key(|o| o.job.node);
        let mut live = VecDeque::new();
        for owner in jobs {
            let s = &mut self.arena;
            let m = &mut s.stats;
            m.steps += owner.used;
            m.goals[self.tier-1] += 1;
            m.spin_order_cuts += owner.cuts;
            m.peak_active = m.peak_active.max(owner.peak);
            if self.direct { m.probes += owner.used; }
            else {
                m.live_scans += 1;
                m.scan_steps[self.tier-1] += owner.used;
                m.scan_splits += owner.splits;
                m.scan_busy += owner.busy;
                m.exhausted[self.tier-1] += u64::from(owner.exhausted);
            }
            for hit in owner.hits { self.accept(owner.job.node, hit); }
            if !owner.complete { live.push_back(owner.job); }
        }
        let s = &mut self.arena;
        while let Some(j) = live.pop_back() { s.current.push_front(j); }
        s.queued = s.current.len() + s.later.values().map(VecDeque::len).sum::<usize>();
        Ok(())
    }

    // The coordinator owns no compute permit. Workers pull whole nodes,
    // keep their node across quanta and return unused checkpoint credit.
    // A faster owner can take the next field without waiting for its peers.
    fn dispatch(&mut self, ctrl: &ExecutionControl, credit: u64, yield_on_hit: bool) -> R<Vec<Owner>> {
        let s = &mut self.arena;
        let width = ctrl.parallelism();
        let direct = self.direct;
        let remaining = AtomicUsize::new(s.current.len());
        let solo = width > 1 && s.current.len() == 1 && !direct;
        let share = if solo { 2048 } else { SLICE };
        let limit = credit.min(SLICE.saturating_mul(width as u64).saturating_mul(4));
        let queue = Mutex::new((std::mem::take(&mut s.current), limit));
        let found = std::sync::atomic::AtomicBool::new(false);
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let (nodes, guides, examples) = (&s.nodes, &s.guides, &s.examples);
        let target = guides.get(nodes[self.sources.start].depth+1).map(|g| g.start);
        let work = |mut cache: Cache| -> R<_> {
            let mut jobs = Vec::new();
            while !ctrl.is_cancelled() && !found.load(Ordering::Relaxed) {
                let (job, mut quota) = {
                    let mut q = queue.lock().unwrap();
                    if q.1 == 0 { break; }
                    let Some(job) = q.0.pop_front() else { break };
                    let n = q.1.min(share);
                    q.1 -= n;
                    (job,n)
                };
                peak.fetch_max(active.fetch_add(1, Ordering::Relaxed)+1, Ordering::Relaxed);
                let mut owner = Owner::new(job, nodes, guides, cache, yield_on_hit);
                if !direct { owner.prepare()?; }
                loop {
                    let start = owner.used;
                    if direct { owner.probe(target, examples, ctrl, quota)?; }
                    else { owner.scan(ctrl, quota, None)?; }
                    if yield_on_hit && !owner.hits.is_empty() { found.store(true, Ordering::Relaxed); }
                    let mut q = queue.lock().unwrap();
                    q.1 += quota - (owner.used - start);
                    if owner.complete || direct || ctrl.is_cancelled() || found.load(Ordering::Relaxed) || q.1 == 0 ||
                        (width > 1 && remaining.load(Ordering::Relaxed) == 1) { break; }
                    quota = q.1.min(share);
                    q.1 -= quota;
                }
                if owner.complete {
                    remaining.fetch_sub(1, Ordering::Relaxed);
                    // Do not keep an exhausted scanner for every field.
                    owner.job.kind = Work::Suggest;
                }
                active.fetch_sub(1, Ordering::Relaxed);
                cache = std::mem::take(&mut owner.cache);
                let pause = !owner.complete;
                jobs.push(owner);
                if pause { break; }
            }
            Ok((jobs, cache))
        };
        let jobs = std::thread::scope(|scope| -> R<_> {
            let mut threads = Vec::new();
            for i in 0..width {
                let permit = ctrl.compute_budget().try_acquire_worker().ok_or("no BFS compute permit")?;
                let cache = s.worker_caches.pop().unwrap_or_else(Cache::reusable);
                let work = &work;
                threads.push(std::thread::Builder::new().name(format!("naga-node-{i}"))
                    .stack_size(4 << 20).spawn_scoped(scope, move ||
                        with_compute_worker(permit, || work(cache))).map_err(|e| e.to_string())?);
            }
            let mut jobs = Vec::new();
            for thread in threads {
                let (batch, cache) = thread.join().map_err(|_| "BFS worker panicked")??;
                s.worker_caches.push(cache);
                jobs.extend(batch);
            }
            Ok(jobs)
        })?;
        s.current = queue.into_inner().unwrap().0;
        self.owners += jobs.len() as u64;
        let peak = peak.load(Ordering::Relaxed);
        self.peak_nodes = self.peak_nodes.max(peak);
        s.stats.peak_active = s.stats.peak_active.max(peak);
        Ok(jobs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(progress: usize) -> Bfs {
        Bfs::new(progress, Modes::Held, vec![Plan::default()], &[]).unwrap()
    }

    // Scheduler-only tests replace the physical oracle with explicit
    // edges. The exhaustive differential tests below use real scanners.
    fn edge(s: &mut Bfs, parent: usize, tag: u16) {
        let mut board = [0; HEIGHT];
        board[0] = tag;
        s.accept(parent, Boundary { board, progress: s.source().at.progress+s.tier, entry: Modes::Held });
    }

    fn drain(s: &mut Bfs) -> bool {
        loop {
            s.arena.current.clear();
            s.arena.queued = 0;
            let tier = s.tier;
            let direct = s.direct;
            if !s.finish() { return false; }
            if !direct || s.tier != tier || s.direct { return true; }
        }
    }

    #[test]
    fn all_peers_try_three_then_two_and_only_productive_parents_survive() {
        let mut s = state(0);
        assert!(drain(&mut s));
        assert_eq!(s.tier, 2);
        assert!(drain(&mut s));
        assert_eq!(s.tier, 1);
        for n in 1..=3 { edge(&mut s, 0, n); }
        assert!(drain(&mut s));
        assert_eq!(s.sources, 1..4);
        assert_eq!(s.tier, 3);
        assert!(drain(&mut s));
        assert_eq!(s.tier, 2);
        assert_eq!(s.arena.current.len(), 3);
        edge(&mut s, 1, 23);
        edge(&mut s, 1, 24);
        edge(&mut s, 3, 24);
        edge(&mut s, 3, 25);
        assert_eq!(s.children(), 3);
        assert!(drain(&mut s));
        assert_eq!(s.sources, 4..7);
        assert_eq!(s.tier, 3);
        assert_eq!(s.back, None);
        assert!(s.arena.nodes[4..].iter().all(|n| n.parent != Some(2)));
        for d in [2,1] {
            assert!(drain(&mut s));
            assert_eq!(s.tier, d);
            assert_eq!(s.sources, 4..7);
        }
        assert!(!drain(&mut s));
        assert_eq!(s.returns, 0);
    }

    #[test]
    fn a_failed_three_returns_once_to_all_previous_peers_even_after_resume() {
        let mut s = state(4);
        for n in 1..=2 { edge(&mut s, 0, n); }
        assert!(drain(&mut s));
        edge(&mut s, 2, 11);
        assert!(drain(&mut s));
        assert_eq!(s.sources, 3..4);
        assert_eq!(s.back, Some(1));
        assert!(drain(&mut s));
        assert_eq!(s.tier, 2);
        let mut buf = s.snapshot().unwrap();
        let mut s = Bfs::restore(&buf).unwrap();
        assert_eq!(buf, s.snapshot().unwrap());
        buf[10] ^= 1;
        assert!(Bfs::restore(&buf).is_err());
        assert!(drain(&mut s));
        assert_eq!(s.returns, 1);
        assert_eq!(s.sources, 1..3);
        assert_eq!(s.tier, 2);
        assert_eq!(s.arena.current.len(), 2);
        assert_eq!(s.arena.progress(), 7);
        assert_eq!(s.arena.nodes.len(), 3);
        assert_eq!(s.arena.index.len(), 3);
        assert_eq!(s.back, None);
        assert!(drain(&mut s));
        assert_eq!(s.tier, 1);
        assert!(!drain(&mut s));
        assert_eq!(s.returns, 1);
    }

    #[test]
    fn forced_three_has_no_alternative_and_last_single_never_needs_two() {
        let mut s = state(36);
        edge(&mut s, 0, 1);
        assert!(drain(&mut s));
        assert_eq!(s.source().at.progress, 39);
        assert_eq!(s.tier, 1);
        assert_eq!(s.returns, 0);
        let mut s = Bfs::new(4, Modes::Held, vec![Plan {lines:3, ..Plan::default()}], &[]).unwrap();
        edge(&mut s, 0, 1);
        assert!(drain(&mut s));
        assert_eq!(s.back, None);
    }

    #[test]
    fn single_step_never_means_a_negative_result() {
        let mut b = [0; HEIGHT];
        b[..2].copy_from_slice(&[991, 1022]);
        let mut s = Bfs::new(1, Modes::Held, vec![Plan {start:b,..Plan::default()}], &[]).unwrap();
        assert_eq!(s.run(9, Some(1), CancellationToken::new(), None, None).unwrap(), Outcome::Pending);
        assert_eq!(s.arena.stats.steps, 1);
        assert_eq!(s.donations, 0);
        assert_eq!(s.tier, 3);
        assert_eq!(s.arena.current.len(), 1);
        let data = s.snapshot().unwrap();
        let mut s = Bfs::restore(&data).unwrap();
        let token = CancellationToken::new();
        token.handle().cancel();
        assert_eq!(s.run(1, None, token, None, None).unwrap(), Outcome::Pending);
        assert_eq!(data, s.snapshot().unwrap());
    }

    #[test]
    fn verified_two_proposals_do_not_bypass_remaining_siblings_or_full_scan() {
        let mut p = Plan { lines: 2, ..Plan::default() };
        p.start[..2].copy_from_slice(&[991,1022]);
        let mut s = Bfs::new(1, Modes::Held, vec![p], &[]).unwrap();
        let mut paused = false;
        for _ in 0..100 {
            assert_eq!(s.run(9, Some(1), CancellationToken::new(), None, Some(1)).unwrap(),
                       Outcome::Pending);
            assert_eq!(s.source().depth, 0);
            assert_eq!(s.tier, 2);
            if s.children() > 0 && !s.direct {
                paused = true;
                break;
            }
        }
        assert!(paused);
        let found = s.children();
        let mut s = Bfs::restore(&s.snapshot().unwrap()).unwrap();
        assert_eq!(s.children(), found);
        assert_eq!(s.run(9, Some(32), CancellationToken::new(), None, Some(1)).unwrap(),
                   Outcome::Pending);
        assert_eq!(s.donations, 0);
        assert_eq!(s.source().depth, 0);
        assert_eq!(s.tier, 2);
        assert_eq!(s.run(9, Some(512), CancellationToken::new(), None, Some(1)).unwrap(),
                   Outcome::Pending);
        assert_eq!(s.donations, 1);
        assert!(s.children() >= found);
    }

    #[test]
    fn the_eight_opening_fields_are_independent_owners_before_the_tail() {
        let mut s = Bfs::new(0, Modes::Empty, vec![Plan { lines: 1, ..Plan::default() }], &[]).unwrap();
        assert_eq!(s.run(9, Some(100), CancellationToken::new(), None, Some(1)).unwrap(),
                   Outcome::Pending);
        assert_eq!(s.sources, 1..9);
        assert_eq!(s.tier, 3);
        let before: HashSet<_> = s.sources.clone().collect();
        assert_eq!(s.run(9, Some(4096), CancellationToken::new(), None, None).unwrap(),
                   Outcome::Pending);
        assert_eq!(s.arena.stats.steps, 4196);
        assert_eq!(s.arena.stats.scan_splits, 0);
        assert_eq!(s.donations, 0);
        let mut s = Bfs::restore(&s.snapshot().unwrap()).unwrap();
        assert_eq!(s.run(4, Some(4096), CancellationToken::new(), None, None).unwrap(),
                   Outcome::Pending);
        assert_eq!(s.donations, 0);
        assert_eq!(s.arena.current.len(), 8);
        assert_eq!(s.arena.current.iter().map(|j|j.node).collect::<HashSet<_>>(), before);
    }

    fn missed(s: &mut Bfs) -> bool {
        s.arena.queued -= s.arena.current.len();
        s.arena.current.clear();
        s.transition().unwrap()
    }

    #[test]
    fn upgrade_starts_from_saved_twos_without_recomputing_parent() {
        let mut p = Plan { lines: 2, ..Plan::default() };
        p.start[..2].copy_from_slice(&[991, 1022]);
        let mut s = Bfs::new(1, Modes::Held, vec![p], &[]).unwrap();
        s.run(1, Some(100), CancellationToken::new(), None, None).unwrap();
        assert!(s.children() > 0 && !s.direct && !s.arena.current.is_empty());
        let legacy = s.snapshot().unwrap();
        assert!(legacy.starts_with(HEADER));
        let mut s = Bfs::restore(&legacy).unwrap();
        let children = s.children();
        s.enable_mixed();
        s.run(9, Some(0), CancellationToken::new(), None, None).unwrap();
        assert_eq!(s.arena.stats.steps, 100);
        assert_eq!(s.sources.len(), children);
        assert_eq!((s.source().depth, s.tier), (1,3));
        assert!(s.reserve.is_some());
        let bytes = s.snapshot().unwrap();
        let mut s = Bfs::restore(&bytes).unwrap();
        assert_eq!(s.mode(), "mixed");
        assert_eq!(s.snapshot().unwrap(), bytes);
        for _ in 0..5 {
            if s.tested > 0 { break; }
            assert!(missed(&mut s));
        }
        assert_eq!(s.tested, children);
        let work = &s.arena.current[0].kind;
        let Work::Scan(bytes) = work else { panic!("lost suspended scanner") };
        let prev = Search::restore(bytes).unwrap().metrics.steps;
        assert!(prev > 0);
        s.run(1, Some(1), CancellationToken::new(), None, None).unwrap();
        let Work::Resident(ref scan) = s.arena.current[0].kind else { panic!("lost cursor") };
        assert_eq!(scan.metrics.steps, prev+1);
    }

    #[test]
    fn siblings_exclude_old_hits_and_rejoin_only_for_the_single_fallback() {
        let mut s = state(7);
        s.enable_mixed();
        assert!(missed(&mut s));
        assert_eq!(s.tier,2);
        edge(&mut s, 0, 1);
        assert!(s.transition().unwrap());
        assert_eq!(s.sources, 1..2);
        assert!(s.reserve.as_ref().unwrap().direct);
        for _ in 0..5 {
            if s.tested > 0 { break; }
            assert!(missed(&mut s));
        }
        assert_eq!(s.tested, 1);
        assert_eq!(s.tier,2);
        assert!(s.direct);
        edge(&mut s, 0, 1);
        assert_eq!(s.children(), 0);
        edge(&mut s, 0, 2);
        assert!(s.transition().unwrap());
        assert_eq!(s.sources, 2..3);
        assert_eq!(s.arena.best, 2);
        let mut s = Bfs::restore(&s.snapshot().unwrap()).unwrap();
        for _ in 0..8 {
            if s.tier == 1 { break; }
            assert!(missed(&mut s));
        }
        assert_eq!(s.tier, 1);
        assert_eq!(s.sources, 1..3);
        assert_eq!(s.arena.current.len(), 2);
        assert!(s.reserve.is_none() && s.arena.later.is_empty());
        assert_eq!(s.returns, 0);
    }

    #[test]
    fn no_lost_scanner_suffix_when_pausing_on_first_two() {
        let mut p = fixture(include_str!("../../../../../fixtures/two.txt"), 5);
        p.lines = 2;
        p.slots[PIECES.iter().position(|&v|v==b'J').unwrap()] = None;
        let mut ordered = Search::fields(5, Modes::Held, vec![p.clone()]).unwrap();
        let mut expected = HashSet::new();
        ordered.execute(1, None, CancellationToken::new(), None, Some(&mut |hit| {
            let mut ends = vec![];
            record(&mut ends, hit)?;
            expected.extend(ends);
            Ok(false)
        })).unwrap();
        assert_eq!(expected.len(), 3);
        let mut s = Bfs::new(5, Modes::Held, vec![p], &[]).unwrap();
        s.enable_mixed();
        let mut cohorts = 0;
        for _ in 0..100 {
            s.run(1, None, CancellationToken::new(), None, Some(1)).unwrap();
            if s.tier == 1 { break; }
            assert_eq!(s.tier, 3);
            cohorts += 1;
            let mut restored = Bfs::restore(&s.snapshot().unwrap()).unwrap();
            for _ in 0..5 {
                if restored.tested > 0 { break; }
                assert!(missed(&mut restored));
            }
            assert!(restored.tested > 0);
            s = Bfs::restore(&restored.snapshot().unwrap()).unwrap();
        }
        assert!(cohorts >= 2);
        assert_eq!(s.tier, 1);
        let found: HashSet<_> = s.arena.nodes[s.sources.clone()].iter().map(|n| n.at).collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn one_remaining_single_is_tried_before_resuming_pending_twos() {
        let mut s = state(37);
        s.enable_mixed();
        assert!(missed(&mut s));
        assert_eq!(s.tier, 2);
        edge(&mut s, 0, 3);
        assert!(s.transition().unwrap());
        assert_eq!((s.tier, s.source().at.progress), (1,39));
        assert!(missed(&mut s));
        assert_eq!(s.tested, 1);
        assert!(missed(&mut s));
        assert!(!missed(&mut s));
    }

    fn compare(mut p: Plan, d: usize) -> usize {
        p.lines = d;
        let mut ordered = Search::fields(p.progress, Modes::Held, vec![p.clone()]).unwrap();
        let mut expected = HashSet::new();
        let outcome = ordered.execute(1, None, CancellationToken::new(), None, Some(&mut |hit| {
            let mut ends = vec![];
            record(&mut ends, hit)?;
            expected.extend(ends);
            Ok(false)
        })).unwrap();
        assert_eq!(outcome, Outcome::Exhausted);
        assert!(!expected.is_empty());
        let mut s = Bfs::new(p.progress, Modes::Held, vec![p], &[]).unwrap();
        for i in 0..400 {
            let before = s.arena.stats.steps;
            let width = [1,9,4][i%3];
            let status = s.run(width, Some(197), CancellationToken::new(), None, Some(1)).unwrap();
            assert_eq!(status, Outcome::Pending);
            assert!(s.arena.stats.steps <= before + 197);
            if s.source().depth == 1 {
                let found: HashSet<_> = s.arena.nodes[s.sources.clone()].iter().map(|n| n.at).collect();
                assert_eq!(found, expected);
                assert_eq!(s.sources.len(), expected.len());
                return found.len();
            }
            if i%3 == 1 { s = Bfs::restore(&s.snapshot().unwrap()).unwrap(); }
        }
        panic!("tier failed to drain")
    }

    #[test]
    fn exhaustive_two_and_three_match_ordered_fields_with_holds_and_pauses() {
        let mut p = fixture(include_str!("../../../../../fixtures/spin-cycle.txt"), 5);
        for k in [b'O', b'J'] { p.slots[PIECES.iter().position(|&v|v==k).unwrap()] = None; }
        assert_eq!(compare(p,3),10);
        let mut p = fixture(include_str!("../../../../../fixtures/two.txt"), 5);
        p.slots[PIECES.iter().position(|&v|v==b'O').unwrap()] = None;
        assert!(compare(p,2) > 0);
    }
}
