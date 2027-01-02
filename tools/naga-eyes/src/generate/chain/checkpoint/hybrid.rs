//! Search the graph of bag boundaries. A 2/3-single edge goes to the
//! front, a one-single edge to the FIFO wave. A stalled exact scanner
//! yields to the next wave *with its unvisited intervals intact*.
use super::*;
use std::collections::VecDeque;
use clearra_core_domain::parallel_work::with_compute_worker;
use std::sync::atomic::{AtomicUsize, Ordering};

const VERSION: &[u8] = b"NAGA/HYBRID2/SRS+Sonic1/P7-IOTSZJL-lex1/40\n";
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
        for d in (1..=(GOAL - at.progress).min(3)).rev() {
            if fixed != 0 && fixed != d { continue; }
            let terminal = at.progress+d == GOAL;
            if terminal && depth+1 < self.guides.len() { continue; }
            if !bounds::feasible(&at.board, ALL, d, terminal) { continue; }
            jobs.push(Job { node:i, lines:d, kind:Work::Suggest });
            if depth+1 >= self.guides.len() {
                jobs.push(Job { node:i, lines:d, kind:Work::Scan(vec![]) });
            }
        }
        // Probe a small set of concrete common fields before a long
        // general expansion at the same spin priority.
        jobs.sort_by_key(|job| (job.lines == 1, matches!(job.kind, Work::Scan(_))));
        if front {
            for job in jobs.into_iter().rev() { self.current.push_front(job); }
        } else {
            self.later.extend(jobs);
        }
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

    // Take a FIFO slice of the outstanding wave. A second slice focuses
    // on a productive DFS subtree. The oldest slice gives even a difficult
    // scanner another turn, without materializing every one-spin sibling.
    fn next_wave(&mut self) {
        self.stats.waves += 1;
        let oldest = self.later.front().unwrap().node;
        let score = |i:usize| {
            let n = &self.nodes[i];
            n.at.progress - n.depth
        };
        let priority = self.later.iter().map(|j|score(j.node)).max().unwrap();
        let mut selected = vec![oldest];
        for job in &self.later {
            if score(job.node)==priority && !selected.contains(&job.node) {
                selected.push(job.node);
                if selected.len()==4 {break;}
            }
        }
        self.later.retain_mut(|j| {
            if !selected.contains(&j.node) {return true;}
            let kind = std::mem::replace(&mut j.kind,Work::Suggest);
            self.current.push_back(Job {node:j.node,lines:j.lines,kind});
            false
        });
        self.current.make_contiguous().sort_by_key(|j|std::cmp::Reverse(score(j.node)));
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
        // Give the immediate successor of a multi-spin edge a longer
        // first one-spin bridge, without monopolizing its sibling wave.
        let slice = if d==1 && self.nodes[node].parent.is_some_and(|parent|
            self.nodes[node].at.progress >= self.nodes[parent].at.progress+2) {
            SLICE*6
        } else {SLICE};
        let status = s.execute(workers,Some(limit.min(slice)),cancel,None,Some(&mut |c| {
            result = Some(c.clone());
            Ok(true)
        }))?;
        self.stats.steps += s.metrics.steps - before;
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
            let old = self.nodes.len();
            let mut hits = hits;
            if d>=2 { hits.reverse(); }
            for hit in hits {
                if self.accept(i,hit)? { return self.solved(); }
            }
            if d>=2 && self.nodes.len() > old {
                // Continue with the new high-spin branch. Competing work
                // at this exact source is postponed once, never discarded.
                let mut keep = VecDeque::new();
                while let Some(other) = self.current.pop_front() {
                    if other.node==i {self.later.push_back(other);}
                    else {keep.push_back(other);}
                }
                self.current = keep;
            }
            if more {
                self.later.push_back(job);
                self.stats.deferred += 1;
            }
        }
    }

    pub fn matches(data: &[u8]) -> bool { data.starts_with(VERSION) }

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
        let mut r = Input(payload.strip_prefix(VERSION).ok_or("incompatible hybrid version")?);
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
        assert_eq!(s.later.front().unwrap().node,a);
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
