//! Search the graph of bag boundaries. A 2/3-single edge goes to the
//! front, a one-single edge to a later wave. A stalled exact scanner
//! yields to the next wave *with its unvisited intervals intact*.
use super::*;
use std::collections::VecDeque;
use clearra_core_domain::parallel_work::with_compute_worker;
use std::sync::atomic::{AtomicUsize, Ordering};

const PREVIOUS: &[u8] = b"NAGA/HYBRID2/SRS+Sonic1/P7-IOTSZJL-lex1/40\n";
const VERSION: &[u8] = b"NAGA/HYBRID3/SRS+Sonic1/P7-IOTSZJL-lex1/40\n";
const SLICE: u64 = 65_536;

struct Node {
    at: Boundary,
    parent: Option<usize>,
    depth: usize,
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
}

#[derive(Debug, Default)]
pub struct Report {
    pub steps: u64,
    pub peak_active: usize,
    pub waves: u64,
    pub probes: u64,
    pub live_scans: u64,
    pub deferred: u64,
    pub seen: u64,
    pub goals: [u64; 3],
    // Per invocation, indexed by singles minus one. A paused scanner
    // contributes steps but never counts as an exhaustion.
    pub scan_steps: [u64; 3],
    pub exhausted: [u64; 3],
    pub hits: [u64; 3],
    pub best: usize,
    pub queue_peak: usize,
}

pub struct Hybrid {
    guides: Vec<Plan>,
    nodes: Vec<Node>,
    index: HashSet<(usize, Boundary)>,
    current: VecDeque<Job>,
    later: VecDeque<Job>,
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
        let base = Search::fields(progress, entry, guides)?;
        let mut s = Self {
            guides: base.guides, nodes: Vec::new(), index: HashSet::new(),
            current: VecDeque::new(), later: VecDeque::new(), best: 0, examples: vec![],
            openings: HashMap::new(),
            stats: Report { best: progress, ..Report::default() },
        };
        let mut prev = [0; HEIGHT];
        for &end in examples {
            validate_board(&end)?;
            s.examples.push((prev, end));
            prev = end;
        }
        s.add(None, base.frames[0].at, true);
        Ok(s)
    }

    fn plan(&self, i: usize, lines: usize) -> Plan {
        let n = &self.nodes[i];
        Plan {
            start: n.at.board, progress: n.at.progress, lines,
            slots: self.guides.get(n.depth).map_or([None; KINDS], |g| g.slots),
        }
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
        let h = height(&b);
        let mut boards = vec![];
        let mut known = HashSet::new();
        let mut push = |t: Board| {
            if blocks(&t) + 10*lines == blocks(&b) + 28 && known.insert(t) { boards.push(t); }
        };
        for &(a, c) in &self.examples {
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
            let root = self.root(i);
            for target in blocks::propose(b,h,&root) { push(target); }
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

    fn add(&mut self, parent: Option<usize>, at: Boundary, front: bool) -> Option<usize> {
        let depth = parent.map_or(0, |p| self.nodes[p].depth+1);
        if self.guides.get(depth).is_some_and(|g| g.start != at.board) { return None; }
        if !self.index.insert((depth, at)) {
            self.stats.seen += 1;
            return None;
        }
        let i = self.nodes.len();
        self.nodes.push(Node { at, depth, parent });
        if (at.progress, std::cmp::Reverse(depth)) >
           (self.stats.best, std::cmp::Reverse(self.nodes[self.best].depth)) {
            self.best = i;
            self.stats.best = at.progress;
        }
        if at.progress == GOAL { return Some(i); }
        let mut jobs = vec![];
        let fixed = self.guides.get(depth).map_or(0, |g| g.lines);
        let target = self.guides.get(depth+1).map(|g| blocks(&g.start));
        for d in (1..=(GOAL - at.progress).min(3)).rev() {
            if fixed != 0 && fixed != d { continue; }
            let terminal = at.progress+d == GOAL;
            if let Some(end) = target {
                // An explicitly required successor rules out a terminal
                // bag. All seven pieces must lock, so the area fixes d.
                if terminal || blocks(&at.board) + 28 != end + 10*d { continue; }
            }
            if !bounds::feasible(&at.board, ALL, d, terminal) { continue; }
            jobs.push(Job { node:i, lines:d, kind:Work::Suggest });
            if depth+1 >= self.guides.len() {
                jobs.push(Job { node:i, lines:d, kind:Work::Scan(vec![]) });
            }
        }
        // New multi-spin descendants start in front. Ordinary bridges
        // are admitted only by next_wave, even after an exhausted scan.
        if front {
            let count = jobs.iter().take_while(|j| self.urgent(j)).count();
            for job in jobs.drain(..count).rev() { self.current.push_front(job); }
        }
        self.later.extend(jobs);
        self.stats.queue_peak = self.stats.queue_peak.max(self.current.len()+self.later.len());
        Some(i)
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
            self.add(Some(i), Boundary { board:end, progress, entry:Modes::Both }, true);
            return Ok(true);
        }
        for entry in hit.exits.into_iter().rev() {
            self.add(Some(i), Boundary { board:end, progress, entry }, d >= 2);
        }
        Ok(false)
    }

    // A suspended three-single scan is not a failed goal. Move the
    // source's remaining probes together, including its two-single work.
    // Batches and scans for one goal take turns across waves.
    fn park(&mut self, node: usize, pending: Option<Job>, hit: bool) {
        self.current.retain_mut(|j| {
            if j.node != node || (!hit && j.lines == 1) { return true; }
            let kind = std::mem::replace(&mut j.kind, Work::Suggest);
            self.later.push_back(Job { node, lines: j.lines, kind });
            false
        });
        if let Some(job) = pending {
            self.later.push_back(job);
            self.stats.deferred += 1;
        }
    }

    fn urgent(&self, job: &Job) -> bool {
        job.lines > 1 || self.nodes[job.node].at.progress + job.lines == GOAL
    }

    // Until each new source has tried 3 and then 2, do not spend
    // work on an ordinary one-spin bridge.
    // After that first pass, give one bridge a turn behind the scanners.
    fn next_wave(&mut self) {
        self.stats.waves += 1;
        let mut selected = Vec::new();
        let mut other = None;
        let mut fresh = false;
        let mut bridge = None;
        for j in &self.later {
            if self.urgent(j) {
                let first_pass = j.lines == 3 || matches!(j.kind, Work::Suggest)
                    || matches!(&j.kind, Work::Scan(bytes) if bytes.is_empty());
                fresh |= first_pass;
                // One FIFO source keeps even long proofs advancing. Give
                // remaining slots to fields awaiting their first test.
                if selected.is_empty() || (first_pass && selected.len() < 4 && !selected.contains(&j.node)) {
                    selected.push(j.node);
                } else if j.node != selected[0] && other.is_none() {
                    other = Some(j.node);
                }
            } else {
                let n = &self.nodes[j.node];
                // Alternate FIFO bridges with continuations that have
                // already gained the most extra singles per path.
                let score = if self.stats.waves % 2 == 0 {
                    (n.at.progress - n.depth, n.at.progress)
                } else {
                    (0, 0)
                };
                if bridge.is_none_or(|(best,_)| score > best) {
                    bridge = Some((score, j.node));
                }
            }
        }

        // Avoid running 2 then 1 at the very same source when another
        // field could take a turn in between.
        if !fresh && bridge.is_some_and(|(_,i)| selected.first() == Some(&i)) {
            selected.extend(other);
        }
        let mut groups: Vec<Vec<Job>> = selected.iter().map(|_| vec![]).collect();
        let mut single = None;
        for _ in 0..self.later.len() {
            let j = self.later.pop_front().unwrap();
            if self.urgent(&j) {
                if let Some(pos) = selected.iter().position(|&i| i == j.node) {
                    groups[pos].push(j);
                    continue;
                }
            } else if !fresh && single.is_none() && bridge.is_some_and(|(_,i)| i == j.node) {
                single = Some(j);
                continue;
            }
            self.later.push_back(j);
        }
        for mut group in groups {
            group.sort_by_key(|j| std::cmp::Reverse(j.lines));
            self.current.extend(group);
        }
        self.current.extend(single);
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
        let mut result = vec![];
        let mut parent = 0;
        for child in self.trace() {
            let a = self.nodes[parent].at;
            let b = self.nodes[child].at;
            let plan = self.plan(parent, b.progress - a.progress);
            let (coverage, variants) = field_coverage(&plan,b.board)?;
            if !universal(&coverage,a.entry,b.entry) {
                return Err("unproven common field in selected prefix".into());
            }
            result.push((Candidate {
                plan: variants[0].clone(), variants, coverage, end_board:Some(b.board),
                exits:minimal_exits(&coverage,a.entry), stops:None,
            },a.entry,b.entry));
            parent = child;
        }
        Ok(result)
    }

    fn solved(&self) -> R<Outcome> {
        let mut s = Solution { plans:vec![], entries:vec![], variants:vec![] };
        for (hit,entry,_) in self.prefix()? {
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
                        found
                    })).map_err(|e| e.to_string())?);
            }
            let mut hits = vec![];
            for t in threads { hits.extend(t.join().map_err(|_|"direct worker panic")?); }
            Ok(hits)
        })?;
        self.stats.peak_active = self.stats.peak_active.max(peak.load(Ordering::Relaxed));
        self.stats.steps += count as u64;
        self.stats.probes += count as u64;
        hits.sort_by_key(|(i,_)| *i);
        Ok(hits.into_iter().map(|(_,c)| c).collect())
    }

    fn scan(&mut self, node: usize, d: usize, bytes: &mut Vec<u8>, workers: usize,
            limit: u64, cancel: CancellationToken) -> R<Option<Candidate>> {
        let at = self.nodes[node].at;
        let mut s = if bytes.is_empty() {
            Search::fields(at.progress,at.entry,vec![self.plan(node,d)])?
        } else {
            Search::restore(bytes)?
        };
        if bytes.is_empty() { s.frames[0].root = Some(self.root(node)); }
        s.first_ready = true;
        let before = s.metrics.steps;
        let mut result = None;
        // Three-single proofs are usually short. Let them finish before
        // serializing. Keep expensive two-single scans interruptible.
        let slice = if d == 3 { SLICE * 16 } else if d == 1 { SLICE * 6 } else { SLICE };
        let status = s.execute(workers,Some(limit.min(slice)),cancel,None,Some(&mut |c| {
            result = Some(c.clone());
            Ok(true)
        }))?;
        self.stats.steps += s.metrics.steps - before;
        self.stats.scan_steps[d-1] += s.metrics.steps - before;
        if status == Outcome::Exhausted { self.stats.exhausted[d-1] += 1; }
        self.stats.peak_active = self.stats.peak_active.max(s.metrics.peak_active);
        self.stats.live_scans += 1;
        if status == Outcome::Exhausted { bytes.clear(); }
        else { *bytes = s.snapshot()?; }
        Ok(result)
    }

    pub fn run(
        &mut self, workers: usize, budget: Option<u64>, cancel: CancellationToken,
        checkpoint: Option<(&Path,u64)>, until: Option<usize>,
    ) -> R<Outcome> {
        if workers == 0 || checkpoint.is_some_and(|(_,n)| n==0) {
            return Err("workers and save interval must be positive".into());
        }
        // A shallower path may have as much progress as the first
        // path at the requested depth. Measure the requested boundary.
        // A previous --until-bags pause may have selected a deeper path
        // for display without changing the global incumbent.
        if budget != Some(0) && !cancel.is_cancelled() {
            self.best = (0..self.nodes.len()).max_by_key(|&i| {
                let n = &self.nodes[i];
                (n.at.progress,std::cmp::Reverse(n.depth),std::cmp::Reverse(i))
            }).unwrap();
        }
        let mut checked = 0;
        let last = self.stats.steps.saturating_add(budget.unwrap_or(u64::MAX));
        let interval = checkpoint.map_or(u64::MAX, |(_,n)| n);
        let mut save = self.stats.steps.saturating_add(interval);
        loop {
            self.stats.queue_peak = self.stats.queue_peak.max(self.current.len()+self.later.len());
            if self.stats.best == GOAL { return self.solved(); }
            let reached = until.and_then(|n| (checked..self.nodes.len())
                .filter(|&i|self.nodes[i].depth>=n)
                .max_by_key(|&i| self.nodes[i].at.progress));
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
                Work::Scan(bytes) => (
                    self.scan(i,d,bytes,workers,credit,cancel.clone())?.into_iter().collect(),
                    !bytes.is_empty(),
                ),
            };
            if more || !hits.is_empty() {
                self.park(i, more.then_some(job), !hits.is_empty());
            }
            let mut hits = hits;
            if d>=2 { hits.reverse(); }
            for hit in hits {
                if self.accept(i,hit)? { return self.solved(); }
            }
        }
    }

    pub fn matches(data: &[u8]) -> bool { data.starts_with(VERSION) || data.starts_with(PREVIOUS) }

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
            w.n(n.parent.map_or(0,|p|p+1));
        }
        w.n(self.best);
        for queue in [&self.current,&self.later] {
            w.n(queue.len());
            for job in queue {
                w.n(job.node);
                w.n(job.lines);
                match &job.kind {
                    Work::Suggest => {w.n(0); w.n(0); w.n(1);}
                    Work::Scan(s) => { w.n(0); w.n(s.len()); if s.is_empty() { w.n(0); } w.0.extend(s); }
                    Work::Direct(ts) => {
                        w.n(ts.len());
                        for t in ts { w.board(t); }
                    }
                }
            }
        }
        let sum = checksum(&w.0);
        w.0.extend(sum.to_le_bytes());
        Ok(w.0)
    }

    pub fn restore(data: &[u8]) -> R<Self> {
        let (payload, tail) = data.split_at_checked(data.len().saturating_sub(8)).ok_or("short hybrid checkpoint")?;
        if checksum(payload).to_le_bytes() != tail { return Err("hybrid checksum mismatch".into()); }
        let previous = payload.starts_with(PREVIOUS);
        let header = if previous { PREVIOUS } else { VERSION };
        let mut r = Input(payload.strip_prefix(header).ok_or("incompatible hybrid version")?);
        let steps = u64::from_le_bytes(r.bytes()?);
        let waves = u64::from_le_bytes(r.bytes()?);
        let mut guides = vec![];
        for _ in 0..r.n(GOAL)? {
            guides.push(Plan { start:r.board()?, slots:r.slots()?, progress:0, lines:r.n(3)? });
        }
        let mut examples = vec![];
        for _ in 0..r.n(r.0.len())? { examples.push((r.board()?,r.board()?)); }
        let mut nodes: Vec<Node> = vec![];
        let mut index = HashSet::new();
        for i in 0..r.n(r.0.len())? {
            let at = Boundary { board:r.board()?, progress:r.n(GOAL)?, entry:r.mode()? };
            let parent = r.n(i)?.checked_sub(1);
            let depth = match parent {
                None if i==0 => 0,
                Some(p) if (1..=3).contains(&at.progress.saturating_sub(nodes[p].at.progress)) =>
                    nodes[p].depth+1,
                _ => return Err("invalid ancestry".into()),
            };
            if !index.insert((depth,at)) || guides.get(depth).is_some_and(|g|g.start!=at.board) {
                return Err("invalid field frontier".into());
            }
            nodes.push(Node { at,parent,depth });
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
        if !r.0.is_empty() {return Err("trailing hybrid data".into());}
        // HYBRID2 could split one field across both queues in any goal
        // order. Re-admit all of its work without regenerating a scan.
        if previous {
            current.append(&mut later);
            std::mem::swap(&mut current, &mut later);
        }
        Ok(Self {guides,nodes,index,current,later,best,examples,stats,openings: HashMap::new()})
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
    fn one_spin_is_fifo_and_multi_spin_descends_without_losing_siblings() {
        let mut s = Hybrid::new(0,Modes::Empty,vec![Plan::default()],&[]).unwrap();
        let mut b = [0;HEIGHT];
        b[..2].copy_from_slice(&[991,1022]);
        let a = s.add(Some(0),Boundary{board:b,progress:1,entry:Modes::Held},false).unwrap();
        assert_eq!(s.current.front().unwrap().node,0);
        assert!(s.later.iter().any(|j|j.node==a));
        let mut c = [0;HEIGHT];
        c[..4].copy_from_slice(&[991,765,700,152]);
        let child = Boundary {board:c,progress:3,entry:Modes::Held};
        let k = s.add(Some(a),child,true).unwrap();
        assert_eq!(s.current.front().unwrap().node,k);
        assert!(s.current.iter().any(|j|j.node==0));
        assert!(s.add(Some(a),child,true).is_none());
        let mut saved = s.snapshot().unwrap();
        let mut resumed = Hybrid::restore(&saved).unwrap();
        assert_eq!(saved,resumed.snapshot().unwrap());
        assert_eq!(resumed.prefix().unwrap().len(),2);
        let before = resumed.later.len();
        assert_eq!(play(&mut resumed,1,1,None),Outcome::Pending);
        assert!(resumed.later.len()>=before);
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
        s.current.clear();
        s.later.clear();
        let board = s.nodes[0].at.board;
        s.current.push_back(Job { node: 0, lines: 2, kind: Work::Direct(vec![board]) });
        s.current.push_back(Job { node: 0, lines: 1, kind: Work::Suggest });
        s.later.push_back(Job { node: 0, lines: 3, kind: Work::Scan(vec![3, 7]) });
        let mut old = s.snapshot().unwrap();
        old[..PREVIOUS.len()].copy_from_slice(PREVIOUS);
        let end = old.len() - 8;
        let sum = checksum(&old[..end]);
        old[end..].copy_from_slice(&sum.to_le_bytes());
        assert!(Hybrid::matches(&old));
        let mut t = Hybrid::restore(&old).unwrap();
        assert!(t.current.is_empty());
        t.next_wave();
        assert!(matches!(&t.current[0].kind, Work::Scan(v) if v == &[3, 7]));
        assert!(matches!(&t.current[1].kind, Work::Direct(v) if v == &[board]));
        assert_eq!(t.later.len(), 1);
        assert_eq!(t.later[0].lines, 1);
    }

    #[test]
    fn another_field_gets_its_turn_before_a_one_single_bridge() {
        let mut s = open_field();
        // Simulate exhausted 3 and 2 at the initial field.
        s.current.clear();
        let mut b = [0; HEIGHT];
        b[..4].copy_from_slice(&[991, 765, 700, 152]);
        let i = s.add(Some(0), Boundary {board: b, progress: 3, entry: Modes::Held}, false).unwrap();
        s.next_wave();
        assert_eq!(s.current[0].node, i);
        assert_eq!(s.current[0].lines, 3);
        assert!(s.current.iter().all(|j| j.node == i && j.lines >= 2));
        // A two-single scan has now had a turn. Its frontier survives.
        s.current.clear();
        s.park(i, Some(Job { node: i, lines: 2, kind: Work::Scan(vec![1]) }), false);
        s.next_wave();
        assert_eq!(s.current[0].lines, 2);
        assert_eq!(s.current.back().unwrap().lines, 1);
        assert_eq!(s.current.iter().filter(|j| j.lines == 1).count(), 1);
        s.current.pop_front();
        s.park(i, Some(Job { node: i, lines: 2, kind: Work::Scan(vec![2]) }), false);
        assert_eq!(s.current[0].lines, 1);
        assert!(s.later.iter().any(|j|matches!(&j.kind, Work::Scan(v) if v == &[2])));
    }

    #[test]
    fn a_paused_two_probe_yields_to_another_source_before_its_bridge() {
        let mut s = open_field();
        let mut b = [0; HEIGHT];
        b[..4].copy_from_slice(&[991, 765, 700, 152]);
        let i = s.add(Some(0), Boundary {board: b, progress: 3, entry: Modes::Held}, false).unwrap();
        s.current.clear();
        s.later.clear();
        for node in [0, i] {
            s.later.push_back(Job { node, lines: 2, kind: Work::Scan(vec![1]) });
            s.later.push_back(Job { node, lines: 1, kind: Work::Suggest });
        }
        s.next_wave();
        assert_eq!(s.current.iter().map(|j| (j.node, j.lines)).collect::<Vec<_>>(),
                   [(0,2), (i,2), (0,1)]);
        let mut job = s.current.pop_front().unwrap();
        job.kind = Work::Scan(vec![2]);
        s.park(0, Some(job), false);
        assert_eq!(s.current.pop_front().unwrap().node, i);
        assert_eq!(s.current.pop_front().unwrap().lines, 1);
        assert!(s.later.iter().any(|j|matches!(&j.kind, Work::Scan(v) if v == &[2])));
    }

    #[test]
    fn the_three_single_seed_is_a_real_permutation_and_survives_resume() {
        let mut s = open_field();
        assert_eq!(play(&mut s, 1, 20, None), Outcome::Pending);
        let bytes = s.later.iter().find_map(|j| match &j.kind {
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
        assert_eq!(s.later[0].lines, 1);
        assert_eq!(play(&mut s, 1, 1, Some(1)), Outcome::Pending);
        assert_eq!(s.stats.goals, [1, 0, 0]);
        assert_eq!(s.progress(), 1);
        let t = Hybrid::new(39, Modes::Empty, vec![Plan::default()], &[]).unwrap();
        assert_eq!(t.current[0].lines, 1);
        assert!(t.later.is_empty());
    }

    #[test]
    fn resumed_scan_keeps_a_partially_split_frontier_and_the_step_budget() {
        let mut s = Hybrid::new(0,Modes::Empty,vec![Plan {lines:2,..Plan::default()}],&[]).unwrap();
        assert_eq!(play(&mut s,3,100,None),Outcome::Pending);
        assert_eq!(s.stats.steps,100);
        assert!(s.stats.deferred>0);
        let mut restored = Hybrid::restore(&s.snapshot().unwrap()).unwrap();
        assert_eq!(play(&mut restored,1,40,None),Outcome::Pending);
        assert_eq!(restored.stats.steps,140);
    }
}
