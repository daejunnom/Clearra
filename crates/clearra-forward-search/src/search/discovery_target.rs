//! Necessary conditions for a lock on the way to a known common field.
//! Counts determine the number of removed rows modulo two. When at most
//! one can disappear, build the inverse images once for all queue probes.
use super::{
    demand::{ClearIndex, Section},
    t_corner_counts, ForwardBoard, ForwardSearchConfig, ForwardSearchMode, PieceKind,
    SpinProfileId,
};
use crate::reachability::{piece_index, ReachabilityWorkspace};
use clearra_core_domain::board::standard_pc_board::Board256Mask;
use std::sync::OnceLock;

pub(super) struct Target {
    pub pair: [ForwardBoard; 2],
    max_deletions: usize,
    end: usize,
    unused: usize,
    before: Vec<ForwardBoard>,
    require_t: bool,
    pub(super) gap_free_pc: bool,
}

// The seed's explicit suffix filter and the PC probe's free-cell filter
// never run on the same expansion. Keep a single optional hot-loop test.
pub(super) enum Footprints<'a> {
    Listed(&'a [ForwardBoard]),
    Free(ForwardBoard),
    Either(ForwardBoard, ForwardBoard),
}

impl Footprints<'_> {
    #[inline]
    pub(super) fn admits(&self, mask: ForwardBoard) -> bool {
        match self {
            Self::Listed(masks) => masks.contains(&mask),
            Self::Free(free) => subset(mask, *free),
            Self::Either(a, b) => subset(mask, *a) || subset(mask, *b),
        }
    }
}

#[inline]
fn subset(board: ForwardBoard, mask: ForwardBoard) -> bool {
    let [a, b, c, d] = board.words();
    let [x, y, z, w] = mask.words();
    (a & !x) | (b & !y) | (c & !z) | (d & !w) == 0
}

pub(super) fn cells(b: ForwardBoard) -> usize {
    b.words().iter().map(|w| w.count_ones() as usize).sum()
}

// Return unused draws and the number of lines removed at the latest
// possible stopping depth. Queue lengths have already been checked as u32.
pub(super) fn last_stop(start: usize, end: usize, len: usize) -> Option<(usize, usize)> {
    let slack = (start as u64 + 4 * len as u64).checked_sub(end as u64)?;
    if !slack.is_multiple_of(2) {
        return None;
    }
    // 4u = slack (mod 10). The inverse of 2 modulo 5 is 3.
    let unused = ((slack / 2 * 3) % 5) as usize;
    if unused >= len {
        return None;
    }
    let extra = slack.checked_sub(4 * unused as u64)?;
    Some((unused, (extra / 10) as usize))
}

impl Target {
    pub fn new(
        pair: [ForwardBoard; 2],
        config: ForwardSearchConfig,
        len: usize,
        damage: bool,
    ) -> Self {
        let start = cells(config.board);
        let end = cells(pair[0]);
        let mut target = Self {
            pair,
            max_deletions: usize::MAX,
            end,
            unused: usize::MAX,
            before: Vec::new(),
            require_t: false,
            gap_free_pc: false,
        };
        // A lock moves four cells from the remaining supply to the board.
        // Only a clear changes their sum, by ten. Thus the largest feasible
        // total depth, modulo five, is fixed throughout every probe.
        let Some((unused, clears)) = last_stop(start, end, len) else {
            return target;
        };
        target.unused = unused;
        target.max_deletions = clears;
        // A supported, connected piece cannot create a new empty row
        // under the roof. Clearing rows preserves that invariant as well.
        target.gap_free_pc = end == 0
            && pair[1].is_empty()
            && (0..config.board.occupied_height_10()).all(|y| config.board.row_10(y) != 0);
        if clears >= 2 {
            return target;
        }
        if clears == 0 {
            return target;
        }
        // With a single clear from empty to nonempty, the only attack of
        // two or more from neutral chains in these profiles is a regular
        // T single. The immobility fallback scores as mini. Keep every
        // three-corner pose, including possible fifth-kick upgrades.
        target.require_t = damage
            && start == 0
            && end != 0
            && matches!(config.mode, ForwardSearchMode::DamageAtLeast(2..))
            && config.initial_combo.is_none()
            && config.initial_back_to_back.is_none()
            && matches!(
                config.spin_profile,
                SpinProfileId::AllMiniPlus
                    | SpinProfileId::AllMini
                    | SpinProfileId::TSpins
                    | SpinProfileId::TSpinsPlus
            );
        target.add_rows(pair[0], config.height, config.board);
        if pair[0] != pair[1] {
            target.add_rows(pair[1], config.height, config.board);
        }
        target
    }

    fn add_rows(&mut self, field: ForwardBoard, height: u8, initial: ForwardBoard) {
        // A row inserted above the highest occupied row is permitted.
        // Upper target cells may also have been added after compaction.
        for (row, expanded) in crate::board::restored_rows(field, height) {
            // All initial cells either survive or belong to the one row.
            if !subset(initial, expanded) {
                continue;
            }
            if !self.require_t {
                self.before.push(expanded);
                continue;
            }
            // The full row has to intersect T. Remove that footprint from
            // the optimistic pre-clear occupancy. All older cells survive
            // up to the clear, so none can occupy the reserved footprint.
            static T_SECTIONS: OnceLock<Vec<&Section>> = OnceLock::new();
            for pose in T_SECTIONS.get_or_init(|| {
                ClearIndex::get(PieceKind::T)
                    .by_gap
                    .iter()
                    .flatten()
                    .collect()
            }) {
                let Some(bottom) = row.checked_sub(pose.offset) else {
                    continue;
                };
                if bottom + pose.span > height {
                    continue;
                }
                let mut open = expanded.words();
                let mut fits = true;
                for i in 0..pose.span {
                    let mut bits = pose.rows[usize::from(i)];
                    if bits & !expanded.row_10(bottom + i) != 0 {
                        fits = false;
                        break;
                    }
                    while bits != 0 {
                        let index = 10 * usize::from(bottom + i) + bits.trailing_zeros() as usize;
                        open[index / 64] &= !(1u64 << (index % 64));
                        bits &= bits - 1;
                    }
                }
                if !fits {
                    continue;
                }
                let open = ForwardBoard::from_words(open);
                if t_corner_counts(
                    open,
                    height,
                    PieceKind::T,
                    pose.rotation,
                    pose.x,
                    bottom as i8,
                )
                .0 >= 3
                {
                    self.before.push(open);
                }
            }
        }
    }

    // Only a one-clear target populates before. T-specific masks lack
    // the reserved T, and lifting a top-row cell would truncate it.
    // Neither is a complete geometric frame for an exact cover.
    pub(super) fn one_clear_frames(&self, height: u8) -> Option<&[ForwardBoard]> {
        (!self.require_t && !self.before.is_empty() && self.pair[0].occupied_height_10() < height)
            .then_some(&self.before)
    }

    // True if we have already checked every child before scoring.
    pub fn compiled(&self) -> bool {
        self.max_deletions <= 1
    }

    // A surviving old row can only gain cells. Compaction keeps its order,
    // so survivors match a bottom prefix of the target. At most d deletions
    // require a match of length h-d. Greedily take the first fitting old row
    // for each target row. Inductively the j-th greedy match is no later
    // than the j-th match in any other embedding: all rows after the latter's
    // previous match are still available. This computes the same optimistic
    // test as enumerating deletion subsets, in one pass, even with holes.
    #[inline]
    pub(super) fn embeds(&self, board: ForwardBoard, d: usize) -> bool {
        if d == 0 {
            return subset(board, self.pair[0])
                || (self.pair[0] != self.pair[1] && subset(board, self.pair[1]));
        }
        let height = board.occupied_height_10();
        if d >= usize::from(height) {
            return true;
        }
        let needed = height - d as u8;
        let fits = |field: ForwardBoard| {
            let mut kept = 0;
            for y in 0..height {
                if board.row_10(y) & !field.row_10(kept) == 0 {
                    kept += 1;
                    if kept == needed {
                        return true;
                    }
                } else if y - kept == d as u8 {
                    return false;
                }
            }
            false
        };
        fits(self.pair[0]) || (self.pair[0] != self.pair[1] && fits(self.pair[1]))
    }

    #[inline]
    fn allows_start(&self, board: ForwardBoard, piece: PieceKind, cleared: u8) -> bool {
        if self.compiled() {
            return self.allows(board, piece, cleared);
        }
        // Every earlier stop removes at most this many rows. A successful
        // first lock itself embeds with no further locks or deletions.
        self.max_deletions
            .checked_sub(usize::from(cleared))
            .is_some_and(|remaining| self.embeds(board, remaining))
    }

    // The caller tests the current lock for success before asking whether
    // another lock can help. Both target orientations have the same size.
    pub(super) fn has_locks(&self, left: usize) -> bool {
        left > self.unused
    }

    #[inline]
    pub(super) fn clear_budget(&self, board: ForwardBoard, left: usize) -> Option<usize> {
        let locks = left.checked_sub(self.unused)?;
        if locks == 0 {
            return None;
        }
        let extra = (cells(board) as u64 + 4 * locks as u64).checked_sub(self.end as u64)?;
        debug_assert_eq!(extra % 10, 0);
        Some((extra / 10) as usize)
    }

    #[inline]
    fn holes_in(frame: ForwardBoard, board: ForwardBoard) -> Option<ForwardBoard> {
        subset(board, frame).then(|| {
            ForwardBoard::from_mask(
                Board256Mask::from_words(frame.words())
                    .without(Board256Mask::from_words(board.words())),
            )
        })
    }

    #[inline]
    pub(super) fn surviving_footprints(&self, board: ForwardBoard) -> Option<Footprints<'_>> {
        let a = Self::holes_in(self.pair[0], board);
        if self.pair[0] == self.pair[1] {
            return a.map(Footprints::Free);
        }
        // Both parent and lock must fit the SAME orientation. Taking
        // the union of the masks would admit a mixed-orientation lock.
        match (a, Self::holes_in(self.pair[1], board)) {
            (Some(x), Some(y)) => Some(Footprints::Either(x, y)),
            (Some(x), None) | (None, Some(x)) => Some(Footprints::Free(x)),
            (None, None) => None,
        }
    }

    // If the pre-clear roof is h and this lock clears c rows, a gap-free
    // stack still needs at least h-c deletions. Thus h <= d, even for
    // shorter stops. At the latest stop exactly four cells remain free,
    // so containment of a legal tetromino forces the exact complement.
    #[inline]
    pub(super) fn pc_holes(&self, board: ForwardBoard, d: usize) -> Option<ForwardBoard> {
        debug_assert!(self.gap_free_pc && d <= crate::FORWARD_BOARD_HEIGHT as usize);
        let frame = Board256Mask::all_cells((10 * d) as u16).ok()?;
        Self::holes_in(ForwardBoard::from_mask(frame), board)
    }

    // A deletion changes bit 1 of the occupied count. When at most
    // one is possible, equal residues rule out any subsequent clear.
    pub(super) fn no_more_clears(&self, board: ForwardBoard) -> bool {
        self.compiled() && (cells(board) & 2) == (self.end & 2)
    }

    #[inline]
    pub fn allows(&self, board: ForwardBoard, piece: PieceKind, cleared: u8) -> bool {
        if !self.compiled() {
            return true;
        }
        if cleared > 1 || (self.require_t && cleared == 1 && piece != PieceKind::T) {
            return false;
        }
        // Each lock adds 4 and each cleared row removes 10. Matching
        // residues means the sole deletion has already taken place.
        if (cells(board) & 2) == (self.end & 2) {
            self.embeds(board, 0)
        } else {
            cleared == 0 && self.before.iter().any(|&open| subset(board, open))
        }
    }
}

// Every input must have at least one legal first lock compatible with the
// target. There are only seven active pieces and at most two choices per
// input. Test each piece at most once, even across 5,040 different queues.
// Apply the configured B2B rule to the first lock. Future lock constraints
// only narrow the optimistic set of compatible starts.
#[derive(Default)]
pub(super) struct FirstLocks {
    choices: Vec<u8>,
    starts: [Vec<(ForwardBoard, u8)>; 7],
    erase_all: usize,
}
impl FirstLocks {
    pub(super) fn add_input(&mut self, q: &[PieceKind], hold: bool) {
        let mut mask = 1 << piece_index(q[0]);
        if hold && q.len() > 1 {
            mask |= 1 << piece_index(q[1]);
        }
        if !self.choices.contains(&mask) {
            self.choices.push(mask);
        }
    }
    pub(super) fn compile(
        &mut self,
        config: ForwardSearchConfig,
        reach: &mut ReachabilityWorkspace,
    ) {
        let needed = self.choices.iter().fold(0, |a, b| a | b);
        let mut erase = [usize::MAX; 7];
        for piece in PieceKind::STANDARD_TETROMINOES {
            let i = piece_index(piece);
            if needed & (1 << i) == 0 {
                continue;
            }
            let save =
                config.line_clear_policy == super::ForwardLineClearPolicy::PreserveBackToBack;
            let policy = super::BackToBackPreservationPolicy::new(super::SpinProfile::builtin(
                config.spin_profile,
            ));
            for &lock in reach.forward_locks(
                config.board,
                piece,
                save && super::rotation_evidence_affects_result(config.spin_profile, piece),
                save && super::immobility_affects_result(config.spin_profile, piece),
            ) {
                let (next, _, lines) =
                    super::place_and_clear(10, config.height, config.board.union(lock.mask));
                if save
                    && lines != 0
                    && !policy.allows(super::scoring_edge(
                        config.board,
                        config.height,
                        piece,
                        lock,
                        lines,
                        next.is_empty(),
                        super::t_corners_affect_result(config.spin_profile, piece),
                    ))
                {
                    continue;
                }
                if !self.starts[i].contains(&(next, lines)) {
                    erase[i] =
                        erase[i].min(usize::from(next.occupied_height_10()) + usize::from(lines));
                    self.starts[i].push((next, lines));
                }
            }
        }
        // Every first choice has a witness whose entire post-clear stack
        // can optimistically disappear at this budget. Compute once.
        self.erase_all = self
            .choices
            .iter()
            .map(|&mask| {
                let a = mask.trailing_zeros() as usize;
                let b = mask.ilog2() as usize;
                erase[a].min(erase[b])
            })
            .max()
            .unwrap_or(0);
    }
    // Compute once per request. The exact supply determines a single
    // possible clear count even for repeated pieces and multiple bags.
    pub(super) fn pc_lines(&self, initial: ForwardBoard, len: usize) -> Option<usize> {
        let d = clearra_core_domain::board::standard_pc_board::exact_supply_lines(
            cells(initial),
            0,
            len,
        )?;
        let height = initial.occupied_height_10();
        let occupied = (0..height).filter(|&y| initial.row_10(y) != 0).count();
        // With initial gaps the post-lock roof can include empty rows.
        if d < occupied || (occupied == usize::from(height) && d < self.erase_all) {
            return None;
        }
        Some(d)
    }

    // Zero/one-clear covers already have specialized opening filters.
    // Above erase_all each pair has a start that can vanish completely
    // in the relaxed embedding, so there is no information to gain.
    pub(super) fn needs_multi_check(&self, start: usize, end: usize, len: usize) -> bool {
        self.erase_all > 2
            && last_stop(start, end, len)
                .is_some_and(|(_, d)| (2..self.erase_all).contains(&d))
    }

    pub(super) fn possible(&self, target: &Target) -> bool {
        if !target.compiled() && target.max_deletions >= self.erase_all {
            return true;
        }
        let mut tested = 0u8;
        let mut allowed = 0u8;
        for &choices in &self.choices {
            if choices & allowed != 0 {
                continue;
            }
            let mut unseen = choices & !tested;
            while unseen != 0 {
                let bit = unseen.isolate_lowest_one();
                unseen ^= bit;
                tested |= bit;
                let i = bit.trailing_zeros() as usize;
                let piece = PieceKind::STANDARD_TETROMINOES[i];
                if self.starts[i]
                    .iter()
                    .any(|&(b, n)| target.allows_start(b, piece, n))
                {
                    allowed |= bit;
                    break;
                }
            }
            if choices & allowed == 0 {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(pair: [ForwardBoard; 2], max_deletions: usize) -> Target {
        Target {
            pair,
            max_deletions,
            end: cells(pair[0]),
            unused: 0,
            before: Vec::new(),
            require_t: false,
            gap_free_pc: false,
        }
    }

    #[test]
    fn surviving_footprints_agree_with_parent_and_lock_in_one_orientation() {
        let board = |bits| ForwardBoard::from_words([bits, 0, 0, 0]);
        let t = target([board(0x3f), board(0x3f0)], 0);
        for parent in [0, 1, 0x10, 0x200, 0x201] {
            let filter = t.surviving_footprints(board(parent));
            for locked in 0..1024_u64 {
                if locked.count_ones() != 4 || locked & parent != 0 {
                    continue;
                }
                assert_eq!(
                    filter.as_ref().is_some_and(|f| f.admits(board(locked))),
                    t.embeds(board(parent | locked), 0)
                );
            }
        }
    }

    #[test]
    fn pc_preclear_mask_matches_postclear_embedding_including_intermediate_clears() {
        use crate::ForwardSearchQuery;
        use clearra_rules::profile::rule_profile::RuleProfileId;

        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            24,
            vec![PieceKind::O, PieceKind::I],
            true,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        let mut config = ForwardSearchConfig::from_query(&query);
        let pc = [ForwardBoard::EMPTY; 2];
        let low = ForwardBoard::from_words([1020 | (1020 << 10), 0, 0, 0]);
        let mut wide = ForwardBoard::EMPTY;
        for y in 0..7 {
            for x in 0..10 {
                if x != 4 && (y != 6 || x != 5) {
                    wide.insert(10 * y + x);
                }
            }
        }
        let mut reach = ReachabilityWorkspace::new(config.height, config.rule_profile).unwrap();
        // A PC on lock one can be terminal (one draw) or intermediate
        // (six draws). The last board spans two words.
        for (board, len, d) in [(low, 1, 2), (low, 6, 4), (wide, 2, 7)] {
            config.board = board;
            let t = Target::new(pc, config, len, false);
            assert!(t.gap_free_pc);
            assert_eq!(t.clear_budget(board, len), Some(d));
            let free = t.pc_holes(board, d).unwrap();
            let filter = Footprints::Free(free);
            for piece in PieceKind::STANDARD_TETROMINOES {
                for lock in reach.forward_locks(board, piece, false, false) {
                    let (after, _, cleared) =
                        super::super::place_and_clear(10, config.height, board.union(lock.mask));
                    let possible = d
                        .checked_sub(usize::from(cleared))
                        .is_some_and(|left| t.embeds(after, left));
                    assert_eq!(filter.admits(lock.mask), possible);
                }
            }
            if board == low {
                let square = ForwardBoard::from_words([3 | (3 << 10), 0, 0, 0]);
                assert!(filter.admits(square));
                if len == 1 {
                    assert_eq!(free, square);
                }
            }
        }
        assert!(!Target::new([low; 2], config, 1, false).gap_free_pc);
        config.board = ForwardBoard::from_words([1020 | (1020 << 20), 0, 0, 0]);
        assert!(!Target::new(pc, config, 2, false).gap_free_pc);
    }

    #[test]
    fn greedy_embedding_matches_every_subset_with_internal_empty_rows() {
        // All occupancies on three rows of two columns. The oracle chooses
        // deleted rows explicitly and compacts once in the original order.
        let field = |code: u64| {
            let rows = (0..3).fold(0, |b, y| b | ((code >> (2 * y)) & 3) << (10 * y));
            ForwardBoard::from_words([rows, 0, 0, 0])
        };
        for before in (0..64).map(field) {
            for after in (0..64).map(field) {
                let candidate = target([after; 2], 3);
                let minimum = (0u8..8)
                    .filter(|&deleted| {
                        let mut dest = 0;
                        for y in 0..3 {
                            if deleted & (1 << y) == 0 {
                                if before.row_10(y) & !after.row_10(dest) != 0 {
                                    return false;
                                }
                                dest += 1;
                            }
                        }
                        true
                    })
                    .map(u8::count_ones)
                    .min()
                    .unwrap();
                for budget in 0..=3 {
                    assert_eq!(candidate.embeds(before, budget), budget >= minimum as usize);
                }
            }
        }
    }

    #[test]
    fn multiclear_starts_charge_prior_deletions_and_keep_first_hits_and_mirrors() {
        let mut left = ForwardBoard::EMPTY;
        let mut right = ForwardBoard::EMPTY;
        for row in [6, 12, 19, 23] {
            left.insert(10 * row);
            right.insert(10 * row + 9);
        }
        let i = PieceKind::I;
        let o = PieceKind::O;
        let mut first = FirstLocks {
            erase_all: usize::MAX,
            ..Default::default()
        };
        first.add_input(&[i, o], true);
        first.starts[piece_index(i)].push((left, 2));
        first.starts[piece_index(o)].push((right, 3));
        assert!(!first.possible(&target([right; 2], 2)));
        assert!(first.possible(&target([right, left], 2)));
        assert!(first.possible(&target([left; 2], 4)));
        first.starts[piece_index(o)].push((right, 2));
        assert!(first.possible(&target([right; 2], 2)));
        first.add_input(&[i, o], false);
        assert!(!first.possible(&target([right; 2], 2)));
    }

    #[test]
    fn invariant_stop_depth_matches_direct_row_counts() {
        for len in 1..=14 {
            for start in 0..=30 {
                for end in 0..=48 {
                    let direct = |b: usize, left: usize| {
                        (1..=left).rev().find_map(|k| {
                            let extra = (b + 4 * k).checked_sub(end)?;
                            extra.is_multiple_of(10).then_some((left - k, extra / 10))
                        })
                    };
                    let bound = last_stop(start, end, len);
                    assert_eq!(bound, direct(start, len));
                    let Some((unused, max)) = bound else {
                        continue;
                    };
                    let target = Target {
                        pair: [ForwardBoard::EMPTY; 2],
                        end,
                        unused,
                        max_deletions: max,
                        require_t: false,
                        gap_free_pc: false,
                        before: Vec::new(),
                    };
                    for used in 1..len {
                        let left = len - used;
                        let placed = start + 4 * used;
                        for clears in 0..=placed / 10 {
                            let b = placed - 10 * clears;
                            let bits = (1u128 << b) - 1;
                            let board =
                                ForwardBoard::from_words([bits as u64, (bits >> 64) as u64, 0, 0]);
                            assert_eq!(
                                target.clear_budget(board, left),
                                direct(b, left).map(|(_, d)| d)
                            );
                        }
                    }
                }
            }
        }
    }
}
