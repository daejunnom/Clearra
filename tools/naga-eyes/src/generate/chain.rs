//! Ordered search over independently split pieces of the current DFS stack.
//! The only authoritative order is the order within each frame. A completion
//! may fill a later slot but cannot overtake an earlier slot.
use super::*;
use clearra_core_domain::execution_cancellation::{CancellationToken, ExecutionControl};
use std::time::Duration;

mod checkpoint;
mod pool;
pub use checkpoint::{save_atomic, Bfs, Branch, Hybrid};

pub fn default_workers() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Solution {
    pub plans: Vec<Plan>,
    pub variants: Vec<Vec<Plan>>,
    pub entries: Vec<Modes>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Solved(Solution),
    Exhausted,
    Pending,
    Limit,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Metrics {
    pub steps: u64,
    pub splits: u64,
    pub returned_out_of_order: u64,
    pub dispatched: u64,
    pub peak_active: usize,
    pub busy: Duration,
    pub idle: Duration,
    /// Coordinator time waiting with a single outstanding lease, and
    /// the final uninterrupted part of those waits (parallel runs).
    pub solo_wait: Duration,
    pub solo_tail: Duration,
    pub max_tail: Duration,
    pub deepest: usize,
    pub frames: u64,
    pub backtracks: u64,
    pub reused_failures: u64,
    pub targets: [u64; 3],
    pub seeds: u64,
    pub extensions: u64,
    pub budget_cuts: u64,
    pub opening_cuts: u64,
    pub row_cuts: u64,
    pub packing_cuts: u64,
    pub wait_cuts: u64,
    pub incidence_cuts: u64,
    pub order_cuts: u64,
    pub spin_order_cuts: u64,
    pub list_builds: u64,
    pub list_hits: u64,
    pub witness_queries: u64,
    pub witness_hits: u64,
    pub replays: u64,
    pub proof_hits: u64,
    pub verified: u64,
    pub visits: u64,
    pub duplicate_prefixes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Boundary {
    board: Board,
    progress: usize,
    entry: Modes,
}

// Exactly one head per interval can be pending. All later work stays on the
// interval's LIFO stack. An empty generator field means a leased interval.
struct Span {
    id: u64,
    work: Option<Box<Generator>>,
    hit: Option<Box<Candidate>>,
    next_exit: usize,
}

struct Frame {
    at: Boundary,
    remaining: u8,
    line: usize,
    ticks: u64,
    spans: Vec<Span>,
    // Physical openings depend only on the start board, not the line goal.
    root: Option<Arc<Openings>>,
}

impl Frame {
    fn new(at: Boundary, fixed: usize) -> Self {
        let allowed = (1u8 << (GOAL - at.progress).min(3)) - 1;
        let remaining = if fixed == 0 { allowed } else { allowed & (1 << (fixed - 1)) };
        Self { at, remaining, line: 0, ticks: 0, spans: Vec::new(), root: None }
    }
}

impl Generator {
    // Cut only unvisited work. In the reversed vector pop() visits the
    // highest index first. The bottom prefix therefore follows the retained
    // stack and precedes the next interval. No active proof crosses the cut.
    fn split(&mut self, nearby: bool, hungry: bool) -> Option<Box<Self>> {
        // Start close to the DFS head. On long goals split larger,
        // shallower ranges so the workers keep their local suffix work.
        let at = if self.fields.is_some() {
            // Normally keep short suffixes local. If workers would idle,
            // allow the remaining choices of locks six and seven to be
            // donated too. A single pending proof stays indivisible.
            let worth_splitting = |t: &Task| matches!(t, Task::Next(s, v, _)
                if s.used.count_ones() <= 4 && v.len() >= 2);
            let cut = if nearby { self.stack.iter().rposition(worth_splitting) }
                else { self.stack.iter().position(worth_splitting) };
            cut.or_else(|| {
                if !hungry { return None; }
                self.stack.iter().position(|t| matches!(t, Task::Next(_, v, _) if v.len() >= 2))
                    .or_else(|| (self.stack.len() > 1).then_some(0))
            })?
        } else if nearby {
            self.stack.iter().rposition(|t| {
                matches!(t, Task::Next(s, v, _) if s.used.count_ones() <= 4 && v.len() > 1)
            }).unwrap_or(0)
        } else { 0 };
        let depth = self.stack.len();
        let mut tail: Vec<_> = self.stack.drain(..at).collect();
        match self.stack.first_mut()? {
            Task::Next(s, pending, offset) if pending.len() > 1 => {
                let n = pending.len() / 2;
                let later = pending.drain(..n).collect();
                tail.push(Task::Next(*s, later, *offset));
                *offset += n;
            }
            _ if depth > 1 => tail.push(self.stack.remove(0)),
            _ => return None,
        }
        debug_assert!(self.goals.is_empty());
        Some(Box::new(Self {
            fields: self.fields.clone(), legacy: self.legacy, proof_seed: self.proof_seed,
            exits_only: self.exits_only,
            template: self.template.clone(), entries: self.entries, goals: vec![],
            root: self.root.clone(), stack: tail, cache: Cache::default(),
            free: vec![], seen: HashSet::new(), probed: HashSet::new(),
            emitted: HashSet::new(), shared: self.shared.clone(),
        }))
    }

    fn cool(&mut self) {
        // These tables are accelerators, not part of the frontier. In
        // particular no parent's physical cache is pinned by a child.
        self.seen = HashSet::new();
        self.probed = HashSet::new();
        self.emitted = HashSet::new();
        self.free.clear();
    }
}

/// One research request. Optional consecutive diagrams constrain a test
/// prefix. The first board is mandatory. A zero line count means 3,2,1.
/// After the prefix the search has no pins or assumed child boards.
pub struct Search {
    guides: Vec<Plan>,
    fields: bool,
    legacy: bool,
    first_ready: bool,
    worker_caches: Vec<Cache>,
    stop_depth: Option<usize>,
    frames: Vec<Frame>,
    dead: HashSet<(usize, Boundary)>,
    serial: u64,
    parallel: bool,
    metrics: Metrics,
    // Only used by the single-bag enumerator. Chain mode tracks successors.
    reported: HashSet<(usize, Slots)>,
}

impl Search {
    /// Union of independently verified layouts per physical endpoint.
    pub fn fields(progress: usize, entries: Modes, guides: Vec<Plan>) -> Result<Self, String> {
        let mut search = Self::new(progress, entries, guides)?;
        search.fields = true;
        Ok(search)
    }

    pub fn new(progress: usize, entries: Modes, mut guides: Vec<Plan>) -> Result<Self, String> {
        if guides.is_empty() || progress >= GOAL || guides.len() > GOAL - progress {
            return Err("expected a nonempty prefix within the remaining singles".into());
        }
        for (i, g) in guides.iter_mut().enumerate() {
            g.progress = 0;
            for slot in g.slots.iter_mut().flatten() {
                slot.sort_unstable();
            }
            bag::validate(&Plan { lines: g.lines.max(1), ..g.clone() }, true)?;
            if g.lines > GOAL - progress - i {
                return Err("line goal exceeds remaining singles".into());
            }
        }
        let at = Boundary { board: guides[0].start, progress, entry: entries };
        let frames = vec![Frame::new(at, guides[0].lines)];
        Ok(Self {
            fields: false, legacy: false, first_ready: false, worker_caches: vec![], stop_depth: None, frames, guides, dead: HashSet::new(), serial: 0, parallel: false, reported: HashSet::new(),
            metrics: Metrics { frames: 1, deepest: progress, ..Metrics::default() },
        })
    }

    /// Stop at a certified, nonterminal bag boundary for measurement.
    pub fn until_bags(&mut self, count: usize) { self.stop_depth = Some(count); }

    pub fn metrics(&self) -> &Metrics { &self.metrics }

    /// Only resolved ancestors, never speculative answers or a 40-line proof.
    pub fn current_prefix(&self) -> impl Iterator<Item = (&Plan, Modes, Modes)> {
        self.current_candidates().map(|(c, entry, exit)| (&c.plan, entry, exit))
    }

    /// Includes every contributing assignment, not just a display diagram.
    pub fn current_candidates(&self) -> impl Iterator<Item = (&Candidate, Modes, Modes)> {
        self.frames.windows(2).map(|w| {
            let head = w[0].spans[0].hit.as_deref().expect("resolved parent");
            (head, w[0].at.entry, w[1].at.entry)
        })
    }

    pub fn current_goal(&self) -> Option<(usize, usize)> {
        self.frames.last().map(|f| (f.at.progress, f.line))
    }

    pub fn advance(&mut self, workers: usize, steps: Option<u64>) -> Result<Outcome, String> {
        self.run(workers, steps, CancellationToken::new(), None)
    }

    /// A save boundary drains currently leased intervals before serializing.
    /// The supplied limit is additional work, including speculative work.
    pub fn run(
        &mut self, workers: usize, steps: Option<u64>, cancel: CancellationToken,
        checkpoint: Option<(&std::path::Path, u64)>,
    ) -> Result<Outcome, String> {
        self.execute(workers, steps, cancel, checkpoint, None)
    }

    fn execute(
        &mut self, workers: usize, steps: Option<u64>, cancel: CancellationToken,
        checkpoint: Option<(&std::path::Path, u64)>, mut visitor: Visitor<'_>,
    ) -> Result<Outcome, String> {
        if workers == 0 || checkpoint.is_some_and(|(_, n)| n == 0) {
            return Err("workers and save interval must be positive".into());
        }
        self.parallel = workers > 1;
        let control = ExecutionControl::new(cancel).with_parallelism(workers);
        pool::drive(self, &control, steps, checkpoint, &mut visitor)
    }

    fn span(&mut self, work: Box<Generator>) -> Span {
        self.serial += 1;
        Span { id: self.serial, work: Some(work), hit: None, next_exit: 0 }
    }

    // Resolve only the logical head. Every child consumes at least one
    // single, so a failed successor cannot depend on an in-flight ancestor.
    fn resolve(&mut self, visitor: &mut Visitor<'_>) -> Result<Option<Outcome>, String> {
        loop {
            if self.frames.is_empty() { return Ok(Some(Outcome::Exhausted)) }
            let depth = self.frames.len() - 1;
            if self.stop_depth.is_some_and(|n| depth >= n) { return Ok(Some(Outcome::Pending)); }
            let f = &mut self.frames[depth];
            if f.spans.is_empty() {
                if f.remaining == 0 {
                    let at = f.at;
                    if self.dead.len() >= 131072 {
                        self.dead.clear();
                    }
                    self.dead.insert((depth, at));
                    self.frames.pop();
                    self.metrics.backtracks += 1;
                    continue;
                }
                let d = (u8::BITS - f.remaining.leading_zeros()) as usize;
                f.line = d;
                f.ticks = 0;
                f.remaining &= !(1 << (d - 1));
                let pins = self.guides.get(depth).map_or([None; KINDS], |g| g.slots);
                let mut work = Generator::new(f.at.board, pins, f.at.progress, f.at.entry, Some(d))?;
                work.root = f.root.clone();
                work.legacy = self.legacy;
                work.exits_only = self.first_ready;
                work.proof_seed = self.first_ready && self.fields && d == 3;
                if self.fields { work.fields = Some(Arc::default()); }
                else if self.parallel { work.shared = Some(Arc::default()); }
                let part = self.span(Box::new(work));
                self.frames[depth].spans.push(part);
                self.metrics.targets[d - 1] += 1;
                return Ok(None);
            }
            // A hybrid scan can consume any completed field. The exact
            // enumerator retains its original deterministic DFS order.
            if self.first_ready && visitor.is_some() {
                if let Some(i) = f.spans.iter().position(|s| s.hit.is_some()) {
                    let hit = f.spans[i].hit.take().unwrap();
                    if f.spans[i].work.as_ref().unwrap().stack.is_empty() { f.spans.remove(i); }
                    if visitor.as_mut().unwrap()(&hit)? { return Ok(Some(Outcome::Limit)); }
                    continue;
                }
            }
            let first = &mut f.spans[0];
            let Some(hit) = &first.hit else { return Ok(None) };
            let reached = hit.plan.progress + hit.plan.lines;
            self.metrics.deepest = self.metrics.deepest.max(reached);
            if let Some(emit) = visitor.as_mut() {
                if self.reported.insert((hit.plan.lines, hit.plan.slots)) && emit(hit)? {
                    return Ok(Some(Outcome::Limit));
                }
            } else if hit.plan.terminal() && depth + 1 >= self.guides.len() {
                let plans = self.frames.iter().map(|f| f.spans[0].hit.as_ref().unwrap().plan.clone()).collect();
                let entries = self.frames.iter().map(|f| f.at.entry).collect();
                let variants = if self.fields {
                    self.frames.iter().map(|f| f.spans[0].hit.as_ref().unwrap().variants.clone()).collect()
                } else { Vec::new() };
                return Ok(Some(Outcome::Solved(Solution { plans, entries, variants })));
            } else if let Some(&entry) = hit.exits.get(first.next_exit) {
                first.next_exit += 1;
                let next = Boundary {
                    board: hit.end_board.expect("normal bag end"), progress: reached, entry,
                };
                let guide = self.guides.get(depth + 1);
                if guide.is_some_and(|g| g.start != next.board) {
                    continue;
                }
                // Failure on E or H implies failure on Both, never the converse.
                if self.dead.contains(&(depth + 1, next)) || (entry == Modes::Both &&
                    [Modes::Empty, Modes::Held].iter().any(|&e| {
                        self.dead.contains(&(depth + 1, Boundary { entry: e, ..next }))
                    })) {
                    self.metrics.reused_failures += 1;
                    continue;
                }
                // No descendant needs a parent's transposition table.
                if let Some(cache) = f.spans[0].work.as_ref().and_then(|g| g.shared.as_ref()) {
                    *cache.lock().unwrap() = Prior::default();
                }
                if let Some(memo) = f.spans[0].work.as_ref().and_then(|g| g.fields.as_ref()) {
                    memo.cool();
                }
                for span in &mut f.spans {
                    if let Some(w) = &mut span.work { w.cool() }
                }
                self.frames.push(Frame::new(next, guide.map_or(0, |g| g.lines)));
                self.metrics.frames += 1;
                continue;
            }
            first.next_exit = 0;
            first.hit = None;
            if first.work.as_ref().unwrap().stack.is_empty() {
                f.spans.remove(0);
            }
        }
    }
}

type Visitor<'a> = Option<&'a mut dyn FnMut(&Candidate) -> Result<bool, String>>;

pub fn enumerate_fields(
    guide: Plan, entries: Modes, workers: usize, steps: Option<u64>,
    visitor: &mut dyn FnMut(&Candidate) -> Result<bool, String>,
) -> Result<(Outcome, Metrics), String> {
    let mut s = Search::fields(guide.progress, entries, vec![guide])?;
    let result = s.execute(workers, steps, CancellationToken::new(), None, Some(visitor))?;
    Ok((result, s.metrics))
}

pub fn enumerate(
    guide: Plan, entries: Modes, workers: usize, steps: Option<u64>,
    visitor: &mut dyn FnMut(&Candidate) -> Result<bool, String>,
) -> Result<(Outcome, Metrics), String> {
    let mut s = Search::new(guide.progress, entries, vec![guide])?;
    let result = s.execute(workers, steps, CancellationToken::new(), None, Some(visitor))?;
    Ok((result, s.metrics))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exercise coordinator ordering with synthetic worker replies. No
    // fabricated coverage is accepted by the external proof checker.
    fn ready(s: &mut Search, at: Boundary, d: usize, end: Option<Board>, exits: Vec<Modes>) -> Span {
        let mut g = Generator::new(at.board, [None; KINDS], at.progress, at.entry, Some(d)).unwrap();
        g.goals.clear();
        let plan = g.template.clone();
        let mut span = s.span(Box::new(g));
        span.hit = Some(Box::new(Candidate {
            variants: Vec::new(), plan, exits, end_board: end, coverage: [[[0; WORDS]; 2]; 2], stops: None,
        }));
        span
    }

    #[test]
    fn later_reply_cannot_jump_a_three_line_sibling_or_its_second_exit() {
        let mut s = Search::new(36, Modes::Empty, vec![Plan::default()]).unwrap();
        let at = s.frames[0].at;
        let mut bad = at.board;
        bad[0] = 1;
        let mut good = at.board;
        good[0] = 2;
        let later = ready(&mut s, at, 3, Some(good), vec![Modes::Held]);
        let mut first = ready(&mut s, at, 3, Some(bad), vec![Modes::Empty, Modes::Held]);
        let deferred = first.hit.take();
        s.frames[0].line = 3;
        s.frames[0].remaining = 3;
        s.frames[0].spans = vec![first, later];
        assert!(s.resolve(&mut None).unwrap().is_none());
        assert_eq!(s.frames.len(), 1);
        s.frames[0].spans[0].hit = deferred;
        for mode in [Modes::Empty, Modes::Held] {
            assert!(s.resolve(&mut None).unwrap().is_none());
            assert_eq!(s.frames[1].at, Boundary { board: bad, progress: 39, entry: mode });
            s.frames[1].spans.clear(); // child reported complete exhaustion
        }
        assert!(s.resolve(&mut None).unwrap().is_none());
        assert_eq!(s.frames[1].at.board, good);
        assert_eq!(s.frames[0].remaining, 3);
        let child = s.frames[1].at;
        let done = ready(&mut s, child, 1, None, vec![]);
        s.frames[1].spans = vec![done];
        let Some(Outcome::Solved(result)) = s.resolve(&mut None).unwrap() else { panic!() };
        assert_eq!(result.entries, [Modes::Empty, Modes::Held]);
        assert_eq!(result.plans[1].start, good);
        assert_eq!(s.metrics.backtracks, 2);
    }

    #[test]
    fn first_position_wins_even_when_seen_last() {
        let mut index = HashMap::new();
        let mut later = Ordinal::default();
        later.descend(1);
        let mut earlier = Ordinal::default();
        earlier.descend(2);
        assert!(claim(&mut index, 0, later));
        assert!(claim(&mut index, 0, earlier));
        assert!(!claim(&mut index, 0, later));
        assert!(!claim(&mut index, 0, earlier));
    }
}
