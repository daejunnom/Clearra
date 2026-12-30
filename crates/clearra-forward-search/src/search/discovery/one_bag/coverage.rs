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
}

impl Coverage {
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
                if self.orders[a][b] == FIVE {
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
