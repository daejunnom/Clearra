//! Reverse a P7 build target including prefilled cells and intermediate clears.
//! The final occupancy alone does not specify when a line disappeared.
//! Insert the deleted rows back into the target. A subset of a fixed
//! tiling determines both occupancy and which rows have disappeared.
//! Each tile carries the phases in which it is a legal physical shape.
use super::{coverage::Coverage, OneBag};
#[cfg(test)]
use super::Missing;
use crate::{
    board::ForwardBoard, reachability::ReachabilityWorkspace, search::discovery::Metrics,
    search::t_blocked_corners, ForwardSearchError,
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
    full_rows(bits) != 0
}
#[inline]
pub(super) fn full_rows(bits: u128) -> u128 {
    let pairs = bits & (bits >> 1);
    let fours = pairs & (pairs >> 2);
    fours & (fours >> 4) & (pairs >> 8) & COLUMN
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

#[cfg(test)]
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
        let (_, max) = crate::search::discovery_target::last_stop(self.start_cells, end, 7)?;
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

// Bit p of SUBSETS[m] is set iff phase p is a subset of m.
const SUBSETS: [u16; 1 << MAX_DELETIONS] = {
    let mut sets = [0; 1 << MAX_DELETIONS];
    let mut i = 0;
    while i < sets.len() {
        let mut sub = i;
        loop {
            sets[i] |= 1u16 << sub;
            if sub == 0 {
                break;
            }
            sub = (sub - 1) & i;
        }
        i += 1;
    }
    sets
};

// Each bit names a deleted virtual row. Keep the original cells in
// every subset and remove only rows already full at that subset.
// A tile may span a gap precisely after that row has disappeared.
#[derive(Clone, Copy, Default)]
struct Rows {
    lines: [u128; MAX_DELETIONS],
    count: usize,
    selected: u16,
}
impl Rows {
    fn new(mut selected: u16) -> Self {
        let mut rows = Self {
            selected,
            ..Self::default()
        };
        while selected != 0 {
            rows.lines[rows.count] = FULL << (10 * selected.trailing_zeros());
            rows.count += 1;
            selected &= selected - 1;
        }
        rows
    }
    // Enumerate only distinct four-row windows, preserving the full
    // phase labels for later physical checks. The anchor row must survive.
    // Cuts above it cannot change a pose. Of n lower cuts, at most n-1
    // others can close the gap to a particular cut. If its distance is
    // greater than 3+(n-1), it can only translate the entire pose.
    // Keep all lower cuts when translation can bring the anchor in bounds.
    #[inline]
    fn top_phases(&self, y: usize, inside: bool) -> (u16, u16) {
        if self.count == 0 {
            return (1, 1);
        }
        let anchor = 1u16 << y;
        let below = self.selected & (anchor - 1);
        let n = below.count_ones() as usize;
        let distant = if inside {
            let low = y.saturating_sub(n + 2);
            (below & ((1u16 << low) - 1)).count_ones()
        } else {
            0
        };
        let varying = (1usize << n) - (1usize << distant);
        let excluded = usize::from(self.selected & anchor != 0) << n;
        let ignored = ((1usize << self.count) - 1) & !(varying | excluded);
        (SUBSETS[varying], SUBSETS[ignored])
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
    free: u128,
    physical_mask: u128,
    built: u128,
}
impl Layout {
    fn prepare(&mut self, free: u128, rows: Rows, physical_mask: u128) {
        self.rows = rows;
        self.free = free;
        self.physical_mask = physical_mask;
        self.built = 0;
    }

    // Projecting away rows preserves the ordering of every surviving
    // cell. Thus the top of a virtual tile must project to the top of
    // the physical pose. Materialize just this bucket, once per frame,
    // using all original free cells so it is valid for every sibling.
    fn prepare_top(&mut self, top: usize) {
        let anchor = 1u128 << top;
        if self.built & anchor != 0 {
            return;
        }
        self.built |= anchor;
        let rows = self.rows;
        let list = &mut self.at[top];
        list.clear();
        let (mut phases, copies) = rows.top_phases(top / 10, anchor & self.physical_mask != 0);
        while phases != 0 {
            let phase = phases.trailing_zeros() as usize;
            phases &= phases - 1;
            // Ignored bits and the representative are disjoint, so
            // adding phase to each index is the same as bitwise union.
            let labels = copies << phase;
            let target = rows.project(anchor, phase) & self.physical_mask;
            if target == 0 {
                continue;
            }
            let free = rows.project(self.free, phase) & self.physical_mask;
            super::opening::at_top(free, target.ilog2() as usize, |piece, m| {
                let mask = rows.lift(m, phase);
                if phase != 0 {
                    if let Some(t) = list.iter_mut().find(|t| t.piece == piece && t.mask == mask) {
                        t.phases |= labels;
                        return;
                    }
                }
                list.push(Tile {
                    mask,
                    piece,
                    phases: labels,
                });
            });
        }
    }

    // Cover the highest remaining cell. It must be the highest cell
    // of its own tile, so each tiling is visited exactly once.
    fn tile<const SUPPORT_ONLY: bool>(
        &mut self,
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
            return proof.coverage.include(
                BAG ^ remaining,
                proof.base,
                &fixed.tiles,
                proof.masks,
                |used, b| {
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
                            && (if SUPPORT_ONLY {
                                let full = full_rows(field | m);
                                full == 0
                                    || proof.preserve.is_none_or(|profile| {
                                        preservation(profile, PIECES[p], field, m, full)
                                            != BeforeSpinEvidenceDecision::Rejects
                                    })
                            } else {
                                allows(proof.reach, proof.preserve, field, p, m)
                            })
                        {
                            moves |= 1 << p;
                        }
                    }
                    // A relaxed transition is not a proved lock.
                    if !SUPPORT_ONLY {
                        proof.metrics.locks += u64::from(moves.count_ones());
                    }
                    moves
                },
            );
        }
        let top = free.ilog2() as usize;
        self.prepare_top(top);
        for i in 0..self.at[top].len() {
            let tile = self.at[top][i];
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
    masks: &'a mut [u64; 128],
    coverage: &'a mut Coverage,
    metrics: &'a mut Metrics,
}

fn allows(
    reach: &mut ReachabilityWorkspace,
    preserve: Option<SpinProfileId>,
    before: u128,
    p: usize,
    mask: u128,
) -> bool {
    let Some(profile) = preserve else {
        return reachable(reach, before, p, mask);
    };
    let placed = before | mask;
    let rows = full_rows(placed);
    if rows == 0 {
        return reachable(reach, before, p, mask);
    }
    let piece = PIECES[p];
    match preservation(profile, piece, before, mask, rows) {
        BeforeSpinEvidenceDecision::Rejects => false,
        BeforeSpinEvidenceDecision::Preserves => reachable(reach, before, p, mask),
        BeforeSpinEvidenceDecision::RequiresSpinEvidence => {
            reach.can_rotate_into(board(before), piece, board(mask))
        }
    }
}

// This is a yes/no test on a grounded footprint. Full and mini both
// preserve. Kick rank affects which one is scored, never their union.
// The first bit of every completed row gives the exact post-lock line
// count and (by expanding it to ten bits) the perfect-clear predicate.
pub(super) fn preservation(
    profile: SpinProfileId,
    piece: PieceKind,
    before: u128,
    mask: u128,
    rows: u128,
) -> BeforeSpinEvidenceDecision {
    use BeforeSpinEvidenceDecision::*;
    let policy = BackToBackPreservationPolicy::new(SpinProfile::builtin(profile));
    let decision = policy.before_spin_evidence(
        piece,
        rows.count_ones() as u8,
        rows * FULL == (before | mask),
    );
    if decision != RequiresSpinEvidence {
        return decision;
    }
    // Down is blocked by construction. The sky stays open above the
    // packed window, including on a board whose visible height is lower.
    if (piece != PieceKind::T || profile.allows_immobile_t_fallback())
        && (mask << 10) & before != 0
        && (mask & COLUMN != 0 || (mask >> 1) & before != 0)
        && (mask & (COLUMN << 9) != 0 || (mask << 1) & before != 0)
    {
        return RequiresSpinEvidence;
    }
    if piece == PieceKind::T {
        // The pivot is the middle of the unique run of three cells.
        let pivot = (mask & (((mask << 1) & (mask >> 1)) | ((mask << 10) & (mask >> 10))))
            .trailing_zeros() as i16;
        if t_blocked_corners(board(before), ROWS as u8, pivot % 10, pivot / 10) >= 3 {
            return RequiresSpinEvidence;
        }
    }
    Rejects
}

// A[S] is the set of inputs with every member of S among their first
// |S|+1 draws. On an edge to S only the latest piece is new. The earlier
// pieces already passed stronger prefix checks. Testing A[S] once per
// vertex is therefore equivalent to testing readiness on every edge.
pub(super) fn reachable(
    reach: &mut ReachabilityWorkspace,
    before: u128,
    piece: usize,
    mask: u128,
) -> bool {
    crate::reachability::clear_drop(before, mask)
        || reach.can_lock(board(before), PIECES[piece], board(mask))
}

pub(in crate::search::discovery) struct Solver {
    layout: Layout,
    masks: Box<[u64; 128]>,
    coverage: Coverage,
    pub(in crate::search::discovery) metrics: Metrics,
}
impl Solver {
    pub(in crate::search::discovery) fn new() -> Self {
        Self {
            layout: Layout {
                at: std::array::from_fn(|_| vec![]),
                free: 0,
                physical_mask: 0,
                built: 0,
                rows: Rows::default(),
            },
            masks: Box::new([0; 128]),
            coverage: Coverage::default(),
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
        // For a no-clear target, the original cells remain untouched.
        if !bag.initial.is_empty()
            && matches!(
                (field.count_ones() as usize).checked_sub(bag.start_cells),
                Some(24 | 28)
            )
        {
            let start = packed(bag.initial);
            if field & start != start
                || !super::opening::from_board(field ^ start, start, bag.reflected)
            {
                return Ok(false);
            }
        }
        // Relaxing movement and rotation access adds edges. The first
        // pass can reject any target, but only the exact pass can prove it.
        if !self.check::<true>(bag, reach, field, control)? {
            return Ok(false);
        }
        self.check::<false>(bag, reach, field, control)
    }
    #[cfg(test)]
    pub(super) fn accepts_input(
        &mut self,
        bag: &OneBag,
        reach: &mut ReachabilityWorkspace,
        field: u128,
        input: &[PieceKind],
        control: &ExecutionControl,
    ) -> Result<bool, ForwardSearchError> {
        let (opening, tail) = super::coverage_tests::input_class(input);
        // Inspect the actual bit even when another opening refutes P7.
        self.check::<true>(bag, reach, field, control)?;
        let relaxed = self.coverage.covers(opening, tail);
        self.check::<false>(bag, reach, field, control)?;
        let exact = self.coverage.covers(opening, tail);
        assert!(!exact || relaxed);
        Ok(exact)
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
        self.coverage = Coverage::default();
        let mut proof = ProofRun {
            base: start,
            control,
            reach,
            preserve: bag.preserve,
            masks: &mut self.masks,
            coverage: &mut self.coverage,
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

#[cfg(test)]
#[test]
fn phase_groups_partition_all_surviving_top_windows() {
    for selected in 0u16..(1 << ROWS) {
        if selected.count_ones() as usize > MAX_DELETIONS {
            continue;
        }
        let rows = Rows::new(selected);
        for y in 0..ROWS {
            let anchor = 1u128 << (10 * y);
            for inside in [false, true] {
                let (mut groups, copies) = rows.top_phases(y, inside);
                let mut seen = 0u16;
                while groups != 0 {
                    let repr = groups.trailing_zeros() as usize;
                    groups &= groups - 1;
                    let mut labels = copies << repr;
                    assert_eq!(seen & labels, 0);
                    seen |= labels;
                    let window = |phase| {
                        let at = rows.project(anchor, phase);
                        let four = at | (at >> 10) | (at >> 20) | (at >> 30);
                        (rows.lift(four, phase), inside || at == rows.project(anchor, repr))
                    };
                    while labels != 0 {
                        let phase = labels.trailing_zeros() as usize;
                        labels &= labels - 1;
                        assert_eq!(window(phase), window(repr));
                    }
                }
                for phase in 0..(1usize << rows.count) {
                    assert_eq!(seen & (1 << phase) != 0, rows.project(anchor, phase) != 0);
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn projected_top_buckets_match_full_pose_enumeration() {
    use std::collections::BTreeMap;
    let mut solver = Solver::new();
    let mut random = 1_u128;
    for selected in [0, 1, 8, 5, 0x108, 0x25, 0x512, 0x80b] {
        let rows = Rows::new(selected);
        for height in [6, 8, ROWS] {
            for _ in 0..4 {
                random = random.wrapping_mul(0xda942042e4dd58b5).wrapping_add(1);
                let free = (random | random.rotate_right(19)) & ((1 << BITS) - 1);
                let limit = (1 << (10 * height)) - 1;
                let mut expected = BTreeMap::new();
                for phase in 0..1usize << rows.count {
                    for (piece, poses) in catalog().iter().enumerate() {
                        for &pose in poses {
                            pose.contained(rows.project(free, phase) & limit, |m| {
                                *expected.entry((piece, rows.lift(m, phase))).or_insert(0u16) |=
                                    1 << phase;
                            });
                        }
                    }
                }
                solver.layout.prepare(free, rows, limit);
                let mut actual = BTreeMap::new();
                let mut todo = free;
                while todo != 0 {
                    let top = todo.trailing_zeros() as usize;
                    todo &= todo - 1;
                    solver.layout.prepare_top(top);
                    for tile in &solver.layout.at[top] {
                        assert_eq!(tile.mask.ilog2() as usize, top);
                        assert_eq!(actual.insert((tile.piece, tile.mask), tile.phases), None);
                    }
                }
                assert_eq!(actual, expected);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn projected_preservation_matches_concrete_scoring_edges() {
    use crate::search::scoring_edge;
    use clearra_rules::profile::rule_profile::RuleProfileId;
    use SpinProfileId::*;
    let mut seed = 15961_u64;
    let mut accepted = [0usize; 2];
    for rule in [
        RuleProfileId::NoKick,
        RuleProfileId::Srs,
        RuleProfileId::SrsPlus,
        RuleProfileId::SrsX,
        RuleProfileId::Jstris180,
    ] {
        let mut reach = ReachabilityWorkspace::new(24, rule).unwrap();
        for (p, piece) in PIECES.into_iter().enumerate() {
            for &pose in &catalog()[p] {
                for x in [0, 3, 5] {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let mask = pose.cells << x;
                    // Fill the bottom row except the tile, then vary the
                    // overhang and the cells adjacent to the clearing lock.
                    for roof in [0, (seed as u128 & 0x7efc_bedf) << 10] {
                        let before = (FULL | roof) & !mask;
                        let (end, _, lines) =
                            crate::board::place_and_clear(10, 24, board(before | mask));
                        let locks = reach
                            .reachable_locks(board(before), piece, true, true)
                            .to_vec();
                        for profile in [
                            Disabled,
                            TSpinSimple,
                            TSpins,
                            TSpinsPlus,
                            AllSpin,
                            AllSpinPlus,
                            AllMini,
                            AllMiniPlus,
                        ] {
                            let policy =
                                BackToBackPreservationPolicy::new(SpinProfile::builtin(profile));
                            let reference = locks.iter().any(|&lock| {
                                lock.mask == board(mask)
                                    && policy.allows(scoring_edge(
                                        board(before),
                                        24,
                                        piece,
                                        lock,
                                        lines,
                                        end.is_empty(),
                                        true,
                                    ))
                            });
                            assert_eq!(
                                allows(&mut reach, Some(profile), before, p, mask),
                                reference,
                                "{rule:?} {piece:?} {profile:?} {before:x} {mask:x}"
                            );
                            accepted[usize::from(reference)] += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(accepted.into_iter().all(|v| v > 0));
}
