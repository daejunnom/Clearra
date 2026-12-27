//! Reverse a P7 build target including prefilled cells and intermediate clears.
//! The final occupancy alone does not specify when a line disappeared.
//! Insert the deleted rows back into the target. A subset of a fixed
//! tiling determines both occupancy and which rows have disappeared.
//! Each tile carries the phases in which it is a legal physical shape.
use super::{Missing, OneBag};
use crate::{
    board::ForwardBoard,
    reachability::ReachabilityWorkspace,
    search::discovery::Metrics,
    search::{
        immobility_affects_result, rotation_evidence_affects_result, scoring_edge,
        t_corners_affect_result,
    },
    ForwardSearchError,
};
use clearra_core_domain::{
    execution_cancellation::ExecutionControl,
    piece::{piece_kind::PieceKind, rotation::RotationState},
};
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;
use clearra_scoring::{
    b2b_preservation::{BackToBackPreservationPolicy, BeforeSpinEvidenceDecision},
    profile::{SpinProfile, SpinProfileId},
};
use std::sync::OnceLock;

pub(super) const PIECES: [PieceKind; 7] = PieceKind::STANDARD_TETROMINOES;
pub(super) const FULL: u128 = 1023;
// Pack complete ten-cell rows and a seven-identity supply into one
// cache key. This is a representation limit, never a search limit.
pub(super) const ROWS: usize = (u128::BITS as usize - 7) / 10;
pub(super) const BITS: usize = ROWS * 10;
pub(super) const COLUMN: u128 = ((1 << BITS) - 1) / FULL;
pub(super) const BAG: u8 = 127;

pub(super) fn board(bits: u128) -> ForwardBoard {
    ForwardBoard::from_words([bits as u64, (bits >> 64) as u64, 0, 0])
}

// The virtual frame must also accommodate any restored rows. With
// seven tetrominoes, 24 and 28 cells force zero clears, 10/14/18 one,
// and 0/4/8 may need two. Larger frames use the exact forward verifier.
pub(in crate::search::discovery) fn frame(field: ForwardBoard, cells: usize) -> Option<u128> {
    let reserve = match cells {
        24 | 28 => 0,
        10 | 14 | 18 => 1,
        _ => 2,
    };
    (usize::from(field.occupied_height_10()) + reserve <= ROWS).then(|| packed(field))
}

pub(super) fn packed(field: ForwardBoard) -> u128 {
    debug_assert!(usize::from(field.occupied_height_10()) <= ROWS);
    let words = field.words();
    u128::from(words[0]) | (u128::from(words[1]) << 64)
}

pub(super) fn mirror(bits: u128) -> u128 {
    let reversed = bits.reverse_bits() >> (128 - BITS);
    let mut other = 0;
    for y in 0..ROWS {
        other |= ((reversed >> ((ROWS - 1 - y) * 10)) & FULL) << (10 * y);
    }
    other
}

#[derive(Clone, Copy)]
pub(super) struct Pose {
    pub(super) cells: u128,
    pub(super) offsets: [u32; 3],
    pub(super) anchors: u128,
}

// The independent historical eight-row enumeration has its own bounds.
#[cfg(test)]
pub(super) fn poses(piece: PieceKind) -> Vec<Pose> {
    poses_in(piece, 8)
}

fn poses_in(piece: PieceKind, rows: usize) -> Vec<Pose> {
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
        let positions =
            (COLUMN * ((1 << (11 - width)) - 1)) & ((1 << (10 * (rows + 1 - height as usize))) - 1);
        result.push(Pose {
            cells,
            offsets,
            anchors: positions << first,
        });
    }
    result
}

pub(super) fn catalog() -> &'static [Vec<Pose>; 7] {
    static POSES: OnceLock<[Vec<Pose>; 7]> = OnceLock::new();
    POSES.get_or_init(|| PIECES.map(|piece| poses_in(piece, ROWS)))
}
#[inline]
pub(super) fn has_line(bits: u128) -> bool {
    let pairs = bits & (bits >> 1);
    let fours = pairs & (pairs >> 2);
    fours & (fours >> 4) & (pairs >> 8) & COLUMN != 0
}
// Enumerate only grounded poses. Straight drops are certified by an
// unobstructed column shadow. Every other pose needs actual movement reachability.
#[inline]
pub(super) fn placements(poses: &[Pose], before: u128, visit: impl FnMut(u128)) {
    supported(poses, before, 0, visit)
}

// A bit in `old_support` forbids the corresponding contact. With
// FULL | (earlier << 10) this enumerates just the newly supported poses.
#[inline]
pub(super) fn supported(
    poses: &[Pose],
    before: u128,
    old_support: u128,
    mut visit: impl FnMut(u128),
) {
    for pose in poses {
        let [x, y, z] = pose.offsets;
        let free = !(before | (before >> x) | (before >> y) | (before >> z)) & pose.anchors;
        let mut grounded = free & !(free << 10);
        if old_support != 0 {
            grounded &=
                !(old_support | (old_support >> x) | (old_support >> y) | (old_support >> z));
        }
        while grounded != 0 {
            let offset = grounded.trailing_zeros() - pose.cells.trailing_zeros();
            grounded &= grounded - 1;
            visit(pose.cells << offset);
        }
    }
}

pub(super) fn intersect(left: &mut Missing, right: &Missing) {
    for (a, b) in left.iter_mut().zip(right) {
        *a &= *b;
    }
}

impl Pose {
    pub(super) fn contained(self, field: u128, mut add: impl FnMut(u128)) {
        let [i, j, k] = self.offsets;
        let mut anchors = field & (field >> i) & (field >> j) & (field >> k) & self.anchors;
        while anchors != 0 {
            let shift = anchors.trailing_zeros() - self.cells.trailing_zeros();
            anchors &= anchors - 1;
            add(self.cells << shift);
        }
    }
}

// A packed proof is used only when every possible restoration fits.
// Other boards retain the unrestricted physical queue verifier.
const MAX_DELETIONS: usize = 4;
impl OneBag {
    pub(in crate::search::discovery) fn frame(
        &self,
        field: ForwardBoard,
        end: usize,
    ) -> Option<u128> {
        if self.initial.is_empty() {
            return frame(field, end);
        }
        // 4k = end + 10d - start. The size bound alone can overcount
        // deletions by one when its parity disagrees with this identity.
        let slack = (self.start_cells + 28).checked_sub(end)?;
        let max = (slack / 10).checked_sub(usize::from(slack % 10 % 4 != 0))?;
        let height = usize::from(
            self.initial
                .occupied_height_10()
                .max(field.occupied_height_10()),
        );
        if max > MAX_DELETIONS || height + max > ROWS || has_line(packed(self.initial)) {
            return None;
        }
        Some(packed(field))
    }
}

#[derive(Clone, Copy)]
struct Tile {
    mask: u128,
    piece: usize,
    phases: u16,
}

// Each bit names a deleted virtual row. Keep the original cells in
// every subset and remove only rows already full at that subset.
// A tile may span a gap precisely after that row has disappeared.
#[derive(Clone, Copy, Default)]
struct Rows {
    lines: [u128; MAX_DELETIONS],
    count: usize,
}
impl Rows {
    fn new(mut selected: u16) -> Self {
        let mut rows = Self::default();
        while selected != 0 {
            rows.lines[rows.count] = FULL << (10 * selected.trailing_zeros());
            rows.count += 1;
            selected &= selected - 1;
        }
        rows
    }
    fn phase(self, b: u128) -> usize {
        let mut phase = 0;
        for i in 0..self.count {
            let line = self.lines[i];
            phase |= usize::from(b & line == line) << i;
        }
        phase
    }
    #[inline]
    fn project(self, mut b: u128, mut phase: usize) -> u128 {
        // Cut from the top down, leaving lower row numbers unchanged.
        while phase != 0 {
            let i = phase.ilog2() as usize;
            phase ^= 1 << i;
            let low = self.lines[i].isolate_lowest_one() - 1;
            b = (b & low) | ((b >> 10) & !low);
        }
        b
    }
    #[inline]
    fn lift(self, mut b: u128, mut phase: usize) -> u128 {
        while phase != 0 {
            let i = phase.trailing_zeros() as usize;
            phase &= phase - 1;
            let low = self.lines[i].isolate_lowest_one() - 1;
            b = (b & low) | ((b & !low) << 10);
        }
        b
    }
    fn restore(self, field: u128) -> u128 {
        let mut b = self.lift(field, (1 << self.count) - 1);
        for &line in &self.lines[..self.count] {
            b |= line;
        }
        b
    }
}
struct Layout {
    at: [Vec<Tile>; BITS],
    rows: Rows,
}
impl Layout {
    fn prepare(&mut self, free: u128, rows: Rows, physical_mask: u128) {
        // Only these high-cell buckets can be consulted by tile().
        let mut used = free;
        while used != 0 {
            self.at[used.trailing_zeros() as usize].clear();
            used &= used - 1;
        }
        self.rows = rows;
        let pieces = catalog();
        for phase in 0..(1usize << rows.count) {
            let physical = rows.project(free, phase);
            for (piece, variants) in pieces.iter().enumerate() {
                for &pose in variants {
                    pose.contained(physical & physical_mask, |m| {
                        let mask = rows.lift(m, phase);
                        let list = &mut self.at[mask.ilog2() as usize];
                        if phase != 0 {
                            if let Some(tile) =
                                list.iter_mut().find(|t| t.piece == piece && t.mask == mask)
                            {
                                tile.phases |= 1 << phase;
                                return;
                            }
                        }
                        list.push(Tile {
                            piece,
                            mask,
                            phases: 1 << phase,
                        });
                    });
                }
            }
        }
    }

    // Cover the highest remaining cell. It must be the highest cell
    // of its own tile, so each tiling is visited exactly once.
    fn tile<const SUPPORT_ONLY: bool>(
        &self,
        free: u128,
        remaining: u8,
        fixed: &mut Fixed,
        proof: &mut ProofRun<'_>,
    ) -> bool {
        if free == 0 {
            if proof.control.is_cancelled() {
                return true;
            }
            let rows = self.rows;
            let mut graph = Coverage {
                available: proof.available,
                masks: proof.masks,
                seen: 0,
                live: 0,
                active: BAG ^ remaining,
            };
            let has_path = graph.compute(0, proof.base, &fixed.tiles, &mut |used, b| {
                let phase = rows.phase(b);
                let physical = |m: u128| rows.project(m, phase);
                let field = physical(b);
                let support = FULL | (field << 10);
                let mut test = fixed.allowed[phase] & !used;
                let mut moves = 0u8;
                proof.metrics.visited += 1;
                while test != 0 {
                    let p = test.trailing_zeros() as usize;
                    test &= test - 1;
                    let m = physical(fixed.tiles[p]);
                    if m & support != 0
                        && (SUPPORT_ONLY || allows(proof.reach, proof.preserve, field, p, m))
                    {
                        moves |= 1 << p;
                    }
                }
                // A relaxed transition is not a proved lock.
                if !SUPPORT_ONLY {
                    proof.metrics.locks += u64::from(moves.count_ones());
                }
                moves
            });
            if has_path {
                for (word, &won) in proof.missing.iter_mut().zip(&proof.masks[0]) {
                    *word &= !won;
                }
            }
            return proof.missing.iter().all(|&w| w == 0);
        }
        for &tile in &self.at[free.ilog2() as usize] {
            let bit = 1 << tile.piece;
            if remaining & bit != 0 && tile.mask & !free == 0 {
                fixed.tiles[tile.piece] = tile.mask;
                let old = fixed.allowed;
                let mut phases = tile.phases;
                while phases != 0 {
                    fixed.allowed[phases.trailing_zeros() as usize] |= bit;
                    phases &= phases - 1;
                }
                if self.tile::<SUPPORT_ONLY>(free ^ tile.mask, remaining ^ bit, fixed, proof) {
                    return true;
                }
                fixed.allowed = old;
            }
        }
        false
    }
}

#[derive(Default)]
struct Fixed {
    tiles: [u128; 7],
    allowed: [u8; 1 << MAX_DELETIONS],
}
struct ProofRun<'a> {
    base: u128,
    control: &'a ExecutionControl,
    reach: &'a mut ReachabilityWorkspace,
    preserve: Option<SpinProfileId>,
    available: &'a [Missing],
    masks: &'a mut [Missing],
    missing: Missing,
    metrics: &'a mut Metrics,
}

fn allows(
    reach: &mut ReachabilityWorkspace,
    preserve: Option<SpinProfileId>,
    before: u128,
    p: usize,
    mask: u128,
) -> bool {
    let Some(profile) = preserve.filter(|_| has_line(before | mask)) else {
        return reachable(reach, before, p, mask);
    };
    // B2B save depends only on this lock and its immediate clear.
    // A straight drop proves geometry but cannot prove a required spin.
    let piece = PIECES[p];
    let height = reach.height();
    let (after, _, lines) = crate::board::place_and_clear(10, height, board(before | mask));
    let perfect = after.is_empty();
    let policy = BackToBackPreservationPolicy::new(SpinProfile::builtin(profile));
    match policy.before_spin_evidence(piece, lines, perfect) {
        BeforeSpinEvidenceDecision::Rejects => false,
        BeforeSpinEvidenceDecision::Preserves => reachable(reach, before, p, mask),
        BeforeSpinEvidenceDecision::RequiresSpinEvidence => {
            let before = board(before);
            let required = board(mask);
            reach
                .forward_locks(
                    before,
                    piece,
                    rotation_evidence_affects_result(profile, piece),
                    immobility_affects_result(profile, piece),
                )
                .iter()
                .any(|&lock| {
                    lock.mask == required
                        && policy.allows(scoring_edge(
                            before,
                            height,
                            piece,
                            lock,
                            lines,
                            perfect,
                            t_corners_affect_result(profile, piece),
                        ))
                })
        }
    }
}

// A[S] is the set of inputs with every member of S among their first
// |S|+1 draws. On an edge to S only the latest piece is new. The earlier
// pieces already passed stronger prefix checks. Testing A[S] once per
// vertex is therefore equivalent to testing readiness on every edge.
impl OneBag {
    fn available(&self) -> &[Missing] {
        self.subsets.get_or_init(|| {
            let mut masks = vec![Self::missing(); 128];
            for (s, mask) in masks.iter_mut().enumerate().skip(1) {
                let depth = s.count_ones() as usize;
                if depth >= 6 {
                    continue;
                }
                let mut pieces = s;
                while pieces != 0 {
                    let p = pieces.trailing_zeros() as usize;
                    pieces &= pieces - 1;
                    for (word, ready) in mask.iter_mut().zip(&self.ready) {
                        *word &= ready[depth - 1][p]
                    }
                }
            }
            masks.into_boxed_slice()
        })
    }
}

// For this tiling only, compute C[S] = A[S] AND (OR of C[legal child]).
// A terminal contributes A[S]. At five locks the last two draws are
// both available, so one legal suffix suffices. Share only C[empty]
// across distinct tilings, row placements and target orientations.
struct Coverage<'a> {
    available: &'a [Missing],
    masks: &'a mut [Missing],
    active: u8,
    seen: u128,
    live: u128,
}
impl Coverage<'_> {
    fn compute(
        &mut self,
        used: u8,
        b: u128,
        tiles: &[u128; 7],
        choices: &mut impl FnMut(u8, u128) -> u8,
    ) -> bool {
        let key = 1u128 << used;
        if self.seen & key != 0 {
            return self.live & key != 0;
        }
        self.seen |= key;
        let i = used as usize;
        if used == self.active {
            self.masks[i] = self.available[i];
            self.live |= key;
            return true;
        }
        let mut successors = choices(used, b) & self.active & !used;
        let mut first = true;
        while successors != 0 {
            let bit = successors.isolate_lowest_one();
            successors ^= bit;
            let child = used | bit;
            if !self.compute(
                child,
                b | tiles[bit.trailing_zeros() as usize],
                tiles,
                choices,
            ) {
                continue;
            }
            if used.count_ones() >= 5 {
                self.masks[i] = self.available[i];
                self.live |= key;
                return true;
            }
            if first {
                self.masks[i] = self.masks[child as usize];
                first = false;
            } else {
                let (lower, higher) = self.masks.split_at_mut(child as usize);
                for (word, other) in lower[i].iter_mut().zip(&higher[0]) {
                    *word |= *other
                }
            }
        }
        if first {
            return false;
        }
        intersect(&mut self.masks[i], &self.available[i]);
        self.live |= key;
        true
    }
}

#[cfg(test)]
pub(super) fn coverage_for_test(bag: &OneBag, active: u8, edges: &[u8; 128]) -> Missing {
    let mut masks = vec![[0; super::WORDS]; 128];
    let mut graph = Coverage {
        available: bag.available(),
        masks: &mut masks,
        active,
        seen: 0,
        live: 0,
    };
    graph.compute(0, 0, &[0; 7], &mut |s, _| edges[s as usize]);
    masks[0]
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
    shadow |= shadow >> 80;
    mask & shadow == 0 || reach.can_lock(board(before), PIECES[piece], board(mask))
}

pub(in crate::search::discovery) struct Solver {
    layout: Layout,
    masks: Box<[Missing]>,
    pub(in crate::search::discovery) metrics: Metrics,
}
impl Solver {
    pub(in crate::search::discovery) fn new() -> Self {
        Self {
            layout: Layout {
                at: std::array::from_fn(|_| vec![]),
                rows: Rows::default(),
            },
            masks: vec![[0; super::WORDS]; 128].into_boxed_slice(),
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
        // Large no-clear targets frequently fail on support and supply
        // alone. Ignoring obstacles adds edges, so this pass can only
        // refute a target. Never carry relaxed witnesses into the proof.
        if matches!(
            (field.count_ones() as usize).checked_sub(bag.start_cells),
            Some(24 | 28)
        ) {
            if !bag.initial.is_empty() {
                let start = packed(bag.initial);
                if field & start != start
                    || !super::opening::from_board(field ^ start, start, bag.reflected)
                {
                    return Ok(false);
                }
            }
            if !self.check::<true>(bag, reach, field, control)? {
                return Ok(false);
            }
        }
        self.check::<false>(bag, reach, field, control)
    }
    fn check<const SUPPORT_ONLY: bool>(
        &mut self,
        bag: &OneBag,
        reach: &mut ReachabilityWorkspace,
        field: u128,
        control: &ExecutionControl,
    ) -> Result<bool, ForwardSearchError> {
        let cells = field.count_ones() as usize;
        // A restored row can lie outside a bounded research field even
        // when the target fits. Limit physical poses, not the virtual frame.
        let limit = ROWS.min(usize::from(reach.height()));
        let physical_mask = (1u128 << (limit * 10)) - 1;
        let start = packed(bag.initial);
        let mut proof = ProofRun {
            base: start,
            control,
            reach,
            available: bag.available(),
            preserve: bag.preserve,
            masks: &mut self.masks,
            missing: OneBag::missing(),
            metrics: &mut self.metrics,
        };
        let other = if bag.reflected { mirror(field) } else { field };
        let occupied = field | start;
        let height = if occupied == 0 {
            0
        } else {
            occupied.ilog2() as usize / 10 + 1
        };
        // Every occupied virtual row above the starting stack has support
        // below it. At most d additional rows can lie above max(h_F,h_B).
        // Empty starts alone admit the adjacent-two-deletions theorem.
        let max = if start == 0 { 2 } else { MAX_DELETIONS };
        for count in 0..=max {
            let Some(total) = (cells + 10 * count).checked_sub(bag.start_cells) else {
                continue;
            };
            if total == 0 || total > 28 || total % 4 != 0 || bag.all_locks && total != 28 {
                continue;
            }
            let mut selected = (1u16 << count) - 1;
            let top = 1u16 << (height + count);
            while selected < top {
                let rows = Rows::new(selected);
                for side in [field, other] {
                    if control.is_cancelled() {
                        return Err(ForwardSearchError::Cancelled);
                    }
                    let frame = rows.restore(side);
                    if frame & start == start {
                        let free = frame ^ start;
                        self.layout.prepare(free, rows, physical_mask);
                        let done = self.layout.tile::<SUPPORT_ONLY>(
                            free,
                            BAG,
                            &mut Fixed::default(),
                            &mut proof,
                        );
                        if control.is_cancelled() {
                            return Err(ForwardSearchError::Cancelled);
                        }
                        if done {
                            return Ok(true);
                        }
                    }
                    if field == other {
                        break;
                    }
                }
                if count == 0 {
                    break;
                }
                if start == 0 {
                    selected <<= 1;
                } else {
                    // Next subset of the same cardinality (Gosper).
                    let unit = selected.isolate_lowest_one();
                    let next = selected + unit;
                    selected = next | (((next ^ selected) >> 2) / unit);
                }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
#[test]
fn support_alone_cannot_certify_a_common_field() {
    let bag = super::tests::compile("P7", true).unwrap();
    let control = ExecutionControl::default();
    let mut reach = ReachabilityWorkspace::new(
        8,
        clearra_rules::profile::rule_profile::RuleProfileId::SrsPlus,
    )
    .unwrap();
    let mut solver = Solver::new();
    // Both fields cover every input if unreachable pockets are allowed.
    for field in [0x03f7_fffb, 0x5ff7_fffb] {
        assert!(solver
            .check::<true>(&bag, &mut reach, field, &control)
            .unwrap());
        assert_eq!(solver.metrics.locks, 0);
        assert!(!solver.accepts(&bag, &mut reach, field, &control).unwrap());
        assert!(solver.metrics.locks > 0);
        solver.metrics = Metrics::default();
    }
}

#[cfg(test)]
#[test]
fn b2b_uses_the_arrival_of_the_clearing_tile() {
    use clearra_rules::profile::rule_profile::RuleProfileId;
    let mut reach =
        ReachabilityWorkspace::new(crate::FORWARD_BOARD_HEIGHT, RuleProfileId::SrsPlus).unwrap();
    let save = Some(SpinProfileId::AllMiniPlus);
    let hole = 0b1111001111;
    let square = 0b110000 | (0b110000 << 10);
    let o = crate::reachability::piece_index(PieceKind::O);
    assert!(allows(&mut reach, None, hole, o, square));
    assert!(!allows(&mut reach, save, hole, o, square));
    assert!(allows(&mut reach, save, hole | (hole << 10), o, square));
    // Same T single as the forward damage/spin fixture, after the O.
    let before = 0x3f7 | (0x301 << 10) | (7 << 20) | (4 << 30);
    let t = crate::reachability::piece_index(PieceKind::T);
    let mask = 8 | (7 << 12);
    assert!(allows(&mut reach, save, before, t, mask));
    assert!(!allows(
        &mut reach,
        Some(SpinProfileId::Disabled),
        before,
        t,
        mask
    ));
}
