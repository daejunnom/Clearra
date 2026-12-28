//! Bounded independent windows of the strip product. The two scans use
//! different certificates. A candidate with a physical suffix is still
//! provisional after a clear. With no clear we can decide the prefix by
//! supported cover immediately. Conversely, checking a cleared vertex
//! never requires loading any zero-clear layer: a supported predecessor
//! and the edge to this vertex provide both certificates.
use super::super::hydra_muse::{Dag, LayerOrder, LIVE, PROVISIONAL_SUFFIX};
use super::boundary::{compact_rows, Choices, SupportTable};
use super::strips::{Domain, Space};
use super::*;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;

// Limit the active product to 2 GiB. The index is an exact mixed-radix
// rank, not a digest. Window size participates in the cache namespace.
const WINDOW: usize = 1usize << 34;
const BLOCK: usize = 1usize << 24;
const CHUNK: usize = 1usize << 22;
const ENDPOINTS: &str = "353d1cdd01900faf629a86725137e822393e61f5809efed7d8339d48fdf371e2";
const ZERO_TWELVE: &str = "6c2a41fc69bd681299f056f45c614346517cfb1578433ebb8f6614a03e7ca4c3";
#[derive(Clone, Copy)]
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
            if self.kind == LIVE { "live" } else { "back" },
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

struct Job {
    g: Graph,
    domain: Domain,
    choices: Choices,
    workers: usize,
    out: PathBuf,
    window: usize,
    clock: Instant,
}
impl Job {
    fn new(height: u8, workers: usize, out: PathBuf, window: usize) -> Self {
        assert!(
            matches!(height, 4 | 6)
                && workers > 0
                && window > 0
                && window <= WINDOW
                && window.is_multiple_of(64)
        );
        let clock = Instant::now();
        let g = Graph::new(height, true);
        let domain = Domain::new(&g, workers);
        let choices = Choices::new(&g);
        let out = out.join(format!("h{height}-jstris-i2-cut-v1-w{window}"));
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
        let mut fields = line.split('\t');
        let file = fields.next().unwrap();
        assert!(!file.contains('/') && !file.contains('\\') && file.ends_with(".dag"));
        let n = fields.next().unwrap().parse::<u64>().unwrap();
        let data = fs::read(self.root(id).join(file)).unwrap();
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
    fn scan(&self, id: Cell, mut f: impl FnMut(Dag)) {
        let body = fs::read_to_string(self.root(id).join("index.tsv")).unwrap();
        let (signature, rows) = body.split_once('\n').unwrap();
        assert_eq!(
            signature,
            format!("{} {}", id.key(), digest(rows.as_bytes()))
        );
        for line in rows.lines() {
            f(self.checked(id, line))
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
        let dir = self.root(id);
        let rank = self.space(id);
        let order = LayerOrder::new(self.g.height, id.c);
        let next = AtomicUsize::new(w.first);
        let logs = Mutex::new(Vec::new());
        // Bound simultaneous sort and encoder buffers even if many hardware
        // threads are present. The inverse projection is evaluated only for
        // set bits. Splits never change the physical representation.
        let workers = self.workers.min(4).min((w.end - w.first).div_ceil(BLOCK));
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    let mut support = SupportTable::new();
                    let mut words = Vec::new();
                    loop {
                        let from = next.fetch_add(BLOCK, Ordering::Relaxed);
                        if from >= w.end {
                            break;
                        }
                        let to = (from + BLOCK).min(w.end);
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
                                let b = (rank.board(pos) << (10 * id.c)) | low(id.c as u8);
                                if id.c == 0 && !support.solve(&self.choices, b, b) {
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
            w.first,
            w.end,
            digest(body.as_bytes())
        );
        publish(
            &dir.join(format!("{}-{}.ok", w.first, w.end)),
            marker.as_bytes(),
        );
    }
    fn work<T: Send>(
        &self,
        d: &Dag,
        init: impl Fn() -> T + Sync,
        mut_worker: impl Fn(&mut T, u64) + Sync,
    ) {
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
    fn compute(&self, id: Cell, action: impl Fn(&Window)) {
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
        let rank = self.space(id);
        self.compute(id, |w| {
            if 4 * k == 10 * c {
                // At nonzero k this is a terminal. A first PC at any such
                // height has a straight-drop O bridge witness.
                w.mark(rank.index(0).unwrap());
                return;
            }
            if 4 * k == 10 * self.g.height as usize {
                return;
            }
            let next = k + 1;
            for j in c..=(c + 4).min(4 * next / 10) {
                let child = self.source(next, j);
                self.scan(child, |d| {
                    self.work(
                        &d,
                        || (),
                        |_, b| {
                            self.g.predecessors_for(
                                b,
                                |old| old as usize == c,
                                |p, _, lock| {
                                    if (c == 0 && projection::isolated(p))
                                        || (c != 0 && !compact_rows(p))
                                    {
                                        return false;
                                    }
                                    let Some(i) = rank.index(p >> (10 * c)) else {
                                        return false;
                                    };
                                    let Some((word, mask)) = w.slot(i) else {
                                        return false;
                                    };
                                    if word.load(Ordering::Relaxed) & mask == 0
                                        && lock.reachable(&self.g, p)
                                    {
                                        word.fetch_or(mask, Ordering::Relaxed);
                                    }
                                    false
                                },
                            );
                        },
                    );
                });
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
                    self.scan(prev, |d| {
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
                    self.scan(candidates, |d| {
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
                self.scan(candidates, |d| {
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
    fn zero_parent(&self, b: u64, memo: &mut SupportTable) -> bool {
        self.g.predecessors_for(
            b,
            |n| n == 0,
            |p, _, lock| {
                !projection::isolated(p)
                    && lock.reachable(&self.g, p)
                    && memo.solve(&self.choices, p, p)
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
    let job = Job::new(
        h,
        workers,
        base.join("stream"),
        if h == 4 { 1 << 25 } else { WINDOW },
    );
    // The released proof bundle uses a different column order for
    // k11-c4 from the scratch encoder. Its byte digest is authoritative.
    job.import(&base.join("delivery"));
    job.close_first_clear(&base.join("delivery"));
    job.run();
    if h == 4 {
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
}
