//! Exact rank in the product of two relaxed five-column languages.
//!
//! Keep four columns as a table index. Each bit of a 64-bit word
//! represents one choice for the remaining column next to the cut.
//! A move changes the whole family by masking and shifting once.
use super::{low, Graph, FLOOR};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

const COLUMN: u64 = ((1 << 60) - 1) / FLOOR;

#[inline(always)]
fn inner(x: u64) -> usize {
    let x = x & (15 * COLUMN);
    let pairs = (x | (x >> 6)) & (255 | (255 << 20) | (255 << 40));
    ((pairs & 255) | ((pairs >> 12) & 0xff00) | ((pairs >> 24) & 0xff0000)) as usize
}
#[inline(always)]
fn edge(x: u64) -> usize {
    // Cell 10i lands at 10i+9(5-i)=45+i. No other product term
    // intersects those six bits.
    (((x & COLUMN).wrapping_mul(((1u64 << 54) - 1) / 511) >> 45) & 63) as usize
}
#[inline(always)]
fn dense(x: u64) -> usize {
    let x = x & (31 * (((1u64 << 40) - 1) / FLOOR));
    let y = (x | (x >> 5)) & ((1023 << 20) | 1023);
    ((y | (y >> 10)) & 0xfffff) as usize
}
fn reflect(mut x: usize) -> usize {
    x = ((x & 0x555555) << 1) | ((x >> 1) & 0x555555);
    ((x & 0x333333) << 2) | ((x >> 2) & 0x333333)
}
fn unpack(x: usize, y: usize, right: bool) -> u64 {
    let x = if right { reflect(x) } else { x };
    let mut word = 0;
    for i in 0..6 {
        let row = (x >> (4 * i)) & 15;
        let bit = (y >> i) & 1;
        let cells = if right {
            row << 6 | bit << 5
        } else {
            row | bit << 4
        };
        word |= (cells as u64) << (10 * i);
    }
    word
}
const fn weight_masks() -> [u64; 7] {
    let mut values = [0; 7];
    let mut i = 0u32;
    while i < 64 {
        values[i.count_ones() as usize] |= 1 << i;
        i += 1;
    }
    values
}
const WEIGHT: [u64; 7] = weight_masks();
fn disjoint(y: usize) -> u64 {
    let mut bits = 0;
    for i in 0..64 {
        if i & y == 0 {
            bits |= 1 << i;
        }
    }
    bits
}
#[derive(Clone, Copy)]
struct Arc {
    body: usize,
    shift: u32,
    support: usize,
    free: u64,
    supported: u64,
}
impl Arc {
    fn new(cells: u64, need: u64) -> Self {
        let shift = edge(cells >> 4);
        let free = disjoint(shift);
        Self {
            body: inner(cells),
            shift: shift as u32,
            support: inner(need),
            free,
            supported: if need == 0 {
                free
            } else {
                free & !disjoint(edge(need >> 4))
            },
        }
    }
}

// An occurrence on the opposite side can supply any missing support.
// Neither ordered kicks nor a move's identity participate here. The
// language is mirror-symmetric even with asymmetric physical kicks.
// Confirm this property directly on the actual catalog before reuse.
fn masks(g: &Graph, h: u8, physical: bool) -> Vec<(u64, u64)> {
    let mut sides = [Vec::new(), Vec::new()];
    let mut add = |t: u64| {
        if t & !low(h) != 0 {
            return;
        }
        for (side, rows) in sides.iter_mut().enumerate() {
            let v = if side == 0 {
                t & (31 * COLUMN)
            } else {
                // Normalize x=9,8,7,6,5 to x=0,1,2,3,4.
                let mut v = 0;
                for i in 0..5 {
                    v |= ((t >> (9 - i)) & COLUMN) << i;
                }
                v
            };
            if v == 0 {
                continue;
            }
            let need = if physical && v.count_ones() == 4 && v & FLOOR == 0 {
                (v >> 10) & !v
            } else {
                0
            };
            rows.push((v, need));
        }
    };
    if physical {
        for (cell, rows) in g.by_cell.iter().enumerate() {
            for &(t, _) in rows {
                if t.trailing_zeros() as usize == cell {
                    add(t);
                }
            }
        }
    } else {
        for &t in &g.projected.remaining {
            add(t);
        }
    }
    for v in &mut sides {
        v.sort_unstable();
        v.dedup();
    }
    assert_eq!(sides[0], sides[1]);
    // A horizontal I crossing at the edge can add any singleton
    // there. Therefore all supersets on this column are legal in the
    // relaxation. This also subsumes every edge-only tile.
    for y in 0..h {
        assert!(sides[0].binary_search(&(16 << (10 * y), 0)).is_ok());
    }
    std::mem::take(&mut sides[0])
}

struct State {
    prefix: AtomicU64,
    suffix: AtomicU64,
}
struct Rules {
    prefix: Vec<Arc>,
    suffix: [Vec<Arc>; 24],
    all: u64,
}
impl Rules {
    fn new(g: &Graph, h: u8) -> Self {
        let mut prefix: Vec<_> = masks(g, h, true)
            .into_iter()
            .map(|(v, s)| Arc::new(v, s))
            .filter(|a| a.body != 0)
            .collect();
        prefix.sort_unstable_by_key(|a| (a.body.count_ones(), a.shift.count_ones()));
        let mut suffix: [Vec<Arc>; 24] = std::array::from_fn(|_| vec![]);
        for (v, _) in masks(g, h, false) {
            let a = Arc::new(v, 0);
            if a.body != 0 {
                suffix[a.body.trailing_zeros() as usize].push(a);
            }
        }
        for rows in &mut suffix {
            rows.sort_unstable_by_key(|a| (a.shift.count_ones(), a.body.count_ones()));
        }
        let all = u64::MAX >> (64 - (1usize << h));
        Self {
            prefix,
            suffix,
            all,
        }
    }

    fn solve(&self, dp: &[State], x: usize) {
        // Every projected lock changes at least one inner bit, or
        // is covered by upward closure of the cut column. Inverting a
        // lock clears its body. All predecessors are numerically smaller.
        let state = &dp[x];
        let mut from = state.prefix.load(Relaxed);
        for t in &self.prefix {
            if x & t.body != t.body {
                continue;
            }
            let allowed = if x & t.support != 0 {
                t.free
            } else {
                t.supported
            };
            if allowed != 0 {
                from |= (dp[x ^ t.body].prefix.load(Relaxed) & allowed) << t.shift;
                if from == self.all {
                    break;
                }
            }
        }
        state.prefix.store(from, Relaxed);
        // Lifting all future locks across the erased rows gives a
        // disjoint cover by gapped ILC masks. Test the cover of x
        // by fixing the unique row containing its lowest inner bit.
        let mut to = 0;
        for t in &self.suffix[x.trailing_zeros() as usize] {
            if x & t.body == t.body {
                to |= (dp[x ^ t.body].suffix.load(Relaxed) & t.free) << t.shift;
                if to == self.all {
                    break;
                }
            }
        }
        state.suffix.store(to, Relaxed);
    }
    fn solve_all(&self, dp: &[State], workers: usize) {
        let n = dp.len();
        dp[0].suffix.store(self.all, Relaxed);
        if n <= 65536 || workers == 1 {
            for x in 1..n {
                self.solve(dp, x);
            }
            return;
        }
        // Group contiguous blocks by the Hamming weight of their
        // upper bits. A dependency is either earlier within a block,
        // or in a strictly lower group. Joins publish the latter.
        let width = 1usize << 12;
        let groups = n / width;
        for count in 0..=groups.ilog2() {
            let tasks: Vec<_> = (0..groups).filter(|x| x.count_ones() == count).collect();
            let next = AtomicUsize::new(0);
            std::thread::scope(|s| {
                for _ in 0..workers.min(tasks.len()) {
                    s.spawn(|| {
                        while let Some(&i) = tasks.get(next.fetch_add(1, Relaxed)) {
                            let base = i * width;
                            for x in base.max(1)..base + width {
                                self.solve(dp, x);
                            }
                        }
                    });
                }
            });
        }
    }
}

// For a row removal, retain column masks containing that row, delete
// its bit and shift the rows above it down. Independent of whether a
// completed suffix exists; deletions propagate all prefix seeds.
fn remove_masks(h: u8) -> Vec<Vec<u16>> {
    (0..h)
        .map(|y| {
            let bit = 1usize << y;
            (0..(1usize << h))
                .filter(|v| v & bit != 0)
                .map(|v| v as u16)
                .collect()
        })
        .collect()
}

struct Group {
    allowed: u64,
    offsets: [u32; 7],
}
struct Side {
    codes: [Vec<u32>; 2],
    groups: Vec<Group>,
    inverse: [Vec<u32>; 31],
    counts: [usize; 31],
}
impl Side {
    fn compile(
        g: &Graph,
        h: u8,
        seed: Vec<u64>,
        workers: usize,
        dense_index: bool,
    ) -> (Self, Vec<u64>) {
        let n = 1usize << (4 * h);
        let dp: Vec<_> = seed
            .into_iter()
            .map(|v| State {
                prefix: AtomicU64::new(v),
                suffix: AtomicU64::new(0),
            })
            .collect();
        assert_eq!(n, dp.len());
        Rules::new(g, h).solve_all(&dp, workers);
        let mut below = vec![0; n >> 4];
        let rows = remove_masks(h);
        assert!(!dense_index || h <= 4);
        let mut side = Side {
            codes: std::array::from_fn(|_| vec![0u32; if dense_index { 1 << (5 * h) } else { n }]),
            groups: Vec::new(),
            inverse: std::array::from_fn(|_| Vec::new()),
            counts: [0; 31],
        };
        for x in 0..n {
            let from = dp[x].prefix.load(Relaxed);
            if from == 0 {
                continue;
            }
            let mut full = x & (x >> 1) & (x >> 2) & (x >> 3) & 0x111111;
            while full != 0 {
                let shift = full.trailing_zeros();
                let lo = (1usize << shift) - 1;
                let under = (x & lo) | ((x >> 4) & !lo);
                let mut v = 0u64;
                for (i, &b) in rows[(shift / 4) as usize].iter().enumerate() {
                    v |= ((from >> b) & 1) << i;
                }
                below[under] |= v;
                full &= full - 1;
            }
            let mut allowed =
                from & (dp[n - 1 - x].suffix.load(Relaxed).reverse_bits() >> (64 - (1usize << h)));
            if allowed == 0 {
                continue;
            }
            let body = x.count_ones() as usize;
            if !dense_index {
                let offsets =
                    std::array::from_fn(|j| side.counts.get(body + j).copied().unwrap_or(0) as u32);
                side.groups.push(Group { allowed, offsets });
                let id = side.groups.len() as u32;
                side.codes[0][x] = id;
                side.codes[1][reflect(x)] = id;
            }
            while allowed != 0 {
                let y = allowed.trailing_zeros() as usize;
                let weight = body + y.count_ones() as usize;
                side.counts[weight] += 1;
                side.inverse[weight].push(((x << 6) | y) as u32);
                if dense_index {
                    let offset = side.counts[weight] as u32;
                    side.codes[0][dense(unpack(x, y, false))] = offset;
                    side.codes[1][dense(unpack(x, y, true) >> 5)] = offset;
                }
                allowed &= allowed - 1;
            }
        }
        (side, below)
    }
    #[inline(always)]
    fn rank(&self, b: u64, right: bool) -> Option<usize> {
        let side = usize::from(right);
        if self.groups.is_empty() {
            return (self.codes[side][dense(b >> (5 * side))] as usize).checked_sub(1);
        }
        let x = inner(b >> (6 * side));
        let y = edge(b >> (if right { 5 } else { 4 }));
        let id = self.codes[side][x];
        if id == 0 {
            return None;
        }
        let g = &self.groups[id as usize - 1];
        if g.allowed & (1 << y) == 0 {
            return None;
        }
        let w = y.count_ones() as usize;
        let prior = g.allowed & WEIGHT[w] & ((1u64 << y) - 1);
        Some((g.offsets[w] + prior.count_ones()) as usize)
    }
}

pub(super) struct Domain(Vec<Side>);
pub(super) struct Space<'a> {
    side: &'a Side,
    active: usize,
    spans: [(usize, usize); 31],
    len: usize,
}
impl Domain {
    pub(super) fn new(g: &Graph, workers: usize) -> Self {
        assert!(matches!(g.height, 2 | 4 | 6) && workers > 0 && usize::BITS >= 64);
        let mut seed = vec![0; 1usize << (4 * g.height)];
        seed[0] = u64::MAX >> (64 - (1usize << g.height));
        let mut result = Vec::new();
        for h in (0..=g.height).rev() {
            let (side, below) = Side::compile(g, h, seed, workers, h <= 4);
            result.push(side);
            seed = below;
        }
        Self(result)
    }
    pub(super) fn counts(&self, c: usize) -> &[usize; 31] {
        &self.0[c].counts
    }
    pub(super) fn space(&self, k: usize, c: usize) -> Space<'_> {
        let side = &self.0[c];
        let active = k * 4 - 10 * c;
        let mut len = 0;
        let spans = std::array::from_fn(|i| {
            let width = active
                .checked_sub(i)
                .and_then(|j| side.counts.get(j))
                .copied()
                .unwrap_or(0);
            let start = len;
            len += side.counts[i] * width;
            (start, width)
        });
        Space {
            side,
            active,
            spans,
            len,
        }
    }
}
impl Space<'_> {
    pub(super) fn len(&self) -> usize {
        self.len
    }
    #[inline(always)]
    pub(super) fn index(&self, board: u64) -> Option<usize> {
        debug_assert_eq!(board.count_ones() as usize, self.active);
        let a = self.side.rank(board, false)?;
        let b = self.side.rank(board, true)?;
        let (start, width) = self.spans[(board & (31 * COLUMN)).count_ones() as usize];
        Some(start + a * width + b)
    }
    // Each left strip owns all compatible right ranks consecutively.
    // Sites whose ranges touch a window boundary must go to both sides.
    #[inline]
    pub(super) fn left_range(&self, left: u64) -> Option<std::ops::Range<usize>> {
        debug_assert_eq!(left & !(31 * COLUMN), 0);
        let (start, width) = self.spans[left.count_ones() as usize];
        if width == 0 {
            return None;
        }
        let first = start + self.side.rank(left, false)? * width;
        Some(first..first + width)
    }
    pub(super) fn board(&self, index: usize) -> u64 {
        assert!(index < self.len);
        let i = self.spans.partition_point(|&(start, _)| start <= index) - 1;
        let (base, width) = self.spans[i];
        let off = index - base;
        let a = self.side.inverse[i][off / width] as usize;
        let b = self.side.inverse[self.active - i][off % width] as usize;
        unpack(a >> 6, a & 63, false) | unpack(b >> 6, b & 63, true)
    }
}

#[test]
fn packed_strip_columns_preserve_all_six_rows() {
    for i in 0..24 {
        let x = 1 << i;
        for y in 0..64 {
            let b = unpack(x, y, false) | unpack(x ^ 0xffffff, y ^ 63, true);
            assert_eq!(inner(b), x);
            assert_eq!(edge(b >> 4), y);
            assert_eq!(reflect(inner(b >> 6)), x ^ 0xffffff);
            assert_eq!(edge(b >> 5), y ^ 63);
        }
    }
}

#[test]
fn strip_ranks_cover_dense_and_grouped_storage() {
    let graph = Graph::new(4, true);
    let d = Domain::new(&graph, 1);
    for (c, count) in [28264, 4282, 231, 7, 1].into_iter().enumerate() {
        assert_eq!(d.counts(c).iter().sum::<usize>(), count);
        for k in (10 * c).div_ceil(4)..=10 {
            let s = d.space(k, c);
            for &(start, _) in &s.spans {
                for i in [start.saturating_sub(1), start, start + 1] {
                    if i < s.len() {
                        let b = s.board(i);
                        assert_eq!(b.count_ones() as usize, 4 * k - 10 * c);
                        assert_eq!(s.index(b), Some(i));
                    }
                }
            }
        }
    }
    // Check the large-height rank representation on a small full
    // language. This exercises every cut-column combination, including
    // multiple groups at a common Hamming weight and absent body masks.
    let mut seed = vec![0u64; 1 << 16];
    seed[0] = 0xffff;
    let (sparse, _) = Side::compile(&graph, 4, seed, 1, false);
    assert_eq!(sparse.inverse, d.0[0].inverse);
    for (weight, entries) in sparse.inverse.iter().enumerate() {
        for (i, &entry) in entries.iter().enumerate() {
            let e = entry as usize;
            let board = unpack(e >> 6, e & 63, false) | unpack(e >> 6, e & 63, true);
            assert_eq!(board.count_ones() as usize, 2 * weight);
            for right in [false, true] {
                assert_eq!(sparse.rank(board, right), Some(i));
                assert_eq!(d.0[0].rank(board, right), Some(i));
            }
        }
    }
}
