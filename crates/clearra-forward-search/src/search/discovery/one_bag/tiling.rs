//! Reverse an empty-field, SRS+ P7 build target with at most one clear.
//! The final occupancy alone does not specify when a line disappeared.
//! Restore it in turn at every legal height. A piece crossing the restored
//! seam is only legal after compaction. A subset of any fixed tiling
//! determines the board and whether the row has already been removed.
use super::{piece_index, Missing, OneBag};
use crate::{
    board::ForwardBoard, reachability::ReachabilityWorkspace, search::discovery::Metrics,
    ForwardSearchError,
};
use clearra_core_domain::{
    execution_cancellation::ExecutionControl,
    piece::{piece_kind::PieceKind, rotation::RotationState},
};
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;
use std::sync::OnceLock;

pub(super) const PIECES: [PieceKind; 7] = PieceKind::STANDARD_TETROMINOES;
pub(super) const FACT: [usize; 8] = [1, 1, 2, 6, 24, 120, 720, 5040];
pub(super) const FULL: u128 = 1023;
pub(super) const COLUMN: u128 = ((1 << 80) - 1) / FULL;
pub(super) const BAG: u8 = 127;

pub(super) fn board(bits: u128) -> ForwardBoard {
    ForwardBoard::from_words([bits as u64, (bits >> 64) as u64, 0, 0])
}

pub(in crate::search::discovery) fn packed(field: ForwardBoard) -> u128 {
    let words = field.words();
    u128::from(words[0]) | (u128::from(words[1]) << 64)
}

pub(super) fn mirror(bits: u128) -> u128 {
    let reversed = bits.reverse_bits() >> 48;
    let mut other = 0;
    for y in 0..8 {
        other |= ((reversed >> ((7 - y) * 10)) & FULL) << (10 * y);
    }
    other
}

#[derive(Clone, Copy)]
pub(super) struct Pose {
    pub(super) cells: u128,
    pub(super) offsets: [u32; 3],
    pub(super) anchors: u128,
}

pub(super) fn poses(piece: PieceKind) -> Vec<Pose> {
    let mut result = Vec::<Pose>::new();
    let definition = standard_tetromino_registry().get(piece).unwrap();
    for turn in RotationState::ALL {
        let (mut cells, mut width, mut height) = (0u128, 0, 0);
        for c in definition.shape(turn).cells() {
            cells |= 1 << (c.x() + 10 * c.y());
            width = width.max(c.x() + 1);
            height = height.max(c.y() + 1);
        }
        if result.iter().any(|p| p.cells == cells) {
            continue;
        }
        let first = cells.trailing_zeros();
        let mut others = cells & (cells - 1);
        let offsets = std::array::from_fn(|_| {
            let shift = others.trailing_zeros() - first;
            others &= others - 1;
            shift
        });
        let positions = (COLUMN * ((1 << (11 - width)) - 1)) & ((1 << (10 * (9 - height))) - 1);
        result.push(Pose {
            cells,
            offsets,
            anchors: positions << first,
        });
    }
    result
}

// The membership table depends on the selected source's class ordering.
// Build it once per request, and only if there are targets to check.
impl OneBag {
    pub(super) fn orders(&self) -> &[Missing] {
        self.orders.get_or_init(|| {
            let mut out = Vec::with_capacity(FACT[7]);
            orders(self, BAG, &mut Vec::with_capacity(7), &mut out);
            out
        })
    }
}
// All completions of one lock prefix form a contiguous factorial-sized
// interval. Precompute the uncovered inputs for every possible full order.
fn orders(bag: &OneBag, supply: u8, prefix: &mut Vec<PieceKind>, out: &mut Vec<Missing>) {
    if supply == 0 {
        let mut missing = OneBag::missing();
        bag.apply(&mut missing, prefix.iter().copied());
        out.push(missing);
        return;
    }
    for (i, piece) in PIECES.into_iter().enumerate() {
        assert_eq!(piece_index(piece), i);
        if supply & (1 << i) != 0 {
            prefix.push(piece);
            orders(bag, supply ^ (1 << i), prefix, out);
            prefix.pop();
        }
    }
}

pub(super) fn intersect(left: &mut Missing, right: &Missing) {
    for (a, b) in left.iter_mut().zip(right) {
        *a &= *b;
    }
}

impl Pose {
    fn contained(self, field: u128, mut add: impl FnMut(u128)) {
        let [i, j, k] = self.offsets;
        let mut anchors = field & (field >> i) & (field >> j) & (field >> k) & self.anchors;
        while anchors != 0 {
            let shift = anchors.trailing_zeros() - self.cells.trailing_zeros();
            anchors &= anchors - 1;
            add(self.cells << shift);
        }
    }
}

#[derive(Clone, Copy)]
struct Tile {
    mask: u128,
    piece: usize,
    after_only: bool,
}

struct Layout {
    // Branch on the highest uncovered cell. It must also be the
    // highest cell of the next tile, so each tiling is visited once.
    at: [Vec<Tile>; 90],
    line: u128,
    low: u128,
}
impl Layout {
    fn prepare(&mut self, field: u128, row: Option<usize>) -> u128 {
        static POSES: OnceLock<[Vec<Pose>; 7]> = OnceLock::new();
        for list in &mut self.at {
            list.clear();
        }
        self.low = row.map_or(u128::MAX, |y| (1u128 << (10 * y)) - 1);
        self.line = row.map_or(0, |y| FULL << (10 * y));
        let low = self.low;
        let lift = |mask: u128| (mask & low) | ((mask & !low) << 10);
        let frame = lift(field) | self.line;
        for (piece, variants) in POSES.get_or_init(|| PIECES.map(poses)).iter().enumerate() {
            for &pose in variants {
                let mut add = |mask: u128, after_only| {
                    self.at[mask.ilog2() as usize].push(Tile {
                        piece,
                        mask,
                        after_only,
                    })
                };
                pose.contained(frame, |m| add(m, false));
                // Entirely above/below the restored row is already in
                // the pre-clear catalog unless it uses the new sky row.
                if row.is_some() {
                    pose.contained(field, |m| {
                        let mask = lift(m);
                        if mask >> 80 != 0 || (mask & low != 0 && mask & !low != 0) {
                            add(mask, true);
                        }
                    });
                }
            }
        }
        frame
    }

    fn tile(
        &self,
        free: u128,
        remaining: u8,
        tiles: &mut [u128; 7],
        late: u8,
        proof: &mut ProofRun<'_>,
    ) -> bool {
        if free == 0 {
            if proof.control.is_cancelled() {
                return true;
            }
            return Fixed {
                layout: self,
                tiles,
                late,
                moves: [u8::MAX; 128],
            }
            .visit(proof, 0, BAG, 0);
        }
        for &tile in &self.at[free.ilog2() as usize] {
            let bit = 1 << tile.piece;
            if remaining & bit == 0 || tile.mask & !free != 0 {
                continue;
            }
            tiles[tile.piece] = tile.mask;
            if self.tile(
                free ^ tile.mask,
                remaining ^ bit,
                tiles,
                if tile.after_only { late | bit } else { late },
                proof,
            ) {
                return true;
            }
            tiles[tile.piece] = 0;
        }
        false
    }
}

struct ProofRun<'a> {
    control: &'a ExecutionControl,
    reach: &'a mut ReachabilityWorkspace,
    orders: &'a [Missing],
    omitted: usize,
    missing: Missing,
    seen: [u64; 79],
    metrics: &'a mut Metrics,
}

impl ProofRun<'_> {
    fn record(&mut self, id: usize, left: usize) -> bool {
        let flag = 1u64 << (id % 64);
        if self.seen[id / 64] & flag != 0 {
            return false;
        }
        self.seen[id / 64] |= flag;
        for order in &self.orders[id..id + FACT[left]] {
            intersect(&mut self.missing, order);
        }
        self.missing.iter().all(|&w| w == 0)
    }
}

struct Fixed<'a> {
    layout: &'a Layout,
    tiles: &'a [u128; 7],
    late: u8,
    moves: [u8; 128],
}
impl Fixed<'_> {
    fn compact(&self, b: u128) -> u128 {
        (b & self.layout.low) | ((b >> 10) & !self.layout.low)
    }
    fn choices(&mut self, proof: &mut ProofRun<'_>, field: u128, remaining: u8) -> u8 {
        let cached = self.moves[remaining as usize];
        if cached != u8::MAX {
            return cached;
        }
        proof.metrics.visited += 1;
        let line = self.layout.line;
        let done = line != 0 && field & line == line;
        let mut test = if done {
            remaining
        } else {
            remaining & !self.late
        };
        let b = if done { self.compact(field) } else { field };
        let support = FULL | (b << 10);
        let mut ok = 0u8;
        while test != 0 {
            let p = test.trailing_zeros() as usize;
            test &= test - 1;
            let mask = if done {
                self.compact(self.tiles[p])
            } else {
                self.tiles[p]
            };
            if mask & support != 0 && reachable(proof.reach, b, p, mask) {
                ok |= 1 << p
            }
        }
        proof.metrics.locks += u64::from(ok.count_ones());
        self.moves[remaining as usize] = ok;
        ok
    }

    fn visit(&mut self, proof: &mut ProofRun<'_>, field: u128, remaining: u8, rank: usize) -> bool {
        let left = remaining.count_ones() as usize;
        if left == proof.omitted {
            return proof.record(rank, left);
        }
        let mut allowed = self.choices(proof, field, remaining);
        while allowed != 0 {
            let p = allowed.trailing_zeros() as usize;
            allowed &= allowed - 1;
            let ordinal = (remaining & ((1 << p) - 1)).count_ones() as usize;
            if self.visit(
                proof,
                field | self.tiles[p],
                remaining ^ (1 << p),
                rank + ordinal * FACT[left - 1],
            ) {
                return true;
            }
        }
        false
    }
}
pub(super) fn reachable(
    reach: &mut ReachabilityWorkspace,
    before: u128,
    piece: usize,
    mask: u128,
) -> bool {
    let mut shadow = before | (before >> 10);
    shadow |= shadow >> 20;
    shadow |= shadow >> 40;
    mask & shadow == 0
        || reach
            .forward_locks(board(before), PIECES[piece], false, false)
            .iter()
            .any(|lock| packed(lock.mask) == mask)
}

pub(in crate::search::discovery) struct Solver {
    layout: Layout,
    pub(in crate::search::discovery) metrics: Metrics,
}

impl Solver {
    pub(in crate::search::discovery) fn new() -> Self {
        Self {
            layout: Layout {
                at: std::array::from_fn(|_| vec![]),
                line: 0,
                low: 0,
            },
            metrics: Metrics::default(),
        }
    }
    pub(in crate::search::discovery) fn accepts(
        &mut self,
        bag: &OneBag,
        reach: &mut ReachabilityWorkspace,
        field: u128,
        control: &ExecutionControl,
    ) -> Result<bool, ForwardSearchError> {
        let cells = field.count_ones() as usize;
        debug_assert!(matches!(cells, 10 | 14 | 18 | 24 | 28));
        let clears = cells % 4 == 2;
        let omitted = 7 - (cells + usize::from(clears) * 10) / 4;
        let mut proof = ProofRun {
            control,
            reach,
            orders: bag.orders(),
            omitted,
            missing: OneBag::missing(),
            seen: [0; 79],
            metrics: &mut self.metrics,
        };
        let last = if clears {
            7.min(field.ilog2() as usize / 10 + 1)
        } else {
            0
        };
        let other = mirror(field);
        for y in 0..=last {
            for side in [field, other] {
                let frame = self.layout.prepare(side, clears.then_some(y));
                let complete = self.layout.tile(frame, BAG, &mut [0; 7], 0, &mut proof);
                if control.is_cancelled() {
                    return Err(ForwardSearchError::Cancelled);
                }
                if complete {
                    return Ok(true);
                }
                if field == other {
                    break;
                }
            }
        }
        Ok(false)
    }
}
