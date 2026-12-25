mod supply_execution_automaton;

pub use supply_execution_automaton::{
    HoldTransition, SupplyBranchKind, SupplyExecutionAutomaton, SupplyExecutionError,
    SupplyExecutionMemoKey, SupplyExecutionState, SupplyExecutionStep, SupplyHoldState,
    SupplyObservationIdentity, SupplyProvenanceId, SupplyTransitionEvidence,
};

#[cfg(test)]
#[path = "supply_execution_automaton_tests.rs"]
mod tests;

pub use supply_execution_automaton::piece_tag;

/// One bit per source pattern. Zero denotes empty Hold. Piece codes are
/// shared with the supply automaton. The caller owns the position index and
/// any domain-specific spawn or terminal guards.
#[derive(Clone, Copy)]
pub struct SupplyWord {
    pub current: u64,
    pub exchange: u64,
}

impl SupplyWord {
    /// Swap and Store have the same new Hold (the current draw). Only Store
    /// requires a match on the following draw. Compute that mask lazily.
    #[inline]
    pub fn matching(
        active: u64,
        required: u8,
        held: u8,
        hold_enabled: bool,
        current: u64,
        next: impl FnOnce() -> u64,
    ) -> Self {
        Self {
            current: active & current,
            exchange: if !hold_enabled {
                0
            } else if held == required {
                active
            } else if held == 0 {
                active & next()
            } else {
                0
            },
        }
    }

    /// Partition by the piece entering Hold. Current and an equal-piece Swap
    /// have identical successors. Only path-counting must keep both.
    #[inline]
    pub fn exchanges(
        self,
        mut eligible: u8,
        held: u8,
        count_paths: bool,
        mut draw: impl FnMut(u8) -> u64,
    ) -> impl Iterator<Item = (u8, u64)> {
        if !count_paths {
            eligible &= !(1 << held);
        }
        core::iter::from_fn(move || {
            while eligible != 0 {
                let piece = eligible.trailing_zeros() as u8;
                eligible &= eligible - 1;
                let patterns = self.exchange & draw(piece);
                if patterns != 0 {
                    return Some((piece, patterns));
                }
            }
            None
        })
    }
}
