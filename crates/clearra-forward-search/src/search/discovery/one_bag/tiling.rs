//! Reverse a P7 build target including prefilled cells and intermediate clears.
//! The final occupancy alone does not specify when a line disappeared.
//! Insert the deleted rows back into the target. A subset of a fixed
//! tiling determines both occupancy and which rows have disappeared.
//! A tile only records the internal rows that must disappear before use.
#[cfg(test)]
use super::Missing;
use super::{
    coverage::{Choices, Coverage},
    OneBag,
};
use crate::{
    board::ForwardBoard,
    reachability::{can_slide, drop_shadow, ReachabilityWorkspace},
    search::{discovery::Metrics, t_blocked_corners},
    ForwardSearchError,
};
use clearra_core_domain::{
    board::standard_pc_board::exact_supply_lines,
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
pub(in crate::search::discovery) const FULL: u128 = 1023;
// Pack complete ten-cell rows and a seven-identity supply into one
// cache key. This is a representation limit, never a search limit.
pub(in crate::search::discovery) const ROWS: usize = (u128::BITS as usize - 7) / 10;
pub(in crate::search::discovery) const BITS: usize = ROWS * 10;
pub(super) const COLUMN: u128 = ((1 << BITS) - 1) / FULL;
pub(super) const BAG: u8 = 127;

pub(in crate::search::discovery) fn board(bits: u128) -> ForwardBoard {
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

pub(in crate::search::discovery) fn packed(field: ForwardBoard) -> u128 {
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
pub(in crate::search::discovery) struct Pose {
    pub(in crate::search::discovery) cells: u128,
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

pub(in crate::search::discovery) fn catalog() -> &'static [Vec<Pose>; 7] {
    static POSES: OnceLock<[Vec<Pose>; 7]> = OnceLock::new();
    POSES.get_or_init(|| PIECES.map(|piece| poses_in(piece, ROWS)))
}
#[inline]
pub(super) fn has_line(bits: u128) -> bool {
    full_rows(bits) != 0
}
#[inline]
pub(in crate::search::discovery) fn full_rows(bits: u128) -> u128 {
    let pairs = bits & (bits >> 1);
    let fours = pairs & (pairs >> 2);
    fours & (fours >> 4) & (pairs >> 8) & COLUMN
}
// Enumerate only grounded poses. Reachability is checked separately.
#[inline]
pub(super) fn placements(poses: &[Pose], before: u128, visit: impl FnMut(u128)) {
    supported(poses, before, 0, visit)
}

// A bit in `old_support` forbids the corresponding contact. With
// FULL | (earlier << 10) this enumerates just the newly supported poses.
#[inline]
pub(super) fn supported(poses: &[Pose], before: u128, old_support: u128, visit: impl FnMut(u128)) {
    filtered(
        poses,
        before,
        |pose, grounded| grounded & !pose.touching(old_support),
        visit,
    )
}
#[inline]
pub(super) fn filtered(
    poses: &[Pose],
    before: u128,
    mut filter: impl FnMut(&Pose, u128) -> u128,
    mut visit: impl FnMut(u128),
) {
    for pose in poses {
        let free = !pose.touching(before) & pose.anchors;
        let mut grounded = filter(pose, free & !(free << 10));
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
    // Anchors whose translated four-cell footprint touches any marked cell.
    #[inline]
    pub(super) fn touching(&self, cells: u128) -> u128 {
        let [i, j, k] = self.offsets;
        cells | (cells >> i) | (cells >> j) | (cells >> k)
    }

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

// Grounded, connected locks cannot introduce empty rows below the roof.
// Empty survivors above the last occupied survivor come from initial gaps.
impl OneBag {
    #[cfg(test)]
    fn pc_lines(&self) -> Option<usize> {
        exact_supply_lines(self.start_cells, 0, PIECES.len())
    }
    // Only historical test fixtures compare partial placement languages.
    fn clear_range(&self, end: usize) -> Option<(usize, usize)> {
        #[cfg(test)]
        if !self.all_locks {
            let (unused, max) =
                crate::search::discovery_target::last_stop(self.start_cells, end, PIECES.len())?;
            return Some((if unused < 2 && max >= 2 { max - 2 } else { max }, max));
        }
        let d = exact_supply_lines(self.start_cells, end, PIECES.len())?;
        Some((d, d))
    }
    fn virtual_height(&self, height: usize, deleted: usize) -> usize {
        (height + self.initial_gaps).min(height.max(self.initial.occupied_height_10() as usize))
            + deleted
    }
    pub(in crate::search::discovery) fn frame(
        &self,
        field: ForwardBoard,
        end: usize,
    ) -> Option<u128> {
        if self.initial.is_empty() {
            return frame(field, end);
        }
        let (_, max) = self.clear_range(end)?;
        if self.initial_full_row
            || usize::from(self.initial.occupied_height_10()) > ROWS
            || self.virtual_height(field.occupied_height_10() as usize, max) > ROWS
        {
            return None;
        }
        Some(packed(field))
    }
}
#[derive(Clone, Copy)]
struct Tile {
    mask: u128,
    piece: usize,
    gaps: u16,
}
#[derive(Clone, Copy, Default)]
struct Rows {
    selected: u16,
    physical_mask: u128,
}
impl Rows {
    fn new(selected: u16) -> Self {
        Self {
            selected,
            physical_mask: (1 << BITS) - 1,
        }
    }
    #[inline]
    fn phase(self, b: u128) -> u16 {
        let mut selected = self.selected;
        let mut phase = 0;
        while selected != 0 {
            let bit = selected.isolate_lowest_one();
            selected ^= bit;
            let line = FULL << (10 * bit.trailing_zeros());
            if b & line == line {
                phase |= bit;
            }
        }
        phase
    }
    #[inline]
    fn project(self, mut b: u128, mut phase: u16) -> u128 {
        while phase != 0 {
            let i = phase.ilog2();
            phase ^= 1 << i;
            let low = (1u128 << (10 * i)) - 1;
            b = (b & low) | ((b >> 10) & !low);
        }
        b
    }
    #[inline]
    fn lift(self, mut b: u128, mut phase: u16) -> u128 {
        while phase != 0 {
            let i = phase.trailing_zeros();
            phase &= phase - 1;
            let low = (1u128 << (10 * i)) - 1;
            b = (b & low) | ((b & !low) << 10);
        }
        b
    }
    fn restore(self, field: u128) -> u128 {
        let mut b = self.lift(field, self.selected);
        let mut selected = self.selected;
        while selected != 0 {
            b |= FULL << (10 * selected.trailing_zeros());
            selected &= selected - 1;
        }
        b
    }
}

impl Rows {
    // A gap needs at most three surviving rows above and one below.
    // Visit O(h^3) windows, never the power set of all deleted rows.
    fn windows(self, free: u128, top: usize, list: &mut Vec<Tile>) {
        let row = top / 10;
        self.window(free, top, 0, list);
        if self.selected & ((1 << row) - 1) == 0 {
            return;
        }
        fn descend(
            rows: Rows,
            free: u128,
            top: usize,
            list: &mut Vec<Tile>,
            mut y: usize,
            mut live: u8,
            gaps: u16,
        ) {
            while y > 1 && live < 4 {
                y -= 1;
                if rows.selected & (1 << y) != 0 {
                    let next = gaps | (1 << y);
                    rows.window(free, top, next, list);
                    descend(rows, free, top, list, y, live, next);
                }
                live += 1;
            }
        }
        descend(self, free, top, list, row, 1, 0);
    }

    #[inline]
    fn window(self, free: u128, top: usize, gaps: u16, list: &mut Vec<Tile>) {
        let anchor = top - 10 * gaps.count_ones() as usize;
        super::opening::at_top(self.project(free, gaps), anchor, |piece, m| {
            let mask = self.lift(m, gaps);
            // Cuts below the tile produce no new virtual placement.
            if gaps != 0 && mask.trailing_zeros() >= 10 * gaps.trailing_zeros() {
                return;
            }
            if mask & !self.physical_mask != 0 {
                let below = (1u16 << (mask.trailing_zeros() / 10)) - 1;
                let lowest = self.project(mask, gaps | (self.selected & below));
                if lowest & !self.physical_mask != 0 {
                    return;
                }
            }
            list.push(Tile { mask, piece, gaps });
        });
    }
}

// Adjacent occupied cells in a physical piece stay in the same
// virtual row across a horizontal edge. If no empty pair bridges
// boundary x, every remaining piece lies entirely on one side. Each
// prefix at such a cut must therefore have a multiple of four holes.
// Fold the 12 rows without mixing the edge from x=9 to the next row.
#[inline]
pub(super) fn strips_fit(free: u128) -> bool {
    let edges = free & (free >> 1);
    let lo = (edges | (edges >> 60)) as u64;
    let lo = lo | (lo >> 30);
    let bridges = (lo | (lo >> 10) | (lo >> 20)) as u16;
    let mut cuts = !bridges & 0x1ff;
    while cuts != 0 {
        let width = cuts.trailing_zeros() + 1;
        cuts &= cuts - 1;
        if (free & (COLUMN * ((1 << width) - 1))).count_ones() & 3 != 0 {
            return false;
        }
    }
    true
}

#[test]
fn folded_horizontal_cuts_match_per_row_boundaries() {
    // Mix sparse and dense windows, including cuts across the word boundary.
    let mut state = 1u128;
    for height in 0..=ROWS {
        for _ in 0..256 {
            state ^= state << 23;
            state ^= state >> 17;
            state ^= state << 31;
            for bits in [state, state & (state >> 7), state | (state >> 5)] {
                let free = bits & ((1u128 << (10 * height)) - 1);
                let possible = (1..10).all(|x| {
                    let mut left = 0;
                    for y in 0..height {
                        let row = (free >> (y * 10)) & FULL;
                        if (row >> (x - 1)) & 3 == 3 {
                            return true;
                        }
                        left += (row & ((1 << x) - 1)).count_ones();
                    }
                    left % 4 == 0
                });
                assert_eq!(strips_fit(free), possible, "{free:x}");
            }
        }
    }
}

struct Layout {
    at: [Vec<Tile>; BITS],
    rows: Rows,
    free: u128,
    built: u128,
}
impl Layout {
    fn prepare(&mut self, free: u128, rows: Rows, physical_mask: u128) {
        // Reuse the lazily materialized buckets between support and
        // exact passes when both see the same restored occupancy.
        if self.free == free
            && self.rows.selected == rows.selected
            && self.rows.physical_mask == physical_mask
        {
            return;
        }
        self.rows = rows;
        self.free = free;
        self.rows.physical_mask = physical_mask;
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
        rows.windows(self.free, top, list);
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
            return fixed.covers::<SUPPORT_ONLY>(BAG ^ remaining, self.rows, proof);
        }
        if !strips_fit(free) {
            return false;
        }
        let top = free.ilog2() as usize;
        self.prepare_top(top);
        for i in 0..self.at[top].len() {
            let tile = self.at[top][i];
            let bit = 1 << tile.piece;
            if remaining & bit != 0 && tile.mask & !free == 0 {
                fixed.tiles[tile.piece] = tile.mask;
                fixed.gaps[tile.piece] = tile.gaps;
                if self.tile::<SUPPORT_ONLY>(free ^ tile.mask, remaining ^ bit, fixed, proof) {
                    return true;
                }
            }
        }
        false
    }
}

#[derive(Default)]
struct Fixed {
    tiles: [u128; 7],
    gaps: [u16; 7],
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

// No row disappears in a six- or seven-lock no-clear tiling. Adding
// tiles takes unions both of support cells and of vertical shadows.
// Compile their effects on each other once. The low byte identifies
// grounded tiles, the high byte those that cannot drop straight down.
struct Contacts([u16; 24]);

impl Contacts {
    fn effects<const RELAXED: bool>(base: u128, tiles: &[u128; 7], active: u8) -> (u16, [u16; 7]) {
        let effects = |source: u128, floor: u128, mut targets: u8| {
            let support = floor | (source << 10);
            let shadow = if RELAXED { 0 } else { drop_shadow(source) };
            let mut changes = 0u16;
            while targets != 0 {
                let bit = targets.isolate_lowest_one();
                targets ^= bit;
                let mask = tiles[bit.trailing_zeros() as usize];
                if mask & support != 0 {
                    changes |= u16::from(bit);
                }
                if mask & shadow != 0 {
                    changes |= u16::from(bit) << 8;
                }
            }
            changes
        };
        let mut changes = [0; 7];
        let mut left = active;
        while left != 0 {
            let bit = left.isolate_lowest_one();
            left ^= bit;
            let i = bit.trailing_zeros() as usize;
            changes[i] = effects(tiles[i], 0, active ^ bit);
        }
        (effects(base, FULL, active), changes)
    }
    fn compile<const RELAXED: bool>(base: u128, tiles: &[u128; 7], active: u8) -> Self {
        let (floor, changes) = Self::effects::<RELAXED>(base, tiles, active);
        // Split the subset into four and three bits, so 16 + 8 entries
        // suffice. Apply the starting board once, on the low side.
        let mut table = [0; 24];
        table[0] = floor;
        for set in 1usize..16 {
            table[set] = table[set & (set - 1)] | changes[set.trailing_zeros() as usize];
        }
        for set in 1usize..8 {
            table[16 + set] =
                table[16 + (set & (set - 1))] | changes[4 + set.trailing_zeros() as usize];
        }
        Self(table)
    }

    #[inline]
    fn at(&self, used: u8) -> (u8, u8) {
        let mask = self.0[usize::from(used & 15)] | self.0[16 + usize::from(used >> 4)];
        let grounded = mask as u8 & !used;
        (grounded, (mask >> 8) as u8 & grounded)
    }
}

struct Arrival {
    field: u128,
    phase: u16,
    rotations: u8,
}

impl Fixed {
    fn covers<const RELAXED: bool>(
        &self,
        active: u8,
        rows: Rows,
        proof: &mut ProofRun<'_>,
    ) -> bool {
        // All tiles in this completed cover were legal in phase zero
        // when no rows were restored. A subset cannot complete a line
        // absent from the final board.
        if RELAXED && rows.selected == 0 && active == BAG {
            let (floor, edges) = Contacts::effects::<true>(proof.base, &self.tiles, BAG);
            return proof.coverage.support(
                floor as u8,
                edges.map(|v| v as u8),
                &mut proof.metrics.visited,
            );
        }
        let contacts = (rows.selected == 0 && active.count_ones() >= 6)
            .then(|| Contacts::compile::<RELAXED>(proof.base, &self.tiles, active));
        let mut confirmed = 0;
        let complete = proof.coverage.include(
            active,
            proof.base,
            &self.tiles,
            proof.masks,
            |used, b| {
                proof.metrics.visited += 1;
                let edges = self.choices::<RELAXED>(
                    rows,
                    contacts.as_ref(),
                    proof.preserve,
                    active,
                    used,
                    b,
                );
                if !RELAXED {
                    proof.metrics.locks += u64::from(edges.ready.count_ones());
                }
                edges
            },
            |arrival, piece| {
                let mask = rows.project(self.tiles[piece], arrival.phase);
                let valid = if arrival.rotations & (1 << piece) != 0 {
                    proof
                        .reach
                        .can_rotate_into(board(arrival.field), PIECES[piece], board(mask))
                } else {
                    proof
                        .reach
                        .can_lock(board(arrival.field), PIECES[piece], board(mask))
                };
                confirmed += u64::from(valid);
                valid
            },
        );
        proof.metrics.locks += confirmed;
        complete
    }

    fn choices<const RELAXED: bool>(
        &self,
        rows: Rows,
        contacts: Option<&Contacts>,
        preserve: Option<SpinProfileId>,
        active: u8,
        used: u8,
        b: u128,
    ) -> Choices<Arrival> {
        let phase = rows.phase(b);
        let field = rows.project(b, phase);
        let mut rotations = 0;
        let (grounded, mut blocked) = if let Some(table) = contacts {
            table.at(used)
        } else {
            let support = FULL | (field << 10);
            let mut left = active & !used;
            let mut grounded = 0;
            while left != 0 {
                let bit = left.isolate_lowest_one();
                left ^= bit;
                let p = bit.trailing_zeros() as usize;
                // A row of an unplaced tile cannot be full. Only its
                // internal gaps and the physical ceiling require tests.
                if self.gaps[p] & !phase != 0 {
                    continue;
                }
                let mask = rows.project(self.tiles[p], phase);
                if mask & support == 0 || mask & !rows.physical_mask != 0 {
                    continue;
                }
                if let Some(profile) = preserve {
                    let full = full_rows(field | mask);
                    if full != 0 {
                        match preservation(profile, PIECES[p], field, mask, full) {
                            BeforeSpinEvidenceDecision::Rejects => continue,
                            BeforeSpinEvidenceDecision::RequiresSpinEvidence => rotations |= bit,
                            BeforeSpinEvidenceDecision::Preserves => {}
                        }
                    }
                }
                grounded |= bit;
            }
            // Without a fixed projection the shadow depends on the phase.
            // Compute it once for all remaining non-spin candidates.
            (grounded, if RELAXED { 0 } else { grounded })
        };
        // Horizontal motion is a constructive geometry witness only.
        // A B2B clear requiring a spin must still enter by rotation.
        if !RELAXED && blocked & !rotations != 0 {
            let shadow = drop_shadow(field);
            let mut test = blocked & !rotations;
            while test != 0 {
                let bit = test.isolate_lowest_one();
                test ^= bit;
                let mask = rows.project(self.tiles[bit.trailing_zeros() as usize], phase);
                if mask & shadow == 0 || can_slide(field, mask, shadow) {
                    blocked ^= bit;
                }
            }
        }
        Choices {
            ready: grounded & !blocked,
            pending: blocked,
            parent: Arrival {
                field,
                phase,
                rotations,
            },
        }
    }
}

#[cfg(test)]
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
pub(in crate::search::discovery) fn preservation(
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

// A single tile X already fills all the requested rows, but fails support
// or the B2B test on its own. A spare Y played BEFORE X must be grounded
// on the initial field and disjoint from X. It must change a neighbour
// of X: support and immobility inspect its four translations, and each
// T corner is adjacent to at least one cell of the T. Edge wrap in the
// contact mask only admits extra anchors. A simultaneous additional line
// must touch both tiles and is tested separately at that shared row.
pub(in crate::search::discovery) fn enabling_spare(
    base: u128,
    mask: u128,
    rows: u128,
    piece: PieceKind,
    spare: usize,
    profile: SpinProfileId,
) -> bool {
    if base >> (BITS - 40) != 0 {
        // A grounded spare may extend outside the packed window.
        return true;
    }
    let policy = BackToBackPreservationPolicy::new(SpinProfile::builtin(profile));
    // Y cannot disappear in an X-only clear.
    if policy.before_spin_evidence(piece, rows.count_ones() as u8, false)
        == BeforeSpinEvidenceDecision::Rejects
    {
        return false;
    }
    let adjacent = (mask >> 10) | (mask << 10) | (mask >> 1) | (mask << 1);
    for pose in &catalog()[spare] {
        let free = pose.anchors & !pose.touching(base);
        let mut candidates = free & !(free << 10) & !pose.touching(mask) & pose.touching(adjacent);
        while candidates != 0 {
            let delta = candidates.trailing_zeros() - pose.cells.trailing_zeros();
            candidates &= candidates - 1;
            let before = base | (pose.cells << delta);
            if mask & (FULL | (before << 10)) != 0
                && preservation(profile, piece, before, mask, rows)
                    != BeforeSpinEvidenceDecision::Rejects
            {
                return true;
            }
        }
    }
    false
}

// Eager reference for the small-board and scoring differential tests.
#[cfg(test)]
pub(super) fn reachable(
    reach: &mut ReachabilityWorkspace,
    before: u128,
    piece: usize,
    mask: u128,
) -> bool {
    drop_shadow(before) & mask == 0 || reach.can_lock(board(before), PIECES[piece], board(mask))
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
                built: 0,
                rows: Rows::default(),
            },
            masks: Box::new([0; 128]),
            coverage: Coverage::default(),
            metrics: Metrics::default(),
        }
    }
    #[cfg(test)]
    pub(in crate::search::discovery) fn accepts(
        &mut self,
        bag: &OneBag,
        reach: &mut ReachabilityWorkspace,
        field: u128,
        control: &ExecutionControl,
    ) -> Result<bool, ForwardSearchError> {
        self.accepts_or(bag, reach, field, control, bag.pc_lines(), |_| Ok(None))
    }

    pub(in crate::search::discovery) fn accepts_or(
        &mut self,
        bag: &OneBag,
        reach: &mut ReachabilityWorkspace,
        field: u128,
        control: &ExecutionControl,
        pc: Option<usize>,
        inverse: impl FnOnce(&mut Metrics) -> Result<Option<bool>, ForwardSearchError>,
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
        // One clear on a full bag adds 4*7 - 10 cells. Even with
        // partial stops, 18 extra cells require all seven locks.
        // Collect the first two placements of complete geometric covers
        // before solving each tile order. A failed opening pair refutes
        // all orders. Reflection only renames shapes in this relaxation.
        if field.count_ones() as usize == bag.start_cells + 4 * PIECES.len() - 10 {
            let start = packed(bag.initial);
            let top = bag.virtual_height(field.ilog2() as usize / 10 + 1, 1);
            let mut openings = super::opening::Openings::default();
            restorations(start, field, top, 1, |rows, frame| {
                openings.add_cut(frame ^ start, start, rows.selected.trailing_zeros());
                false
            });
            if !openings.possible(bag.reflected) {
                return Ok(false);
            }
        }
        // Relaxing movement and rotation access adds edges. The first
        // pass can reject any target, but only the exact pass can prove it.
        let before = self.metrics.visited;
        if !self.check::<true, true>(bag, reach, field, control, pc)? {
            return Ok(false);
        }
        // On a dense PC the relaxed pass can already visit more subsets
        // than there are input classes. Instead of repeating that traversal
        // with rotations, offer the exact job to the compact PC engine.
        // This crossover is a cost hint only, never a rejection.
        if field == 0 && pc.is_some() && self.metrics.visited - before >= super::CLASSES as u64 {
            if let Some(result) = inverse(&mut self.metrics)? {
                return Ok(result);
            }
        }
        self.check::<false, false>(bag, reach, field, control, pc)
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
        let pc = bag.pc_lines();
        // Inspect the actual bit even when another opening refutes P7.
        self.check::<true, false>(bag, reach, field, control, pc)?;
        let relaxed = self.coverage.covers(opening, tail);
        self.check::<false, false>(bag, reach, field, control, pc)?;
        let exact = self.coverage.covers(opening, tail);
        assert!(!exact || relaxed);
        Ok(exact)
    }

    fn check<const SUPPORT_ONLY: bool, const FOLD: bool>(
        &mut self,
        bag: &OneBag,
        reach: &mut ReachabilityWorkspace,
        field: u128,
        control: &ExecutionControl,
        pc: Option<usize>,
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
        let height = if field == 0 {
            0
        } else {
            field.ilog2() as usize / 10 + 1
        };
        let range = if field == 0 {
            pc.map(|d| (d, d))
        } else {
            bag.clear_range(cells)
        };
        let Some((shortest, max)) = range else {
            return Ok(false);
        };
        for count in (shortest..=max).step_by(2) {
            if cells + 10 * count < bag.start_cells + 4 {
                continue;
            }
            let top = bag.virtual_height(height, count);
            if top < bag.initial.occupied_height_10() as usize {
                continue;
            }
            debug_assert!(top <= ROWS);
            for side in [field, other] {
                let done = restorations(start, side, top, count, |rows, frame| {
                    if control.is_cancelled() {
                        return true;
                    }
                    let free = frame ^ start;
                    if count == 0 {
                        if free & !physical_mask != 0 {
                            return false;
                        }
                        return super::opening::covers(free, |active, tiles| {
                            proof.control.is_cancelled()
                                || Fixed {
                                    tiles: *tiles,
                                    gaps: [0; 7],
                                }
                                .covers::<SUPPORT_ONLY>(active, rows, &mut proof)
                        });
                    }
                    self.layout.prepare(free, rows, physical_mask);
                    self.layout
                        .tile::<SUPPORT_ONLY>(free, BAG, &mut Fixed::default(), &mut proof)
                });
                if control.is_cancelled() {
                    return Err(ForwardSearchError::Cancelled);
                }
                if done {
                    return Ok(true);
                }
                // Support and row projection commute with reflection.
                // Keep the second physical traversal for kicks and spin
                // preservation, and for multiple historical stop depths.
                if SUPPORT_ONLY
                    && FOLD
                    && field != other
                    && shortest == max
                    && (count == 0 || bag.preserve.is_none())
                {
                    return Ok(proof.coverage.complete_with_reflection());
                }
                if field == other {
                    break;
                }
            }
        }
        Ok(false)
    }
}

// A surviving row has to contain the corresponding initial cells. Test
// that immediately, before assigning any higher positions. The frontier
// contains one path, with no list of candidate targets or phase tables.
fn restorations(
    start: u128,
    field: u128,
    top: usize,
    cuts: usize,
    mut visit: impl FnMut(Rows, u128) -> bool,
) -> bool {
    if cuts == 0 {
        return start & !field == 0 && visit(Rows::new(0), field);
    }
    if start == 0 || cuts == 1 {
        // With an empty P7 start the two deleted rows must be adjacent.
        let mut selected = (1u16 << cuts) - 1;
        while selected < 1u16 << top {
            let rows = Rows::new(selected);
            let frame = rows.restore(field);
            if start & !frame == 0 && visit(rows, frame) {
                return true;
            }
            selected <<= 1;
        }
        return false;
    }
    fn walk(
        base: u128,
        target: u128,
        y: usize,
        ceiling: usize,
        left: usize,
        mask: u16,
        visit: &mut impl FnMut(Rows, u128) -> bool,
    ) -> bool {
        if left == 0 || y + left == ceiling {
            let rows = Rows::new(mask | (((1u16 << left) - 1) << y));
            let frame = rows.restore(target);
            return base & !frame == 0 && visit(rows, frame);
        }
        let prev = y - mask.count_ones() as usize;
        let compatible = ((base >> (10 * y)) & !(target >> (10 * prev))) & FULL == 0;
        walk(
            base,
            target,
            y + 1,
            ceiling,
            left - 1,
            mask | (1 << y),
            visit,
        ) || compatible && walk(base, target, y + 1, ceiling, left, mask, visit)
    }
    walk(start, field, 0, top, cuts, 0, &mut visit)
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
            .check::<true, false>(&bag, &mut reach, field, &control, bag.pc_lines())
            .unwrap());
        assert_eq!(solver.metrics.locks, 0);
        assert!(!solver.accepts(&bag, &mut reach, field, &control).unwrap());
        assert!(solver.metrics.locks > 0);
        solver.metrics = Metrics::default();
    }
}

#[cfg(test)]
#[test]
fn compiled_contacts_match_board_tests_for_every_subset() {
    let column = 1u128 | (1 << 10) | (1 << 20) | (1 << 30);
    let tiles = std::array::from_fn(|i| column << (2 * (i % 3) + 40 * (i / 3)));
    let base = (1 << 104) | (1 << 92) | (1 << 7);
    for omit in 0..=7 {
        let active = BAG & !(1 << omit);
        let exact = Contacts::compile::<false>(base, &tiles, active);
        let relaxed = Contacts::compile::<true>(base, &tiles, active);
        for used in 0..=BAG {
            if used & !active != 0 {
                continue;
            }
            let mut field = base;
            for (i, mask) in tiles.iter().enumerate() {
                if used & (1 << i) != 0 {
                    field |= *mask;
                }
            }
            let mut grounded = 0;
            let mut blocked = 0;
            for (i, &mask) in tiles.iter().enumerate() {
                let bit = 1 << i;
                if active & !used & bit != 0 && mask & (FULL | (field << 10)) != 0 {
                    grounded |= bit;
                    if mask & drop_shadow(field) != 0 {
                        blocked |= bit;
                    }
                }
            }
            assert_eq!(exact.at(used), (grounded, blocked));
            assert_eq!(relaxed.at(used), (grounded, 0));
        }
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
    let mut fixed = Fixed::default();
    fixed.tiles[t] = mask;

    let rows = Rows::new(1);
    let exact = fixed.choices::<false>(rows, None, save, 1 << t, 0, before);
    assert_eq!(exact.ready, 0);
    assert_eq!(exact.pending, 1 << t);
    assert_eq!(exact.parent.rotations, 1 << t);
    let relaxed = fixed.choices::<true>(rows, None, save, 1 << t, 0, before);
    assert_eq!(relaxed.ready, 1 << t);
    assert_eq!(relaxed.pending, 0);
    let disabled = Some(SpinProfileId::Disabled);
    let rejected = fixed.choices::<false>(rows, None, disabled, 1 << t, 0, before);
    assert_eq!(rejected.ready | rejected.pending, 0);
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
fn projected_top_buckets_match_full_pose_enumeration() {
    use std::collections::BTreeSet;
    let mut solver = Solver::new();
    let mut random = 1_u128;
    for selected in [
        0u16, 1, 8, 5, 0x108, 0x25, 0x512, 0x80b, 0x1f, 0x55b, 0x3ff, 0xfff,
    ] {
        for height in [6, 8, ROWS] {
            let limit = (1u128 << (10 * height)) - 1;
            let mut rows = Rows::new(selected);
            rows.physical_mask = limit;
            for _ in 0..if selected.count_ones() > 7 { 1 } else { 4 } {
                random = random.wrapping_mul(0xda942042e4dd58b5).wrapping_add(1);
                let free = (random | random.rotate_right(19)) & ((1 << BITS) - 1);
                solver.layout.prepare(free, rows, limit);
                let mut tiles = vec![];
                let mut todo = free;
                while todo != 0 {
                    let top = todo.trailing_zeros() as usize;
                    todo &= todo - 1;
                    solver.layout.prepare_top(top);
                    for tile in &solver.layout.at[top] {
                        assert_eq!(tile.mask.ilog2() as usize, top);
                        tiles.push(*tile);
                    }
                }
                let mut phase = selected;
                loop {
                    let mut expected = BTreeSet::new();
                    for (piece, poses) in catalog().iter().enumerate() {
                        for &pose in poses {
                            pose.contained(rows.project(free, phase) & limit, |m| {
                                expected.insert((piece, rows.lift(m, phase)));
                            });
                        }
                    }
                    let mut actual = BTreeSet::new();
                    for tile in &tiles {
                        let physical = rows.project(tile.mask, phase);
                        if tile.gaps & !phase == 0
                            && physical.count_ones() == 4
                            && physical & !limit == 0
                        {
                            assert!(actual.insert((tile.piece, tile.mask)));
                        }
                    }
                    assert_eq!(
                        actual, expected,
                        "rows={selected:x} phase={phase:x} height={height}"
                    );
                    if phase == 0 {
                        break;
                    }
                    phase = (phase - 1) & selected;
                }
            }
        }
    }
}

#[test]
fn surviving_rows_match_literal_restorations_with_gaps() {
    for height in 1..=ROWS {
        let mut base = 0u128;
        let mut field = 0u128;
        for y in 0..height {
            if y % 4 != 2 {
                base |= 1u128 << (10 * y + y % 3);
            }
            field |= 7u128 << (10 * y);
        }
        for d in 0..=height {
            let target = field >> (10 * d);
            let mut actual = Vec::new();
            restorations(base, target, height, d, |rows, b| {
                actual.push((rows.selected, b));
                false
            });
            actual.sort_unstable();
            let expected: Vec<_> = (0u16..(1 << height))
                .filter(|v| v.count_ones() as usize == d)
                .map(|m| (m, Rows::new(m).restore(target)))
                .filter(|&(_, b)| base & !b == 0)
                .collect();
            assert_eq!(actual, expected);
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
    let control = ExecutionControl::default();
    let mut masks = [0; 128];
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
                    let mut fixed = Fixed::default();
                    fixed.tiles[p] = mask;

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
                            // An input starting with this piece can use a
                            // one-lock tiling iff its only edge is proved.
                            let mut coverage = Coverage::default();
                            let mut proof = ProofRun {
                                base: before,
                                control: &control,
                                reach: &mut reach,
                                preserve: Some(profile),
                                masks: &mut masks,
                                coverage: &mut coverage,
                                metrics: &mut Metrics::default(),
                            };
                            fixed.covers::<false>(1 << p, Rows::new(1), &mut proof);
                            let opening = [p, (p + 1) % 7, (p + 2) % 7];
                            assert_eq!(
                                coverage.covers(opening, 0),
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
