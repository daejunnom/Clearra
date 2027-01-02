//! DFS over the sequence of singles per bag. BFS shares one spin-count
//! word across all known source fields. Only exact witnesses create edges.
use super::*;
mod bfs;
pub use bfs::{Bfs, Branch};
use std::collections::{BTreeMap, VecDeque};
use clearra_core_domain::parallel_work::{try_for_each_chunk, with_compute_worker};
use std::sync::atomic::{AtomicUsize, Ordering};

const PREVIOUS: &[u8] = b"NAGA/HYBRID2/SRS+Sonic1/P7-IOTSZJL-lex1/40\n";
const PER_FIELD: &[u8] = b"NAGA/HYBRID3/SRS+Sonic1/P7-IOTSZJL-lex1/40\n";
const VERSION: &[u8] = b"NAGA/HYBRID4/SRS+Sonic1/P7-IOTSZJL-lex1/40\n";
const SLICE: u64 = 65_536;
// A live field keeps its own bounded memo shards. Never retain one
// per discovered node. All colder jobs use the existing checkpoint form.
const MAX_RESIDENT: usize = 6;

struct Node {
    at: Boundary,
    parent: Option<usize>,
    depth: usize,
    origin: Option<usize>,
    children: Vec<usize>,
    rank: u128,
}

impl Node {
    fn plan(&self, guides: &[Plan], lines: usize) -> Plan {
        Plan { start: self.at.board, progress: self.at.progress, lines,
            slots: guides.get(self.depth).map_or([None; KINDS], |g| g.slots) }
    }

    // Nonzero base-4 digits in bag order. A child outranks its own
    // prefix and all descendants of a smaller sibling. At most 40 bags.
    fn extend(&self, d: usize) -> u128 {
        debug_assert!((1..=3).contains(&d) && self.depth < GOAL);
        self.rank | ((d as u128) << (2 * (GOAL - self.depth - 1)))
    }

    fn priority(&self) -> (bool, u128) {
        (self.at.progress == GOAL, self.rank)
    }
}

struct Job {
    node: usize,
    lines: usize,
    // Proposals are only an accelerator. A general scanner always remains
    // queued unless the next field is explicitly constrained by the caller.
    kind: Work,
}

enum Work {
    Suggest,
    Direct(Vec<Board>),
    Scan(Vec<u8>),
    Resident(Box<Search>),
}

#[derive(Debug, Default)]
pub struct Report {
    pub steps: u64,
    pub peak_active: usize,
    pub waves: u64,
    pub probes: u64,
    pub live_scans: u64,
    pub warm_resumes: u64,
    pub cold_resumes: u64,
    pub scan_busy: Duration,
    pub scan_idle: Duration,
    pub solo_wait: Duration,
    pub solo_tail: Duration,
    pub max_tail: Duration,
    pub scan_splits: u64,
    pub dispatches: u64,
    pub deferred: u64,
    pub seen: u64,
    pub goals: [u64; 3],
    // Per invocation, indexed by singles minus one. A paused scanner
    // contributes steps but never counts as an exhaustion.
    pub scan_steps: [u64; 3],
    pub exhausted: [u64; 3],
    pub spin_order_cuts: u64,
    pub hits: [u64; 3],
    pub best: usize,
    pub queue_peak: usize,
}

pub struct Hybrid {
    guides: Vec<Plan>,
    nodes: Vec<Node>,
    index: HashMap<(usize, Boundary), usize>,
    links: Vec<(usize, usize)>,
    current: VecDeque<Job>,
    later: BTreeMap<u128, VecDeque<Job>>,
    queued: usize,
    resident: usize,
    // Shared between scheduling turns, never per parked field.
    worker_caches: Vec<Cache>,
    best: usize,
    // Transfer a row replacement only as a proposed target. Even an
    // exact skyline match never transfers spawn, spin or hold evidence.
    examples: Vec<(Board, Board)>,
    openings: HashMap<usize,Arc<Openings>>,
    pub stats: Report,
}

fn height(b: &Board) -> usize {
    b.iter().rposition(|&r| r != 0).map_or(0, |y| y+1)
}

fn blocks(b: &[u16]) -> usize {
    b.iter().map(|r| r.count_ones() as usize).sum()
}

impl Hybrid {
    pub fn new(progress: usize, entry: Modes, guides: Vec<Plan>, examples: &[Board]) -> R<Self> {
        let mut s = Self::arena(progress, entry, guides, examples)?;
        s.schedule(0);
        Ok(s)
    }

    fn arena(progress: usize, entry: Modes, guides: Vec<Plan>, examples: &[Board]) -> R<Self> {
        let base = Search::fields(progress, entry, guides)?;
        let mut s = Self {
            guides: base.guides, nodes: Vec::new(), index: HashMap::new(), links: vec![],
            current: VecDeque::new(), later: BTreeMap::new(), queued: 0, resident: 0, worker_caches: vec![], best: 0, examples: vec![],
            openings: HashMap::new(),
            stats: Report { best: progress, ..Report::default() },
        };
        let mut prev = [0; HEIGHT];
        for &end in examples {
            validate_board(&end)?;
            s.examples.push((prev, end));
            prev = end;
        }
        s.register(None, base.frames[0].at);
        Ok(s)
    }

    fn plan(&self, i: usize, lines: usize) -> Plan {
        let n = &self.nodes[i];
        n.plan(&self.guides, lines)
    }

    // A node fixes the board and pins for all its goals. Evicting this
    // bounded cache never affects discovery or the saved frontier.
    fn root(&mut self, i: usize) -> Arc<Openings> {
        if let Some(root) = self.openings.get(&i) {return root.clone();}
        let p = self.plan(i,1);
        let root = Arc::new(Openings::new(p.start,p.slots,&mut Cache::default()));
        if self.openings.len()>=12 { self.openings.clear(); }
        self.openings.insert(i,root.clone());
        root
    }

    fn proposals(&mut self, i: usize, lines: usize) -> Vec<Board> {
        let n = &self.nodes[i];
        if let Some(child) = self.guides.get(n.depth + 1) { return vec![child.start]; }
        let b = n.at.board;
        let root = (lines == 2).then(|| self.root(i));
        Self::targets(b, lines, &self.examples, root.as_deref())
    }

    fn targets(b: Board, lines: usize, examples: &[(Board, Board)], root: Option<&Openings>) -> Vec<Board> {
        let h = height(&b);
        let mut boards = vec![];
        let mut known = HashSet::new();
        let mut push = |t: Board| {
            if blocks(&t) + 10*lines == blocks(&b) + 28 && known.insert(t) { boards.push(t); }
        };
        for &(a, c) in examples {
            let same = a.iter().zip(&c).take_while(|(x,y)| x==y).count().min(height(&a));
            let depth = height(&a) - same;
            if depth > h { continue; }
            let top = height(&c);
            if same > top || h-depth + top-same > HEIGHT { continue; }
            for mirror in [false,true] {
                let mut t = b;
                t[h-depth..].fill(0);
                for (j, &r) in c[same..top].iter().enumerate() {
                    t[h-depth+j] = if mirror { r.reverse_bits() >> 6 } else { r };
                }
                push(t);
            }
        }
        if lines==2 && h>0 && b[h-1].count_ones()>=6 {
            for target in blocks::propose(b,h,root.expect("two-single openings")) { push(target); }
        }
        // A full bag adds 18 cells for one single. Two *new* rows can
        // hold them iff each has one hole. These are cheap BFS siblings.
        if lines == 1 && h+2 <= HEIGHT {
            for x in [0,9,4,5,1,8,3,6,2,7] {
                for y in [4,5,0,9,3,6,2,7,1,8] {
                    let mut t = b;
                    t[h] = 1023 ^ (1 << y);
                    t[h+1] = 1023 ^ (1 << x);
                    push(t);
                }
            }
        }
        boards
    }

    fn enqueue(&mut self, job: Job) {
        let key = self.nodes[job.node].extend(job.lines);
        self.later.entry(key).or_default().push_back(job);
        self.queued += 1;
        self.stats.queue_peak = self.stats.queue_peak.max(self.queued);
    }

    // The primary tree is in creation order for checkpoint decoding.
    // An additional incoming edge may give the same physical state a
    // better spin prefix. Propagate through already verified descendants
    // without restarting a scan or accepting any unverified transition.
    fn connect(&mut self, p: usize, i: usize) {
        if self.nodes[p].children.contains(&i) { return; }
        self.nodes[p].children.push(i);
        self.links.push((p, i));
        let mut work = vec![(p, i)];
        let mut changed = false;
        while let Some((parent, child)) = work.pop() {
            let d = self.nodes[child].at.progress - self.nodes[parent].at.progress;
            let rank = self.nodes[parent].extend(d);
            if rank <= self.nodes[child].rank { continue; }
            self.nodes[child].rank = rank;
            self.nodes[child].parent = Some(parent);
            if self.nodes[child].priority() > self.nodes[self.best].priority() {
                self.best = child;
            }
            work.extend(self.nodes[child].children.iter().map(|&k| (child, k)));
            changed = true;
        }
        if changed && self.queued != 0 {
            let jobs = std::mem::take(&mut self.current);
            let later = std::mem::take(&mut self.later);
            self.queued = 0;
            for j in jobs.into_iter().chain(later.into_values().flatten()) {
                self.enqueue(j);
            }
        }
    }

    fn add(&mut self, parent: Option<usize>, at: Boundary) -> Option<usize> {
        let i = self.register(parent, at)?;
        self.schedule(i);
        Some(i)
    }

    fn register(&mut self, parent: Option<usize>, at: Boundary) -> Option<usize> {
        let depth = parent.map_or(0, |p| self.nodes[p].depth + 1);
        if self.guides.get(depth).is_some_and(|g| g.start != at.board) { return None; }
        if let Some(&i) = self.index.get(&(depth, at)) {
            if let Some(p) = parent { self.connect(p, i); }
            self.stats.seen += 1;
            return None;
        }
        let i = self.nodes.len();
        self.index.insert((depth, at), i);
        let rank = parent.map_or(0, |p| {
            self.nodes[p].children.push(i);
            self.nodes[p].extend(at.progress - self.nodes[p].at.progress)
        });
        self.nodes.push(Node { at, depth, parent, origin: parent, rank, children: vec![] });
        self.stats.best = self.stats.best.max(at.progress);
        if self.nodes[i].priority() > self.nodes[self.best].priority() {
            self.best = i;
        }
        Some(i)
    }

    fn matches_guide(&self, i: usize, d: usize) -> bool {
        let Node { at, depth, .. } = self.nodes[i];
        if at.progress + d > GOAL { return false; }
        let fixed = self.guides.get(depth).map_or(0, |g| g.lines);
        if fixed != 0 && fixed != d { return false; }
        let terminal = at.progress + d == GOAL;
        if let Some(next) = self.guides.get(depth+1) {
            if terminal || blocks(&at.board) + 28 != blocks(&next.start) + 10*d { return false; }
        }
        true
    }

    fn eligible(&self, i: usize, d: usize) -> bool {
        let at = &self.nodes[i].at;
        self.matches_guide(i, d) && bounds::feasible(&at.board, ALL, d, at.progress+d == GOAL)
    }

    fn schedule(&mut self, i: usize) {
        for d in (1..=3).rev() {
            if !self.eligible(i, d) { continue; }
            self.enqueue(Job { node: i, lines: d, kind: Work::Suggest });
            if self.guides.get(self.nodes[i].depth+1).is_none() {
                self.enqueue(Job { node: i, lines: d, kind: Work::Scan(vec![]) });
            }
        }
    }

    // One complete spin-count word per wave. Every known field for the
    // same prefix receives a turn before the next DFS choice. Incomplete
    // jobs rejoin their exact word, never a lower tier.
    fn next_wave(&mut self) {
        debug_assert!(self.current.is_empty());
        let (key, mut jobs) = self.later.pop_last().unwrap();
        self.stats.waves += 1;
        let mut served = HashSet::new();
        let mut waiting = VecDeque::new();
        while let Some(job) = jobs.pop_front() {
            if served.insert(job.node) { self.current.push_back(job); }
            else { waiting.push_back(job); }
        }
        if !waiting.is_empty() { self.later.insert(key, waiting); }
    }

    fn accept(&mut self, i: usize, hit: Candidate) -> R<bool> {
        let d = hit.plan.lines;
        let end = hit.end_board.ok_or("missing common field")?;
        self.stats.hits[d-1] += 1;
        let start = self.nodes[i].at.board;
        if self.examples.len() < 128 && !self.examples.contains(&(start,end)) {
            self.examples.push((start,end));
        }
        let progress = hit.plan.progress + d;
        if progress == GOAL {
            self.add(Some(i), Boundary { board:end, progress, entry:Modes::Both });
            return Ok(true);
        }
        for entry in hit.exits {
            self.add(Some(i), Boundary { board:end, progress, entry });
        }
        Ok(false)
    }

    fn trace(&self) -> Vec<usize> {
        let mut i = self.best;
        let mut path = Vec::new();
        while let Some(p) = self.nodes[i].parent {
            path.push(i);
            i = p;
        }
        path.reverse();
        path
    }

    pub fn progress(&self) -> usize { self.nodes[self.best].at.progress }

    /// Reconstruct evidence only on the selected path. No speculative
    /// board transition can be used as a solution certificate.
    pub fn prefix(&self) -> R<Vec<(Candidate, Modes, Modes)>> {
        self.prefix_with_workers(1)
    }

    pub fn prefix_with_workers(&self, workers: usize) -> R<Vec<(Candidate, Modes, Modes)>> {
        if workers == 0 { return Err("workers must be positive".into()); }
        // Only the trace depends on ancestry. Once the endpoints and
        // boundary modes are known, each bag has a separate proof.
        let mut jobs = Vec::new();
        let mut parent = 0;
        for child in self.trace() {
            let a = self.nodes[parent].at;
            let b = self.nodes[child].at;
            jobs.push((self.plan(parent, b.progress - a.progress), a.entry, b));
            parent = child;
        }
        let prove = |i: usize| -> R<_> {
            let (plan, entry, b) = &jobs[i];
            let (coverage, variants) = field_coverage(plan, b.board)?;
            if !universal(&coverage, *entry, b.entry) {
                return Err("unproven common field in selected prefix".into());
            }
            Ok((Candidate {
                plan: variants[0].clone(), variants, coverage, end_board: Some(b.board),
                exits: minimal_exits(&coverage, *entry), stops: None,
            }, *entry, b.entry))
        };
        if jobs.is_empty() { return Ok(Vec::new()); }
        let results: Vec<_> = jobs.iter().map(|_| std::sync::OnceLock::new()).collect();
        let ctrl = ExecutionControl::new(CancellationToken::new()).with_parallelism(workers.min(jobs.len()));
        try_for_each_chunk(&ctrl, jobs.len(), 1, || Ok::<(),String>(()), |_, range| {
            for i in range {
                results[i].set(prove(i)?).map_err(|_| "duplicate prefix job")?;
            }
            Ok(())
        }).map_err(|e| format!("prefix verification failed: {e:?}"))?;
        results.into_iter().map(|r| r.into_inner().ok_or_else(|| "missing prefix job".into())).collect()
    }

    fn solved(&self, workers: usize) -> R<Outcome> {
        let mut s = Solution { plans:vec![], entries:vec![], variants:vec![] };
        for (hit,entry,_) in self.prefix_with_workers(workers)? {
            s.plans.push(hit.plan);
            s.entries.push(entry);
            s.variants.push(hit.variants);
        }
        Ok(Outcome::Solved(s))
    }

    fn direct(&mut self, node: usize, lines: usize, targets: &mut Vec<Board>,
              workers: usize, limit: u64) -> R<Vec<Candidate>> {
        // Small machines still inspect a useful batch of suggestions
        // before paying for a full general search slice.
        let batch = workers.saturating_mul(2).max(16);
        let count = targets.len().min(batch).min(limit as usize);
        let tasks: Vec<_> = (0..count).map(|_| targets.pop().unwrap()).collect();
        let n = workers.min(count);
        let control = ExecutionControl::new(CancellationToken::new()).with_parallelism(n);
        let plan = self.plan(node,lines);
        let modes = self.nodes[node].at.entry;
        let root = self.root(node);
        let cursor = AtomicUsize::new(0);
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let mut hits = std::thread::scope(|scope| -> R<Vec<(usize,Candidate)>> {
            let mut threads = vec![];
            for _ in 0..n {
                let permit = control.compute_budget().try_acquire_worker().ok_or("no compute slot")?;
                let mut scan = Generator::new(plan.start,plan.slots,plan.progress,modes,Some(lines))?;
                scan.root = Some(root.clone());
                scan.exits_only = true;
                let (cursor,tasks,active,peak) = (&cursor,&tasks,&active,&peak);
                threads.push(std::thread::Builder::new().stack_size(4 << 20)
                    .spawn_scoped(scope,move || with_compute_worker(permit,|| {
                        let mut found = vec![];
                        loop {
                            let j = cursor.fetch_add(1,Ordering::Relaxed);
                            if j >= tasks.len() { break; }
                            peak.fetch_max(active.fetch_add(1,Ordering::Relaxed)+1,Ordering::Relaxed);
                            if let Some(hit) = scan.certify_field(tasks[j]) { found.push((j,hit)); }
                            active.fetch_sub(1,Ordering::Relaxed);
                        }
                        (found, scan.stats().spin_order_cuts)
                    })).map_err(|e| e.to_string())?);
            }
            let mut hits = vec![];
            for t in threads {
                let (batch, cuts) = t.join().map_err(|_|"direct worker panic")?;
                hits.extend(batch);
                self.stats.spin_order_cuts += cuts;
            }
            Ok(hits)
        })?;
        self.stats.peak_active = self.stats.peak_active.max(peak.load(Ordering::Relaxed));
        self.stats.steps += count as u64;
        self.stats.probes += count as u64;
        hits.sort_by_key(|(i,_)| *i);
        Ok(hits.into_iter().map(|(_,c)| c).collect())
    }

    fn scan(&mut self, node: usize, d: usize, kind: &mut Work, workers: usize,
            limit: u64, cancel: CancellationToken) -> R<(Vec<Candidate>, bool)> {
        let at = self.nodes[node].at;
        let mut s = match std::mem::replace(kind, Work::Scan(Vec::new())) {
            Work::Resident(scan) => {
                self.resident -= 1;
                self.stats.warm_resumes += 1;
                scan
            }
            Work::Scan(bytes) if bytes.is_empty() => {
                let mut s = Search::fields(at.progress, at.entry, vec![self.plan(node,d)])?;
                s.frames[0].root = Some(self.root(node));
                Box::new(s)
            }
            Work::Scan(bytes) => {
                self.stats.cold_resumes += 1;
                Box::new(Search::restore(&bytes)?)
            }
            _ => unreachable!(),
        };
        s.first_ready = true;
        for span in &mut s.frames[0].spans {
            if let Some(work) = &mut span.work { work.exits_only = true; }
        }
        self.worker_caches.truncate(workers);
        std::mem::swap(&mut s.worker_caches, &mut self.worker_caches);
        let before = s.metrics.steps;
        let cuts = s.metrics.spin_order_cuts;
        let m = &s.metrics;
        let counters = (m.busy, m.idle, m.solo_wait, m.solo_tail, m.splits, m.dispatched);
        let mut result = None;
        // Three-single proofs are usually short. Let them finish before
        // serializing. Keep expensive two-single scans interruptible.
        let slice = if d == 3 { SLICE * 16 } else if d == 1 { SLICE * 6 } else { SLICE };
        let status = s.execute(workers,Some(limit.min(slice)),cancel,None,Some(&mut |c| {
            result = Some(c.clone());
            Ok(true)
        }))?;
        std::mem::swap(&mut s.worker_caches, &mut self.worker_caches);
        self.stats.steps += s.metrics.steps - before;
        self.stats.spin_order_cuts += s.metrics.spin_order_cuts - cuts;
        self.stats.scan_steps[d-1] += s.metrics.steps - before;
        if status == Outcome::Exhausted { self.stats.exhausted[d-1] += 1; }
        self.stats.peak_active = self.stats.peak_active.max(s.metrics.peak_active);
        self.stats.live_scans += 1;
        let m = &s.metrics;
        self.stats.scan_busy += m.busy - counters.0;
        self.stats.scan_idle += m.idle - counters.1;
        self.stats.solo_wait += m.solo_wait - counters.2;
        self.stats.solo_tail += m.solo_tail - counters.3;
        self.stats.max_tail = self.stats.max_tail.max(m.max_tail);
        self.stats.scan_splits += m.splits - counters.4;
        self.stats.dispatches += m.dispatched - counters.5;
        let more = status != Outcome::Exhausted;
        if more {
            // A hit can descend for many bags. Park that parent cheaply.
            // Retain only interrupted peers to avoid rebuilding their
            // frontier, openings and field proofs every scheduling turn.
            *kind = if result.is_none() && self.resident < MAX_RESIDENT {
                self.resident += 1;
                Work::Resident(s)
            } else {
                Work::Scan(s.snapshot()?)
            };
        }
        Ok((result.into_iter().collect(), more))
    }

    pub fn run(
        &mut self, workers: usize, budget: Option<u64>, cancel: CancellationToken,
        checkpoint: Option<(&Path,u64)>, until: Option<usize>,
    ) -> R<Outcome> {
        if workers == 0 || checkpoint.is_some_and(|(_,n)| n==0) {
            return Err("workers and save interval must be positive".into());
        }
        // A prior pause may have selected a depth-specific prefix.
        if budget != Some(0) && !cancel.is_cancelled() {
            self.best = (0..self.nodes.len()).max_by_key(|&i| {
                let n = &self.nodes[i];
                (n.priority(), std::cmp::Reverse(i))
            }).unwrap();
        }
        let mut checked = 0;
        let last = self.stats.steps.saturating_add(budget.unwrap_or(u64::MAX));
        let interval = checkpoint.map_or(u64::MAX, |(_,n)| n);
        let mut save = self.stats.steps.saturating_add(interval);
        loop {
            if self.stats.best == GOAL { return self.solved(workers); }
            let reached = until.and_then(|n| (checked..self.nodes.len())
                .filter(|&i|self.nodes[i].depth>=n)
                .max_by_key(|&i| (self.nodes[i].priority(), std::cmp::Reverse(i))));
            checked = self.nodes.len();
            if let Some(i) = reached { self.best = i; }
            let stop = self.stats.steps >= last || cancel.is_cancelled() || reached.is_some();
            if self.stats.steps >= save || stop {
                if let Some((path,_)) = checkpoint { save_atomic(path,&self.snapshot()?)?; }
                if stop { return Ok(Outcome::Pending); }
                save = self.stats.steps.saturating_add(interval);
            }
            if self.current.is_empty() {
                if self.later.is_empty() { return Ok(Outcome::Exhausted); }
                self.next_wave();
            }
            let mut job = self.current.pop_front().unwrap();
            self.queued -= 1;
            let i = job.node;
            let d = job.lines;
            if matches!(job.kind,Work::Suggest) {
                let mut targets = self.proposals(i,d);
                if targets.is_empty() { continue; }
                targets.reverse();
                job.kind=Work::Direct(targets);
            }
            self.stats.goals[d-1] += 1;
            let credit = last.min(save) - self.stats.steps;
            let (hits, more) = match &mut job.kind {
                Work::Suggest => unreachable!(),
                Work::Direct(t) => (self.direct(i,d,t,workers,credit)?,!t.is_empty()),
                kind @ (Work::Scan(_) | Work::Resident(_)) =>
                    self.scan(i, d, kind, workers, credit, cancel.clone())?,
            };
            if more {
                self.enqueue(job);
                self.stats.deferred += 1;
            }
            for hit in hits {
                if self.accept(i,hit)? { return self.solved(workers); }
            }
        }
    }

    pub fn matches(data: &[u8]) -> bool { [VERSION, PER_FIELD, PREVIOUS].iter().any(|h| data.starts_with(h)) }

    pub fn snapshot(&self) -> R<Vec<u8>> {
        let mut w = Output(VERSION.to_vec());
        w.0.extend(self.stats.steps.to_le_bytes());
        w.0.extend(self.stats.waves.to_le_bytes());
        w.n(self.guides.len());
        for p in &self.guides { w.board(&p.start); w.slots(&p.slots); w.n(p.lines); }
        w.n(self.examples.len());
        for (a,b) in &self.examples { w.board(a); w.board(b); }
        w.n(self.nodes.len());
        for n in &self.nodes {
            w.board(&n.at.board);
            w.n(n.at.progress);
            w.n(n.at.entry as usize);
            w.n(n.origin.map_or(0,|p|p+1));
        }
        w.n(self.best);
        let queues: [&mut dyn Iterator<Item = &Job>; 2] = [
            &mut self.current.iter(), &mut self.later.values().flatten(),
        ];
        for (size, queue) in [self.current.len(), self.queued - self.current.len()].into_iter().zip(queues) {
            w.n(size);
            for job in queue {
                w.n(job.node);
                w.n(job.lines);
                match &job.kind {
                    Work::Suggest => {w.n(0); w.n(0); w.n(1);}
                    Work::Resident(s) => {
                        let bytes = s.snapshot()?;
                        w.n(0); w.n(bytes.len()); w.0.extend(bytes);
                    }
                    Work::Scan(s) => { w.n(0); w.n(s.len()); if s.is_empty() { w.n(0); } w.0.extend(s); }
                    Work::Direct(ts) => {
                        w.n(ts.len());
                        for t in ts { w.board(t); }
                    }
                }
            }
        }
        w.n(self.links.len());
        for &(p, i) in &self.links { w.n(p); w.n(i); }
        let sum = checksum(&w.0);
        w.0.extend(sum.to_le_bytes());
        Ok(w.0)
    }

    pub fn restore(data: &[u8]) -> R<Self> {
        let (payload, tail) = data.split_at_checked(data.len().saturating_sub(8)).ok_or("short hybrid checkpoint")?;
        if checksum(payload).to_le_bytes() != tail { return Err("hybrid checksum mismatch".into()); }
        let legacy = !payload.starts_with(VERSION);
        let mut r = Input([VERSION, PER_FIELD, PREVIOUS].into_iter()
            .find_map(|h| payload.strip_prefix(h)).ok_or("incompatible hybrid version")?);
        let steps = u64::from_le_bytes(r.bytes()?);
        let waves = u64::from_le_bytes(r.bytes()?);
        let mut guides = vec![];
        for _ in 0..r.n(GOAL)? {
            guides.push(Plan { start:r.board()?, slots:r.slots()?, progress:0, lines:r.n(3)? });
        }
        let mut examples = vec![];
        for _ in 0..r.n(r.0.len())? { examples.push((r.board()?,r.board()?)); }
        let mut nodes: Vec<Node> = vec![];
        let mut index = HashMap::new();
        for i in 0..r.n(r.0.len())? {
            let at = Boundary { board:r.board()?, progress:r.n(GOAL)?, entry:r.mode()? };
            let parent = r.n(i)?.checked_sub(1);
            let depth = match parent {
                None if i==0 => 0,
                Some(p) if (1..=3).contains(&at.progress.saturating_sub(nodes[p].at.progress)) =>
                    nodes[p].depth+1,
                _ => return Err("invalid ancestry".into()),
            };
            if index.insert((depth,at),i).is_some() || guides.get(depth).is_some_and(|g|g.start!=at.board) {
                return Err("invalid field frontier".into());
            }
            let rank = parent.map_or(0, |p| {
                nodes[p].children.push(i);
                nodes[p].extend(at.progress - nodes[p].at.progress)
            });
            nodes.push(Node { at, parent, depth, origin: parent, children: vec![], rank });
        }
        let root = nodes.first().ok_or("missing hybrid root")?;
        let guides = Search::fields(root.at.progress,root.at.entry,guides)?.guides;
        let best = r.n(nodes.len()-1)?;
        let stats = Report { steps,waves,best:nodes.iter().map(|n|n.at.progress).max().unwrap(),..Report::default() };
        let mut current = VecDeque::new();
        let mut later = VecDeque::new();
        for queue in [&mut current,&mut later] {
            for _ in 0..r.n(r.0.len())? {
                let node = r.n(nodes.len()-1)?;
                let lines = r.n(3)?;
                if lines==0 || nodes[node].at.progress+lines>GOAL { return Err("invalid probe".into()); }
                let count = r.n(r.0.len())?;
                let kind = if count==0 {
                    let len = r.n(r.0.len())?;
                    let (part,rest) = r.0.split_at(len);
                    r.0=rest;
                    if len==0 && r.n(1)?==1 {Work::Suggest} else {Work::Scan(part.to_vec())}
                } else {
                    let mut targets = Vec::new();
                    for _ in 0..count { targets.push(r.board()?); }
                    Work::Direct(targets)
                };
                queue.push_back(Job {node,lines,kind});
            }
        }
        let mut state = Self {
            guides, nodes, index, best, examples, stats, links: vec![],
            current: VecDeque::new(), later: BTreeMap::new(), queued: 0, resident: 0, worker_caches: vec![], openings: HashMap::new(),
        };
        if !legacy {
            for _ in 0..r.n(r.0.len()/8)? {
                let p = r.n(state.nodes.len()-1)?;
                let i = r.n(state.nodes.len()-1)?;
                let (a,b) = (&state.nodes[p], &state.nodes[i]);
                if b.depth != a.depth + 1 ||
                    !(1..=3).contains(&b.at.progress.saturating_sub(a.at.progress)) {
                    return Err("invalid extra incoming edge".into());
                }
                state.connect(p, i);
            }
        }
        if !r.0.is_empty() { return Err("trailing hybrid data".into()); }
        state.best = best;
        // Older checkpoints can mix goals even within one source.
        // Re-key every job; never regenerate an in-flight scan.
        if legacy {
            for job in current { state.enqueue(job); }
        } else {
            state.queued = current.len();
            state.current = current;
        }
        for job in later { state.enqueue(job); }
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(s: &mut Hybrid, workers: usize, steps: u64, depth: Option<usize>) -> Outcome {
        s.run(workers, Some(steps), CancellationToken::new(), None, depth).unwrap()
    }

    #[test]
    fn interchangeable_triples_reach_a_real_two_spin_field_without_examples() {
        let mut guide = Plan {lines:2, ..Plan::default()};
        guide.start[..2].copy_from_slice(&[991,1022]);
        let mut s = Hybrid::new(1,Modes::Held,vec![guide],&[]).unwrap();
        assert!(s.openings.is_empty());
        assert_eq!(play(&mut s,1,0,None), Outcome::Pending);
        assert!(s.openings.is_empty());
        assert_eq!(play(&mut s,9,18,Some(1)), Outcome::Pending);
        assert_eq!(s.stats.live_scans,0);
        assert_eq!(s.progress(),3);
        let prefix = s.prefix().unwrap();
        assert_eq!(prefix.len(),1);
        let (hit,entry,exit) = &prefix[0];
        assert_eq!((*entry,*exit),(Modes::Held,Modes::Held));
        assert_eq!(count(&hit.coverage[H][H]),RANKS);
        audit_field(&hit.variants,hit.end_board.unwrap(),&hit.coverage).unwrap();
        let checkpoint = s.snapshot().unwrap();
        let mut resumed = Hybrid::restore(&checkpoint).unwrap();
        assert_eq!(checkpoint,resumed.snapshot().unwrap());
        assert_eq!(play(&mut resumed,1,3,None),Outcome::Pending);
        assert_eq!(resumed.stats.steps,21);
    }

    #[test]
    fn no_hint_can_replace_an_impossible_pin_or_a_missing_queue() {
        let mut p = Plan {lines:1,..Plan::default()};
        p.slots[0] = Some([(0,0),(2,0),(4,0),(7,0)]);
        let mut example = [0;HEIGHT];
        example[..2].copy_from_slice(&[991,1022]);
        let mut s = Hybrid::new(0,Modes::Empty,vec![p,Plan {start:example,..Plan::default()}],
                                &[example]).unwrap();
        assert_eq!(play(&mut s,2,10,None),Outcome::Exhausted);
        assert_eq!(s.stats.best,0);
    }

    #[test]
    fn duplicate_fields_do_not_duplicate_work_or_corrupt_the_checkpoint() {
        let mut s = Hybrid::new(0, Modes::Empty, vec![Plan::default()], &[]).unwrap();
        let mut b = [0; HEIGHT];
        b[..2].copy_from_slice(&[991, 1022]);
        let a = s.add(Some(0), Boundary {board:b, progress:1, entry:Modes::Held}).unwrap();
        let mut c = [0; HEIGHT];
        c[..4].copy_from_slice(&[991, 765, 700, 152]);
        let next = Boundary {board:c, progress:3, entry:Modes::Held};
        let k = s.add(Some(a), next).unwrap();
        let waiting = s.queued;
        assert!(s.add(Some(a), next).is_none());
        assert_eq!(s.queued, waiting);
        let mut saved = s.snapshot().unwrap();
        let mut resumed = Hybrid::restore(&saved).unwrap();
        assert_eq!(saved, resumed.snapshot().unwrap());
        assert_eq!(resumed.prefix().unwrap().len(), 2);
        // This synthetic branch was inserted before the root's 2 and
        // the first field's 3 had finished. Both still outrank [1,2,*].
        for (node, lines) in [(0, 2), (0, 2), (a, 3), (a, 3), (k, 3)] {
            let j = take(&mut resumed);
            assert_eq!((j.node, j.lines), (node, lines));
        }
        saved[7] ^= 0x40;
        assert!(Hybrid::restore(&saved).is_err());
    }

    fn open_field() -> Hybrid {
        let mut start = [0; HEIGHT];
        start[..2].copy_from_slice(&[991, 1022]);
        Hybrid::new(1, Modes::Held, vec![Plan { start, ..Plan::default() }], &[]).unwrap()
    }

    #[test]
    fn a_real_three_scan_must_finish_before_any_two_probe_even_on_resume() {
        let mut s = open_field();
        assert_eq!(play(&mut s, 2, 200, None), Outcome::Pending);
        assert_eq!(s.stats.goals, [0, 0, 1]);
        assert_eq!(s.stats.scan_steps, [0, 0, 200]);
        assert_eq!(s.stats.exhausted, [0; 3]);
        let saved = s.snapshot().unwrap();
        let mut t = Hybrid::restore(&saved).unwrap();
        assert_eq!(play(&mut t, 1, 0, None), Outcome::Pending);
        assert_eq!(saved, t.snapshot().unwrap());
        assert_eq!(play(&mut t, 1, 40, None), Outcome::Pending);
        assert_eq!(t.stats.goals, [0, 0, 1]);
        assert_eq!(t.stats.scan_steps, [0, 0, 40]);
        assert_eq!(t.stats.steps, 240);
    }

    #[test]
    fn old_split_queues_keep_their_exact_ranges_and_untried_targets() {
        let mut s = open_field();
        reset_jobs(&mut s);
        let board = s.nodes[0].at.board;
        s.queued = 3;
        s.current.push_back(Job { node: 0, lines: 2, kind: Work::Direct(vec![board]) });
        s.current.push_back(Job { node: 0, lines: 1, kind: Work::Suggest });
        s.later.entry(0).or_default().push_back(Job { node: 0, lines: 3, kind: Work::Scan(vec![3, 7]) });
        let mut old = s.snapshot().unwrap();
        old.truncate(old.len() - 4); // HYBRID2 had no extra link count.
        old[..PREVIOUS.len()].copy_from_slice(PREVIOUS);
        let end = old.len() - 8;
        let sum = checksum(&old[..end]);
        old[end..].copy_from_slice(&sum.to_le_bytes());
        assert!(Hybrid::matches(&old));
        let mut t = Hybrid::restore(&old).unwrap();
        assert!(t.current.is_empty());
        assert!(matches!(take(&mut t).kind, Work::Scan(v) if v == [3, 7]));
        assert!(matches!(take(&mut t).kind, Work::Direct(v) if v == [board]));
        assert_eq!(take(&mut t).lines, 1);
    }

    fn child(s: &mut Hybrid, p: usize, d: usize, id: u16) -> usize {
        let mut board = [0; HEIGHT];
        board[..3].copy_from_slice(&[991, 1022, id]);
        let progress = s.nodes[p].at.progress + d;
        s.add(Some(p), Boundary {board, progress, entry: Modes::Held}).unwrap()
    }

    fn reset_jobs(s: &mut Hybrid) {
        s.later.clear();
        s.current.clear();
        s.queued = 0;
    }

    fn take(s: &mut Hybrid) -> Job {
        if s.current.is_empty() { s.next_wave(); }
        s.queued -= 1;
        s.current.pop_front().unwrap()
    }

    #[test]
    fn bfs_includes_every_peer_before_lowering_the_spin_goal() {
        let mut s = open_field();
        let peers = [1, 2, 3, 4, 5].map(|id| child(&mut s, 0, 1, id));
        reset_jobs(&mut s);
        // Put A last, beyond the previous cap of four sources. B and C
        // even have concrete two-spin targets ready to try.
        for &node in &peers {
            s.enqueue(Job {node, lines: 2, kind: Work::Direct(vec![[0; HEIGHT]])});
            s.enqueue(Job {node, lines: 3, kind: Work::Scan(vec![])});
        }
        for &node in &peers {
            let j = take(&mut s);
            assert_eq!((j.node, j.lines), (node, 3));
            if node == peers[0] { s.enqueue(j); }
        }
        // B's unfinished three spins keep every two-spin probe parked.
        let j = take(&mut s);
        assert_eq!((j.node, j.lines), (peers[0], 3));
        // The next choice is the entire 2 tier, in FIFO order.
        for &node in &peers {
            let j = take(&mut s);
            assert_eq!((j.node, j.lines), (node, 2));
        }
        assert_eq!(s.queued, 0);
    }

    #[test]
    fn a_real_three_spin_target_outranks_three_verified_two_spin_targets() {
        fn rows(input: &[u16]) -> Board {
            let mut board = [0; HEIGHT];
            board[..input.len()].copy_from_slice(input);
            board
        }
        // Synthetic common parent. All transitions from the three
        // sources below are checked by the ordinary physical verifier.
        let mut s = Hybrid::new(7, Modes::Held, vec![Plan::default()], &[]).unwrap();
        let peers = [
            rows(&[127, 127, 991, 1022]),
            rows(&[1016, 1016, 511, 1022]),
            rows(&[967, 486, 963, 967, 519, 1, 1]),
        ].map(|board| s.add(Some(0), Boundary { board, progress: 8, entry: Modes::Held }).unwrap());
        let targets = [
            rows(&[127, 127, 991, 765, 700, 152]),
            rows(&[1016, 1016, 511, 765, 700, 152]),
            rows(&[494, 967, 871, 877, 569, 55, 36]),
        ];
        let three = rows(&[510, 615, 963, 399, 3, 3]);
        reset_jobs(&mut s);
        for (node, two) in peers.into_iter().zip(targets) {
            let hits = s.direct(node, 2, &mut vec![two], 1, 1).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(count(&hits[0].coverage[H][H]), RANKS);
            s.enqueue(Job { node, lines: 2, kind: Work::Direct(vec![two]) });
            s.enqueue(Job { node, lines: 3, kind: Work::Direct(vec![three]) });
        }
        assert_eq!(play(&mut s, 1, 3, Some(2)), Outcome::Pending);
        assert_eq!(s.stats.goals, [0, 0, 3]);
        assert_eq!(s.stats.hits, [0, 0, 1]);
        assert_eq!(s.trace()[0], peers[2]);
        assert_eq!(s.progress(), 11);
        assert_eq!(s.nodes[s.best].at.board, three);
    }

    #[test]
    fn spin_words_drive_both_descent_and_the_displayed_prefix() {
        let mut s = open_field();
        let a = child(&mut s, 0, 1, 1);
        let b = child(&mut s, 0, 1, 2);
        let low = child(&mut s, b, 1, 3);
        let deep = child(&mut s, low, 3, 4);
        let high = child(&mut s, a, 2, 5);
        assert_eq!(s.best, high);
        assert!(s.nodes[deep].at.progress > s.progress());
        // Finish both sibling three-spin tiers and the root work.
        for _ in 0..8 {
            let j = take(&mut s);
            assert!(j.node == 0 || ([a,b].contains(&j.node) && j.lines == 3));
        }
        let j = take(&mut s);
        assert_eq!((j.node, j.lines), (high, 3));
        let best = child(&mut s, b, 3, 6);
        assert_eq!(s.best, best);
        let j = take(&mut s);
        assert_eq!((j.node, j.lines), (best, 3));
        assert!(s.later.values().flatten().any(|j| j.node == deep));
    }

    #[test]
    fn improved_ancestry_propagates_to_descendants_and_resumes_without_restarts() {
        let mut s = open_field();
        let a = child(&mut s, 0, 1, 1);
        let c = child(&mut s, a, 2, 3);
        let d = child(&mut s, c, 1, 4);
        let b = child(&mut s, 0, 2, 2);
        let before = s.queued;
        let boundary = s.nodes[c].at;
        assert!(s.add(Some(b), boundary).is_none());
        assert_eq!(s.queued, before);
        assert_eq!(s.nodes[c].origin, Some(a));
        assert_eq!(s.trace(), [b, c, d]);
        let data = s.snapshot().unwrap();
        let mut t = Hybrid::restore(&data).unwrap();
        assert_eq!(t.trace(), [b, c, d]);
        assert_eq!(data, t.snapshot().unwrap());
        // With [3], [2,3] and [2,2] exhausted, [2,1,3] comes
        // before [2,1,1,3]. The node id alone cannot encode this.
        for (node,lines) in [(0,3), (b,3), (b,2), (c,3), (c,2)] {
            for _ in 0..2 {
                let j = take(&mut t);
                assert_eq!((j.node,j.lines), (node,lines));
            }
        }
        assert_eq!(take(&mut t).node, d);
    }

    #[test]
    fn the_three_single_seed_is_a_real_permutation_and_survives_resume() {
        let mut s = open_field();
        assert_eq!(play(&mut s, 1, 20, None), Outcome::Pending);
        let restored = Hybrid::restore(&s.snapshot().unwrap()).unwrap();
        let bytes = restored.later.values().flatten().find_map(|j| match &j.kind {
            Work::Scan(v) if j.lines == 3 && !v.is_empty() => Some(v),
            _ => None,
        }).unwrap();
        let inner = Search::restore(bytes).unwrap();
        let mut checked = 0;
        for span in &inner.frames[0].spans {
            for task in &span.work.as_ref().unwrap().stack {
                if let Task::Visit(state) | Task::Next(state, _, _) = task {
                    let mut q = state.queue;
                    assert_eq!(&q.map(|i| PIECES[i]), b"ISZJLTO");
                    q.sort_unstable();
                    assert_eq!(q, std::array::from_fn(|i| i));
                    checked += 1;
                }
            }
        }
        assert!(checked > 0);
    }

    #[test]
    fn a_required_successor_fixes_area_but_the_last_single_has_no_full_bag_rule() {
        let mut child = Plan::default();
        child.start[..2].copy_from_slice(&[991, 1022]);
        let mut s = Hybrid::new(0, Modes::Empty, vec![Plan::default(), child], &[]).unwrap();
        assert!(s.current.is_empty());
        assert_eq!(s.later.len(), 1);
        assert_eq!(s.later.values().next().unwrap()[0].lines, 1);
        assert_eq!(play(&mut s, 1, 1, Some(1)), Outcome::Pending);
        assert_eq!(s.stats.goals, [1, 0, 0]);
        assert_eq!(s.progress(), 1);
        let mut t = Hybrid::new(39, Modes::Empty, vec![Plan::default()], &[]).unwrap();
        assert_eq!(take(&mut t).lines, 1);
    }

    #[test]
    fn interrupted_first_ready_and_ordered_scans_exhaust_the_same_positive_fields() {
        let mut plan = fixture(include_str!("../../../../fixtures/spin-cycle.txt"), 5);
        plan.lines = 3;
        for kind in [b'O', b'J'] {
            plan.slots[PIECES.iter().position(|&p| p == kind).unwrap()] = None;
        }
        let mut exact = Search::fields(5, Modes::Held, vec![plan.clone()]).unwrap();
        let mut expected = HashSet::new();
        let status = exact.execute(1, None, CancellationToken::new(), None, Some(&mut |hit| {
            expected.insert((hit.end_board.unwrap(), hit.exits.clone()));
            Ok(false)
        })).unwrap();
        assert_eq!(status, Outcome::Exhausted);
        assert_eq!(expected.len(), 10);
        let mut hybrid = Hybrid::new(5, Modes::Held, vec![plan], &[]).unwrap();
        let mut found = HashSet::new();
        let mut kind = Work::Scan(Vec::new());
        for i in 0..256 {
            // Force both resident resumes and rehydration from a frontier
            // with search intervals split at different worker widths.
            let width = [9, 1, 4][i % 3];
            let (hits, more) = hybrid.scan(0, 3, &mut kind, width, 197, CancellationToken::new()).unwrap();
            for hit in hits { found.insert((hit.end_board.unwrap(), hit.exits)); }
            if !more {
                assert_eq!(expected, found);
                assert_eq!(hybrid.resident, 0);
                assert!(hybrid.stats.warm_resumes > 0 && hybrid.stats.cold_resumes > 0);
                return;
            }
        }
        panic!("interrupted search failed to drain");
    }

    #[test]
    fn resumed_scan_keeps_a_partially_split_frontier_and_the_step_budget() {
        let mut s = Hybrid::new(0,Modes::Empty,vec![Plan {lines:2,..Plan::default()}],&[]).unwrap();
        assert_eq!(play(&mut s,3,100,None),Outcome::Pending);
        assert_eq!(s.stats.steps,100);
        assert!(s.stats.deferred>0);
        assert_eq!(s.resident, 1);
        let bytes = s.snapshot().unwrap();
        let cold = Hybrid::restore(&bytes).unwrap();
        assert_eq!(cold.resident, 0);
        assert_eq!(cold.snapshot().unwrap(), bytes);
        assert_eq!(play(&mut s, 2, 40, None), Outcome::Pending);
        assert_eq!(s.stats.steps, 140);
        assert_eq!(s.stats.warm_resumes, 1);
        assert_eq!(s.worker_caches.len(), 2);
        let mut restored = cold;
        assert_eq!(play(&mut restored,1,40,None),Outcome::Pending);
        assert_eq!(restored.stats.steps,140);
        assert_eq!(restored.stats.cold_resumes, 1);
    }
}
