//! Necessary conditions for a lock on the way to a known common field.
//! Counts determine the number of removed rows modulo two. When at most
//! one can disappear, build the inverse images once for all queue probes.
use super::{
    demand::{ClearIndex, Section},
    t_corner_counts, ForwardBoard, ForwardSearchConfig, ForwardSearchMode, PieceKind,
    SpinProfileId,
};
use crate::reachability::{piece_index, ReachabilityWorkspace};
use std::sync::OnceLock;

pub(super) struct Target {
    pub pair: [ForwardBoard; 2],
    max_one_clear: bool,
    end: usize,
    unused: usize,
    before: Vec<ForwardBoard>,
    require_t: bool,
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
            max_one_clear: false,
            end,
            unused: usize::MAX,
            before: Vec::new(),
            require_t: false,
        };
        // A lock moves four cells from the remaining supply to the board.
        // Only a clear changes their sum, by ten. Thus the largest feasible
        // total depth, modulo five, is fixed throughout every probe.
        let Some((unused, clears)) = last_stop(start, end, len) else {
            return target;
        };
        target.unused = unused;
        if clears >= 2 {
            return target;
        }
        target.max_one_clear = true;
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
        self.max_one_clear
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

    // A deletion changes bit 1 of the occupied count. When at most
    // one is possible, equal residues rule out any subsequent clear.
    pub(super) fn no_more_clears(&self, board: ForwardBoard) -> bool {
        self.max_one_clear && (cells(board) & 2) == (self.end & 2)
    }

    #[inline]
    pub fn allows(&self, board: ForwardBoard, piece: PieceKind, cleared: u8) -> bool {
        if !self.max_one_clear {
            return true;
        }
        if cleared > 1 || (self.require_t && cleared == 1 && piece != PieceKind::T) {
            return false;
        }
        // Each lock adds 4 and each cleared row removes 10. Matching
        // residues means the sole deletion has already taken place.
        if (cells(board) & 2) == (self.end & 2) {
            subset(board, self.pair[0])
                || (self.pair[0] != self.pair[1] && subset(board, self.pair[1]))
        } else {
            cleared == 0 && self.before.iter().any(|&open| subset(board, open))
        }
    }
}

// Every input must have at least one legal first lock compatible with the
// target. There are only seven active pieces and at most two choices per
// input. Test each piece at most once, even across 5,040 different queues.
// Ignore B2B and spin evidence here, since they can only remove choices.
#[derive(Default)]
pub(super) struct FirstLocks {
    choices: Vec<u8>,
    starts: [Vec<(ForwardBoard, u8)>; 7],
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
                    self.starts[i].push((next, lines));
                }
            }
        }
    }
    pub(super) fn possible(&self, target: &Target) -> bool {
        if !target.compiled() {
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
                    .any(|&(b, n)| target.allows(b, piece, n))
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
                        max_one_clear: max < 2,
                        require_t: false,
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
