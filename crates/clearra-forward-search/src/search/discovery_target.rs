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
    residue: usize,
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

impl Target {
    pub fn new(
        pair: [ForwardBoard; 2],
        config: ForwardSearchConfig,
        len: usize,
        damage: bool,
    ) -> Self {
        let mut target = Self {
            pair,
            max_one_clear: false,
            residue: cells(pair[0]) & 2,
            before: Vec::new(),
            require_t: false,
        };
        let start = cells(config.board);
        let end = cells(pair[0]);
        // At most five possible residues of the lock count. Every earlier
        // solution would remove two fewer rows than the largest feasible one.
        let Some(extra) = (len.saturating_sub(4)..=len).rev().find_map(|n| {
            n.checked_mul(4)?
                .checked_add(start)?
                .checked_sub(end)
                .filter(|v| v % 10 == 0)
        }) else {
            return target;
        };
        if extra >= 20 {
            return target;
        }
        target.max_one_clear = true;
        if extra == 0 {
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

    // True if we have already checked every child before scoring.
    pub fn compiled(&self) -> bool {
        self.max_one_clear
    }

    // A deletion changes bit 1 of the occupied count. When at most
    // one is possible, equal residues rule out any subsequent clear.
    pub(super) fn no_more_clears(&self, board: ForwardBoard) -> bool {
        self.max_one_clear && cells(board) & 2 == self.residue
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
        if cells(board) & 2 == self.residue {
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
