//! Supply tests for no-clear and single-clear targets before expanding hold orders.
//! Cover the topmost remaining cell with one of the 19 distinct shapes.
//! Each placement lies within 31 consecutive bits below that cell.
use super::tiling::{self, BAG, BITS, FULL, ROWS};
use crate::board::ForwardBoard;
use crate::reachability::piece_index;
use clearra_core_domain::piece::piece_kind::PieceKind;
use clearra_scoring::{b2b_preservation::BeforeSpinEvidenceDecision, profile::SpinProfileId};
use std::sync::OnceLock;
const COUNT: usize = 19;
// piece_index order is I, O, T, S, Z, J, L. The table describes
// reflection of geometry only, never of a kick or scored witness.
pub(super) const MIRROR: [usize; 7] = [0, 1, 2, 4, 3, 6, 5];

// Relative to the highest occupied bit, a connected tetromino can
// occupy only offsets -1..-3, -8..-12, -19..-21 and -30. Normalize
// the highest bit to 30 and gather the other twelve possible bits.
// The four runs land at bits 52..54, 55..59, 60..62 and 63. Cross
// terms below these runs cannot carry through the unused bit 50.
#[inline(always)]
fn vicinity(window: u32) -> usize {
    const MASK: u32 = (7 << 27) | (31 << 18) | (7 << 9) | 1;
    const PACK: u64 = (1 << 25) | (1 << 37) | (1 << 51) | (1 << 63);
    (u64::from(window & MASK).wrapping_mul(PACK) >> 52) as usize
}

struct Catalog {
    projected: Box<[u32]>,
    fits: [[u32; 256]; 4],
    inside: [u32; BITS],
    allowed: [u32; 128],
    kind: [usize; COUNT],
    masks: Box<[[u128; COUNT]]>,
    reflected: [u8; 128],
}
fn catalog() -> &'static Catalog {
    static TABLE: OnceLock<Catalog> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut patterns = [0u32; COUNT];
        let mut c = Catalog {
            projected: vec![0; 1 << 12].into_boxed_slice(),
            fits: [[0; 256]; 4],
            inside: [0; BITS],
            allowed: [0; 128],
            kind: [0; COUNT],
            masks: vec![[0; COUNT]; BITS].into_boxed_slice(),
            reflected: std::array::from_fn(|set| {
                let mut r = 0;
                for (i, &j) in MIRROR.iter().enumerate() {
                    r |= ((set as u8 >> i) & 1) << j;
                }
                r
            }),
        };
        let mut k = 0;
        for (p, poses) in tiling::catalog().iter().enumerate() {
            for &pose in poses {
                let bit = 1 << k;
                c.kind[k] = p;
                for (s, a) in c.allowed.iter_mut().enumerate() {
                    if s & (1 << p) != 0 {
                        *a |= bit
                    }
                }
                // The vertical I spans 30 bits. Right-align every
                // shape's highest cell with bit 30 for the lookup.
                assert!(pose.cells.ilog2() - pose.cells.trailing_zeros() <= 30);
                let pattern = ((pose.cells << 30) >> pose.cells.ilog2()) as u32;
                patterns[k] = pattern;
                for (row, want) in c.fits.iter_mut().zip(pattern.to_le_bytes()) {
                    for (i, a) in row.iter_mut().enumerate() {
                        if i as u8 & want == want {
                            *a |= bit
                        }
                    }
                }
                pose.contained((1 << BITS) - 1, |mask| {
                    let top = mask.ilog2() as usize;
                    c.inside[top] |= bit;
                    c.masks[top][k] = mask;
                });
                k += 1;
            }
        }
        assert_eq!(k, COUNT);
        c.project(&patterns);
        c
    })
}

#[derive(Default)]
pub(super) struct Openings {
    tiles: [u128; 7],
    pairs: Pairs,
    may_clear_first: bool,
}
impl Catalog {
    // Suppose the top tile has identity p. Every other tile has a
    // strictly lower highest bit, and its intersection with this window
    // avoids p. These intersections partition all remaining visible cells.
    // Ignore overlap outside the window and allow repeats of kinds other
    // than p. Even this relaxation must succeed for any ordinary cover.
    // Never use it where another tile could cross a restored gap.
    fn project(&mut self, patterns: &[u32; COUNT]) {
        let mut parts: [Vec<(usize, u8)>; 12] = std::array::from_fn(|_| Vec::new());
        for (k, &pattern) in patterns.iter().enumerate() {
            for delta in 1..=30 {
                let cells = vicinity(pattern >> delta);
                if cells != 0 {
                    parts[cells.trailing_zeros() as usize].push((cells, BAG ^ (1 << self.kind[k])));
                }
            }
        }
        // avoid[s] contains p if at least one partition of s avoids p.
        // The part covering the first set bit has that same first bit.
        let mut avoid = [0u8; 1 << 12];
        avoid[0] = BAG;
        for cells in 1usize..avoid.len() {
            let mut possible = 0;
            for &(part, kinds) in &parts[cells.trailing_zeros() as usize] {
                if part & cells == part {
                    possible |= avoid[cells ^ part] & kinds;
                    if possible == BAG {
                        break;
                    }
                }
            }
            avoid[cells] = possible;
        }
        for (k, &pattern) in patterns.iter().enumerate() {
            let tile = vicinity(pattern);
            debug_assert_eq!(tile.count_ones(), 3);
            let bit = 1u8 << self.kind[k];
            for (cells, allowed) in self.projected.iter_mut().enumerate() {
                if cells & tile == tile && avoid[cells ^ tile] & bit != 0 {
                    *allowed |= 1 << k;
                }
            }
        }
    }

    #[inline(always)]
    fn complete_options(&self, free: u128, remaining: u8, top: usize) -> u32 {
        // Move the top cell to bit 30 even if fewer than 30 bits precede it.
        let window = ((free << (127 - top)) >> 97) as u32;
        self.inside[top] & self.allowed[remaining as usize] & self.projected[vicinity(window)]
    }

    #[inline]
    fn options(&self, free: u128, remaining: u8, top: usize) -> u32 {
        // There are no occupied bits higher than top. Intersect byte
        // requirements and the in-bounds and unused-identity masks.
        let [a, b, c, d] = (if top >= 30 {
            free >> (top - 30)
        } else {
            free << (30 - top)
        } as u32)
            .to_le_bytes();
        self.inside[top]
            & self.allowed[remaining as usize]
            & self.fits[0][a as usize]
            & self.fits[1][b as usize]
            & self.fits[2][c as usize]
            & self.fits[3][d as usize]
    }
    // With just one restored row a tile is either an ordinary footprint
    // or crosses the missing row after that deletion. In the latter case
    // it cannot be one of the first two locks if lock one cannot clear.
    fn visit_cut(
        &self,
        free: u128,
        remaining: u8,
        ground: u8,
        support: u128,
        below: u128,
        out: &mut Openings,
    ) {
        // At or below the cut there is no gap left to cross.
        if free <= ((below << 10) | FULL) {
            self.visit(free, remaining, ground, support, out, None);
            return;
        }
        if !tiling::strips_fit(free) {
            return;
        }
        let top = free.ilog2() as usize;
        let mut options = self.options(free, remaining, top);
        while options != 0 {
            let k = options.trailing_zeros() as usize;
            options &= options - 1;
            let p = self.kind[k];
            let bit = 1 << p;
            let mask = self.masks[top][k];
            out.tiles[p] = mask;
            self.visit_cut(
                free ^ mask,
                remaining ^ bit,
                if mask & support != 0 {
                    ground | bit
                } else {
                    ground
                },
                support,
                below,
                out,
            );
        }
        if (free & below) == 0 || top >= below.count_ones() as usize + 40 {
            return;
        }
        let compact = (free & below) | ((free >> 10) & !below);
        let mut options = self.options(compact, remaining, top - 10);
        while options != 0 {
            let k = options.trailing_zeros() as usize;
            options &= options - 1;
            let mask = self.masks[top - 10][k];
            if mask & below == 0 {
                continue;
            }
            let lifted = (mask & below) | ((mask & !below) << 10);
            let p = self.kind[k];
            // A zero footprint has no phase-zero support or contact.
            out.tiles[p] = 0;
            self.visit_cut(
                free ^ lifted,
                remaining ^ (1 << p),
                ground,
                support,
                below,
                out,
            );
        }
    }

    fn visit(
        &self,
        free: u128,
        remaining: u8,
        ground: u8,
        support: u128,
        out: &mut Openings,
        prefix: Option<&Prefix>,
    ) {
        self.walk(
            free,
            remaining,
            ground,
            support,
            &mut out.tiles,
            prefix,
            &mut |remaining, ground, tiles| {
                out.pairs.include(BAG ^ remaining, ground, tiles);
                false
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn walk(
        &self,
        free: u128,
        remaining: u8,
        ground: u8,
        support: u128,
        tiles: &mut [u128; 7],
        prefix: Option<&Prefix>,
        visit: &mut impl FnMut(u8, u8, &[u128; 7]) -> bool,
    ) -> bool {
        if free == 0 {
            return visit(remaining, ground, tiles);
        }
        let top = free.ilog2() as usize;
        // A hit restores the outgoing branches, never a union of tiles
        // from different covers. The visitor still sees one witness at a time.
        let mut options = if let Some(summary) = prefix.and_then(|p| p.lookup(free, remaining)) {
            summary.choices()
        } else {
            if isolated(free) {
                return false;
            }
            self.options(free, remaining, top)
        };
        while options != 0 {
            let k = options.trailing_zeros() as usize;
            options &= options - 1;
            let p = self.kind[k];
            let bit = 1 << p;
            let mask = self.masks[top][k];
            tiles[p] = mask;
            if self.walk(
                free ^ mask,
                remaining ^ bit,
                if mask & support != 0 {
                    ground | bit
                } else {
                    ground
                },
                support,
                tiles,
                prefix,
                visit,
            ) {
                return true;
            }
        }
        false
    }
}

// A no-clear target has no gap projections. Use the ordinary opening
// catalog to visit each tiling directly, without per-cell pose buckets.
pub(super) fn covers(free: u128, mut visit: impl FnMut(u8, &[u128; 7]) -> bool) -> bool {
    catalog().walk(
        free,
        BAG,
        0,
        0,
        &mut [0; 7],
        None,
        &mut |remaining, _, tiles| visit(BAG ^ remaining, tiles),
    )
}

// Above the packed window keep peeling exact tiles off the highest
// occupied cell. Only a four-row window can contain each such tile.
// With start height <= 5, the first two locks reach at most row 12
// (I and a distinct piece), so no peeled tile can be either lock.
impl Catalog {
    fn high(&self, low: u128, high: u128, remaining: u8, leaf: &mut impl FnMut(u128, u8)) {
        if high == 0 {
            leaf(low, remaining);
            return;
        }
        let top = high.ilog2() as usize;
        let start = BITS + (top / 10) * 10 - 30;
        let relative = 30 + top % 10;
        let window = if start < BITS {
            (low >> start) | (high << (BITS - start))
        } else {
            high >> (start - BITS)
        };
        let mut options = self.options(window, remaining, relative);
        while options != 0 {
            let k = options.trailing_zeros() as usize;
            options &= options - 1;
            let m = self.masks[relative][k];
            let (l, h) = if start < BITS {
                ((m << start) & ((1 << BITS) - 1), m >> (BITS - start))
            } else {
                (0, m << (start - BITS))
            };
            let p = self.kind[k];
            self.high(low ^ l, high ^ h, remaining ^ (1 << p), leaf);
        }
    }
}
pub(super) fn tall(field: ForwardBoard, base: ForwardBoard, mirrored: bool) -> bool {
    tall_check(field, base, mirrored, None)
}

fn tall_check(
    field: ForwardBoard,
    base: ForwardBoard,
    mirrored: bool,
    cache: Option<&mut Prefix>,
) -> bool {
    if base.occupied_height_10() > 5 {
        return true;
    }
    let start = tiling::packed(base);
    let [a, b, c, d] = field.words();
    let first = u128::from(a) | (u128::from(b) << 64);
    if first & start != start {
        return false;
    }
    let low = (first ^ start) & ((1 << BITS) - 1);
    let high = (first >> BITS) | (u128::from(c) << (128 - BITS)) | (u128::from(d) << (192 - BITS));
    check_openings(low, high, start, mirrored, cache)
}
fn check_openings(
    low: u128,
    high: u128,
    start: u128,
    mirrored: bool,
    cache: Option<&mut Prefix>,
) -> bool {
    let c = catalog();
    let cache = cache.filter(|_| low.count_ones() + high.count_ones() == 28);
    let prefix = if let Some(cache) = cache {
        let starts = cache.residual(low, high, BAG);
        if !cache.enough(starts) {
            return false;
        }
        Some(&*cache)
    } else {
        None
    };
    let mut out = Openings::default();
    c.high(low, high, BAG, &mut |free, remaining| {
        out.tiles.fill(0);
        c.visit(free, remaining, 0, FULL | (start << 10), &mut out, prefix)
    });
    out.possible(mirrored)
}

// Every footprint anchored at this cell fits the same four-byte
// lookup, even when some rows were already deleted.
pub(super) fn at_top(free: u128, top: usize, mut add: impl FnMut(usize, u128)) {
    let c = catalog();
    let mut choices = c.options(free, BAG, top);
    while choices != 0 {
        let k = choices.trailing_zeros() as usize;
        choices &= choices - 1;
        add(c.kind[k], c.masks[top][k]);
    }
}

impl Openings {
    pub(super) fn add_cut(&mut self, free: u128, base: u128, row: u32) {
        let support = FULL | (base << 10);
        // A first clear can change the support and shape of the second
        // physical lock. In that case only use the starter union.
        self.may_clear_first |= ((free >> (row * 10)) & FULL).count_ones() <= 4;
        if row == 0 {
            catalog().visit(free, BAG, 0, support, self, None);
        } else {
            catalog().visit_cut(free, BAG, 0, support, (1u128 << (10 * row)) - 1, self);
        }
    }

    pub(super) fn possible(&self, mirrored: bool) -> bool {
        self.pairs.possible(mirrored, self.may_clear_first)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pairs {
    first: u8,
    second: [u8; 7],
}

impl Pairs {
    fn include(&mut self, active: u8, ground: u8, tiles: &[u128; 7]) {
        self.first |= ground;
        // First two tiles must coexist in a single complete tiling.
        let mut first = ground;
        while first != 0 {
            let p = first.trailing_zeros() as usize;
            first &= first - 1;
            let mut second = ground & !(1 << p);
            let mut elevated = active & !ground & !self.second[p];
            while elevated != 0 {
                let q = elevated.trailing_zeros() as usize;
                elevated &= elevated - 1;
                if (tiles[p] << 10) & tiles[q] != 0 {
                    second |= 1 << q
                }
            }
            self.second[p] |= second;
        }
    }

    fn possible(self, mirrored: bool, may_clear_first: bool) -> bool {
        let reflect = |bits: u8| catalog().reflected[bits as usize];
        let first = if mirrored {
            self.first | reflect(self.first)
        } else {
            self.first
        };
        if first.count_ones() < 6 {
            return false;
        }
        if may_clear_first {
            return true;
        }
        let edges: [u8; 7] = if mirrored {
            std::array::from_fn(|i| self.second[i] | reflect(self.second[MIRROR[i]]))
        } else {
            self.second
        };
        // With a,b drawn first and c third, the two locks must be
        // ab, ba, ac or bc. If neither ab nor ba is possible, every
        // other identity c must therefore occur after a or b.
        for i in 0..7 {
            for j in 0..i {
                let pair = (1 << i) | (1 << j);
                let moves = edges[i] | edges[j];
                if moves & pair == 0 && moves | pair != BAG {
                    return false;
                }
            }
        }
        true
    }
}
#[cfg(test)]
/// A necessary condition for a universal no-clear field. Every
/// physical witness induces a complete tiling of one orientation.
/// Forgetting movement and support after lock two only adds edges.
pub(in crate::search::discovery) fn possible(field: u128) -> bool {
    debug_assert!(matches!(field.count_ones(), 24 | 28) && field >> BITS == 0);
    from_board(field, 0, true)
}
pub(super) fn from_board(free: u128, base: u128, mirrored: bool) -> bool {
    let mut out = Openings::default();
    catalog().visit(free, BAG, 0, FULL | (base << 10), &mut out, None);
    out.possible(mirrored)
}

// Low byte: union of grounded identities plus the existence bit.
// Upper bits: exactly those top-cell shapes that admit a complete cover.
// A successful child with no starter must keep its edge as well.
#[derive(Clone, Copy, Default)]
struct CoverSummary(u32);

impl CoverSummary {
    #[inline]
    fn starters(self) -> u8 {
        self.0 as u8
    }

    #[inline]
    fn choices(self) -> u32 {
        self.0 >> 8
    }
}

const _: () = assert!(COUNT + 8 <= u32::BITS as usize);

// Keep the table local to the initial support, across five-lock prefixes.
// Store full keys even where the index uses only a subset of the bits.
const COVER_INDEX_BITS: u32 = 15;
const COVER_SLOTS: usize = 1 << COVER_INDEX_BITS;

// Which pieces can start any exact cover of this residual mask?
// Bit 7 records a nonempty set of covers even with no grounded piece.
// Include all remaining identities in each key. Eviction can only cost work.
pub(super) struct Prefix {
    support: u128,
    mirrored: bool,
    keys: Vec<u128>,
    values: Vec<CoverSummary>,
}
impl Prefix {
    pub(super) fn new() -> Self {
        Self {
            support: FULL,
            mirrored: true,
            keys: vec![0; COVER_SLOTS],
            values: vec![CoverSummary::default(); COVER_SLOTS],
        }
    }
    #[inline]
    fn location(free: u128, remaining: u8) -> (usize, u128) {
        let key = free | ((remaining as u128) << BITS);
        let idx = (((free as u64 ^ (free >> 35) as u64 ^ remaining as u64)
            .wrapping_mul(0x9e3779b97f4a7c15))
            >> (u64::BITS - COVER_INDEX_BITS)) as usize;
        (idx, key)
    }

    #[inline]
    fn lookup(&self, free: u128, remaining: u8) -> Option<CoverSummary> {
        let (idx, key) = Self::location(free, remaining);
        (self.keys[idx] == key).then(|| self.values[idx])
    }

    #[inline]
    fn store(&mut self, idx: usize, key: u128, summary: CoverSummary) -> u8 {
        self.keys[idx] = key;
        self.values[idx] = summary;
        summary.starters()
    }

    fn openings(&self, free: u128) -> bool {
        let mut out = Openings::default();
        catalog().visit(free, BAG, 0, self.support, &mut out, Some(self));
        out.possible(self.mirrored)
    }

    // Peel every upper cover, taking the union of possible starters.
    // The remaining cells must use exactly the remaining identities.
    fn residual(&mut self, low: u128, high: u128, supply: u8) -> u8 {
        let c = catalog();
        let mut starts = 0;
        c.high(low, high, supply, &mut |free, remaining| {
            debug_assert_eq!(free.count_ones(), 4 * remaining.count_ones());
            starts |= match remaining.count_ones() {
                7 => self.rec::<7>(c, free, remaining),
                6 => self.rec::<6>(c, free, remaining),
                5 => self.rec::<5>(c, free, remaining),
                4 => self.rec::<4>(c, free, remaining),
                3 => self.rec::<3>(c, free, remaining),
                2 => self.rec::<2>(c, free, remaining),
                1 => self.rec::<1>(c, free, remaining),
                _ => 0,
            };
        });

        starts
    }
    // Each cover chooses exactly one tile at the top cell. The high
    // bit of a child distinguishes a cover with no starters from a miss.
    #[inline(always)]
    fn collect(
        &mut self,
        c: &Catalog,
        top: usize,
        mut choices: u32,
        mut child: impl FnMut(&mut Self, u128, u8) -> u8,
    ) -> CoverSummary {
        let mut found = 0;
        while choices != 0 {
            let k = choices.trailing_zeros() as usize;
            choices &= choices - 1;
            let bit = 1u8 << c.kind[k];
            let m = c.masks[top][k];
            let f = child(self, m, bit);
            if f != 0 {
                found |= u32::from(f) | (1 << (8 + k));
                if m & self.support != 0 {
                    found |= u32::from(bit);
                }
            }
        }
        CoverSummary(found)
    }

    // Only the one-tile leaf needs no cache. Six-tile residuals can
    // recur across prefixes, and a later walk needs their viable edges.
    #[inline]
    fn rec<const D: usize>(&mut self, c: &Catalog, free: u128, r: u8) -> u8 {
        let top = free.ilog2() as usize;
        if D <= 6 && isolated(free) {
            return 0;
        }
        let choices = c.complete_options(free, r, top);
        if D == 1 {
            return if choices == 0 {
                0
            } else {
                128 | if free & self.support != 0 { r } else { 0 }
            };
        }
        if choices == 0 {
            return 0;
        }
        let (idx, key) = Self::location(free, r);
        if self.keys[idx] == key {
            return self.values[idx].starters();
        }
        let found = self.collect(c, top, choices, |cache, m, bit| {
            let b = free ^ m;
            let s = r ^ bit;
            match D {
                7 => cache.rec::<6>(c, b, s),
                6 => cache.rec::<5>(c, b, s),
                5 => cache.rec::<4>(c, b, s),
                4 => cache.rec::<3>(c, b, s),
                3 => cache.rec::<2>(c, b, s),
                2 => cache.rec::<1>(c, b, s),
                _ => unreachable!(),
            }
        });
        self.store(idx, key, found)
    }
    // Even without a forced tile, one top choice can leave the exact
    // six-piece board already solved for this route. A newly supported
    // last pose has no route of its own, so only the other cache exists.
    #[inline]
    fn paired(
        &mut self,
        free: u128,
        x: &mut Route,
        y: u128,
        mut opposite: Option<&mut Option<u8>>,
    ) -> u8 {
        let c = catalog();
        let top = free.ilog2() as usize;
        let found = self.collect(
            c,
            top,
            c.complete_options(free, BAG, top),
            |cache, m, bit| {
                let mut solve = || cache.rec::<6>(c, free ^ m, BAG ^ bit);
                if m == y {
                    return *x.six.get_or_insert_with(solve);
                }
                if m == x.mask {
                    if let Some(six) = opposite.as_deref_mut() {
                        return *six.get_or_insert_with(solve);
                    }
                }
                solve()
            },
        );
        // The route shortcuts above supply exact child starter sets.
        // Their existence bits also determine the complete root choices.
        // The second walk can reuse these even if a child slot was evicted.
        let (idx, key) = Self::location(free, BAG);
        self.store(idx, key, found)
    }

    #[cfg(test)]
    pub(super) fn first(&mut self, f: u128) -> bool {
        debug_assert_eq!(f.count_ones(), 28);
        let starters = self.rec::<7>(catalog(), f, BAG);
        self.enough(starters)
    }

    #[inline]
    fn enough(&self, starters: u8) -> bool {
        let g = starters & BAG;
        g.count_ones() >= 6
            || self.mirrored && (g | catalog().reflected[g as usize]).count_ones() >= 6
    }
}

// If every cover contains a fixed tile Y, deleting it gives a bijection
// with covers of the other six pieces. Retain their first-two relation.
// Only edges incident to Y need a new test, each involving just ONE
// residual tile. Thus per-identity unions suffice for those contacts.
#[derive(Default)]
struct Attachment {
    pairs: Pairs,
    above_starters: [u128; 7],
    occupied: [u128; 7],
}

impl Attachment {
    fn collect(cache: &Prefix, free: u128, supply: u8) -> Self {
        let mut result = Self::default();
        catalog().walk(
            free,
            supply,
            0,
            cache.support,
            &mut [0; 7],
            Some(cache),
            &mut |remaining, ground, tiles| {
                debug_assert_eq!(remaining, 0);
                result.pairs.include(supply, ground, tiles);
                for (p, &tile) in tiles.iter().enumerate() {
                    result.occupied[p] |= tile;
                    if ground & (1 << p) != 0 {
                        result.above_starters[p] |= tile << 10;
                    }
                }
                false
            },
        );
        result
    }

    fn with_tile(&self, support: u128, bit: u8, tile: u128) -> Pairs {
        let mut pairs = self.pairs;
        let y = bit.trailing_zeros() as usize;
        if tile & support != 0 {
            // Y and any original starter can appear in either order.
            pairs.first |= bit;
            pairs.second[y] = self.pairs.first;
            for p in 0..7 {
                if self.pairs.first & (1 << p) != 0 {
                    pairs.second[p] |= bit;
                }
                if (tile << 10) & self.occupied[p] != 0 {
                    pairs.second[y] |= 1 << p;
                }
            }
        } else {
            // Y can only follow a starter supporting it directly.
            for p in 0..7 {
                if self.above_starters[p] & tile != 0 {
                    pairs.second[p] |= bit;
                }
            }
        }
        pairs
    }
}

// The depth-first seed finishes both orders of this suffix before
// returning to another five-lock field. Keep the reverse edges locally.
#[derive(Default)]
struct Route {
    mask: u128,
    adjacent: u128,
    thin: bool,
    six: Option<u8>,
    attachment: Option<Attachment>,
    clear: bool,
    unbounded_last: bool,
    stop: bool,
    last: Vec<ForwardBoard>,
}

impl Route {
    // Called after the starter check has proved a residual cover exists.
    fn attach(&mut self, cache: &Prefix, free: u128, bit: u8, tile: u128) -> Pairs {
        self.attachment
            .get_or_insert_with(|| Attachment::collect(cache, free, BAG ^ bit))
            .with_tile(cache.support, bit, tile)
    }
}

// Orthogonal contact only. A row boundary cannot connect columns 0 and 9.
#[inline]
fn adjacent(m: u128) -> u128 {
    let left = (m & !tiling::COLUMN) >> 1;
    let right = (m & !(tiling::COLUMN << 9)) << 1;
    left | right | (m >> 10) | (m << 10)
}

#[inline]
fn isolated(free: u128) -> bool {
    // Only use this on ordinary footprints. Restored gaps can break
    // vertical adjacency until their row disappears.
    free & !adjacent(free) != 0
}

#[inline]
fn at_most_one(m: u128) -> bool {
    m & m.wrapping_sub(1) == 0
}

// A split of a four-cell seed tile needs at least two disjoint crossing
// tiles. Each crossing uses an adjacent pair of cells on opposite sides
// of the cut. One contact cell on either side therefore forces the whole
// footprint, whose shape fixes its identity. Initial cells are not tiles.
struct PairCovers {
    free: u128,
    adjacent: u128,
    pieces: [u8; 2],
    five: Option<u8>,
}

impl PairCovers {
    fn new(free: u128, pieces: [PieceKind; 2]) -> Self {
        Self {
            free,
            adjacent: adjacent(free),
            pieces: pieces.map(|p| 1 << piece_index(p)),
            five: None,
        }
    }

    fn prepare(&self, r: &mut Route, mask: u128) {
        r.mask = mask;
        r.adjacent = adjacent(mask);
        r.thin = at_most_one(r.adjacent & self.free) || at_most_one(mask & self.adjacent);
        r.six = None;
        r.attachment = None;
    }

    #[inline]
    fn forced(&self, x: &Route, y: &Route) -> bool {
        x.thin
            && (x.adjacent & y.mask == 0
                || at_most_one(x.adjacent & (self.free | y.mask))
                || at_most_one(x.mask & (self.adjacent | y.adjacent)))
    }

    // A forced tile can be peeled regardless of the highest remaining
    // cell. Each route has just one opposite piece and one prefix board.
    // Keep the existence bit even if no residual tile can start.
    fn starters(
        &mut self,
        cache: &mut Prefix,
        x: &mut Route,
        y: &mut Route,
        [a, b]: [bool; 2],
    ) -> u8 {
        let [p, q] = self.pieces;
        let c = catalog();
        let free = self.free;
        let (mx, my) = (x.mask, y.mask);
        let mut starters = match (a, b) {
            (false, false) => return cache.paired(free | mx | my, x, my, Some(&mut y.six)),
            (true, true) => *self
                .five
                .get_or_insert_with(|| cache.rec::<5>(c, free, BAG ^ p ^ q)),
            (true, false) => *y
                .six
                .get_or_insert_with(|| cache.rec::<6>(c, free | my, BAG ^ p)),
            (false, true) => *x
                .six
                .get_or_insert_with(|| cache.rec::<6>(c, free | mx, BAG ^ q)),
        };
        if starters == 0 {
            return 0;
        }
        if a && mx & cache.support != 0 {
            starters |= p;
        }
        if b && my & cache.support != 0 {
            starters |= q;
        }
        starters
    }

    fn admits(&mut self, cache: &mut Prefix, x: &mut Route, y: &mut Route) -> bool {
        let forced = [self.forced(x, y), self.forced(y, x)];
        let starts = self.starters(cache, x, y, forced);
        if !cache.enough(starts) {
            return false;
        }
        // If both are forced either deletion preserves the complete relation.
        let pairs = if forced[0] {
            y.attach(cache, self.free | y.mask, self.pieces[0], x.mask)
        } else if forced[1] {
            x.attach(cache, self.free | x.mask, self.pieces[1], y.mask)
        } else {
            return cache.openings(self.free | x.mask | y.mask);
        };
        pairs.possible(cache.mirrored, false)
    }
}

pub(in crate::search::discovery) struct Suffix {
    first: Prefix,
    initial: u128,
    preserve: Option<SpinProfileId>,
    before: u128,
    allowed: Vec<ForwardBoard>,
    routes: Vec<Route>,
    size: usize,
}
fn vertical_span(piece: PieceKind) -> usize {
    match piece {
        PieceKind::I => 4,
        PieceKind::O => 2,
        _ => 3,
    }
}
fn may_clear(
    preserve: Option<SpinProfileId>,
    piece: PieceKind,
    before: u128,
    m: u128,
    rows: u128,
) -> bool {
    preserve.is_none_or(|profile| {
        tiling::preservation(profile, piece, before, m, rows) != BeforeSpinEvidenceDecision::Rejects
    })
}

// The windows [0, 12) and [8, 20) overlap by four rows. Encode the
// radius-three neighborhood of one cell in both coordinate systems.
// Any connected four-cell footprint containing that cell stays inside.
const WINDOW_START: usize = 8 * 10;
const OVERLAP: usize = BITS - WINDOW_START;
const WINDOW_MASK: u128 = (1 << BITS) - 1;
const NEIGHBORHOOD: [(u128, u128); BITS + WINDOW_START] = {
    let mut masks = [(0, 0); BITS + WINDOW_START];
    let mut i = 0usize;
    while i < masks.len() {
        let mut j = i.saturating_sub(30);
        while j <= i + 30 && j < masks.len() {
            if (i / 10).abs_diff(j / 10) + (i % 10).abs_diff(j % 10) <= 3 {
                if j < BITS {
                    masks[i].0 |= 1 << j;
                }
                if j >= WINDOW_START {
                    masks[i].1 |= 1 << (j - WINDOW_START);
                }
            }
            j += 1;
        }
        i += 1;
    }
    masks
};

impl Prefix {
    // A last lock avoiding each neighborhood cannot change the unique
    // tile that covers the current highest cell. Peel in that order with
    // the *whole* bag available, not just the seed's first six pieces.
    // Stop at any ambiguity. Unsupported forced tiles cannot open a queue.
    fn required_region(&self, mut low: u128, mut high: u128) -> Option<(u128, u128)> {
        let mut supply = BAG;
        let mut blocked = 0;
        let mut region = (0, 0);
        let c = catalog();
        while high != 0 || low != 0 {
            let (window, offset) = if high == 0 {
                (low, 0)
            } else {
                ((low >> WINDOW_START) | (high << OVERLAP), WINDOW_START)
            };
            let top = window.ilog2() as usize;
            let choices = c.options(window, supply, top);
            if choices.count_ones() != 1 {
                break;
            }
            let k = choices.trailing_zeros() as usize;
            let bit = 1 << c.kind[k];
            let mask = c.masks[top][k];
            let (a, b) = NEIGHBORHOOD[top + offset];
            region.0 |= a;
            region.1 |= b;
            if offset == 0 {
                low ^= mask;
            } else {
                low ^= (mask << WINDOW_START) & WINDOW_MASK;
                high ^= mask >> OVERLAP;
            }
            supply ^= bit;
            // The upper window starts above all initial supports.
            if offset != 0 || mask & self.support == 0 {
                blocked |= bit;
                if !self.enough(BAG ^ blocked) {
                    return Some(region);
                }
            }
        }
        None
    }
}

// A split of the last footprint needs two different cells touching the
// prefix, by the same cut argument as PairCovers. Test all translations
// of an orientation together. A clear must fill the first gap of its row.
struct LastFilter {
    region: u128,
    contacts: u128,
    exceptions: u128,
}

impl LastFilter {
    fn new(before: u128, region: u128, contacts: u128, support: u128) -> Self {
        // Before a no-clear suffix every row has a hole. Adding one in
        // each ten-bit lane never carries past the first empty bit.
        debug_assert!(!tiling::has_line(before));
        let gaps = !before & (before + tiling::COLUMN);
        Self {
            region: region | gaps,
            contacts,
            exceptions: gaps | support,
        }
    }

    #[inline]
    fn anchors(&self, pose: &tiling::Pose, anchors: u128) -> u128 {
        let [x, y, z] = pose.offsets;
        let a = self.contacts;
        let (b, c, d) = (a >> x, a >> y, a >> z);
        let two = (a & b) | (c & d) | ((a | b) & (c | d));
        anchors & pose.touching(self.region) & (two | pose.touching(self.exceptions))
    }
}

impl Suffix {
    #[cfg(test)]
    pub(in crate::search::discovery) fn new() -> Self {
        Self::for_field(0, true, None)
    }
    pub(in crate::search::discovery) fn for_field(
        initial: u128,
        mirrored: bool,
        preserve: Option<SpinProfileId>,
    ) -> Self {
        // The support and reflection policy are invariant for the lifetime
        // of the residual-cover cache. Initial cells are never new tiles.
        Self {
            first: Prefix {
                support: FULL | (initial << 10),
                mirrored,
                ..Prefix::new()
            },
            initial,
            preserve,
            before: 0,
            allowed: Vec::new(),
            routes: Vec::new(),
            size: 0,
        }
    }
    pub(in crate::search::discovery) fn at_six(&self, cells: usize) -> bool {
        cells == self.initial.count_ones() as usize + 24
    }
    // A grounded lock gains at most its vertical span, and a deletion
    // cannot increase that bound. Only use a filter that represents
    // every last lock, including those crossing a window boundary.
    pub(in crate::search::discovery) fn allowed(
        &mut self,
        field: ForwardBoard,
        cells: usize,
        pieces: [PieceKind; 2],
        within: bool,
    ) -> Option<&[ForwardBoard]> {
        let height = usize::from(field.occupied_height_10());
        match cells.checked_sub(self.initial.count_ones() as usize)? {
            20 => {
                self.size = 0;
                (height + vertical_span(pieces[0]).max(vertical_span(pieces[1])) <= ROWS)
                    .then(|| self.prepare(tiling::packed(field), pieces, within))
            }
            24 => {
                if height <= ROWS {
                    if let Some(i) = self.bounded_index(tiling::packed(field)) {
                        return Some(&self.routes[i].last);
                    }
                }
                if self.initial >> 50 == 0
                    && height + vertical_span(pieces[0]) <= ROWS + WINDOW_START / 10
                {
                    self.single_last(field, pieces[0]);
                    return Some(&self.allowed);
                }
                None
            }
            _ => None,
        }
    }
    // The top of any four-row shape in [12,20) puts its bottom in
    // [9,20). A second window starting at row 8 therefore contains
    // every such shape and its actual support. Keep high clears for
    // the exact verifier, since low rows can affect their PC status.
    fn single_last(&mut self, field: ForwardBoard, piece: PieceKind) {
        self.allowed.clear();
        let [a, b, c, d] = field.words();
        let low = (u128::from(a) | (u128::from(b) << 64)) & WINDOW_MASK;
        let upper =
            (u128::from(b) >> 16 | (u128::from(c) << 48) | (u128::from(d) << 112)) & WINDOW_MASK;
        let poses = &tiling::catalog()[piece_index(piece)];
        let base = self.initial;
        let mirrored = self.first.mirrored;
        let preserve = self.preserve;
        let free = low ^ base;
        let high = upper >> OVERLAP;
        let last = 1 << piece_index(piece);
        // A forced chain with too few starters also rules out every
        // unsplit last tile. Otherwise compute the six-tile supply once.
        // With an unsplit last tile it can only gain the final identity,
        // and only if that tile touches the original support.
        let (region, support, restrict) =
            if let Some(region) = self.first.required_region(free, high) {
                (region, 0, true)
            } else {
                let six = self.first.residual(free, high, BAG ^ last);
                let support = if self.first.enough(six | last) {
                    self.first.support
                } else {
                    0
                };
                ((!0, !0), support, !self.first.enough(six))
            };
        // Include neighbors immediately above the low window. Every
        // upper-only candidate starts at row 9 or higher, so row 8 is
        // enough to see its lower contacts. Exclude initial cells.
        let near = adjacent(free) | ((high & FULL) << (BITS - 10));
        let lower = LastFilter::new(low, region.0, near, support);
        let higher = LastFilter::new(upper, region.1, adjacent(upper), 0);

        tiling::filtered(
            poses,
            low,
            |pose, anchors| {
                if restrict {
                    lower.anchors(pose, anchors)
                } else {
                    anchors
                }
            },
            |m| {
                let rows = tiling::full_rows(low | m);
                // An unseen cell above the low window may block an upward
                // move or occupy a T corner. Defer boundary clears as well.
                let possible = if rows != 0 {
                    m >> (BITS - 10) != 0 || may_clear(preserve, piece, low, m, rows)
                } else {
                    check_openings(free | m, high, base, mirrored, Some(&mut self.first))
                };
                if possible {
                    self.allowed.push(tiling::board(m));
                }
            },
        );
        tiling::filtered(
            poses,
            upper,
            |pose, anchors| {
                // The top cell must lie beyond the shared four rows.
                let anchors = anchors & (u128::MAX << (OVERLAP - pose.offsets[2] as usize));
                if restrict {
                    higher.anchors(pose, anchors)
                } else {
                    anchors
                }
            },
            |m| {
                let added = (m << WINDOW_START) & WINDOW_MASK;
                if tiling::has_line(upper | m)
                    || check_openings(
                        free | added,
                        high | (m >> OVERLAP),
                        base,
                        mirrored,
                        Some(&mut self.first),
                    )
                {
                    self.allowed.push(ForwardBoard::from_words([
                        0,
                        (m << 16) as u64,
                        (m >> 48) as u64,
                        (m >> 112) as u64,
                    ]));
                }
            },
        );
    }

    // Check the two suffix orders together, before scoring sixth locks.
    // If both poses are already grounded their union is order independent
    // until a clear. Otherwise the second must acquire its support from
    // the first. Actual movement is still evaluated in each order.
    fn prepare(&mut self, b: u128, pieces: [PieceKind; 2], within: bool) -> &[ForwardBoard] {
        self.size = 0;
        let base = self.initial;
        let mirrored = self.first.mirrored;
        let preserve = self.preserve;
        self.before = b;
        self.allowed.clear();
        let [a, z] = pieces.map(|p| &tiling::catalog()[piece_index(p)]);
        let mut covers = PairCovers::new(b ^ base, pieces);
        let mut split = 0;
        for (side, poses) in [a, z].into_iter().enumerate() {
            if side == 1 {
                split = self.size;
            }
            let last_span = vertical_span(pieces[1 - side]);
            tiling::placements(poses, b, |m| {
                if self.size == self.routes.len() {
                    self.routes.push(Route::default())
                }
                let r = &mut self.routes[self.size];
                self.size += 1;
                covers.prepare(r, m);
                let rows = tiling::full_rows(b | m);
                r.clear = rows != 0;
                r.stop = if r.clear {
                    may_clear(preserve, pieces[side], b, m, rows)
                } else {
                    within && from_board((b | m) ^ base, base, mirrored)
                };
                // Only this child may need a seventh lock above the
                // window. Keep the sixth lock and lift its last filter.
                r.unbounded_last = !r.clear && (b | m) >> ((ROWS - last_span) * 10) != 0;
                r.last.clear();
            })
        }
        let cache = &mut self.first;
        let (left, right) = self.routes[..self.size].split_at_mut(split);
        for x in left {
            for y in &mut *right {
                // A clearing or unbounded route reads no seventh-lock list.
                if (x.clear || x.unbounded_last) && (y.clear || y.unbounded_last) {
                    continue;
                }
                if x.mask & y.mask == 0 {
                    let f = b | x.mask | y.mask;
                    let rows = tiling::full_rows(f);
                    if rows == 0 && !covers.admits(cache, x, y) {
                        continue;
                    }
                    if !x.clear
                        && !x.unbounded_last
                        && (rows == 0 || may_clear(preserve, pieces[1], b | x.mask, y.mask, rows))
                    {
                        x.last.push(tiling::board(y.mask));
                    }
                    if !y.clear
                        && !y.unbounded_last
                        && (rows == 0 || may_clear(preserve, pieces[0], b | y.mask, x.mask, rows))
                    {
                        y.last.push(tiling::board(x.mask));
                    }
                }
            }
        }
        for (i, r) in self.routes[..self.size].iter_mut().enumerate() {
            if !r.clear && !r.unbounded_last {
                let next = b | r.mask;
                let free_six = next ^ base;
                let contacts = adjacent(free_six);
                let last = covers.pieces[usize::from(i < split)];
                let supply = BAG ^ last;
                tiling::supported(if i < split { z } else { a }, next, FULL | (b << 10), |m| {
                    let rows = tiling::full_rows(next | m);
                    let keep = if rows != 0 {
                        may_clear(preserve, pieces[usize::from(i < split)], next, m, rows)
                    } else {
                        let free = free_six | m;
                        // This last pose is only grounded by the sixth tile.
                        // A single contact forces its identity in every cover.
                        // Reuse both the six-tile starter union and any
                        // opening relation built for the opposite order.
                        if at_most_one(m & contacts) || at_most_one(adjacent(m) & free_six) {
                            let starts = *r
                                .six
                                .get_or_insert_with(|| cache.rec::<6>(catalog(), free_six, supply));
                            cache.enough(starts)
                                && r.attach(cache, free_six, last, m).possible(mirrored, false)
                        } else {
                            let starts = cache.paired(free, r, m, None);
                            cache.enough(starts) && cache.openings(free)
                        }
                    };
                    if keep {
                        r.last.push(tiling::board(m));
                    }
                });
            }
            if r.stop || r.unbounded_last || !r.last.is_empty() {
                self.allowed.push(tiling::board(r.mask));
            }
        }
        &self.allowed
    }
    fn route(&self, f: u128) -> Option<&Route> {
        self.routes[..self.size]
            .iter()
            .find(|r| self.before | r.mask == f)
    }
    pub(in crate::search::discovery) fn stop(&self, f: u128) -> bool {
        self.route(f).map_or_else(
            || from_board(f ^ self.initial, self.initial, self.first.mirrored),
            |r| r.stop,
        )
    }
    fn bounded_index(&self, f: u128) -> Option<usize> {
        self.routes[..self.size]
            .iter()
            .position(|r| !r.unbounded_last && (self.before | r.mask) == f)
    }
    #[cfg(test)]
    fn last(&self, f: u128) -> Option<&[ForwardBoard]> {
        self.bounded_index(f)
            .map(|i| self.routes[i].last.as_slice())
    }
}

// Reverse one deletion above the packed window. In virtual coordinates a tile
// lies in at most four rows, or five if it straddles the row already removed.
// Enumerate only the tile owning the highest remaining cell. A tile crossing
// the gap cannot be first. Ordinary footprints may always be counted as
// phase-zero candidates here, since this is only a necessary condition.
// Four empty sentinel rows let every anchor use the same five-row window.
const PAD: usize = 4;
const FRAME_ROWS: usize = crate::FORWARD_BOARD_HEIGHT as usize + PAD;

struct SingleCut {
    free: [u16; FRAME_ROWS],
    support: [u16; FRAME_ROWS],
    cut: usize,
    starters: u8,
}

impl SingleCut {
    fn new(initial: ForwardBoard) -> Self {
        let mut support = [0; FRAME_ROWS];
        support[PAD] = FULL as u16;
        for y in 1..crate::FORWARD_BOARD_HEIGHT {
            support[PAD + usize::from(y)] = initial.row_10(y - 1);
        }
        Self {
            free: [0; FRAME_ROWS],
            support,
            cut: 0,
            starters: 0,
        }
    }

    fn add(&mut self, initial: ForwardBoard, frame: ForwardBoard) {
        for y in 0..crate::FORWARD_BOARD_HEIGHT {
            let row = frame.row_10(y);
            let slot = PAD + usize::from(y);
            if row == FULL as u16 {
                self.cut = slot;
            }
            self.free[slot] = row ^ initial.row_10(y);
        }
        self.collect(catalog(), FRAME_ROWS - 1, BAG, 0);
    }

    fn collect(&mut self, c: &Catalog, mut y: usize, supply: u8, ground: u8) {
        while y >= PAD && self.free[y] == 0 {
            y -= 1;
        }
        if y < PAD {
            // Intermediate stops may leave some pieces unused.
            self.starters |= ground;
            return;
        }
        let mut window = 0u128;
        let mut support = 0u128;
        for i in 0..5 {
            window |= u128::from(self.free[y - PAD + i]) << (10 * i);
            support |= u128::from(self.support[y - PAD + i]) << (10 * i);
        }
        let gap = y.wrapping_sub(self.cut);
        let top = window.ilog2() as usize;
        // Test ordinary masks first. For a post-clear shape crossing
        // the gap, compact the window and lift the resulting mask back.
        // Shapes wholly on one side are already covered by the first pass.
        for after in [false, true] {
            let (bits, anchor, below) = if after {
                if !(1..=3).contains(&gap) {
                    break;
                }
                let below = (1u128 << (10 * (4 - gap))) - 1;
                (
                    (window & below) | ((window >> 10) & !below),
                    top - 10,
                    below,
                )
            } else {
                (window, top, 0)
            };
            let mut choices = c.options(bits, supply, anchor);
            while choices != 0 {
                let k = choices.trailing_zeros() as usize;
                choices &= choices - 1;
                let bit = 1 << c.kind[k];
                let mut mask = c.masks[anchor][k];
                if after {
                    if mask & below == 0 {
                        continue;
                    }
                    mask = (mask & below) | ((mask & !below) << 10);
                }
                let starters = if !after && mask & support != 0 {
                    ground | bit
                } else {
                    ground
                };
                let rest = window ^ mask;
                for i in 0..5 {
                    self.free[y - PAD + i] = ((rest >> (10 * i)) & FULL) as u16;
                }
                self.collect(c, y, supply ^ bit, starters);
                for i in 0..5 {
                    self.free[y - PAD + i] = ((window >> (10 * i)) & FULL) as u16;
                }
                if self.starters.count_ones() >= 6 {
                    return;
                }
            }
        }
    }
}

// Both orientations, when permitted, are already in Target's frames.
// If two pieces cannot open any cover, a queue starting with that pair
// refutes universality even with hold. Passing still requires real walks.
pub(in crate::search::discovery) fn single_cut_possible(
    initial: ForwardBoard,
    frames: &[ForwardBoard],
) -> bool {
    let mut run = SingleCut::new(initial);
    frames.iter().any(|&frame| {
        run.add(initial, frame);
        run.starters.count_ones() >= 6
    })
}

// Independent checks of the geometric relaxation. The order reference
// expands all ordered draws instead of using the 21-pair equivalence.
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restored_openings_keep_forward_witnesses_across_one_clear() {
        // Sample actual grounded orders independently of the reverse catalog.
        // Keep only trajectories fitting the compact verifier's frame.
        let mut seed = 0x7ea2_9a46_136f_097du64;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 32) as usize % n
        };
        let mut observed = [0usize; 4];
        let mut poses = Vec::new();
        for base in [0u128, 3, 0x3f, 0x3fe, 0x3fc | (0x3fc << 20)] {
            'order: for _ in 0..2000 {
                let mut order = [0, 1, 2, 3, 4, 5, 6];
                let mut b = base;
                let mut cut: Option<(usize, u32)> = None;
                let mut split = false;
                for i in 0..7 {
                    order.swap(i, i + pick(7 - i));
                    poses.clear();
                    tiling::placements(&tiling::catalog()[order[i]], b, |m| poses.push(m));
                    if poses.is_empty() {
                        continue 'order;
                    }
                    let mask = poses[pick(poses.len())];
                    if let Some((_, y)) = cut {
                        let below = (1u128 << (10 * y)) - 1;
                        split |= mask & below != 0 && mask & !below != 0;
                    }
                    b |= mask;
                    let rows = tiling::full_rows(b);
                    if rows != 0 {
                        if cut.is_some() || rows.count_ones() != 1 {
                            continue 'order;
                        }
                        cut = Some((i, rows.trailing_zeros() / 10));
                        b = tiling::packed(
                            crate::board::place_and_clear(10, 24, tiling::board(b)).0,
                        );
                    }
                }
                let Some((i, y)) = cut else {
                    continue;
                };
                if b >> (BITS - 10) != 0 {
                    continue;
                }
                let below = (1u128 << (10 * y)) - 1;
                let frame = (b & below) | ((b & !below) << 10) | (FULL << (10 * y));
                assert_eq!(frame & base, base);
                let mut out = Openings::default();
                out.add_cut(frame ^ base, base, y);
                assert_ne!(out.pairs.first & (1 << order[0]), 0);
                if !out.may_clear_first {
                    assert_ne!(out.pairs.second[order[0]] & (1 << order[1]), 0);
                    observed[0] += 1;
                }
                if i == 0 {
                    assert!(out.may_clear_first);
                    observed[1] += 1;
                }
                observed[2] += usize::from(split);
                observed[3] += usize::from(base == 0);
            }
        }
        assert!(observed.iter().all(|&n| n > 0), "{observed:?}");
    }

    #[test]
    fn top_projection_rejects_a_tile_before_it_isolates_its_neighbor() {
        let c = catalog();
        let vertical = (1u128 << 34) | (1 << 24) | (1 << 14) | (1 << 4);
        // Cell 33 only touches cell 34. The I fits, but taking it
        // strands cell 33 even if every cell outside the window is free.
        let free = vertical | (1 << 33) | 0b111;
        assert!(!isolated(free));
        let k = c.masks[34].iter().position(|&m| m == vertical).unwrap();
        assert_ne!(c.options(free, BAG, 34) & (1 << k), 0);
        assert_eq!(c.complete_options(free, BAG, 34) & (1 << k), 0);
    }

    #[test]
    fn top_projection_preserves_all_local_bit_patterns_and_pair_covers() {
        let c = catalog();
        let bits = [27, 28, 29, 18, 19, 20, 21, 22, 9, 10, 11, 0];
        for pattern in 0usize..4096 {
            let window = bits.iter().enumerate().fold(0u32, |w, (i, &bit)| {
                w | (((pattern >> i) & 1) as u32) << bit
            });
            assert_eq!(vicinity(window), pattern);
            assert_eq!(vicinity(window | (1 << 30)), pattern);
        }
        let mut pairs = Vec::new();
        for (p, poses) in tiling::catalog().iter().enumerate() {
            for pose in poses {
                pose.contained((1 << 40) - 1, |mask| pairs.push((1u8 << p, mask)));
            }
        }
        for &(p, first) in &pairs {
            for &(q, second) in &pairs {
                if p == q || first & second != 0 || first < second {
                    continue;
                }
                for shift in [0, 40, 80] {
                    let free = (first | second) << shift;
                    let top = free.ilog2() as usize;
                    let k = c.masks[top]
                        .iter()
                        .position(|&m| m == first << shift)
                        .unwrap();
                    assert_ne!(c.complete_options(free, p | q, top) & (1 << k), 0);
                }
            }
        }
    }

    #[test]
    fn every_in_bounds_shape_and_hole_matches_the_window() {
        let c = catalog();
        for (p, poses) in tiling::catalog().iter().enumerate() {
            assert_eq!(piece_index(tiling::PIECES[p]), p);
            for &pose in poses {
                pose.contained((1 << BITS) - 1, |m| {
                    let top = m.ilog2() as usize;
                    let choices = c.options(m, 1 << p, top);
                    assert_eq!(choices.count_ones(), 1);
                    assert_eq!(c.masks[top][choices.trailing_zeros() as usize], m);
                    assert_eq!(c.options(m, BAG ^ (1 << p), top), 0);
                    let mut cells = m;
                    while cells != 0 {
                        let cell = cells.isolate_lowest_one();
                        assert_eq!(c.options(m ^ cell, BAG, top), 0);
                        cells ^= cell;
                    }
                    let r = tiling::mirror(m);
                    assert_eq!(
                        c.options(r, 1 << MIRROR[p], r.ilog2() as usize)
                            .count_ones(),
                        1
                    );
                });
            }
        }
    }
    #[test]
    fn every_first_triple_must_admit_two_consecutive_placements() {
        let mut seed = 13911u64;
        let mut flags = [false; 2];
        for _ in 0..512 {
            let mut o = Openings::default();
            for (i, q) in o.pairs.second.iter_mut().enumerate() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                *q = (seed >> 57) as u8 & !(1 << i);
                if *q != 0 {
                    o.pairs.first |= 1 << i;
                }
            }
            let edge = |a: usize, b: usize| {
                o.pairs.second[a] & (1 << b) != 0
                    || o.pairs.second[MIRROR[a]] & (1 << MIRROR[b]) != 0
            };
            let mut all = true;
            for a in 0..7 {
                for b in 0..7 {
                    for c in 0..7 {
                        if a != b && a != c && b != c {
                            all &= edge(a, b) || edge(b, a) || edge(a, c) || edge(b, c);
                        }
                    }
                }
            }
            assert_eq!(o.possible(true), all);
            flags[usize::from(all)] = true;
        }
        assert_eq!(flags, [true; 2]);
    }

    #[test]
    fn a_vertical_i_can_cross_any_deleted_row_only_after_the_clear() {
        // O fills the two holes of the restored row. The isolated I spans
        // four physical rows, split in every possible way by this gap.
        for top in [4, 12, 23] {
            for gap in 1..=3 {
                let cut = top - gap;
                let mut initial = ForwardBoard::EMPTY;
                for x in 2..10 {
                    initial.insert(10 * cut + x);
                }
                // Support O from below without supporting the I.
                if cut > 1 {
                    initial.insert(10 * (cut - 2));
                }
                let mut frame = initial;
                for y in [cut - 1, cut] {
                    frame.insert(10 * y);
                    frame.insert(10 * y + 1);
                }
                for y in top - 4..=top {
                    if y != cut {
                        frame.insert(10 * y + 5);
                    }
                }
                let mut run = SingleCut::new(initial);
                run.add(initial, frame);
                assert_eq!(run.starters, 1 << piece_index(PieceKind::O));
            }
        }
    }

    #[test]
    fn high_prefix_cache_agrees_with_all_opening_edges() {
        let positive = 0x2008_0601_0040_1004_131f_7f9du128;
        let mut cases = [false; 2];
        for base in [0, 0x0040_381e_1fc7, 1u128 << 42] {
            for mirrored in [true, false] {
                let start = tiling::board(base);
                let mut cache = Suffix::for_field(base, mirrored, None).first;
                // 24 lower cells with a detached vertical I. Move it
                // through the word boundaries and the 12-row boundary.
                let mut fields = vec![tiling::board(positive), tiling::board(0x07f3_ffef)];
                let lower = 0x07f3_ffefu128;
                for y in 8..=20 {
                    for x in 0..10 {
                        let mut field = start;
                        for i in 0..32 {
                            if lower & (1 << i) != 0 {
                                field.insert(50 + i);
                            }
                        }
                        for h in y..y + 4 {
                            field.insert(10 * h + x);
                        }
                        fields.push(field);
                    }
                }
                for field in fields {
                    let expected = tall(field, start, mirrored);
                    cases[usize::from(expected)] = true;
                    assert_eq!(
                        tall_check(field, start, mirrored, Some(&mut cache)),
                        expected
                    );
                }
            }
        }
        assert_eq!(cases, [true; 2]);
    }

    // Translate every footprint one cell at a time, independently of
    // bit-parallel anchors, window clipping and the six-piece cache.
    fn direct_locks(before: ForwardBoard, p: usize) -> Vec<(ForwardBoard, bool)> {
        let mut locks = Vec::new();
        for pose in &tiling::catalog()[p] {
            let first = pose.cells.trailing_zeros();
            let indices =
                [0, pose.offsets[0], pose.offsets[1], pose.offsets[2]].map(|d| (first + d) as u16);
            let width = 1 + indices.iter().map(|i| i % 10).max().unwrap();
            for y in 0..=u16::from(before.occupied_height_10()) {
                for x in 0..=10 - width {
                    let cells = indices.map(|i| i + 10 * y + x);
                    if cells.iter().any(|&i| before.contains(i))
                        || !cells.iter().any(|&i| i < 10 || before.contains(i - 10))
                    {
                        continue;
                    }
                    let mut mask = ForwardBoard::EMPTY;
                    for i in cells {
                        mask.insert(i);
                    }
                    let (_, _, count) = crate::board::place_and_clear(
                        10,
                        crate::FORWARD_BOARD_HEIGHT,
                        before.union(mask),
                    );
                    locks.push((mask, count != 0));
                }
            }
        }
        locks
    }

    #[test]
    fn last_masks_agree_with_direct_translation_and_complete_covers() {
        let mut seed = 31197u64;
        let mut covered = [false; 6];
        for (base, mirror) in [
            (0, true),
            (0x30, false),
            (0x0040_381e_1fc7, false),
            (0x30 << 40, true),
        ] {
            let start = tiling::board(base);
            let mut suffix = Suffix::for_field(base, mirror, None);
            for (last, &piece) in tiling::PIECES.iter().enumerate() {
                for trial in 0..12 {
                    let mut before = start;
                    for p in (0..7).filter(|&i| i != last) {
                        let mut locks = direct_locks(before, p);
                        locks.retain(|&(m, clear)| {
                            !clear
                                && usize::from(m.occupied_height_10()) + vertical_span(piece) <= 20
                        });
                        if trial % 3 == 0 {
                            locks.sort_by_key(|&(m, _)| std::cmp::Reverse(m.occupied_height_10()));
                            locks.truncate(3);
                        }
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                        before = before.union(locks[(seed >> 32) as usize % locks.len()].0);
                    }
                    let [a, b, c, ..] = before.words();
                    let low = u128::from(a) | (u128::from(b) << 64);
                    let high = (low >> BITS) | (u128::from(c) << (128 - BITS));
                    covered[5] |= suffix
                        .first
                        .required_region((low & WINDOW_MASK) ^ base, high)
                        .is_some();
                    suffix.single_last(before, piece);
                    let mut expected = Vec::new();
                    for (mask, clear) in direct_locks(before, last) {
                        let h = mask.occupied_height_10();
                        covered[0] |= h == 12;
                        covered[1] |= h == 13;
                        covered[2] |= h == 20;
                        let keep = clear || tall(before.union(mask), start, mirror);
                        covered[3] |= clear;
                        covered[4] |= keep && !clear;
                        if keep {
                            expected.push(mask);
                        }
                    }
                    expected.sort_unstable();
                    suffix.allowed.sort_unstable();
                    assert_eq!(suffix.allowed, expected, "{before:?}, {piece:?}");
                }
            }
        }
        assert_eq!(covered, [true; 6]);
    }

    #[test]
    fn a_tall_prefix_cannot_reuse_a_previous_last_filter() {
        let mut check = Suffix::new();
        let pair = [PieceKind::I, PieceKind::T];
        let low = 0x0f_0f0f_f0f0_u128;
        assert_eq!(low.count_ones(), 20);
        assert!(check.allowed(tiling::board(low), 20, pair, true).is_some());
        let child = low | check.routes[0].mask;
        assert!(check.last(child).is_some());
        let mut tall = tiling::board(low);
        tall.insert(230);
        assert!(check.allowed(tall, 20, pair, true).is_none());
        assert!(check.last(child).is_none());
        assert!(tiling::frame(tall, 28).is_none());
    }

    // Independent of the residual cache and the isolation filter. Even a
    // tiling with no original support must carry the existence bit.
    fn enumerate_starters(free: u128, supply: u8, support: u128) -> u8 {
        if free == 0 {
            assert_eq!(supply, 0);
            return 128;
        }
        let mut starts = 0;
        at_top(free, free.ilog2() as usize, |kind, tile| {
            let bit = 1u8 << kind;
            if supply & bit != 0 {
                let child = enumerate_starters(free ^ tile, supply ^ bit, support);
                starts |= child;
                if child != 0 && tile & support != 0 {
                    starts |= bit;
                }
            }
        });
        starts
    }

    fn top_choice(top: usize, tiles: &[u128; 7]) -> u32 {
        let tile = tiles.iter().find(|&&m| m & (1 << top) != 0).unwrap();
        1 << catalog().masks[top].iter().position(|m| m == tile).unwrap()
    }

    #[test]
    fn cached_choices_preserve_whole_covers_and_their_order() {
        let c = catalog();
        let mut prefix = Prefix::new();
        let mut seen = [false; 3];
        // Translate each residual above the ground as well. A nonempty
        // cover with no starter is still a successful child of its parent.
        for kinds in (1u8..=BAG).filter(|m| m.count_ones() >= 2) {
            for shift in [0, 40, 80] {
                let size = kinds.count_ones() * 4;
                for width in 4..=9 {
                    if shift / 10 + (size - 1) / width >= ROWS as u32 {
                        continue;
                    }
                    let free = (0..size).fold(0u128, |acc, i| {
                        acc | (1u128 << (shift + 10 * (i / width) + i % width))
                    });
                    let walk = |prior: Option<&Prefix>| {
                        let mut result = Vec::new();
                        c.walk(
                            free,
                            kinds,
                            0,
                            FULL,
                            &mut [0; 7],
                            prior,
                            &mut |remaining, ground, tiles| {
                                assert_eq!(remaining, 0);
                                result.push((ground, *tiles));
                                false
                            },
                        );
                        result
                    };
                    let expected = walk(None);
                    let result = match kinds.count_ones() {
                        2 => prefix.rec::<2>(c, free, kinds),
                        3 => prefix.rec::<3>(c, free, kinds),
                        4 => prefix.rec::<4>(c, free, kinds),
                        5 => prefix.rec::<5>(c, free, kinds),
                        6 => prefix.rec::<6>(c, free, kinds),
                        7 => prefix.rec::<7>(c, free, kinds),
                        _ => unreachable!(),
                    };
                    assert_eq!(result, enumerate_starters(free, kinds, FULL));
                    assert_eq!(walk(Some(&prefix)), expected);
                    if let Some(summary) = prefix.lookup(free, kinds) {
                        seen[if expected.is_empty() {
                            0
                        } else if result == 128 {
                            1
                        } else {
                            2
                        }] = true;
                        let top = free.ilog2() as usize;
                        let mut viable = 0;
                        for (_, tiles) in &expected {
                            viable |= top_choice(top, tiles);
                        }
                        assert_eq!(summary.choices(), viable);
                        // Evict this entry and leave unrelated payload behind.
                        let (index, _) = Prefix::location(free, kinds);
                        prefix.keys[index] = 0;
                        prefix.values[index] = CoverSummary(u32::MAX);
                        assert_eq!(walk(Some(&prefix)), expected);
                    }
                }
            }
        }
        assert_eq!(seen, [true; 3]);
    }

    #[test]
    fn residual_hits_check_high_rows_and_inventory() {
        let mut cache = Prefix::new();
        let kinds = (1 << piece_index(PieceKind::O)) | (1 << piece_index(PieceKind::I));
        let bottom = 3 | (3 << 10);
        let a = bottom | (15u128 << 110);
        let b = bottom | (15u128 << 111);
        // Both horizontal I positions fall outside the bits used for
        // indexing. They remain distinct in the full key.
        assert_eq!(Prefix::location(a, kinds).0, Prefix::location(b, kinds).0);
        for (free, other) in [(a, b), (b, a), (a, b)] {
            assert!(cache.lookup(free, kinds).is_none());
            let expected = enumerate_starters(free, kinds, FULL);
            assert_ne!(expected, 0);
            assert_eq!(cache.rec::<2>(catalog(), free, kinds), expected);
            assert_eq!(cache.lookup(free, kinds).unwrap().starters(), expected);
            assert!(cache.lookup(other, kinds).is_none());
            assert!(cache.lookup(free, BAG).is_none());
        }
    }

    #[test]
    fn isolation_distinguishes_rows_and_word_boundaries() {
        for i in 0..BITS {
            for j in i + 1..BITS {
                let adjacent = (i / 10).abs_diff(j / 10) + (i % 10).abs_diff(j % 10) == 1;
                assert_eq!(isolated((1u128 << i) | (1u128 << j)), !adjacent, "{i} {j}");
            }
        }
    }

    fn assert_paired_choices(cache: &Prefix, free: u128) {
        let summary = cache.lookup(free, BAG).unwrap();
        let top = free.ilog2() as usize;
        let mut viable = 0;
        covers(free, |_, tiles| {
            viable |= top_choice(top, tiles);
            false
        });
        assert_eq!(summary.choices(), viable);
    }

    #[test]
    fn forced_pairs_preserve_every_starter_and_cover_existence() {
        assert_eq!(adjacent(1 << 9) & (1 << 10), 0);
        assert_eq!(adjacent(1 << 10) & (1 << 9), 0);

        let mut branches = [false; 4];
        let mut left = Vec::<Route>::new();
        let mut right = Vec::<Route>::new();
        let pieces = [PieceKind::T, PieceKind::S];
        // Reuse the route slots across two different support masks and
        // an artificial disconnected prefix with no guaranteed cover.
        let disconnected = (0..20).fold(0u128, |b, i| b | (1u128 << (i / 5 * 20 + i % 5 * 2)));
        for (base, before) in [
            (0, 0x6038_0f43_d0e6u128),
            (0x0040_381e_1fc7, 0x0080_e008_0210_8760_fe7f_9fc7),
            (0, disconnected),
        ] {
            let mut cache = Suffix::for_field(base, base == 0, None).first;
            let mut covers = PairCovers::new(before ^ base, pieces);
            for (piece, slots) in pieces.into_iter().zip([&mut left, &mut right]) {
                let mut n = 0;
                tiling::placements(&tiling::catalog()[piece_index(piece)], before, |m| {
                    if n == slots.len() {
                        slots.push(Route::default());
                    }
                    covers.prepare(&mut slots[n], m);
                    n += 1;
                });
                slots.truncate(n);
            }
            for x in &mut left {
                for y in &mut right {
                    let board = before | x.mask | y.mask;
                    if x.mask & y.mask != 0 || tiling::has_line(board) {
                        continue;
                    }
                    let branch =
                        usize::from(covers.forced(x, y)) + 2 * usize::from(covers.forced(y, x));
                    branches[branch] = true;
                    let expected = enumerate_starters(board ^ base, BAG, cache.support);
                    let forced = [branch & 1 != 0, branch & 2 != 0];
                    assert_eq!(
                        covers.starters(&mut cache, x, y, forced),
                        expected,
                        "{board:x}"
                    );
                    if branch == 0 {
                        assert_paired_choices(&cache, board ^ base);
                    } else if expected != 0 {
                        let mut reference = Openings::default();
                        catalog().visit(board ^ base, BAG, 0, cache.support, &mut reference, None);
                        if forced[0] {
                            assert_eq!(
                                y.attach(&cache, covers.free | y.mask, covers.pieces[0], x.mask),
                                reference.pairs
                            );
                        }
                        if forced[1] {
                            assert_eq!(
                                x.attach(&cache, covers.free | x.mask, covers.pieces[1], y.mask),
                                reference.pairs
                            );
                        }
                    }
                }
                // The last piece gains its first support only after x.
                // Exercise x's cached value across both orderings.
                let next = before | x.mask;
                if !tiling::has_line(next) {
                    tiling::supported(
                        &tiling::catalog()[piece_index(pieces[1])],
                        next,
                        FULL | (before << 10),
                        |m| {
                            if tiling::has_line(next | m) {
                                return;
                            }
                            let free = (next | m) ^ base;
                            let expected = enumerate_starters(free, BAG, cache.support);
                            assert_eq!(cache.paired(free, x, m, None), expected, "{free:x}");
                            assert_paired_choices(&cache, free);
                            let six = next ^ base;
                            if expected != 0
                                && (at_most_one(m & adjacent(six))
                                    || at_most_one(six & adjacent(m)))
                            {
                                let mut reference = Openings::default();
                                catalog().visit(free, BAG, 0, cache.support, &mut reference, None);
                                assert_eq!(
                                    x.attach(&cache, six, covers.pieces[1], m),
                                    reference.pairs
                                );
                            }
                        },
                    );
                }
            }
        }
        assert!(branches.into_iter().all(|seen| seen));
    }

    #[test]
    fn both_suffix_orders_match_direct_expansion() {
        let mut check = Suffix::new();
        let mut coverage = [false; 5];
        let mut rng = 29319u64;
        for i in 0..84 {
            // Cycle through all 21 unordered pairs. Generate independent
            // supported five-lock prefixes without requiring an SRS path.
            let a = i % 7;
            let b = (a + 1 + (i / 7) % 3) % 7;
            let mut before = 0;
            for p in (0..7).filter(|&p| p != a && p != b) {
                let mut options = vec![];
                tiling::placements(&tiling::catalog()[p], before, |m| {
                    if !tiling::has_line(before | m) {
                        options.push(m)
                    }
                });
                if options.is_empty() {
                    break;
                }
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                before |= options[(rng >> 32) as usize % options.len()];
            }
            if before.count_ones() != 20 {
                continue;
            }
            let within = i < 42;
            let allowed = check
                .prepare(before, [tiling::PIECES[a], tiling::PIECES[b]], within)
                .to_vec();
            let mut total = 0;
            for (p, q) in [(a, b), (b, a)] {
                tiling::placements(&tiling::catalog()[p], before, |m| {
                    let f = before | m;
                    let has = allowed.contains(&tiling::board(m));
                    total += usize::from(has);
                    if tiling::has_line(f) {
                        coverage[0] = true;
                        assert!(has);
                        return;
                    }
                    let stop = within && possible(f);
                    assert_eq!(check.stop(f), stop);
                    if usize::from(tiling::board(f).occupied_height_10())
                        + vertical_span(tiling::PIECES[q])
                        > ROWS
                    {
                        assert!(has && check.last(f).is_none());
                        return;
                    }
                    let last = check.last(f).unwrap();
                    let mut n = 0;
                    tiling::placements(&tiling::catalog()[q], f, |v| {
                        let full = f | v;
                        let clears = tiling::has_line(full);
                        let accept = clears || possible(full);
                        if accept {
                            n += 1;
                            coverage[if clears {
                                1
                            } else if v & (FULL | (before << 10)) == 0 {
                                2
                            } else {
                                3
                            }] = true;
                        }
                        assert_eq!(last.contains(&tiling::board(v)), accept);
                    });
                    assert_eq!(last.len(), n);
                    assert_eq!(has, stop || n > 0);
                    coverage[4] |= !has;
                });
            }
            assert_eq!(total, allowed.len());
        }
        assert_eq!(coverage, [true; 5]);
    }
}
