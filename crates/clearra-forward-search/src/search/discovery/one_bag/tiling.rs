//! Reverse an empty-field P7 build target including intermediate clears.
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
    ForwardSearchError, ForwardSpinStep,
};
use clearra_core_domain::{
    execution_cancellation::ExecutionControl,
    piece::{piece_kind::PieceKind, rotation::RotationState},
};
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;
use clearra_scoring::{
    b2b_preservation::{BackToBackPreservationPolicy, BeforeSpinEvidenceDecision},
    event::SpinDetector,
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

#[derive(Clone, Copy)]
struct Tile {
    mask: u128,
    piece: usize,
    phases: u8,
}

// Bits 0 and 1 of a phase indicate which of the two adjacent rows have
// disappeared. With a single row only 0 and 1 occur. The virtual frame
// has space for two additional rows, even at the top of the field.
#[derive(Clone, Copy, Default)]
struct Rows {
    low: u128,
    line: u128,
    upper: u128,
}
impl Rows {
    fn new(y: usize, count: usize) -> Self {
        Self {
            low: (1u128 << (10 * y)) - 1,
            line: if count >= 1 { FULL << (10 * y) } else { 0 },
            upper: if count == 2 { FULL << (10 * y + 10) } else { 0 },
        }
    }
    fn phase(self, b: u128) -> usize {
        usize::from(self.line != 0 && b & self.line == self.line)
            | (usize::from(self.upper != 0 && b & self.upper == self.upper) << 1)
    }
    fn cut(self, phase: usize) -> (u128, u32) {
        match phase {
            1 => (self.low, 10),
            2 => (self.low | self.line, 10),
            3 => (self.low, 20),
            _ => (u128::MAX, 0),
        }
    }
}
struct Layout {
    at: [Vec<Tile>; BITS],
    rows: Rows,
}
impl Layout {
    fn prepare(&mut self, field: u128, y: usize, count: usize, physical_mask: u128) -> u128 {
        for list in &mut self.at {
            list.clear()
        }
        self.rows = Rows::new(y, count);
        let rows = self.rows;
        let frame =
            (field & rows.low) | ((field & !rows.low) << (10 * count)) | rows.line | rows.upper;
        let pieces = catalog();
        for phase in 0..(1usize << count) {
            let (low, shift) = rows.cut(phase);
            let physical = (frame & low) | ((frame >> shift) & !low);
            for (piece, variants) in pieces.iter().enumerate() {
                for &pose in variants {
                    pose.contained(physical & physical_mask, |m| {
                        let mask = (m & low) | ((m & !low) << shift);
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
        frame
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
            let active = BAG ^ remaining;
            let mut graph = Coverage {
                available: proof.available,
                masks: proof.masks,
                seen: [0; 8],
                live: [0; 8],
                steps: proof.sequence.len(),
                active,
            };
            let has_path = graph.compute(0, 0, 0, &fixed.tiles, &mut |used, b, pos| {
                let phase = rows.phase(b);
                if let Some(goal) = proof.sequence.get(pos) {
                    let left = active & !used;
                    let ts = usize::from(
                        left & (1 << crate::reachability::piece_index(PieceKind::T)) != 0,
                    );
                    let rows_left = usize::from(rows.line != 0 && phase & 1 == 0)
                        + usize::from(rows.upper != 0 && phase & 2 == 0);
                    if rows_left < goal.rows || !goal.fits_supply(ts, left.count_ones() as usize) {
                        return (0, 0);
                    }
                }
                let (low, shift) = rows.cut(phase);
                let physical = |m: u128| (m & low) | ((m >> shift) & !low);
                let field = physical(b);
                let support = FULL | (field << 10);
                let mut test = fixed.allowed[phase] & !used;
                let mut moves = 0u8;
                let mut advances = 0u8;
                let goal = proof.sequence.get(pos).map(|s| s.step);
                proof.metrics.visited += 1;
                while test != 0 {
                    let p = test.trailing_zeros() as usize;
                    test &= test - 1;
                    let m = physical(fixed.tiles[p]);
                    if m & support == 0 {
                        continue;
                    }
                    if SUPPORT_ONLY {
                        moves |= 1 << p;
                    } else if let Some(matched) = transition(
                        proof.reach,
                        proof.profile,
                        proof.preserve,
                        field,
                        p,
                        m,
                        goal,
                    ) {
                        moves |= 1 << p;
                        advances |= u8::from(matched) << p;
                    }
                }
                // A relaxed transition is not a proved lock.
                if !SUPPORT_ONLY {
                    proof.metrics.locks += u64::from(moves.count_ones());
                }
                (moves, advances)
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
                for (phase, allowed) in fixed.allowed.iter_mut().enumerate() {
                    if tile.phases & (1 << phase) != 0 {
                        *allowed |= bit
                    }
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
    allowed: [u8; 4],
}
struct ProofRun<'a> {
    control: &'a ExecutionControl,
    reach: &'a mut ReachabilityWorkspace,
    preserve: bool,
    profile: SpinProfileId,
    sequence: &'a [super::Need],
    available: &'a [Missing],
    masks: &'a mut [Missing],
    missing: Missing,
    metrics: &'a mut Metrics,
}

// None means no legal arrival, Some(true) advances the ordered predicate.
// The physical occupancy is identical for every arrival of this tile. A
// matching arrival dominates an unmatched one, even with B2B enabled.
fn transition(
    reach: &mut ReachabilityWorkspace,
    profile: SpinProfileId,
    preserve: bool,
    before: u128,
    p: usize,
    mask: u128,
    goal: Option<ForwardSpinStep>,
) -> Option<bool> {
    let piece = PIECES[p];
    let goal = goal.filter(|s| {
        super::PendingSpin {
            step: *s,
            forced: false,
        }
        .accepts_piece(piece)
    });
    let geometric =
        |reach: &mut ReachabilityWorkspace| reachable(reach, before, p, mask).then_some(false);
    if goal.is_none() && (!preserve || !has_line(before | mask)) {
        return geometric(reach);
    }
    let height = reach.height();
    let (after, _, lines) = crate::board::place_and_clear(10, height, board(before | mask));
    let perfect = lines > 0 && after.is_empty();
    let built = SpinProfile::builtin(profile);
    let required = preserve
        && match BackToBackPreservationPolicy::new(built)
            .before_spin_evidence(piece, lines, perfect)
        {
            BeforeSpinEvidenceDecision::Rejects => return None,
            BeforeSpinEvidenceDecision::Preserves => false,
            BeforeSpinEvidenceDecision::RequiresSpinEvidence => true,
        };
    let goal = goal.filter(|s| s.target().matches_lines(lines));
    if !required && goal.is_none() {
        return geometric(reach);
    }
    let before = board(before);
    let required_mask = board(mask);
    let mut legal = false;
    for &lock in reach.forward_locks(
        before,
        piece,
        rotation_evidence_affects_result(profile, piece),
        immobility_affects_result(profile, piece),
    ) {
        if lock.mask != required_mask {
            continue;
        }
        let edge = scoring_edge(
            before,
            height,
            piece,
            lock,
            lines,
            perfect,
            t_corners_affect_result(profile, piece),
        );
        let spin = SpinDetector::detect_scoring_edge_with_profile(edge, built);
        if required && spin.is_none() {
            continue;
        }
        if goal.is_none() {
            return Some(false);
        }
        if spin.is_some_and(|event| goal.unwrap().matches(event)) {
            return Some(true);
        }
        legal = true;
    }
    legal.then_some(false)
}

#[cfg(test)]
fn allows(
    reach: &mut ReachabilityWorkspace,
    preserve: Option<SpinProfileId>,
    before: u128,
    p: usize,
    mask: u128,
) -> bool {
    transition(
        reach,
        preserve.unwrap_or_default(),
        preserve.is_some(),
        before,
        p,
        mask,
        None,
    )
    .is_some()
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
    seen: [u128; 8],
    live: [u128; 8],
    steps: usize,
}
impl Coverage<'_> {
    fn compute(
        &mut self,
        used: u8,
        b: u128,
        pos: usize,
        tiles: &[u128; 7],
        choices: &mut impl FnMut(u8, u128, usize) -> (u8, u8),
    ) -> bool {
        // At most seven events in a one-bag tiling. Never merge different
        // amounts of progress on an otherwise identical used subset.
        if ((self.active & !used).count_ones() as usize) < self.steps - pos {
            return false;
        }
        let key = 1u128 << used;
        if self.seen[pos] & key != 0 {
            return self.live[pos] & key != 0;
        }
        self.seen[pos] |= key;
        let i = used as usize + pos * 128;
        if used == self.active {
            self.masks[i] = self.available[used as usize];
            self.live[pos] |= key;
            return true;
        }
        let (moves, advances) = choices(used, b, pos);
        let mut successors = moves & self.active & !used;
        let mut first = true;
        while successors != 0 {
            let bit = successors.isolate_lowest_one();
            successors ^= bit;
            let child = used | bit;
            let next = pos + usize::from(advances & bit != 0);
            let slot = child as usize + next * 128;
            if !self.compute(
                child,
                b | tiles[bit.trailing_zeros() as usize],
                next,
                tiles,
                choices,
            ) {
                continue;
            }
            if used.count_ones() >= 5 {
                self.masks[i] = self.available[used as usize];
                self.live[pos] |= key;
                return true;
            }
            if first {
                self.masks[i] = self.masks[slot];
                first = false;
            } else {
                let (lower, higher) = self.masks.split_at_mut(slot);
                for (word, other) in lower[i].iter_mut().zip(&higher[0]) {
                    *word |= *other
                }
            }
        }
        if first {
            return false;
        }
        intersect(&mut self.masks[i], &self.available[used as usize]);
        self.live[pos] |= key;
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
        seen: [0; 8],
        live: [0; 8],
        steps: 0,
    };
    graph.compute(0, 0, 0, &[0; 7], &mut |s, _, _| (edges[s as usize], 0));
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
    masks: Vec<Missing>,
    pub(in crate::search::discovery) metrics: Metrics,
}
impl Solver {
    pub(in crate::search::discovery) fn new() -> Self {
        Self {
            layout: Layout {
                at: std::array::from_fn(|_| vec![]),
                rows: Rows::default(),
            },
            masks: vec![[0; super::WORDS]; 128],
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
        if matches!(field.count_ones(), 24 | 28)
            && !self.check::<true>(bag, reach, field, control)?
        {
            return Ok(false);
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
        if bag.sequence.len() > 7 {
            return Ok(false);
        }
        let sequence = if SUPPORT_ONLY {
            &[][..]
        } else {
            bag.sequence.as_ref()
        };
        let slots = (sequence.len() + 1) * 128;
        if self.masks.len() < slots {
            self.masks.resize(slots, [0; super::WORDS]);
        }
        let mut proof = ProofRun {
            control,
            reach,
            available: bag.available(),
            preserve: bag.preserve.is_some(),
            profile: bag.profile,
            sequence,
            masks: &mut self.masks,
            missing: OneBag::missing(),
            metrics: &mut self.metrics,
        };
        let other = mirror(field);
        // |F|=4k-10d. With two clears the deleted rows are adjacent:
        // nonadjacent sections of all seven pieces supply at most 19
        // cells (pair::separated_limit). The lower row cannot float above
        // a gap above the target. The upper one may be a new sky row.
        let height = if field == 0 {
            0
        } else {
            field.ilog2() as usize / 10 + 1
        };
        for count in 0..=2 {
            let total = cells + 10 * count;
            if bag
                .sequence
                .first()
                .is_some_and(|need| count < need.rows || total / 4 < bag.sequence.len())
            {
                continue;
            }
            if total == 0 || total > 28 || total % 4 != 0 || bag.all_locks && total != 28 {
                continue;
            }
            let last = if count == 0 { 0 } else { height.min(limit - 1) };
            for y in 0..=last {
                for side in [field, other] {
                    if control.is_cancelled() {
                        return Err(ForwardSearchError::Cancelled);
                    }
                    let frame = self.layout.prepare(side, y, count, physical_mask);
                    let done = self.layout.tile::<SUPPORT_ONLY>(
                        frame,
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
                    if field == other {
                        break;
                    }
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
