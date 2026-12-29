//! Exact rank in the product of two relaxed five-column languages.
//!
//! Keep four columns as a table index. Each bit of a 64-bit word
//! represents one choice for the remaining column next to the cut.
//! A move changes the whole family by masking and shifting once.
use super::{low, Graph, FLOOR};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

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
// At most five active rows remain after one deletion. Each entry tracks
// the 32 cut-column patterns for each possible *original* deleted row.
type Origins = [AtomicU32; 6];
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

    fn solve<const TRACK: bool>(&self, dp: &[State], x: usize, origins: &[Origins]) {
        // Every projected lock changes at least one inner bit, or
        // is covered by upward closure of the cut column. Inverting a
        // lock clears its body. All predecessors are numerically smaller.
        let state = &dp[x];
        let mut from = state.prefix.load(Relaxed);
        let mut lanes = [0u32; 6];
        if TRACK {
            lanes = std::array::from_fn(|y| origins[x][y].load(Relaxed));
        }
        for t in &self.prefix {
            if x & t.body != t.body {
                continue;
            }
            let allowed = if x & t.support != 0 {
                t.free
            } else {
                t.supported
            };
            if allowed == 0 {
                continue;
            }
            if TRACK {
                // The union may saturate before the individual witnesses.
                // Do not stop when only the union has become full.
                for (lane, prev) in lanes.iter_mut().zip(&origins[x ^ t.body]) {
                    *lane |= (prev.load(Relaxed) & allowed as u32) << t.shift;
                }
            } else {
                from |= (dp[x ^ t.body].prefix.load(Relaxed) & allowed) << t.shift;
                if from == self.all {
                    break;
                }
            }
        }
        if TRACK {
            from = 0;
            for (lane, output) in lanes.into_iter().zip(&origins[x]) {
                output.store(lane, Relaxed);
                from |= u64::from(lane);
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
    fn solve_all<const TRACK: bool>(&self, dp: &[State], workers: usize, origins: &[Origins]) {
        let n = dp.len();
        dp[0].suffix.store(self.all, Relaxed);
        if n <= 65536 || workers == 1 {
            for x in 1..n {
                self.solve::<TRACK>(dp, x, origins);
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
                                self.solve::<TRACK>(dp, x, origins);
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

// A side belongs to exactly one class, even if it admits several deleted
// rows. With no deletion its class is the cut column itself (including 0).
// Group once per weight, not once per ply or once per opposite strip.
struct Classes {
    // Secondary inverse, needed only by weights reused in joined plies.
    grouped: Vec<u32>,
    // Original rank -> (rank within this class << 6) | class.
    codes: Vec<u32>,
    offsets: [u32; 65],
    // For each left class, cumulative widths of compatible right classes.
    right: Vec<[u32; 65]>,
}
impl Classes {
    fn new(entries: &[u32], weight: usize, c: usize, origins: &[Origins]) -> Self {
        let mut offsets = [0u32; 65];
        let mut codes = Vec::with_capacity(entries.len());
        for &entry in entries.iter() {
            let e = entry & 63;
            let class = if c == 0 {
                e
            } else {
                let mut mask = 0;
                for (y, lane) in origins[(entry >> 6) as usize].iter().enumerate() {
                    mask |= ((lane.load(Relaxed) >> e) & 1) << y;
                }
                assert_ne!(mask, 0);
                mask
            };
            let count = &mut offsets[class as usize + 1];
            // Fixing e leaves at most 24 free bits. For c=1 the entire
            // side has at most 25 bits. Both ranks fit in the upper 26.
            codes.push((*count << 6) | class);
            *count += 1;
        }
        for i in 0..64 {
            offsets[i + 1] += offsets[i];
        }
        // A crossing tile uses an occupied horizontal pair at the cut.
        // Without one, both halves must have area divisible by four.
        // For c=1 the two projections must admit the same deletion.
        let unrestricted = c == 0 && weight.is_multiple_of(4);
        let mut right = vec![[0; 65]; 64];
        for (m, row) in right.iter_mut().enumerate() {
            for n in 0..64 {
                row[n + 1] = row[n];
                if unrestricted || m & n != 0 {
                    row[n + 1] += offsets[n + 1] - offsets[n];
                }
            }
        }
        Self {
            grouped: Vec::new(),
            codes,
            offsets,
            right,
        }
    }
}

// Choose the rank before writing any checkpoint. The count under each
// layout is exact for its relaxed language. Avoid a class lookup on every
// probe when grouping cannot eliminate even one pass over child shards.
#[derive(Clone, Copy)]
struct Selection {
    contact: bool,
    window: Option<usize>,
}
struct Join {
    classes: Vec<Classes>,
    // Per ply, one prefix sum over (left weight, left class).
    starts: Vec<Vec<usize>>,
}
impl Join {
    fn compile(
        side: &mut Side,
        height: u8,
        c: usize,
        origins: &[Origins],
        window: Option<usize>,
    ) -> Self {
        let mut classes: Vec<_> = side
            .inverse
            .iter()
            .enumerate()
            .map(|(i, v)| Classes::new(v, i, c, origins))
            .collect();
        let mut starts = Vec::new();
        let mut plain_needed = [false; 31];
        let mut grouped_needed = [false; 31];
        for k in 0..=usize::from(height) * 10 / 4 {
            let mut sum = vec![0usize];
            if let Some(active) = (4 * k).checked_sub(10 * c) {
                let mut plain = 0usize;
                for (i, left) in classes.iter().enumerate().take(active + 1) {
                    let right = classes.get(active - i);
                    plain += side.counts[i] * side.counts.get(active - i).copied().unwrap_or(0);
                    for m in 0..64 {
                        let count = left.offsets[m + 1] - left.offsets[m];
                        let width = right.map_or(0, |r| r.right[m][64]);
                        sum.push(sum.last().unwrap() + count as usize * width as usize);
                    }
                }
                let compact = *sum.last().unwrap();
                assert!(compact <= plain);
                let needed = if window.is_some_and(|w| compact.div_ceil(w) == plain.div_ceil(w)) {
                    // Empty row = plain ranks. A zero-width grouped layer
                    // still owns a nonempty vector of prefix sums.
                    sum = Vec::new();
                    &mut plain_needed
                } else {
                    &mut grouped_needed
                };
                for (i, flag) in needed.iter_mut().enumerate().take(active + 1) {
                    if side.counts.get(active - i).is_some_and(|&n| n != 0) {
                        *flag = true;
                    }
                }
            }
            starts.push(sum);
        }
        // Share the raw rank lookup across both orders. Each inverse is
        // retained only if at least one ply uses it, for either side.
        for (i, class) in classes.iter_mut().enumerate() {
            let entries = &mut side.inverse[i];
            if grouped_needed[i] {
                class.grouped = vec![0; entries.len()];
                for (&entry, &code) in entries.iter().zip(&class.codes) {
                    let dst = class.offsets[(code & 63) as usize] + (code >> 6);
                    class.grouped[dst as usize] = entry;
                }
            }
            if !plain_needed[i] {
                *entries = Vec::new();
            }
        }
        Self { classes, starts }
    }
}

struct Side {
    codes: [Vec<u32>; 2],
    groups: Vec<Group>,
    inverse: [Vec<u32>; 31],
    counts: [usize; 31],
    join: Option<Join>,
}
impl Side {
    fn compile(
        g: &Graph,
        h: u8,
        seed: Vec<u64>,
        workers: usize,
        dense_index: bool,
        selection: Selection,
        origins: &mut [Origins],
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
        let c = usize::from(g.height - h);
        let rules = Rules::new(g, h);
        if c == 1 && !origins.is_empty() {
            assert_eq!(origins.len(), n);
            rules.solve_all::<true>(&dp, workers, origins);
        } else {
            rules.solve_all::<false>(&dp, workers, &[]);
        }
        let mut below = vec![0; n >> 4];
        let rows = remove_masks(h);
        assert!(!dense_index || h <= 4);
        let mut side = Side {
            codes: std::array::from_fn(|_| vec![0u32; if dense_index { 1 << (5 * h) } else { n }]),
            groups: Vec::new(),
            inverse: std::array::from_fn(|_| Vec::new()),
            counts: [0; 31],
            join: None,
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
                if c == 0 && !origins.is_empty() {
                    // Propagate all prefix seeds, before suffix filtering.
                    *origins[under][(shift / 4) as usize].get_mut() |= v as u32;
                }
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
        drop(dp);
        if (c == 0 && selection.contact) || (c == 1 && !origins.is_empty()) {
            side.join = Some(Join::compile(
                &mut side,
                g.height,
                c,
                origins,
                selection.window,
            ));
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
    join: Option<(&'a [Classes], &'a [usize])>,
    len: usize,
}
impl Domain {
    pub(super) fn new(g: &Graph, workers: usize) -> Self {
        Self::select(g, workers, false, false)
    }
    pub(super) fn filtered(g: &Graph, workers: usize) -> Self {
        Self::select(g, workers, true, true)
    }
    pub(super) fn select(g: &Graph, workers: usize, contact: bool, history: bool) -> Self {
        Self::build(
            g,
            workers,
            Selection {
                contact,
                window: None,
            },
            history,
        )
    }
    pub(super) fn adaptive(g: &Graph, workers: usize) -> Self {
        Self::adaptive_for(g, workers, 1usize << 34)
    }
    fn adaptive_for(g: &Graph, workers: usize, window: usize) -> Self {
        assert!(window > 0);
        Self::build(
            g,
            workers,
            Selection {
                contact: true,
                window: Some(window),
            },
            true,
        )
    }
    fn build(g: &Graph, workers: usize, selection: Selection, history: bool) -> Self {
        assert!(matches!(g.height, 2 | 4 | 6) && workers > 0 && usize::BITS >= 64);
        let mut seed = vec![0; 1usize << (4 * g.height)];
        seed[0] = u64::MAX >> (64 - (1usize << g.height));
        let mut origins = if history {
            (0..seed.len() / 16).map(|_| Origins::default()).collect()
        } else {
            Vec::new()
        };
        let mut result = Vec::new();
        for h in (0..=g.height).rev() {
            let (side, below) = Side::compile(g, h, seed, workers, h <= 4, selection, &mut origins);
            if h + 1 == g.height {
                origins = Vec::new();
            }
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
        if let Some(join) = side.join.as_ref().filter(|join| !join.starts[k].is_empty()) {
            let starts = &join.starts[k];
            return Space {
                side,
                active,
                spans: [(0, 0); 31],
                join: Some((&join.classes, starts)),
                len: *starts.last().unwrap(),
            };
        }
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
            join: None,
            len,
        }
    }
}
struct Run<'a> {
    first: usize,
    left: u64,
    right: &'a [u32],
}
impl Run<'_> {
    #[inline]
    fn get(&self, index: usize) -> u64 {
        let b = self.right[index - self.first] as usize;
        self.left | unpack(b >> 6, b & 63, true)
    }
}
impl<'a> Space<'a> {
    pub(super) fn len(&self) -> usize {
        self.len
    }
    #[inline(always)]
    pub(super) fn index(&self, board: u64) -> Option<usize> {
        self.index_for::<false>(board)
    }
    pub(super) fn grouped(&self) -> bool {
        self.join.is_some()
    }

    // The raw ordinal of a right strip is stable across plies at the same
    // clear count. Class and ordinal within the class use the target order.
    #[inline]
    pub(super) fn right_tag(&self, board: u64) -> Option<(usize, usize)> {
        let weight = (board & ((31 * COLUMN) << 5)).count_ones() as usize;
        Some((weight, self.side.rank(board, true)?))
    }
    #[inline]
    pub(super) fn right_class(&self, weight: usize, raw: usize) -> (usize, usize) {
        if let Some((classes, _)) = self.join {
            let code = classes[weight].codes[raw] as usize;
            (code & 63, code >> 6)
        } else {
            (0, raw)
        }
    }
    #[inline]
    pub(super) fn left_class(&self, left_mask: u64) -> Option<usize> {
        debug_assert_eq!(left_mask & !(31 * COLUMN), 0);
        let raw = self.side.rank(left_mask, false)?;
        Some(self.join.map_or(0, |(classes, _)| {
            classes[left_mask.count_ones() as usize].codes[raw] as usize & 63
        }))
    }
    // Add a right ordinal only within the supplied right class. This is
    // a rank operation; singleton checks and physical locks stay separate.
    #[inline]
    pub(super) fn left_base(
        &self,
        left_mask: u64,
        right_weight: usize,
        right_class: usize,
    ) -> Option<usize> {
        debug_assert_eq!(left_mask & !(31 * COLUMN), 0);
        let i = left_mask.count_ones() as usize;
        if i + right_weight != self.active {
            return None;
        }
        let a = self.side.rank(left_mask, false)?;
        if let Some((classes, starts)) = self.join {
            let code = classes[i].codes[a] as usize;
            let m = code & 63;
            let row = &classes.get(right_weight)?.right[m];
            if right_class >= 64 || row[right_class + 1] == row[right_class] {
                return None;
            }
            return Some(
                starts[64 * i + m] + (code >> 6) * row[64] as usize + row[right_class] as usize,
            );
        }
        let (start, width) = self.spans[i];
        (width != 0 && right_class == 0).then_some(start + a * width)
    }

    // A joined one-clear layer also requires a shared row explaining
    // every singleton. A plain layer leaves this to the physical join.
    #[inline(always)]
    pub(super) fn first_clear_index(&self, board: u64) -> Option<usize> {
        self.index_for::<true>(board)
    }
    #[inline(always)]
    fn index_for<const CHECK_ROWS: bool>(&self, board: u64) -> Option<usize> {
        debug_assert_eq!(board.count_ones() as usize, self.active);
        let a = self.side.rank(board, false)?;
        let b = self.side.rank(board, true)?;
        let i = (board & (31 * COLUMN)).count_ones() as usize;
        if let Some((classes, starts)) = self.join {
            let left = classes[i].codes[a] as usize;
            let right = &classes[self.active - i];
            let code = right.codes[b] as usize;
            let m = left & 63;
            let n = code & 63;
            let row = &right.right[m];
            if row[n + 1] == row[n]
                || (CHECK_ROWS && (m & n & super::boundary::first_clear_rows(board)) == 0)
            {
                return None;
            }
            return Some(
                starts[64 * i + m] + (left >> 6) * row[64] as usize + row[n] as usize + (code >> 6),
            );
        }
        let (start, width) = self.spans[i];
        Some(start + a * width + b)
    }
    // Each left strip owns all compatible right ranks consecutively.
    // Sites whose ranges touch a window boundary must go to both sides.
    #[inline]
    pub(super) fn left_range(&self, left: u64) -> Option<std::ops::Range<usize>> {
        debug_assert_eq!(left & !(31 * COLUMN), 0);
        let i = left.count_ones() as usize;
        if let Some((classes, starts)) = self.join {
            let right = classes.get(self.active.checked_sub(i)?)?;
            let code = classes[i].codes[self.side.rank(left, false)?] as usize;
            let m = code & 63;
            let width = right.right[m][64] as usize;
            if width == 0 {
                return None;
            }
            let first = starts[64 * i + m] + (code >> 6) * width;
            return Some(first..first + width);
        }
        let (start, width) = self.spans[i];
        if width == 0 {
            return None;
        }
        let first = start + self.side.rank(left, false)? * width;
        Some(first..first + width)
    }
    fn run(&self, index: usize) -> Run<'_> {
        assert!(index < self.len);
        if let Some((classes, starts)) = self.join {
            // Empty classes may share an offset. The final equal offset
            // before this index belongs to the unique nonempty interval.
            let group = starts.partition_point(|&start| start <= index) - 1;
            let i = group >> 6;
            let m = group & 63;
            let j = self.active - i;
            let row = &classes[j].right[m];
            let off = index - starts[group];
            let width = row[64] as usize;
            let r = (off % width) as u32;
            let lpos = classes[i].offsets[m] as usize + off / width;
            let a = classes[i].grouped[lpos] as usize;
            let left = unpack(a >> 6, a & 63, false);
            let right = &classes[j].grouped;
            let first = index - r as usize;
            if right.len() == width {
                return Run { first, left, right };
            }
            let n = row.partition_point(|&p| p <= r) - 1;
            let offsets = &classes[j].offsets;
            return Run {
                first: first + row[n] as usize,
                left,
                right: &right[offsets[n] as usize..offsets[n + 1] as usize],
            };
        }
        let i = self.spans.partition_point(|&(start, _)| start <= index) - 1;
        let (base, width) = self.spans[i];
        let off = index - base;
        let a = self.side.inverse[i][off / width] as usize;
        Run {
            first: index - off % width,
            left: unpack(a >> 6, a & 63, false),
            right: &self.side.inverse[self.active - i],
        }
    }
    pub(super) fn board(&self, index: usize) -> u64 {
        self.run(index).get(index)
    }
    // One cursor per output worker. Consecutive set bits usually share
    // their entire left half and an interval in the right inverse table.
    // A jump in either direction (including a new window) is also valid.
    pub(super) fn reader<'s>(&'s self) -> impl FnMut(usize) -> u64 + use<'a, 's> {
        let mut run = Run {
            first: 0,
            left: 0,
            right: &[],
        };
        move |index: usize| {
            if index.wrapping_sub(run.first) >= run.right.len() {
                run = self.run(index);
            }
            run.get(index)
        }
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
    let (sparse, _) = Side::compile(
        &graph,
        4,
        seed,
        1,
        false,
        Selection {
            contact: false,
            window: None,
        },
        &mut [],
    );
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

#[test]
fn joined_ranks_are_disjoint_contiguous_and_keep_projected_languages() {
    for height in [2, 4] {
        let graph = Graph::new(height, true);
        let baseline = Domain::new(&graph, 1);
        let filtered = Domain::filtered(&graph, 2);
        for c in 0..=usize::from(height) {
            // Taking the union of the per-row witnesses must reproduce
            // the entire original language, including later deletions.
            let old_side = &baseline.0[c];
            let new_side = &filtered.0[c];
            assert_eq!(old_side.codes, new_side.codes);
            assert_eq!(old_side.counts, new_side.counts);
            if c > 1 {
                assert_eq!(old_side.inverse, new_side.inverse);
                continue;
            }
            for k in (10 * c).div_ceil(4)..=usize::from(height) * 10 / 4 {
                let old = baseline.space(k, c);
                let new = filtered.space(k, c);
                assert!(new.len() <= old.len());
                let mut read = new.reader();
                let (_, starts) = new.join.unwrap();
                let edges = starts.iter().flat_map(|&x| [x.saturating_sub(1), x]);
                for i in (0..new.len())
                    .step_by((new.len() / 1024).max(1))
                    .chain(edges)
                {
                    if i >= new.len() {
                        continue;
                    }
                    let board = new.board(i);
                    assert_eq!(read(i), board);
                    if i + 1 < new.len() {
                        assert_eq!(read(i + 1), new.board(i + 1));
                        assert_eq!(read(i), board);
                    }
                    assert_eq!(new.index(board), Some(i));
                    assert!(old.index(board).is_some());
                    let left = board & (31 * COLUMN);
                    let range = new.left_range(left).unwrap();
                    assert!(range.contains(&i));
                    assert_eq!(new.board(range.start) & (31 * COLUMN), left);
                    assert_eq!(new.board(range.end - 1) & (31 * COLUMN), left);
                    if range.start > 0 {
                        assert_ne!(new.board(range.start - 1) & (31 * COLUMN), left);
                    }
                    if range.end < new.len() {
                        assert_ne!(new.board(range.end) & (31 * COLUMN), left);
                    }
                }
                for i in (0..old.len()).step_by((old.len() / 1024).max(1)) {
                    let board = old.board(i);
                    let id = new.index(board);
                    if c == 0 {
                        let contact = board & (board >> 1) & (COLUMN << 4) != 0;
                        let area = (board & (31 * COLUMN)).count_ones();
                        assert_eq!(id.is_some(), contact || area.is_multiple_of(4));
                    }
                    if let Some(j) = id {
                        assert_eq!(new.board(j), board);
                    }
                }
            }
        }
    }
}

#[test]
fn filtered_sparse_coordinates_match_dense_storage() {
    let g = Graph::new(4, true);
    let dense = Domain::filtered(&g, 1);
    let mut seed = vec![0; 1 << 16];
    seed[0] = 0xffff;
    let mut origins = (0..1 << 12).map(|_| Origins::default()).collect::<Vec<_>>();
    let filter = Selection {
        contact: true,
        window: None,
    };
    let (a, seed) = Side::compile(&g, 4, seed, 1, false, filter, &mut origins);
    let (b, _) = Side::compile(&g, 3, seed, 1, false, filter, &mut origins);
    let sparse = Domain(vec![a, b]);
    for c in 0..=1 {
        for (a, b) in dense.0[c]
            .join
            .as_ref()
            .unwrap()
            .classes
            .iter()
            .zip(&sparse.0[c].join.as_ref().unwrap().classes)
        {
            assert_eq!(a.grouped, b.grouped);
        }
        for k in (10usize * c).div_ceil(4)..=10 {
            let space = dense.space(k, c);
            let other = sparse.space(k, c);
            assert_eq!(space.len(), other.len());
            for i in (0..space.len()).step_by((space.len() / 2048).max(1)) {
                let board = space.board(i);
                assert_eq!(other.index(board), Some(i));
                let left = board & (31 * COLUMN);
                assert_eq!(other.left_range(left), space.left_range(left));
                if c == 1 {
                    assert_eq!(
                        other.first_clear_index(board),
                        space.first_clear_index(board)
                    );
                }
            }
        }
    }
    // Five active rows, deletion of the original top row.
    let upper = Origins::default();
    upper[5].store(1 << 31, Relaxed);
    let classes = Classes::new(&[31], 5, 1, &[upper]);
    assert_eq!(classes.codes, [32]);
}

#[test]
fn adaptive_orders_and_split_ranks_match_independent_layouts() {
    let g = Graph::new(4, true);
    let plain = Domain::new(&g, 1);
    let filtered = Domain::filtered(&g, 1);
    let window = 1 << 13;
    let mixed = Domain::adaptive_for(&g, 1, window);
    for c in 0usize..=1 {
        let mut seen = [false; 2];
        for k in (10 * c).div_ceil(4)..=10 {
            let a = plain.space(k, c);
            let b = filtered.space(k, c);
            let s = mixed.space(k, c);
            let use_join = b.len().div_ceil(window) < a.len().div_ceil(window);
            assert_eq!(s.grouped(), use_join);
            seen[usize::from(use_join)] = true;
            let expected = if use_join { &b } else { &a };
            assert_eq!(s.len(), expected.len());
            let mut read = s.reader();
            for j in (0..a.len()).step_by((a.len() / 2048).max(1)) {
                let key = a.board(j);
                let left = key & (31 * COLUMN);
                // Reuse this tag under both orders. Incompatible pairs
                // must remain absent even though their tags exist.
                let (weight, raw) = a.right_tag(key).unwrap();
                assert_eq!(s.right_tag(key ^ left), Some((weight, raw)));
                let (class, local) = s.right_class(weight, raw);
                let left_class = s.left_class(left).unwrap();
                if !s.grouped() {
                    assert_eq!((left_class, class), (0, 0));
                } else if c == 1 {
                    assert_eq!(s.index(key).is_some(), left_class & class != 0);
                }
                let index = s.left_base(left, weight, class).map(|v| v + local);
                assert_eq!(index, s.index(key));
                assert_eq!(index, expected.index(key));
                assert_eq!(s.left_range(left), expected.left_range(left));
                if c == 1 {
                    assert_eq!(s.first_clear_index(key), expected.first_clear_index(key));
                }
                if let Some(i) = index {
                    assert_eq!(read(i), key);
                    assert_eq!(s.board(i), key);
                }
            }
        }
        assert!(seen.into_iter().all(|b| b));
    }
}

#[test]
fn shared_deletion_keeps_physical_first_clear_and_its_continuations() {
    let g = Graph::new(4, true);
    let filtered = Domain::filtered(&g, 1);
    // Drop two horizontal I's followed by an O, then another pair of
    // I's to finish the second row. The first clear leaves two cells.
    let mut board = 0;
    for (i, t) in [15, 15 << 4, 3 << 8 | 3 << 18, 15 << 10, 15 << 14]
        .into_iter()
        .enumerate()
    {
        board = super::add(board, t);
        let c = usize::from(super::cleared(board));
        assert_eq!(c, [0, 0, 1, 1, 2][i]);
        assert!(filtered.space(i + 1, c).index(board >> (10 * c)).is_some());
    }
}
