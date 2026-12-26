//! An exact upper envelope for a sparse, empty first bag.
//! At most two rows disappear. A perfect clear requires the first five
//! pieces to cover a rectangle of two rows, which no five distinct pieces
//! can do (exhaustive projection test below). Even if the rows disappear
//! separately, nonadjacent rows receive at most 19 cells from the bag.
//! Thus at most one combo increment and one B2B bonus are possible.
//! After a first single the only base award above zero is a regular T
//! single. Four needs a T double, three needs that double or two difficult
//! singles including a regular T. These are necessary, never sufficient.

use super::{
    demand::Gaps, pair, ForwardBoard, ForwardSearchConfig, PieceKind, SpinProfileId,
    TetrioDamageState,
};
use crate::reachability::piece_index;

const FULL: u16 = 1023;

#[derive(Clone, Copy)]
pub(super) struct Bag {
    remaining: u8,
    next: PieceKind,
    before_t: u8,
    used: u8,
    through_t: Option<&'static Gaps>,
    height: u8,
}

impl Bag {
    pub(super) fn compile(
        config: ForwardSearchConfig,
        queue: &[PieceKind],
        start: usize,
    ) -> Option<Self> {
        if !config.board.is_empty()
            || queue.len() > 7
            || config.initial_back_to_back.is_some()
            || config.initial_combo.is_some()
            || !matches!(
                config.spin_profile,
                SpinProfileId::AllMiniPlus
                    | SpinProfileId::AllMini
                    | SpinProfileId::TSpins
                    | SpinProfileId::TSpinsPlus
            )
        {
            return None;
        }
        let mut all = 0_u8;
        let mut remaining = 0_u8;
        let mut before_t = 0_u8;
        let mut through_t = None;
        for (i, &p) in queue.iter().enumerate() {
            let bit = 1 << piece_index(p);
            if all & bit != 0 {
                return None;
            }
            all |= bit;
            if i < start {
                continue;
            }
            // On turn three the only possible T clear needs disjoint
            // I4 + J/L3 + T3. Neither earlier piece can occupy a corner
            // inside the T interval. No regular T spin is possible.
            if p == PieceKind::T && i >= 3 {
                before_t = remaining;
                through_t = Gaps::from_pieces(queue[start..=i].iter().copied());
            }
            remaining |= bit;
        }
        Some(Self {
            remaining,
            next: *queue.get(start)?,
            before_t,
            through_t,
            used: start as u8,
            height: config.height,
        })
    }

    // A held piece can come from before the cursor. Rebuild the remaining
    // inventory from the live sources, reserving T as late as possible.
    // Giving the setup all other pieces also covers earlier T locks.
    pub(super) fn live(
        mut self,
        active: PieceKind,
        hold: Option<PieceKind>,
        tail: &[PieceKind],
    ) -> Self {
        let pieces = || {
            std::iter::once(active)
                .chain(hold)
                .chain(tail.iter().copied())
        };
        self.remaining = pieces().fold(0, |bits, p| bits | (1 << piece_index(p)));
        let t = 1 << piece_index(PieceKind::T);
        self.through_t = if self.remaining & t != 0 {
            self.before_t = self.remaining & !t;
            self.next = pieces().find(|&p| p != PieceKind::T).unwrap_or(active);
            Gaps::from_pieces(pieces())
        } else {
            None
        };
        self
    }

    fn double(&self, board: ForwardBoard) -> bool {
        if self.through_t.is_none() || self.used + (self.before_t.count_ones() as u8) + 1 < 6 {
            return false;
        }
        self.any_pair(board, |low, high| {
            pair::with_final_t(low, high, self.before_t)
        })
    }

    #[inline]
    fn any_pair(&self, board: ForwardBoard, test: impl Fn(u16, u16) -> bool) -> bool {
        // Two fresh adjacent rows are possible at any stage. Inspect only
        // one such pair. The single-row alternative may expose a sky row.
        let mut low = FULL ^ board.row_10(0);
        for y in 1..=(board.occupied_height_10() + 1).min(self.height) {
            let high = FULL ^ board.row_10(y);
            if test(low, high) {
                return true;
            }
            low = high;
        }
        false
    }

    pub(super) fn possible(
        self,
        board: ForwardBoard,
        state: TetrioDamageState,
        goal: u32,
        gaps: &Gaps,
        mut config: ForwardSearchConfig,
    ) -> bool {
        if state.total_damage() >= goal {
            return true;
        }
        if goal > 4 {
            return false;
        }
        let cells = board.words().into_iter().map(u64::count_ones).sum::<u32>();
        let removed = 4 * u32::from(self.used) - cells;
        if removed >= 20 {
            return false;
        }
        // The very next T must itself earn two (or four for a
        // double). A second difficult single can still add one.
        if self.before_t == 0 && self.through_t.is_some() && goal >= 2 {
            let now = if removed == 0 && goal == 3 { 2 } else { goal };
            config.mode = super::ForwardSearchMode::DamageAtLeast(now);
            if !super::demand::ClearIndex::get(PieceKind::T).accepts(config, board, state) {
                return false;
            }
        }
        if self.before_t.is_power_of_two() && self.through_t.is_some() && goal >= 2 {
            // One preparation is left before the compulsory T. Reuse
            // the spin solver's inverse section/landing test, including
            // any row removed by that intervening piece.
            let lines = if goal == 4 { 2 } else { 1 };
            if lines == 2 && !self.double(board) {
                return false;
            }
            config.mode = super::ForwardSearchMode::SpinFinder(super::ForwardSpinTarget::at_least(
                lines,
                super::ForwardSpinCategory::T,
            ));
            if !super::spin_preimage::short(config, board, &[self.next, PieceKind::T], 1, lines) {
                return false;
            }
            if lines == 2 {
                return removed == 0;
            }
        }
        if goal == 4 {
            return removed == 0 && self.double(board);
        }
        if removed > 0 {
            let bonus = u32::from(state.back_to_back().is_some());
            let needed = goal - state.total_damage();
            if needed > 2 + bonus {
                return false;
            }
            if needed <= bonus {
                return gaps.clearable(board, 1) != 0;
            }
            return self.through_t.is_some_and(|g| g.clearable(board, 1) != 0);
        }
        if goal >= 2 && self.through_t.is_none() {
            return false;
        }
        if goal <= 2 && self.through_t.is_some_and(|g| g.clearable(board, 1) != 0) {
            return true;
        }
        if goal == 2 {
            return false;
        }
        if goal == 3 {
            // The row cleared by T has all its contributors by the T turn,
            // even if the other row is removed first.
            let prefix = self.through_t.expect("mandatory T");
            return self.any_pair(board, |a, b| {
                (prefix.contains(a) || prefix.contains(b)) && pair::adjacent(a, b, self.remaining)
            });
        }
        self.any_pair(board, |a, b| pair::adjacent(a, b, self.remaining))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_five_distinct_pieces_can_perfect_clear_an_empty_board() {
        for supply in 0_u8..128 {
            if supply.count_ones() == 5 {
                assert!(!pair::adjacent(FULL, FULL, supply), "supply {supply}");
            }
        }
    }
}
