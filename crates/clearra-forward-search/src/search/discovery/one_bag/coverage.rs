//! Supply coverage for one exact tiling at a time. With k locks used,
//! n = 7-k pieces remain in the input, including any unused by the tiling.
//! The two playable draws are unordered. The other n-2 retain their order.
//! For k >= 2 this quotient has at most 5!/2 = 60 elements.
const FIVE: u64 = (1 << 60) - 1;
const FOUR: u64 = (1 << 12) - 1;
const THREE: u64 = 7;
const TAILS: u32 = (1 << 24) - 1;

// Lexicographic pair rank, followed by lexicographic tail rank. Names are
// the ranks of the remaining pieces in the original piece-index order.
const fn pair(n: usize, a: usize, b: usize) -> usize {
    let (i, j) = if a < b { (a, b) } else { (b, a) };
    i * (2 * n - i - 1) / 2 + (j - i - 1)
}

// Pull a child mask back through playing p. Before the lock the available
// pair is {p,h} and the next draw is d. Afterwards it is {h,d}. Removing
// those three names leaves the same ordered tail in both descriptions.
const fn lift(n: usize, p: usize, child: u64) -> u64 {
    let width = if n == 5 { 2 } else { 1 }; // (n-3)!
    let mut result = 0;
    let mut h = 0;
    while h < n {
        if h != p {
            let mut d = 0;
            while d < n {
                if d != p && d != h {
                    let a = h - (h > p) as usize;
                    let b = d - (d > p) as usize;
                    let draw = b - (b > a) as usize;
                    let src = pair(n - 1, a, b) * width;
                    let dst = (pair(n, p, h) * (n - 2) + draw) * width;
                    result |= ((child >> src) & ((1 << width) - 1)) << dst;
                }
                d += 1;
            }
        }
        h += 1;
    }
    result
}

// Lifting distributes over union. Two six-bit lookups replace a 4,096
// entry table per choice. All tables are shared immutable program data.
struct Transfers {
    five: [[[u64; 64]; 2]; 5],
    four: [[u64; 8]; 4],
    three: [u64; 3],
    shifts: [[u8; 4]; 5],
}

static TRANSFERS: Transfers = {
    let mut t = Transfers {
        five: [[[0; 64]; 2]; 5],
        four: [[0; 8]; 4],
        three: [0; 3],
        shifts: [[0; 4]; 5],
    };
    let mut p = 0;
    while p < 5 {
        let mut i = 0;
        while i < 64 {
            t.five[p][0][i] = lift(5, p, i as u64);
            t.five[p][1][i] = lift(5, p, (i as u64) << 6);
            if p < 4 && i < 8 {
                t.four[p][i] = lift(4, p, i as u64);
            }
            if i < 4 {
                t.shifts[p][i] = (pair(5, p, i + (i >= p) as usize) * 6) as u8;
            }
            i += 1;
        }
        if p < 3 {
            t.three[p] = lift(3, p, 1);
        }
        p += 1;
    }
    t
};

// Rank five remaining draws exactly as in lift(): unordered pair,
// then three ordered names. For each blocked pair, record the draws in
// which both precede every member of an external support set.
static STALL: [[u64; 32]; 10] = {
    let mut t = [[0u64; 32]; 10];
    let mut bit = 1u64;
    let mut a = 0;
    while a < 5 {
        let mut b = a + 1;
        while b < 5 {
            let mut c = 0;
            while c < 5 {
                let mut d = 0;
                while d < 5 {
                    if c != a && c != b && d != a && d != b && d != c {
                        let order = [a, b, c, d, 10 - a - b - c - d];
                        let mut unseen = 31;
                        let mut j = 0;
                        while j < 5 {
                            unseen ^= 1 << order[j];
                            let mut i = 0;
                            while i < j {
                                t[pair(5, order[i], order[j])][unseen] |= bit;
                                i += 1;
                            }
                            j += 1;
                        }
                        bit <<= 1;
                    }
                    d += 1;
                }
                c += 1;
            }
            b += 1;
        }
        a += 1;
    }
    // If all unseen names come later, every subset does too.
    let mut p = 0;
    while p < 10 {
        let mut mask = 31usize;
        while mask != 0 {
            let mut rest = mask;
            while rest != 0 {
                let b = rest & rest.wrapping_neg();
                t[p][mask ^ b] |= t[p][mask];
                rest ^= b;
            }
            mask -= 1;
        }
        p += 1;
    }
    assert!(bit == 1 << 60);
    t
};

// Remove a pair of locked identities while preserving the order of
// the other five. Both bits are absent in the queried set.
#[inline]
fn compact(set: u8, locked: u8) -> u8 {
    let first = locked.isolate_lowest_one();
    let last = locked ^ first;
    (set & (first - 1)) | ((set & (last - first)) >> 1) | ((set & !(last - 1)) >> 2)
}

// Ready edges have a constructive witness (or are sufficient for the
// relaxed pass). Pending edges need a physical check before their result
// can contribute. Keep the parent data by value across recursive calls.
pub(super) struct Choices<T> {
    pub(super) ready: u8,
    pub(super) pending: u8,
    pub(super) parent: T,
}

struct Local<'a> {
    active: u8,
    tiles: &'a [u128; 7],
    seen: u128,
    masks: &'a mut [u64; 128],
}

impl Local<'_> {
    fn solve<T>(
        &mut self,
        used: u8,
        board: u128,
        choices: &mut impl FnMut(u8, u128) -> Choices<T>,
        confirm: &mut impl FnMut(&T, usize) -> bool,
    ) -> u64 {
        let key = 1u128 << used;
        if self.seen & key != 0 {
            return self.masks[used as usize];
        }
        self.seen |= key;
        let depth = used.count_ones();
        let all = match depth {
            2 => FIVE,
            3 => FOUR,
            4 => THREE,
            _ => 1,
        };
        let mut won = 0;
        if used == self.active {
            won = all;
        } else {
            let edges = choices(used, board);
            // A suffix depends only on its placed subset. It is valid to
            // compute its contribution before testing the incoming edge.
            // If that contribution is empty or dominated, skip the test.
            'classes: for group in [edges.ready, edges.pending] {
                let mut moves = group & self.active & !used;
                while moves != 0 {
                    let bit = moves.isolate_lowest_one();
                    moves ^= bit;
                    let piece = bit.trailing_zeros() as usize;
                    let child = self.solve(used | bit, board | self.tiles[piece], choices, confirm);
                    if child == 0 {
                        continue;
                    }
                    let p = ((bit - 1) & !used).count_ones() as usize;
                    let offered = match depth {
                        2 => {
                            let t = &TRANSFERS.five[p];
                            t[0][child as usize & 63] | t[1][(child >> 6) as usize]
                        }
                        3 => TRANSFERS.four[p][child as usize],
                        4 => TRANSFERS.three[p],
                        _ => 1,
                    };
                    if offered & !won != 0
                        && (edges.ready & bit != 0 || confirm(&edges.parent, piece))
                    {
                        won |= offered;
                        if won == all {
                            break 'classes;
                        }
                    }
                }
            }
        }
        self.masks[used as usize] = won;
        won
    }
}

// Group P7 inputs by the unordered first three draws. There are three
// possible opening pairs per triple and 24 permutations of the last four.
const TRIPLES: [[usize; 3]; 35] = {
    let mut groups = [[0; 3]; 35];
    let mut g = 0;
    let mut a = 0;
    while a < 7 {
        let mut b = a + 1;
        while b < 7 {
            let mut c = b + 1;
            while c < 7 {
                groups[g] = [a, b, c];
                g += 1;
                c += 1;
            }
            b += 1;
        }
        a += 1;
    }
    groups
};

// For each opening triple, index the reflected four-draw tail in
// lexicographic order among the other triple's remaining identities.
// This table concerns supply only. It never reflects a physical lock.
fn reflected_tails() -> &'static [[u32; 24]; 35] {
    use super::opening::MIRROR;
    static TABLE: std::sync::OnceLock<[[u32; 24]; 35]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        TRIPLES.map(|triple| {
            let mut rest = (0..7).filter(|p| !triple.contains(p));
            let names: [usize; 4] = std::array::from_fn(|_| rest.next().unwrap());
            std::array::from_fn(|mut index| {
                let mut pool = names;
                let mut reflected = [0; 4];
                for (i, step) in [6, 2, 1, 1].into_iter().enumerate() {
                    let slot = index / step;
                    index %= step;
                    reflected[i] = MIRROR[pool[slot]];
                    pool.copy_within(slot + 1..4 - i, slot);
                }
                let mut rank = 0;
                for i in 0..4 {
                    rank = rank * (4 - i)
                        + reflected[i + 1..]
                            .iter()
                            .filter(|&&v| v < reflected[i])
                            .count();
                }
                1 << rank
            })
        })
    })
}

#[derive(Default)]
pub(super) struct Coverage {
    // Each bit comes from one complete path, including both opening locks.
    // No intermediate physical state is shared between tilings.
    orders: [[u64; 7]; 7],
    starters: u8,
    checked: usize,
    redundant: [u8; 7],
}

impl Coverage {
    // Support is monotone in a fixed, no-clear tiling. Two currently
    // unsupported draws stop play iff they arrive before all their
    // external supporters. At the first stop every earlier draw except
    // this pair has locked. A single last draw is checked up front.
    pub(super) fn support(&mut self, floor: u8, out: [u8; 7], visited: &mut u64) -> bool {
        use super::tiling::BAG;
        if self.checked == TRIPLES.len() {
            return true;
        }
        *visited += 1;
        if floor == 0 {
            return false;
        }
        let mut pred = [0u8; 7];
        for (i, &targets) in out.iter().enumerate() {
            let mut lifted = targets & !floor;
            while lifted != 0 {
                let j = lifted.trailing_zeros() as usize;
                lifted &= lifted - 1;
                pred[j] |= 1 << i;
            }
        }
        if pred
            .iter()
            .enumerate()
            .any(|(p, &s)| s == 0 && floor & (1 << p) == 0)
        {
            return false;
        }
        let mut changed = false;
        let mut first = floor;
        while first != 0 {
            let x = first.isolate_lowest_one();
            first ^= x;
            let a = x.trailing_zeros() as usize;
            let mut second = first | (out[a] & !floor);
            while second != 0 {
                let y = second.isolate_lowest_one();
                second ^= y;
                let b = y.trailing_zeros() as usize;
                let reverse = y & floor != 0;
                if self.orders[a][b] == FIVE && (!reverse || self.orders[b][a] == FIVE) {
                    continue;
                }
                *visited += 1;
                let mut missing = BAG & !(floor | out[a] | out[b]);
                let locked = x | y;
                let mut wins = FIVE;
                while missing != 0 && wins != 0 {
                    let p = missing.isolate_lowest_one();
                    missing ^= p;
                    let mut others = missing;
                    while others != 0 {
                        let q = others.isolate_lowest_one();
                        others ^= q;
                        let supports = (pred[p.trailing_zeros() as usize]
                            | pred[q.trailing_zeros() as usize])
                            & !(p | q);
                        let i = ((p - 1) & !locked).count_ones() as usize;
                        let j = ((q - 1) & !locked).count_ones() as usize;
                        wins &= !STALL[pair(5, i, j)][compact(supports, locked) as usize];
                    }
                }
                if wins & !self.orders[a][b] != 0 {
                    self.orders[a][b] |= wins;
                    self.starters |= x;
                    changed = true;
                }
                if reverse && wins & !self.orders[b][a] != 0 {
                    self.orders[b][a] |= wins;
                    self.starters |= y;
                    changed = true;
                }
            }
        }
        changed && self.complete()
    }

    // For triple {a,b,c} and a fixed tail, let X,Y,Z be the proven
    // first locks. Another path beginning ab can only add X. It cannot
    // help if X is already true, or if Y and Z already cover all three
    // opening pairs. When this holds for every c and tail, the entire
    // ab suffix can be retired permanently. Never propagate this fact as
    // a physical win: the exact masks also feed the reflection test.
    #[inline]
    fn needs_second(&mut self, a: usize, b: usize) -> bool {
        if self.orders[a][b] == FIVE || self.redundant[a] & (1 << b) != 0 {
            return false;
        }
        // For sparse covers the regular suffix DP is usually cheaper.
        if self.starters.count_ones() < 6 {
            return true;
        }
        for c in 0..7 {
            if c == a || c == b {
                continue;
            }
            let missing = TAILS & !self.start(a, b, c);
            if missing != 0
                && (missing & self.start(b, a, c) & self.start(c, a, b)) != missing
            {
                return true;
            }
        }
        self.redundant[a] |= 1 << b;
        false
    }

    pub(super) fn include<T>(
        &mut self,
        active: u8,
        base: u128,
        tiles: &[u128; 7],
        masks: &mut [u64; 128],
        mut choices: impl FnMut(u8, u128) -> Choices<T>,
        mut confirm: impl FnMut(&T, usize) -> bool,
    ) -> bool {
        if self.checked == TRIPLES.len() {
            return true;
        }
        let mut local = Local {
            active,
            tiles,
            seen: 0,
            masks,
        };
        let mut changed = false;
        let root = choices(0, base);
        let mut first = (root.ready | root.pending) & active;
        while first != 0 {
            let x = first.isolate_lowest_one();
            first ^= x;
            let a = x.trailing_zeros() as usize;
            // Check the first lock before entering a whole opening branch.
            if root.ready & x == 0 && !confirm(&root.parent, a) {
                continue;
            }
            if x == active {
                // Already ended on the first lock. Any continuation works.
                self.orders[a].fill(FIVE);
                self.starters |= x;
                changed = true;
                continue;
            }
            let after = base | tiles[a];
            let edges = choices(x, after);
            let mut second = (edges.ready | edges.pending) & active & !x;
            while second != 0 {
                let y = second.isolate_lowest_one();
                second ^= y;
                let b = y.trailing_zeros() as usize;
                if !self.needs_second(a, b) {
                    continue;
                }
                let mask = local.solve(x | y, after | tiles[b], &mut choices, &mut confirm);
                if mask & !self.orders[a][b] != 0
                    && (edges.ready & y != 0 || confirm(&edges.parent, b))
                {
                    self.orders[a][b] |= mask;
                    self.starters |= x;
                    changed = true;
                }
            }
        }
        changed && self.complete()
    }

    // The survivor of the first three draws is paired with the fourth.
    // Each partner selects a six-bit block. The remaining three draws
    // have the same lexicographic order regardless of which two locked.
    #[inline]
    fn tails(&self, a: usize, b: usize, survivor: usize) -> u32 {
        let mask = self.orders[a][b];
        let rank = survivor - (a < survivor) as usize - (b < survivor) as usize;
        let [i, j, k, l] = TRANSFERS.shifts[rank];
        (((mask >> i) & 63)
            | (((mask >> j) & 63) << 6)
            | (((mask >> k) & 63) << 12)
            | (((mask >> l) & 63) << 18)) as u32
    }

    fn start(&self, a: usize, b: usize, c: usize) -> u32 {
        self.tails(a, b, c) | self.tails(a, c, b)
    }

    #[cfg(test)]
    pub(super) fn covers(&self, [a, b, c]: [usize; 3], tail: usize) -> bool {
        (self.start(a, b, c) | self.start(b, a, c)) & (1 << tail) != 0
    }

    // A triple succeeds iff at least two of its three possible first
    // locks succeed. Union each starter across orientations BEFORE taking
    // that majority. A reflected tail is the same permutation after the
    // two chiral pairs exchange names.
    pub(super) fn complete_with_reflection(&self) -> bool {
        use super::opening::MIRROR;
        let tails = reflected_tails();
        for (i, &[a, b, c]) in TRIPLES.iter().enumerate().skip(self.checked) {
            let x = self.start(a, b, c);
            let y = self.start(b, a, c);
            let z = self.start(c, a, b);
            let mut missing = TAILS & !((x & y) | ((x | y) & z));
            if missing == 0 {
                continue;
            }
            let [ma, mb, mc] = [MIRROR[a], MIRROR[b], MIRROR[c]];
            let rx = self.start(ma, mb, mc);
            let ry = self.start(mb, ma, mc);
            let rz = self.start(mc, ma, mb);
            while missing != 0 {
                let bit = missing.isolate_lowest_one();
                missing ^= bit;
                let mirror = tails[i][bit.trailing_zeros() as usize];
                let sx = x & bit != 0 || rx & mirror != 0;
                let sy = y & bit != 0 || ry & mirror != 0;
                let sz = z & bit != 0 || rz & mirror != 0;
                if !(sx && sy || (sx || sy) && sz) {
                    return false;
                }
            }
        }
        true
    }

    fn complete(&mut self) -> bool {
        // Two absent starters would refute their opening pair. Previously
        // proved triples remain proved as more complete paths are added.
        if self.starters.count_ones() < 6 {
            return false;
        }
        while self.checked < TRIPLES.len() {
            let [a, b, c] = TRIPLES[self.checked];
            let x = self.start(a, b, c);
            let y = self.start(b, a, c);
            let z = self.start(c, a, b);
            // Every opening pair succeeds iff at least two starters
            // work for each tail. The third draw can always play second.
            if ((x & y) | ((x | y) & z)) != TAILS {
                return false;
            }
            self.checked += 1;
        }
        true
    }
}

#[test]
fn reflection_maps_each_concrete_draw_to_its_tail_bit() {
    use super::coverage_tests::{input_class, reflected_class};
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
    let source = QueuePatternExpression::parse("P7", 5040).unwrap();
    let mut seen = [0u32; 35];
    for i in 0..5040 {
        let q = source.sequence_at(i);
        let (mut first, tail) = input_class(&q);
        let (other, flipped) = reflected_class(&q);
        assert_eq!(first.map(|p| super::opening::MIRROR[p]), other);
        first.sort_unstable();
        let group = TRIPLES.iter().position(|&t| t == first).unwrap();
        assert_eq!(reflected_tails()[group][tail], 1 << flipped);
        seen[group] |= 1 << tail;
    }
    assert_eq!(seen, [TAILS; 35]);
}

#[test]
fn stall_table_matches_every_order_and_external_support_set() {
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
    let source = QueuePatternExpression::parse("[IOTSZ]!", 120).unwrap();
    let mut seen = 0u64;
    for n in 0..120 {
        let q = source.sequence_at(n);
        let names: [usize; 5] = std::array::from_fn(|i| super::piece_index(q[i]));
        let mut pos = [0; 5];
        for (i, &p) in names.iter().enumerate() {
            pos[p] = i;
        }
        let mut tail = 0;
        for i in 2..5 {
            tail = tail * (5 - i) + names[i + 1..].iter().filter(|&&v| v < names[i]).count();
        }
        let bit = 1u64 << (6 * pair(5, names[0], names[1]) + tail);
        seen |= bit;
        for a in 0..5 {
            for b in a + 1..5 {
                for supporters in 0..32 {
                    if supporters & ((1 << a) | (1 << b)) != 0 {
                        continue;
                    }
                    let cutoff = pos[a].max(pos[b]);
                    let stalled = names[..=cutoff].iter().all(|&p| supporters & (1 << p) == 0);
                    assert_eq!(STALL[pair(5, a, b)][supporters] & bit != 0, stalled);
                }
            }
        }
    }
    assert_eq!(seen, FIVE);
    for locked in (0..=127u8).filter(|x| x.count_ones() == 2) {
        for set in (0..=127u8).filter(|s| s & locked == 0) {
            let expected = (0..7)
                .filter(|&i| locked & (1 << i) == 0)
                .enumerate()
                .fold(0, |m, (j, i)| m | (((set >> i) & 1) << j));
            assert_eq!(compact(set, locked), expected);
        }
    }
}


#[test]
fn retired_pair_never_invents_an_order_or_hides_a_missing_tail() {
    let mut coverage = Coverage {
        starters: 0b1111110,
        ..Coverage::default()
    };
    // For every third piece c, both 1 and c win independently of 0.
    for c in 2..7 {
        coverage.orders[1][c] = FIVE;
        coverage.orders[c][1] = FIVE;
    }
    coverage.orders[2][1] = 0;
    assert!(coverage.needs_second(0, 1));
    coverage.orders[2][1] = FIVE;
    assert!(!coverage.needs_second(0, 1));
    assert_eq!(coverage.orders[0][1], 0);
    assert!(coverage.needs_second(0, 2));
}
