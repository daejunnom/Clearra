//! Bounded independent windows of the strip product. The two scans use
//! different certificates. A candidate with a physical suffix is still
//! provisional after a clear. With no clear we can decide the prefix by
//! supported cover immediately. Conversely, checking a cleared vertex
//! never requires loading any zero-clear layer: a supported predecessor
//! and the edge to this vertex provide both certificates.
use super::super::hydra_muse::{Dag, LayerOrder, LIVE, PROVISIONAL_SUFFIX, SNAPSHOT};
use super::boundary::{compact_rows, Choices, SupportTable};
use super::strips::{Domain, Space};
use super::*;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;

#[path = "hydra_compare.rs"]
mod compare;
#[path = "hydra_delivery.rs"]
mod delivery;
#[path = "hydra_join.rs"]
mod join;
#[path = "hydra_pack_test.rs"]
mod pack_test;
#[path = "hydra_packed.rs"]
mod packed;
#[path = "hydra_resume.rs"]
mod resume;
#[path = "hydra_sets.rs"]
mod sets;
#[path = "hydra_six.rs"]
mod six;
#[path = "hydra_witness.rs"]
mod witness;

// Local research switches share one binary and separate resume namespaces.
#[derive(Clone, Copy, Default)]
struct Plan(u8);
impl Plan {
    const HISTORY: u8 = 1;
    const CONTACT: u8 = 2;
    const CUT: u8 = 4;
    const JOIN: u8 = 8;
    const PARALLEL: u8 = 16;
    const ALL: Self = Self(31);
    const PAGED: u8 = 32;
    const PACKED: u8 = 64;
    const SMART: u8 = 128;
    fn has(self, flag: u8) -> bool {
        self.0 & flag != 0
    }
    fn read(s: &str) -> Self {
        match s {
            "baseline" => Self::default(),
            "smart" => Self(Self::ALL.0 | Self::PACKED | Self::SMART),
            "all" => Self::ALL,
            // Force the out-of-core path on four rows.
            "paged" => Self(Self::ALL.0 | Self::PAGED),
            "packed" => Self(Self::ALL.0 | Self::PACKED),
            "packed-small" => Self(Self::ALL.0 | Self::PACKED | Self::PAGED),
            "history" => Self(Self::HISTORY),
            "contact" => Self(Self::CONTACT),
            "cut" => Self(Self::CUT),
            "join" => Self(Self::JOIN),
            "parallel" => Self(Self::PARALLEL),
            "rank" => Self(Self::HISTORY | Self::CONTACT),
            "geometry" => Self(Self::HISTORY | Self::CONTACT | Self::CUT),
            "stream" => Self(Self::PARALLEL | Self::JOIN),
            "adaptive" => Self(Self::PARALLEL | Self::JOIN | Self::CUT | Self::HISTORY),
            _ => panic!("unknown Hydra plan: {s}"),
        }
    }
}

// Limit the active product to 2 GiB. The index is an exact mixed-radix
// rank, not a digest. Window size participates in the cache namespace.
const WINDOW: usize = 1usize << 34;
const BLOCK: usize = 1usize << 24;
const CHUNK: usize = 1usize << 22;
const ENDPOINTS: &str = "353d1cdd01900faf629a86725137e822393e61f5809efed7d8339d48fdf371e2";
const ZERO_TWELVE: &str = "6c2a41fc69bd681299f056f45c614346517cfb1578433ebb8f6614a03e7ca4c3";
#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell {
    k: usize,
    c: usize,
    kind: u8,
}
impl Cell {
    fn live(k: usize, c: usize) -> Self {
        Self { k, c, kind: LIVE }
    }
    fn back(k: usize, c: usize) -> Self {
        Self {
            k,
            c,
            kind: if c == 0 || 4 * k == 10 * c {
                LIVE
            } else {
                PROVISIONAL_SUFFIX
            },
        }
    }
    fn key(self) -> String {
        format!(
            "{}-k{:02}-c{}",
            match self.kind {
                LIVE => "live",
                SNAPSHOT => "sample",
                PROVISIONAL_SUFFIX => "back",
                _ => unreachable!(),
            },
            self.k,
            self.c
        )
    }
}
fn digest(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn publish(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    if path.exists() {
        assert!(
            fs::read(path).unwrap() == bytes,
            "conflicting output {}",
            path.display()
        );
        return;
    }
    let tmp = path.with_extension(format!("{}.part", std::process::id()));
    let mut file = fs::File::create(&tmp).unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
    drop(file);
    fs::rename(tmp, path).unwrap();
}

struct Window {
    first: usize,
    end: usize,
    bits: Vec<AtomicU64>,
}
impl Window {
    fn new(first: usize, end: usize) -> Self {
        assert!(end >= first && end - first <= WINDOW && first.is_multiple_of(64));
        Self::allocate(first, end)
    }
    fn allocate(first: usize, end: usize) -> Self {
        Self {
            first,
            end,
            bits: (0..(end - first).div_ceil(64))
                .map(|_| AtomicU64::new(0))
                .collect(),
        }
    }
    #[inline(always)]
    fn slot(&self, id: usize) -> Option<(&AtomicU64, u64)> {
        let local = id.wrapping_sub(self.first);
        if local >= self.end - self.first {
            return None;
        }
        Some((&self.bits[local >> 6], 1u64 << (local & 63)))
    }
    fn mark(&self, id: usize) {
        let (slot, mask) = self.slot(id).unwrap();
        slot.fetch_or(mask, Ordering::Relaxed);
    }
    fn has(&self, id: usize) -> bool {
        self.slot(id)
            .is_some_and(|(slot, m)| slot.load(Ordering::Relaxed) & m != 0)
    }
    fn pop(&self) -> usize {
        self.bits
            .iter()
            .map(|v| v.load(Ordering::Relaxed).count_ones() as usize)
            .sum()
    }
}

// A row restoration never mixes columns. For all right halves below one
// left prefix, the same projected lock has one parent left half. Its rank
// interval is exact in the relaxed product. We may reject a window only
// when it misses that entire interval, even at a cut through a strip.
const LEFT: u64 = 31 * (((1u64 << 60) - 1) / FLOOR);
struct Route<'a> {
    sets: bool,
    g: &'a Graph,
    rank: Space<'a>,
    recipes: Vec<&'a Restore>,
    order: LayerOrder,
    bits: usize,
    tail: usize,
}
impl<'a> Route<'a> {
    fn new(g: &'a Graph, rank: Space<'a>, old: usize, child: usize) -> Self {
        let tail = 5 * (g.height as usize - child);
        Self {
            sets: false,
            g,
            rank,
            recipes: g.undo[child]
                .iter()
                .filter(|r| r.old as usize == old)
                .collect(),
            order: LayerOrder::new(g.height, child),
            bits: 10 * child + tail,
            tail,
        }
    }
    // Right-only anchors all use the same unmodified left strip.
    // For a crossing tile, test just the cells in the known half.
    fn project(
        &self,
        r: &Restore,
        prefix: u64,
        mut accepts: impl FnMut(std::ops::Range<usize>) -> bool,
        mut take: impl FnMut(usize, u64),
    ) {
        let shift = 10 * r.old;
        let filled = r.fill(prefix) | !LEFT;
        let left = filled & LEFT;
        let right = self
            .rank
            .left_range(left >> shift)
            .is_some_and(&mut accepts);
        for &(kind, anchors) in &r.tiles {
            let t = &self.g.shapes[kind];
            // All shapes are normalized to the leftmost occupied column.
            let mut sites = t.contained(anchors & LEFT, filled);
            let mut ok = if right { anchors & !LEFT } else { 0 };
            while sites != 0 {
                let i = sites.trailing_zeros();
                sites &= sites - 1;
                let tile = t.mask << i;
                let parent = left ^ (tile & LEFT);
                if tile & !LEFT == 0 && tile & FLOOR == 0 && (tile >> 10) & parent == 0 {
                    continue;
                }
                if self
                    .rank
                    .left_range(parent >> shift)
                    .is_some_and(&mut accepts)
                {
                    ok |= 1 << i;
                }
            }
            if ok != 0 {
                take(kind, ok);
            }
        }
    }
    fn targets(&self, d: &Dag, win: usize, dst: &mut [u64]) {
        assert!(self.order.matches(d));
        for prefix in d.board_prefixes(self.bits) {
            for &r in &self.recipes {
                self.project(
                    r,
                    prefix,
                    |span| {
                        for i in span.start / win..=(span.end - 1) / win {
                            dst[i / 64] |= 1 << (i % 64);
                        }
                        false
                    },
                    |_, _| unreachable!(),
                );
            }
        }
    }
    fn visit(&self, d: &Dag, w: &Window, take: impl FnMut(u64, u8, Lock<'_>) -> bool) {
        self.visit_prefixes(d, w, d.board_prefixes(self.bits), take)
    }
    fn visit_prefixes(
        &self,
        d: &Dag,
        w: &Window,
        prefixes: impl Iterator<Item = u64>,
        mut take: impl FnMut(u64, u8, Lock<'_>) -> bool,
    ) {
        assert!(self.order.matches(d));
        let mut masks: Vec<_> = self.recipes.iter().map(|_| Vec::new()).collect();
        let mut active = Vec::new();
        let mut batch = sets::Batch::default();
        for prefix in prefixes {
            active.clear();
            for (j, &r) in self.recipes.iter().enumerate() {
                let tiles = &mut masks[j];
                tiles.clear();
                self.project(
                    r,
                    prefix,
                    |s| s.start < w.end && s.end > w.first,
                    |kind, sites| tiles.push((kind, sites)),
                );
                if !tiles.is_empty() {
                    active.push(j);
                }
            }
            if active.is_empty() {
                continue;
            }
            let key = self.order.word(prefix) >> self.tail;
            if self.sets {
                debug_assert_eq!(self.recipes.len(), 1);
                batch.expand(
                    self,
                    prefix,
                    d.boards_with_prefix(key, self.bits),
                    w,
                    &mut masks[0],
                    &mut take,
                );
                continue;
            }
            for b in d.boards_with_prefix(key, self.bits) {
                for &j in &active {
                    if self.g.undo_tiles(b, self.recipes[j], &masks[j], &mut take) {
                        break;
                    }
                }
            }
        }
    }
}

// One bit per (input shard, destination window). No per-vertex routing
// array, and no sidecar file to become stale on restart.
struct Routed<'a> {
    child: Cell,
    route: Route<'a>,
    rows: String,
    lines: Vec<usize>,
    stride: usize,
    reach: Vec<u64>,
}
impl<'a> Routed<'a> {
    fn new(job: &'a Job, id: Cell, child: Cell) -> Self {
        let mut route = Route::new(&job.g, job.space(id), id.c, child.c);
        route.sets = id.c == child.c && job.plan.has(Plan::SMART);
        let rows = job.index(child);
        let lines: Vec<usize> = rows.match_indices('\n').map(|(i, _)| i + 1).collect();
        let stride = route.rank.len().div_ceil(job.window).div_ceil(64);
        let mut result = Self {
            child,
            route,
            rows,
            lines,
            stride,
            reach: vec![],
        };
        let count = result.lines.len() - 1;
        let mut reach = vec![0; stride * count];
        std::thread::scope(|scope| {
            for (i, block) in reach
                .chunks_mut(count.div_ceil(job.workers).max(1) * stride)
                .enumerate()
            {
                let start = i * count.div_ceil(job.workers);
                let plan = &result;
                scope.spawn(move || {
                    for (j, slot) in block.chunks_mut(stride).enumerate() {
                        let d = job.checked(child, plan.line(start + j));
                        plan.route.targets(&d, job.window, slot);
                    }
                });
            }
        });
        result.reach = reach;
        result
    }
    fn line(&self, i: usize) -> &str {
        &self.rows[self.lines[i]..self.lines[i + 1] - 1]
    }
    fn visit(&self, job: &Job, w: &Window, take: &(impl Fn(u64, u8, Lock<'_>) -> bool + Sync)) {
        let target = w.first / job.window;
        let next = AtomicUsize::new(0);
        let count = self.lines.len() - 1;
        // A small number of large files leaves most workers waiting on
        // the biggest subtree. Split those files on exact strip boundaries.
        if job.plan.has(Plan::PARALLEL) && count < job.workers {
            for i in 0..count {
                if self.reach[i * self.stride + target / 64] & (1 << (target % 64)) == 0 {
                    continue;
                }
                let d = job.checked(self.child, self.line(i));
                if d.fields() < 8192 {
                    self.route.visit(&d, w, take);
                    continue;
                }
                let parts = Mutex::new(d.board_prefixes(self.route.bits));
                std::thread::scope(|scope| {
                    for _ in 0..job.workers {
                        scope.spawn(|| {
                            let prefixes = std::iter::from_fn(|| parts.lock().unwrap().next());
                            self.route.visit_prefixes(&d, w, prefixes, take)
                        });
                    }
                });
            }
            return;
        }
        std::thread::scope(|scope| {
            for _ in 0..job.workers.min(count) {
                scope.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= count {
                        break;
                    }
                    if self.reach[i * self.stride + target / 64] & (1 << (target % 64)) == 0 {
                        continue;
                    }
                    let d = job.checked(self.child, self.line(i));
                    self.route.visit(&d, w, take);
                });
            }
        });
    }
}

struct Job {
    g: Graph,
    domain: Domain,
    choices: Choices,
    workers: usize,
    out: PathBuf,
    window: usize,
    clock: Instant,
    plan: Plan,
    link_visits: AtomicU64,
    parent_visits: AtomicU64,
    parent_bytes: AtomicU64,
    read_bytes: AtomicU64,
}
impl Job {
    fn new(height: u8, workers: usize, out: PathBuf, window: usize) -> Self {
        Self::planned(height, workers, out, window, Plan::default())
    }
    fn planned(height: u8, workers: usize, out: PathBuf, window: usize, plan: Plan) -> Self {
        assert!(
            matches!(height, 4 | 6)
                && workers > 0
                && window > 0
                && window <= WINDOW
                && window.is_multiple_of(64)
                && (!plan.has(Plan::JOIN) || window.is_power_of_two())
        );
        let clock = Instant::now();
        let g = Graph::new(height, true);
        let domain = if plan.has(Plan::SMART) {
            Domain::adaptive(&g, workers)
        } else {
            match (plan.has(Plan::CONTACT), plan.has(Plan::HISTORY)) {
                (false, false) => Domain::new(&g, workers),
                (true, true) => Domain::filtered(&g, workers),
                (contact, history) => Domain::select(&g, workers, contact, history),
            }
        };
        let choices = Choices::new(&g);
        let version = if plan.0 == 0 {
            "v1".to_owned()
        } else {
            format!("v2-p{}", plan.0)
        };
        let out = out.join(format!("h{height}-jstris-i2-cut-{version}-w{window}"));
        fs::create_dir_all(&out).unwrap();
        eprintln!(
            "READY h={height} workers={workers} ms={}",
            clock.elapsed().as_millis()
        );
        Self {
            g,
            domain,
            choices,
            workers,
            out,
            window,
            clock,
            plan,
            link_visits: AtomicU64::new(0),
            parent_visits: AtomicU64::new(0),
            parent_bytes: AtomicU64::new(0),
            read_bytes: AtomicU64::new(0),
        }
    }
    fn space(&self, id: Cell) -> Space<'_> {
        self.domain.space(id.k, id.c)
    }
    fn root(&self, id: Cell) -> PathBuf {
        self.out.join(id.key())
    }
    fn done(&self, id: Cell) -> bool {
        self.root(id).join("index.tsv").is_file()
    }
    fn range(&self, id: Cell) -> impl Iterator<Item = (usize, usize)> {
        let count = self.space(id).len();
        let w = self.window;
        (0..count).step_by(w).map(move |a| (a, count.min(a + w)))
    }
    fn checked(&self, id: Cell, line: &str) -> Dag {
        self.read_shard(id, line, false)
    }
    fn parent_shard(&self, id: Cell, line: &str) -> Dag {
        let d = self.read_shard(id, line, true);
        self.parent_visits.fetch_add(d.fields(), Ordering::Relaxed);
        d
    }
    fn read_shard(&self, id: Cell, line: &str, parent: bool) -> Dag {
        let mut fields = line.split('\t');
        let file = fields.next().unwrap();
        assert!(!file.contains('/') && !file.contains('\\') && file.ends_with(".dag"));
        let n = fields.next().unwrap().parse::<u64>().unwrap();
        let data = fs::read(self.root(id).join(file)).unwrap();
        self.read_bytes
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        if parent {
            self.parent_bytes
                .fetch_add(data.len() as u64, Ordering::Relaxed);
        }
        assert_eq!(
            Some(digest(&data).as_str()),
            fields.next(),
            "corrupt shard {file}"
        );
        let d = Dag::decode(&data);
        assert_eq!(
            (d.height(), d.first_pc(), d.plies(), d.kind(), d.fields()),
            (self.g.height, true, 1 << id.k, id.kind, n)
        );
        d
    }
    fn index(&self, id: Cell) -> String {
        let body = fs::read_to_string(self.root(id).join("index.tsv")).unwrap();
        let (signature, rows) = body.split_once('\n').unwrap();
        assert_eq!(
            signature,
            format!("{} {}", id.key(), digest(rows.as_bytes()))
        );
        assert!(rows.is_empty() || rows.ends_with('\n'));
        body
    }
    fn scan(&self, id: Cell, f: impl FnMut(Dag)) {
        self.scan_range(id, 0, usize::MAX, f)
    }
    fn shard_bounds(&self, id: Cell, line: &str) -> (usize, usize) {
        let mut fields = line.rsplit('\t');
        let end = fields.next().unwrap().parse::<usize>().unwrap();
        let start = fields.next().unwrap().parse::<usize>().unwrap();
        assert!(start < end && end <= self.space(id).len());
        (start, end)
    }
    fn scan_range(&self, id: Cell, lo: usize, hi: usize, mut f: impl FnMut(Dag)) {
        for line in self.index(id).lines().skip(1) {
            let (start, end) = self.shard_bounds(id, line);
            if start < hi && lo < end {
                f(self.checked(id, line))
            }
        }
    }
    fn commit(&self, id: Cell) {
        let mut body = String::new();
        let mut count = 0u64;
        for (first, end) in self.range(id) {
            let file = self.root(id).join(format!("{first}-{end}.ok"));
            let data = fs::read_to_string(file).unwrap();
            let (sig, rows) = data.split_once('\n').unwrap();
            assert_eq!(
                sig,
                format!("{} {first} {end} {}", id.key(), digest(rows.as_bytes()))
            );
            for line in rows.lines() {
                count += self.checked(id, line).fields();
            }
            body.push_str(rows);
        }
        let index = format!("{} {}\n{body}", id.key(), digest(body.as_bytes()));
        publish(&self.root(id).join("index.tsv"), index.as_bytes());
        eprintln!(
            "SEALED {} n={count} files={} elapsed_ms={}",
            id.key(),
            body.lines().count(),
            self.clock.elapsed().as_millis()
        );
    }
    fn store(&self, id: Cell, w: &Window) {
        self.store_slice(id, w, w.first, w.end);
    }
    fn store_slice(&self, id: Cell, w: &Window, first: usize, end: usize) {
        assert!(w.first <= first && first < end && end <= w.end);
        assert!(first.is_multiple_of(64));
        let dir = self.root(id);
        let rank = self.space(id);
        let order = LayerOrder::new(self.g.height, id.c);
        let next = AtomicUsize::new(first);
        let logs = Mutex::new(Vec::new());
        // Bound simultaneous sort and encoder buffers even if many hardware
        // threads are present. The inverse projection is evaluated only for
        // set bits. Splits never change the physical representation.
        let workers = self.workers.min(4).min((end - first).div_ceil(BLOCK));
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    let mut support = SupportTable::new();
                    let mut read = rank.reader();
                    let mut words = Vec::new();
                    loop {
                        let from = next.fetch_add(BLOCK, Ordering::Relaxed);
                        if from >= end {
                            break;
                        }
                        let to = (from + BLOCK).min(end);
                        let mut part = 0;
                        let mut emit = |v: &mut Vec<u64>| {
                            if v.is_empty() {
                                return;
                            }
                            v.sort_unstable();
                            let name = format!("{from:015}-{part:04}.dag");
                            let data = order.encode_sorted(id.k, true, id.kind, v.iter().copied());
                            let dag = Dag::decode(&data);
                            assert!(order.matches(&dag) && dag.words().eq(v.iter().copied()));
                            publish(&dir.join(&name), &data);
                            logs.lock().unwrap().push(format!(
                                "{name}\t{}\t{}\t{from}\t{to}\n",
                                v.len(),
                                digest(&data)
                            ));
                            part += 1;
                            v.clear();
                        };
                        for j in (from - w.first) / 64..(to - w.first).div_ceil(64) {
                            let mut x = w.bits[j].load(Ordering::Relaxed);
                            while x != 0 {
                                let pos = w.first + 64 * j + x.trailing_zeros() as usize;
                                x &= x - 1;
                                let active = if !self.plan.has(Plan::PARALLEL) {
                                    rank.board(pos)
                                } else {
                                    read(pos)
                                };
                                let b = (active << (10 * id.c)) | low(id.c as u8);
                                if id.c == 0 && !self.supported(&mut support, b) {
                                    continue;
                                }
                                words.push(order.word(b));
                                if words.len() == CHUNK {
                                    emit(&mut words);
                                }
                            }
                        }
                        emit(&mut words);
                    }
                });
            }
        });
        let mut entries = logs.into_inner().unwrap();
        entries.sort_unstable();
        let body = entries.concat();
        let marker = format!(
            "{} {} {} {}\n{body}",
            id.key(),
            first,
            end,
            digest(body.as_bytes())
        );
        publish(&dir.join(format!("{first}-{end}.ok")), marker.as_bytes());
    }
    fn work<T: Send>(
        &self,
        d: &Dag,
        init: impl Fn() -> T + Sync,
        mut_worker: impl Fn(&mut T, u64) + Sync,
    ) {
        if self.plan.has(Plan::PARALLEL) && d.fields() > 8192 {
            return self.parallel_walk(d, init, mut_worker);
        }
        let src = Mutex::new(d.boards());
        std::thread::scope(|scope| {
            for _ in 0..self.workers.min((d.fields() as usize).div_ceil(32)) {
                scope.spawn(|| {
                    let mut state = init();
                    let mut buf = Vec::with_capacity(128);
                    loop {
                        buf.clear();
                        buf.extend(src.lock().unwrap().by_ref().take(128));
                        if buf.is_empty() {
                            break;
                        }
                        for &b in &buf {
                            mut_worker(&mut state, b);
                        }
                    }
                });
            }
        });
    }
    fn compute(&self, id: Cell, mut action: impl FnMut(&Window)) {
        if self.done(id) {
            return;
        }
        let root = self.root(id);
        fs::create_dir_all(&root).unwrap();
        for (first, end) in self.range(id) {
            if root.join(format!("{first}-{end}.ok")).exists() {
                continue;
            }
            let start = Instant::now();
            let w = Window::new(first, end);
            eprintln!(
                "BEGIN {} [{first},{end}) total={}",
                id.key(),
                self.space(id).len()
            );
            action(&w);
            let search = start.elapsed();
            self.store(id, &w);
            eprintln!(
                "WINDOW {} [{first},{end}) physical={} search_ms={} total_ms={}",
                id.key(),
                w.pop(),
                search.as_millis(),
                start.elapsed().as_millis()
            );
        }
        self.commit(id);
    }
    fn import(&self, base: &Path) {
        // Reuse only pinned, previously certified live proofs for the same
        // movement profile. An unqualified snapshot is never an input.
        let path = base.join("live-ends.dag");
        if self.g.height != 6 || !path.exists() {
            return;
        }
        let data = fs::read(path).unwrap();
        assert_eq!(digest(&data), ENDPOINTS);
        let dag = Dag::decode(&data);
        assert!(dag.height() == 6 && dag.first_pc() && dag.kind() == LIVE);
        let mut seeds = vec![(vec![0, 1, 2, 13, 14, 15], None, dag)];
        for (name, k, c, hash) in [
            ("k12-c0", 12, 0, ZERO_TWELVE),
            (
                "k11-c4",
                11,
                4,
                "d45bf084a98a5fb3da00b5c38b895dc832c3d5d16357cf8d62322c051805aba7",
            ),
            (
                "k12-c4",
                12,
                4,
                "03b376fb43e0be74d647cc3f9b4b73b674082645a0fbb75be12deb70cc8349a4",
            ),
        ] {
            if self.done(Cell::live(k, c)) {
                continue;
            }
            let path = base.join(format!("complete/{name}.dag"));
            if !path.exists() {
                continue;
            }
            let data = fs::read(path).unwrap();
            assert_eq!(digest(&data), hash);
            seeds.push((vec![k], Some(c), Dag::decode(&data)));
        }
        for (plies, scope, d) in seeds {
            for k in plies {
                assert!(d.is_complete(k) && d.first_pc() && d.height() == 6);
                for c in 0..=k * 4 / 10 {
                    if scope.is_some_and(|q| q != c) {
                        continue;
                    }
                    let id = Cell::live(k, c);
                    let rank = self.space(id);
                    self.compute(id, |w| {
                        self.work(
                            &d,
                            || (),
                            |_, b| {
                                if b.count_ones() as usize == k * 4 && cleared(b) as usize == c {
                                    let i = rank
                                        .index(b >> (10 * c))
                                        .expect("certified field failed strip test");
                                    if w.slot(i).is_some() {
                                        w.mark(i);
                                    }
                                }
                            },
                        );
                    });
                }
            }
        }
    }
    // Lower bound from a certified positive subset, upper bound from
    // all legal edges from the certified prior ply. Equality closes a
    // slice without assuming a negative answer from a snapshot.
    fn close_first_clear(&self, base: &Path) {
        let id = Cell::live(3, 1);
        let prev = Cell::live(2, 0);
        let path = base.join("snapshot/k03-c1.dag");
        if self.g.height != 6 || self.done(id) || !self.done(prev) || !path.exists() {
            return;
        }
        let data = fs::read(path).unwrap();
        assert_eq!(
            digest(&data),
            "ab1deefbeecb1e02928ae2716924eb3fc28a018710fce404c026104f084bff37"
        );
        let witnesses = Dag::decode(&data);
        let rank = self.space(id);
        let possible = Window::new(0, rank.len());
        self.scan(prev, |d| {
            self.work(&d, Vec::new, |out, b| {
                out.clear();
                for p in 0..7 {
                    self.g.children(b, p, out);
                }
                for &child in out.iter().filter(|&&v| cleared(v) == 1) {
                    if let Some(i) = rank.index(child >> 10) {
                        possible.mark(i);
                    }
                }
            });
        });
        let certified = witnesses.boards().all(|b| {
            cleared(b) == 1
                && b.count_ones() == 12
                && rank.index(b >> 10).is_some_and(|i| possible.has(i))
        });
        if certified && possible.pop() as u64 == witnesses.fields() {
            self.compute(id, |w| {
                for b in witnesses.boards() {
                    let i = rank.index(b >> 10).unwrap();
                    if w.slot(i).is_some() {
                        w.mark(i);
                    }
                }
            });
        }
    }
    fn source(&self, k: usize, c: usize) -> Cell {
        let live = Cell::live(k, c);
        if self.done(live) {
            live
        } else {
            Cell::back(k, c)
        }
    }
    fn back(&self, k: usize, c: usize) {
        let id = self.source(k, c);
        if self.done(id) {
            return;
        }
        if !self.fused_back(id) {
            self.preimages(id, |search| self.compute(id, search));
        }
    }
    #[inline]
    fn reverse_mark(&self, c: usize, rank: &Space<'_>, w: &Window, p: u64, lock: Lock<'_>) -> bool {
        if (c == 0 && projection::isolated(p)) || (c != 0 && !compact_rows(p)) {
            return false;
        }
        let index = if c == 1 && self.plan.has(Plan::HISTORY) {
            rank.first_clear_index(p >> 10)
        } else {
            rank.index(p >> (10 * c))
        };
        let Some(i) = index else {
            return false;
        };
        let Some((word, mask)) = w.slot(i) else {
            return false;
        };
        if word.load(Ordering::Relaxed) & mask == 0 && lock.reachable(&self.g, p) {
            word.fetch_or(mask, Ordering::Relaxed);
        }
        false
    }
    fn preimages(&self, id: Cell, run: impl FnOnce(&dyn Fn(&Window))) {
        let (k, c) = (id.k, id.c);
        let rank = self.space(id);
        let next = k + 1;
        let children = || (c..=(c + 4).min(4 * next / 10)).map(|j| self.source(next, j));
        let routes = if rank.len() > self.window
            && 4 * k != 10 * c
            && 4 * k != 10 * self.g.height as usize
        {
            children()
                .map(|child| Routed::new(self, id, child))
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        run(&|w| {
            if 4 * k == 10 * c {
                // At nonzero k this is a terminal. A first PC at any such
                // height has a straight-drop O bridge witness.
                w.mark(rank.index(0).unwrap());
                return;
            }
            if 4 * k == 10 * self.g.height as usize {
                return;
            }
            let take = |p: u64, _: u8, lock: Lock<'_>| self.reverse_mark(c, &rank, w, p, lock);
            if routes.is_empty() {
                for child in children() {
                    self.scan(child, |d| {
                        self.work(
                            &d,
                            || (),
                            |_, b| {
                                self.g.predecessors_for(b, |old| old as usize == c, take);
                            },
                        );
                    });
                }
            } else {
                for route in &routes {
                    route.visit(self, w, &take);
                }
            }
        });
    }
    fn link(&self, k: usize, c: usize) {
        let id = Cell::live(k, c);
        if self.done(id) {
            return;
        }
        assert!(c > 0 && k > 0 && k * 4 > 10 * c);
        let rank = self.space(id);
        if self.plan.has(Plan::JOIN) {
            let limit = if self.plan.has(Plan::PAGED) {
                1 << 19
            } else {
                self.window
            };
            self.join_parents(id, limit);
            return;
        }
        // A bounded join over positive-clear parent windows. A failed
        // window says nothing about the other windows. All are unioned.
        self.compute(id, |w| {
            let candidates = Cell::back(k, c);
            let mut include_zero = c <= 4;
            for old in (c.saturating_sub(4).max(1)..=c.min((k - 1) * 4 / 10)).rev() {
                let prev = Cell::live(k - 1, old);
                let parents = self.space(prev);
                for (lo, hi) in self.range(prev) {
                    let bits = Window::new(lo, hi);
                    self.scan_range(prev, lo, hi, |d| {
                        self.parent_visits.fetch_add(d.fields(), Ordering::Relaxed);
                        self.work(
                            &d,
                            || (),
                            |_, p| {
                                let i = parents.index(p >> (10 * old)).unwrap();
                                if bits.slot(i).is_some() {
                                    bits.mark(i)
                                }
                            },
                        );
                    });
                    self.scan_range(candidates, w.first, w.end, |d| {
                        self.link_visits.fetch_add(d.fields(), Ordering::Relaxed);
                        self.work(&d, SupportTable::new, |memo, b| {
                            let i = rank.index(b >> (10 * c)).unwrap();
                            if w.slot(i).is_none() || w.has(i) {
                                return;
                            }
                            let exists = self.g.predecessors_for(
                                b,
                                |n| n as usize == old,
                                |p, _, lock| {
                                    parents
                                        .index(p >> (10 * old))
                                        .is_some_and(|id| bits.has(id))
                                        && lock.reachable(&self.g, p)
                                },
                            );
                            if exists || (include_zero && self.zero_parent(b, memo)) {
                                w.mark(i);
                            }
                        });
                    });
                    include_zero = false;
                }
            }
            if include_zero {
                self.scan_range(candidates, w.first, w.end, |d| {
                    self.link_visits.fetch_add(d.fields(), Ordering::Relaxed);
                    self.work(&d, SupportTable::new, |memo, b| {
                        let i = rank.index(b >> (10 * c)).unwrap();
                        if w.slot(i).is_some() && self.zero_parent(b, memo) {
                            w.mark(i);
                        }
                    });
                });
            }
        });
    }
    fn supported(&self, memo: &mut SupportTable, b: u64) -> bool {
        if self.plan.has(Plan::CUT) {
            memo.solve_cut(&self.choices, b)
        } else {
            memo.solve(&self.choices, b, b)
        }
    }
    fn zero_parent(&self, b: u64, memo: &mut SupportTable) -> bool {
        self.g.predecessors_for(
            b,
            |n| n == 0,
            |p, _, lock| {
                !projection::isolated(p) && lock.reachable(&self.g, p) && self.supported(memo, p)
            },
        )
    }
    fn run(&self) {
        let top = self.g.height as usize * 10 / 4;
        // Cleared rows never decrease. All suffixes above the first clear
        // can be generated and linked before the larger zero-clear planes.
        for c in (1..=self.g.height as usize).rev() {
            for k in ((10 * c).div_ceil(4)..=top).rev() {
                self.back(k, c);
            }
        }
        for k in 1..=top {
            for c in 1..=4 * k / 10 {
                self.link(k, c);
            }
        }
        for k in (0..=top).rev() {
            self.back(k, 0);
        }
        let mut n = 0;
        let mut total = 0;
        let mut result = String::from("ply,cleared,live\n");
        for k in 0..=top {
            for c in 0..=4 * k / 10 {
                let mut count = 0;
                self.scan(Cell::live(k, c), |d| count += d.fields());
                result.push_str(&format!("{k},{c},{count}\n"));
                total += count;
                n += 1;
            }
        }
        publish(&self.out.join("live.csv"), result.as_bytes());
        eprintln!(
            "COMPLETE partitions={n} vertices={total} elapsed_ms={}",
            self.clock.elapsed().as_millis()
        );
    }
}
#[test]
#[ignore = "supervised Hydra production. Run first at height four against the exact control"]
fn hydra_generate_stream() {
    let (workers, base) = membership::config();
    let h = std::env::var("CLEARRA_STREAM_HEIGHT")
        .unwrap()
        .parse::<u8>()
        .unwrap();
    let plan = std::env::var("CLEARRA_HYDRA_PLAN")
        .map(|v| Plan::read(&v))
        .unwrap_or_default();
    let job = Job::planned(
        h,
        workers,
        base.join("stream"),
        if h == 4 { 1 << 25 } else { WINDOW },
        plan,
    );
    // The released proof bundle uses a different column order for
    // k11-c4 from the scratch encoder. Its byte digest is authoritative.
    job.import(&base.join("delivery"));
    job.close_first_clear(&base.join("delivery"));
    if h == 6 && plan.has(Plan::SMART) {
        // R at the top is sufficient for the no-clear predecessor proof.
        // Do not spend the first long run waiting on low-ply c=1 windows
        // before publishing independently verifiable terminal scopes.
        for k in (12..=15).rev() {
            for c in (0..=4 * k / 10).rev() {
                job.back(k, c);
            }
        }
        for (k, c) in [(11, 4), (10, 4), (5, 2), (0, 0)] {
            job.back(k, c);
        }
        if !job.done(Cell::live(14, 2)) || !job.done(Cell::live(1, 0)) {
            job.seed_verified();
        }
        job.export_ready(&job.out.join("bundle"));
        if std::env::var_os("CLEARRA_HYDRA_SEEDS_ONLY").is_some() {
            return;
        }
    }
    job.run();
    if h == 6 && plan.has(Plan::SMART) {
        assert!(job.export_ready(&job.out.join("bundle")));
    }
    if h == 4 {
        check_four(&job, &base);
    }
}

struct Disposable(PathBuf);
impl Drop for Disposable {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("temporary graph cleanup: {e}");
        }
    }
}
// One fresh scratch tree per manager lease, even on repeated runs.
fn disposable(base: &Path) -> Disposable {
    let lease = std::env::var("CLEARRA_RUNTIME_RUN_ID").unwrap();
    assert!(!lease.is_empty() && lease.bytes().all(|x| x.is_ascii_digit() || x == b'-'));
    let dir = base.join(format!("comparison-{lease}"));
    fs::create_dir_all(base).unwrap();
    fs::create_dir(&dir).unwrap();
    Disposable(dir)
}

// Compare from empty, isolated directories; verification runs after both clocks.
#[test]
#[ignore = "supervised disposable end-to-end four-row A/B"]
fn hydra_compare_plans() {
    let (workers, base) = membership::config();
    let guard = disposable(&base);
    let dir = &guard.0;
    let plans = std::env::var("CLEARRA_HYDRA_COMPARE").unwrap_or_else(|_| "baseline,all".into());
    let window = std::env::var("CLEARRA_HYDRA_WINDOW").map_or(1 << 25, |x| x.parse().unwrap());
    let mut jobs = Vec::new();
    for (n, name) in plans.split(',').enumerate() {
        let job = Job::planned(
            4,
            workers,
            dir.join(n.to_string()),
            window,
            Plan::read(name),
        );
        let ready = job.clock.elapsed();
        job.run();
        let elapsed = job.clock.elapsed();
        let mut ranks = [0u64; 2];
        let mut provisional = 0;
        for k in 0..=10 {
            for c in 0..=4 * k / 10 {
                if let Some(sum) = ranks.get_mut(c) {
                    *sum += job.domain.space(k, c).len() as u64;
                }
                if Cell::back(k, c).kind == PROVISIONAL_SUFFIX {
                    for line in job.index(Cell::back(k, c)).lines().skip(1) {
                        provisional += line.split('\t').nth(1).unwrap().parse::<u64>().unwrap();
                    }
                }
            }
        }
        eprintln!("RESULT plan={name} workers={workers} window={window} ready_ms={} total_ms={} ranks={ranks:?} provisional={provisional} child_reads={} parent_reads={} dag_read_bytes={}",
            ready.as_millis(),elapsed.as_millis(),job.link_visits.load(Ordering::Relaxed),job.parent_visits.load(Ordering::Relaxed),job.read_bytes.load(Ordering::Relaxed));
        jobs.push(job);
    }
    if std::env::var_os("CLEARRA_HYDRA_EDGES").is_some() {
        assert_eq!(jobs.len(), 2);
        compare::compare_four(&jobs[0], &jobs[1]);
    } else {
        for j in &jobs {
            compare::verify_four(j)
        }
    }
}

fn check_four(job: &Job, base: &Path) {
    let bytes = fs::read(base.join("first4.dag")).unwrap();
    assert_eq!(
        digest(&bytes),
        "fd73c4088b8a51742bd1a1653336bec994a504bd673be921a86068785bf512fd"
    );
    let mut control = Dag::decode(&bytes);
    control.accelerate();
    let mut total = 0;
    for k in 0..=10 {
        let mut layer = Vec::new();
        for c in 0..=4 * k / 10 {
            job.scan(Cell::live(k, c), |d| layer.extend(d.boards()));
        }
        layer.sort_unstable();
        assert!(layer.windows(2).all(|a| a[0] < a[1]));
        assert!(layer.iter().all(|&b| control.contains(b)));
        total += layer.len() as u64;
    }
    assert_eq!(total, control.fields());
    eprintln!("QUALIFIED {total} distinct fields match the independent four-row reference");
}

// Force different cuts for the full four-line reference. For production
// data, reconstruct one already sealed reverse window without touching
// its files. Check a bijection, not a count or a hash sample.
#[test]
#[ignore = "supervised fresh four-line and production-window equality check"]
fn hydra_verify_routed_windows() {
    let (workers, base) = membership::config();
    {
        let control = Job::new(4, workers, base.join("stream"), 1 << 23);
        control.run();
        check_four(&control, &base);
    }
    let job = Job::new(6, workers, base.join("stream"), WINDOW);
    let id = Cell::back(10, 1);
    let (first, end) = job.range(id).next().unwrap();
    let data = fs::read_to_string(job.root(id).join(format!("{first}-{end}.ok"))).unwrap();
    let (sig, rows) = data.split_once('\n').unwrap();
    assert_eq!(
        sig,
        format!("{} {first} {end} {}", id.key(), digest(rows.as_bytes()))
    );
    let start = Instant::now();
    let window = Window::new(first, end);
    job.preimages(id, |search| search(&window));
    let search = start.elapsed();
    let rank = job.space(id);
    let mut count = 0u64;
    for row in rows.lines() {
        let d = job.checked(id, row);
        count += d.fields();
        for b in d.boards() {
            assert_eq!(cleared(b) as usize, id.c);
            let (word, mask) = window.slot(rank.index(b >> (10 * id.c)).unwrap()).unwrap();
            assert_ne!(word.fetch_and(!mask, Ordering::Relaxed) & mask, 0);
        }
    }
    assert!(count > 0);
    assert_eq!(window.pop(), 0);
    eprintln!(
        "QUALIFIED {} [{first},{end}) fields={count} routed_ms={} verified_ms={}",
        id.key(),
        search.as_millis(),
        start.elapsed().as_millis()
    );
}

#[test]
fn routed_preimages_equal_the_unsplit_restore_relation() {
    let g = Graph::new(4, true);
    for domain in [Domain::new(&g, 1), Domain::filtered(&g, 1)] {
        check_routes(&g, &domain);
    }
}
fn check_routes(g: &Graph, domain: &Domain) {
    let mut comparisons = 0;
    let mut boundary = false;
    let mut crossed = false;
    let mut skipped = false;
    // Exercise non-row-aligned cuts, some splitting a single left rank.
    for (k, c, child) in [
        (3, 0, 0),
        (4, 0, 1),
        (4, 1, 1),
        (4, 1, 2),
        (7, 1, 2),
        (9, 0, 4),
        (9, 2, 4),
    ] {
        let input = domain.space(k + 1, child);
        let route = Route::new(g, domain.space(k, c), c, child);
        let n = route.rank.len();
        let step = n.div_ceil(19).div_ceil(64) * 64;
        assert!(step > 0);
        let order = &route.order;
        let mut words = (0..input.len())
            .step_by(input.len().div_ceil(151).max(1))
            .map(|i| (input.board(i) << (10 * child)) | low(child as u8))
            .filter(|&b| {
                cleared(b) as usize == child
                    && (child..4).all(|j| b & (FLOOR << (10 * j)) != FLOOR << (10 * j))
            })
            .map(|b| order.word(b))
            .collect::<Vec<_>>();
        assert!(!words.is_empty());
        words.sort_unstable();
        let d = Dag::decode(&order.encode_sorted(k + 1, true, LIVE, words));
        let mut dst = vec![0; n.div_ceil(step).div_ceil(64)];
        route.targets(&d, step, &mut dst);
        let mut expected = Vec::new();
        let mut actual = Vec::new();
        let mut key = |p: u64, l: Lock<'_>| {
            let id = route.rank.index(p >> (10 * c))?;
            let tile = l.shape.mask << l.anchor;
            let left = (p >> (10 * c)) & LEFT;
            let span = route.rank.left_range(left).unwrap();
            assert!(span.contains(&id));
            boundary |= span.start / step != (span.end - 1) / step;
            crossed |= tile & LEFT != 0 && tile & !LEFT != 0;
            Some((id, tile, l.obstructed, l.reachable(g, p)))
        };
        for b in d.boards() {
            g.predecessors_for(
                b,
                |old| old as usize == c,
                |p, _, l| {
                    expected.extend(key(p, l));
                    false
                },
            );
        }
        for (i, lo) in (0..n).step_by(step).enumerate() {
            if dst[i / 64] & (1 << (i % 64)) == 0 {
                skipped = true;
                continue;
            }
            let w = Window::new(lo, n.min(lo + step));
            route.visit(&d, &w, |p, _, l| {
                actual.extend(key(p, l).filter(|q| w.slot(q.0).is_some()));
                false
            });
        }
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual.len(), expected.len(), "k={k}, c={c}, child={child}");
        assert!(actual == expected);
        comparisons += actual.len();
    }
    assert!(
        comparisons > 100 && boundary && crossed && skipped,
        "{comparisons} {boundary} {crossed} {skipped}"
    );
}
