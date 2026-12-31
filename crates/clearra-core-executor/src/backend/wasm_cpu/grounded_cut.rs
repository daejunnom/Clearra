//! Cheap necessary lock orders. Every allowed lock ignores the entire
//! approach path, including every spin, kick and possible obstruction.
use super::{
    catalog::GeometryCatalog, geometry::GeometryCandidate, piece_index,
    prefix_dependency::DependencyCatalog, supply_cut::SupplyCut, MAX_BOARD64_PIECES,
};
use crate::performance::{ExecutorSearchStage, SearchStageSpan};
use clearra_problem::SearchProblem;

const FLOOR: u64 = 0x3ff;

#[derive(Clone, Copy, Default)]
struct Operation {
    cells: u64,
    gaps: u16,
    kind: usize,
}

// Operation masks belong to exactly one candidate. Reuse them when
// expanding the same candidate's concrete graph after the bounded search.
#[derive(Clone, Copy)]
pub(super) struct Inventory {
    kinds: [u16; 7],
    supply: [u8; 7],
    depth: usize,
}

impl Inventory {
    #[cfg(feature = "placement-dependency-pc")]
    pub(super) fn distinct_prefix(
        pieces: &[clearra_core_domain::piece::piece_kind::PieceKind],
        depth: usize,
    ) -> Self {
        let mut kinds = [0; 7];
        for (index, &piece) in pieces.iter().enumerate() {
            kinds[piece_index(piece)] |= 1 << index;
        }
        Self {
            kinds,
            supply: [1; 7],
            depth,
        }
    }

    #[cfg(feature = "placement-dependency-pc")]
    pub(super) fn distinct_depth(self) -> Option<usize> {
        (self.supply == [1; 7] && (6..=7).contains(&self.depth)).then_some(self.depth)
    }

    /// The exact sparse relation applies permitted() to every edge. Its
    /// first seven locks contain all kinds once or the tripled kind A
    /// twice with one kind H missing. Store the single A draw and use the
    /// first full bag in lock order. At the second A draw H instead and
    /// swap out A. If there was no repeat, H is A and no swap is needed.
    ///
    /// The last eight locks now contain H twice and each other kind once.
    /// If the final lock X is H, play the first seven directly. Otherwise
    /// draw X at the second H and swap out H. Both constructions end with
    /// X held for the terminal release. No extra queue draw is required.
    #[cfg(feature = "placement-dependency-pc")]
    pub(super) fn certifies_single_then_two_full_bags(
        &self,
        fixed: Option<clearra_core_domain::piece::piece_kind::PieceKind>,
        pieces: impl IntoIterator<Item = clearra_core_domain::piece::piece_kind::PieceKind>,
    ) -> bool {
        // In a fixed-leading source only its named kind can be the A
        // carried into the first bag. P1 permits any tripled kind.
        if self.depth != 7 || fixed.is_some_and(|piece| self.supply[piece_index(piece)] != 2) {
            return false;
        }
        // Bind the exact operation masks as well as the total counts.
        let mut kinds = [0_u16; 7];
        let mut observed = 0;
        for piece in pieces {
            if observed == 15 {
                return false;
            }
            kinds[piece_index(piece)] |= 1 << observed;
            observed += 1;
        }
        // Fifteen locks and seven counts in 2..=3 imply exactly one 3.
        observed == 15
            && kinds == self.kinds
            && kinds.iter().zip(self.supply).all(|(mask, limit)| {
                (1..=2).contains(&limit) && mask.count_ones() == u32::from(limit) + 1
            })
    }

    /// Only the newly consumed kind can become exhausted. Discard the
    /// entire restriction as soon as the first-bag boundary is crossed.
    #[inline]
    pub(super) fn blocked_after(&self, child: u16, kind: usize, blocked: u16) -> u16 {
        if child.count_ones() as usize >= self.depth {
            return 0;
        }
        let same = self.kinds[kind];
        if (child & same).count_ones() >= u32::from(self.supply[kind]) {
            blocked | same
        } else {
            blocked
        }
    }

    pub(super) fn permitted(&self, placed: u16, pending: u16) -> u16 {
        if (placed.count_ones() as usize) < self.depth {
            permitted_by_supply(&self.kinds, &self.supply, placed, pending)
        } else {
            pending
        }
    }
}

/// A kind at its draw limit cannot supply another operation in this prefix.
#[inline]
pub(super) fn permitted_by_supply(
    kinds: &[u16; 7],
    supply: &[u8; 7],
    placed: u16,
    mut pending: u16,
) -> u16 {
    for (&mask, &limit) in kinds.iter().zip(supply) {
        if (placed & mask).count_ones() >= u32::from(limit) {
            pending &= !mask;
        }
    }
    pending
}

struct Prefix {
    operations: [Operation; MAX_BOARD64_PIECES],
    inventory: Inventory,
    all: u16,
    stop: usize,
    // A collision evicts the previous entry. An exact subset determines
    // the same target cells, deleted rows and placed piece inventory.
    failed: [u16; 64],
    budget: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Impossible,
    // A relaxed prefix exists. Never use this as a build witness.
    Possible,
    // Unsupported geometry or exhausted budget. Continue exact search.
    Unknown,
}

pub(super) fn screen(
    problem: &SearchProblem,
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
) -> (Decision, Option<Inventory>) {
    let mode = screen_mode();
    if mode == 0 {
        return (Decision::Unknown, None);
    }
    let Some(cut) = SupplyCut::for_problem(problem) else {
        return (Decision::Unknown, None);
    };
    let (decision, inventory) = screen_rows(catalog, candidate.row_ids(), cut, mode == 2);
    (decision, if mode >= 3 { inventory } else { None })
}

pub(super) fn screen_mode() -> usize {
    // Local comparison only. 0 bypasses the screen, 1 stops at the
    // bag boundary, 2 also tests grounding to the end. Production (3)
    // stops at the boundary and reuses the inventory in the exact graph.
    #[cfg(feature = "local-search-ab")]
    let mode = *{
        static MODE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        MODE.get_or_init(|| {
            std::env::var("CLEARRA_AB_GROUNDED_CUT")
                .ok()
                .and_then(|x| x.parse().ok())
                .unwrap_or(3)
        })
    };
    #[cfg(not(feature = "local-search-ab"))]
    let mode = 3;
    mode
}

pub(super) fn screen_rows(
    catalog: &GeometryCatalog,
    rows: &[u32],
    cut: SupplyCut,
    complete: bool,
) -> (Decision, Option<Inventory>) {
    let span = SearchStageSpan::begin(ExecutorSearchStage::WasmCandidateGroundedCut);
    let (decision, inventory) = decide_rows(catalog, rows, cut, complete, 128);
    span.finish(u64::from(decision == Decision::Impossible));
    (decision, inventory)
}

#[cfg(test)]
pub(super) fn decide(
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
    cut: SupplyCut,
    complete: bool,
    budget: usize,
) -> (Decision, Option<Inventory>) {
    decide_rows(catalog, candidate.row_ids(), cut, complete, budget)
}

fn decide_rows(
    catalog: &GeometryCatalog,
    rows: &[u32],
    cut: SupplyCut,
    complete: bool,
    budget: usize,
) -> (Decision, Option<Inventory>) {
    if catalog.width() != 10 || catalog.height() > 6 || rows.len() > 15 || rows.len() <= cut.depth {
        return (Decision::Unknown, None);
    }
    // Preserve the exact verifier's preclear-normalization error.
    let initial = catalog.initial_board();
    if initial != 0 && (0..catalog.height()).any(|y| (initial >> (10 * y)) & FLOOR == FLOOR) {
        return (Decision::Unknown, None);
    }
    let mut totals = [0; 7];
    let mut prefix = Prefix {
        operations: [Operation::default(); MAX_BOARD64_PIECES],
        inventory: Inventory {
            kinds: [0; 7],
            supply: [0; 7],
            depth: cut.depth,
        },
        all: (1 << rows.len()) - 1,
        stop: if complete { rows.len() } else { cut.depth },
        failed: [0; 64],
        budget,
    };
    for (index, &id) in rows.iter().enumerate() {
        let row = catalog.skeleton(id);
        let kind = piece_index(row.piece);
        totals[kind] += 1;
        prefix.inventory.kinds[kind] |= 1 << index;
        let (_, gaps) = catalog.deletion_edges(id);
        prefix.operations[index] = Operation {
            cells: row.cells,
            gaps: gaps as u16,
            kind,
        };
    }
    let Some(counts) = cut.counts_for(totals) else {
        return (Decision::Unknown, None);
    };
    prefix.inventory.supply = counts;
    (prefix.visit(0, initial, 0, 0, 0), Some(prefix.inventory))
}

// The prefix already owns the union in original coordinates. Add one
// independently in the low nine bits of each 10-cell row and test for
// a carry into an occupied tenth bit. The six isolated high bits at
// positions 9 + 10*y move to 54 + y by shifts 45 - 9*y. Other products
// fall outside this six-bit window and no pair lands on the same bit.
#[inline]
pub(super) fn full_rows_10(board: u64) -> u16 {
    const STARTS: u64 = 1 | (1 << 10) | (1 << 20) | (1 << 30) | (1 << 40) | (1 << 50);
    const ENDS: u64 = STARTS << 9;
    const PACK: u64 = 1 | (1 << 9) | (1 << 18) | (1 << 27) | (1 << 36) | (1 << 45);
    let full = ((board & !ENDS) + STARTS) & board & ENDS;
    ((full.wrapping_mul(PACK) >> 54) & 63) as u16
}

/// Support in original coordinates. Pass the support directly below each
/// deleted row up to its successor, bottom to top (including adjacent
/// clears). Deleted cells themselves cannot obstruct a vertical entry.
#[inline]
pub(super) fn original_row_support(board: u64, mut deleted: u16, width: u32) -> (u64, u64) {
    let floor = (1_u64 << width) - 1;
    let mut support = (board << width) | floor;
    let mut live = board;
    while deleted != 0 {
        let lane = floor << (deleted.trailing_zeros() * width);
        deleted &= deleted - 1;
        live &= !lane;
        support = (support & !(lane << width)) | ((support & lane) << width);
    }
    (support, live)
}

impl Prefix {
    fn visit(
        &mut self,
        used: u16,
        board: u64,
        deleted: u16,
        blocked: u16,
        depth: usize,
    ) -> Decision {
        if depth == self.stop {
            return Decision::Possible;
        }
        let slot = usize::from(used.wrapping_mul(40_503) >> 10);
        if used != 0 && self.failed[slot] == used {
            return Decision::Impossible;
        }
        if self.budget == 0 {
            return Decision::Unknown;
        }
        self.budget -= 1;
        let mut pending = self.all & !used;
        if depth < self.inventory.depth {
            pending &= !blocked;
        }
        let (support, _) = original_row_support(board, deleted, 10);
        while pending != 0 {
            let bit = pending & pending.wrapping_neg();
            pending ^= bit;
            let op = self.operations[bit.trailing_zeros() as usize];
            if op.gaps & !deleted != 0 || op.cells & support == 0 {
                continue;
            }
            let child = used | bit;
            let unavailable = self.inventory.blocked_after(child, op.kind, blocked);
            let next = board | op.cells;
            let lines = full_rows_10(next);
            let result = self.visit(child, next, lines, unavailable, depth + 1);
            if result != Decision::Impossible {
                return result;
            }
        }
        self.failed[slot] = used;
        Decision::Impossible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "placement-dependency-pc")]
    #[test]
    fn source_certificate_single_then_two_bags_replays_swaps_and_terminal_release() {
        use super::super::symbolic_prefix_orders::SourcePrefixConstraint;
        use clearra_core_domain::{pc::pc_target::PcTarget, piece::piece_kind::PieceKind};
        use clearra_objectives::policy::objective_policy::ObjectivePolicy;
        use clearra_pc_graph::request::{
            OpeningPcSearchQuery, PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow,
            SupplyWindowSize,
        };
        use clearra_problem::ProblemCompiler;
        use clearra_supply::execution_automaton::{SupplyBranchKind, SupplyExecutionAutomaton};
        use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
        use SupplyBranchKind::{Current, StoreCurrent, SwapHeld};

        let problem = super::super::geometry::prefix_pruning_tests::p1p7p7_problem();
        let cut = SupplyCut::for_problem(&problem).unwrap();
        let literal = ProblemCompiler::compile_opening_pc(
            &OpeningPcSearchQuery::new(PcTarget::six_lines())
                .with_objective(ObjectivePolicy::unique())
                .with_queue(PcQueueInput::pattern_expression(
                    QueuePatternExpression::parse("OP7P7", 0).unwrap(),
                )),
        )
        .unwrap();
        let held = ProblemCompiler::compile_scenario_pc(
            &PcScenarioQuery::new(
                PcScenarioBoard::standard_10(6, 0),
                PcQueueInput::standard_7_bag(),
                PieceWindow::new(15),
            )
            .with_count_policy(clearra_pc_graph::request::PcCountPolicy::CountUnique)
            .with_hold_piece(Some(PieceKind::O))
            .with_supply_window_size(SupplyWindowSize::new(14))
            .with_exact_pieces(Some(15)),
        )
        .unwrap();
        for fixed in [&literal, &held] {
            let fixed_cut = SupplyCut::for_problem(fixed).unwrap();
            assert_eq!(fixed_cut.depth, cut.depth);
            assert_eq!(
                fixed_cut.counts_for([2, 3, 2, 2, 2, 2, 2]),
                Some([1, 2, 1, 1, 1, 1, 1])
            );
        }
        let automaton = SupplyExecutionAutomaton::sequence();
        const KINDS: [PieceKind; 7] = PieceKind::STANDARD_TETROMINOES;
        // Vary the tripled kind, the carry between bags and the EOF release.
        for a in KINDS {
            let mut supply = [2; 7];
            supply[piece_index(a)] += 1;
            for h in KINDS {
                for x in KINDS {
                    let mut queue = [a; 15];
                    queue[1..8].copy_from_slice(&KINDS);
                    queue[8..].copy_from_slice(&KINDS);
                    // Put each stored piece first in the next permutation.
                    queue.swap(1, 1 + piece_index(a));
                    queue.swap(8, 8 + piece_index(h));
                    let mut state = problem.initial_hold();
                    let mut word = [a; 15];
                    for (lock, piece) in word[..14].iter_mut().enumerate() {
                        let cursor = usize::from(state.cursor());
                        let action = match lock {
                            0 => StoreCurrent,
                            1..=6 if h != a && queue[cursor] == h => SwapHeld,
                            7..=13 if x != h && queue[cursor] == x => SwapHeld,
                            _ => Current,
                        };
                        let step = automaton
                            .transition(
                                state,
                                action,
                                queue[cursor],
                                queue.get(cursor + 1).copied(),
                            )
                            .unwrap();
                        *piece = step.used_piece;
                        state = step.next_state;
                    }
                    assert_eq!(state.cursor(), 15);
                    assert_eq!(state.hold_piece(), Some(x));
                    word[14] = x;
                    let mut inventory = Inventory {
                        kinds: [0; 7],
                        supply: cut.counts_for(supply).unwrap(),
                        depth: cut.depth,
                    };
                    for (op, piece) in word.into_iter().enumerate() {
                        inventory.kinds[piece_index(piece)] |= 1 << op;
                    }
                    for op in 0..15 {
                        assert_ne!(inventory.permitted((1 << op) - 1, 1 << op), 0);
                    }
                    let proof =
                        SourcePrefixConstraint::for_candidate(&problem, Some(inventory)).unwrap();
                    assert!(proof.certifies_every_word(15, word));
                    for fixed in [&literal, &held] {
                        let proof =
                            SourcePrefixConstraint::for_candidate(fixed, Some(inventory)).unwrap();
                        assert_eq!(proof.certifies_every_word(15, word), a == PieceKind::O);
                        #[cfg(feature = "parallel")]
                        assert!(proof.for_covered_draw(piece_index(a) as u8).is_none());
                    }
                    #[cfg(feature = "parallel")]
                    {
                        let draw = piece_index(a) as u8;
                        assert!(proof.certifies_covered_draw(draw, &word));
                        assert!(!proof.certifies_covered_draw((draw + 1) % 7, &word));
                        assert!(proof.for_covered_draw(7).is_none());
                        let block = proof.for_covered_draw(draw).unwrap();
                        assert!(block.certifies_every_word(15, word));
                        assert!(!block.certifies_every_word(15, [a; 15]));
                        assert!(block.for_covered_draw(draw).is_none());
                    }
                    assert!(!proof.certifies_every_word(14, word));
                    assert!(!proof.certifies_every_word(15, [a; 15]));
                    let mut wrong_order = word;
                    let other = word.iter().position(|&piece| piece != a).unwrap();
                    wrong_order.swap(0, other);
                    assert!(!proof.certifies_every_word(15, wrong_order));
                    inventory.depth -= 1;
                    assert!(
                        !SourcePrefixConstraint::for_candidate(&problem, Some(inventory))
                            .unwrap()
                            .certifies_every_word(15, word)
                    );
                }
            }
        }
        assert!(SourcePrefixConstraint::for_candidate(&problem, None).is_none());
    }

    #[test]
    fn first_bag_mask_expires_at_the_boundary_and_respects_extra_draws() {
        // Three instances of one kind (two available), two of another
        // (one available). A swap changes the order but never these bounds.
        let inventory = Inventory {
            kinds: [0b00111, 0b11000, 0, 0, 0, 0, 0],
            supply: [2, 1, 1, 1, 1, 1, 1],
            depth: 3,
        };
        assert_eq!(inventory.permitted(0b00001, 0b11110), 0b11110);
        assert_eq!(inventory.permitted(0b00011, 0b11100), 0b11000);
        assert_eq!(inventory.permitted(0b01001, 0b10110), 0b00110);
        assert_eq!(inventory.permitted(0b01011, 0b10100), 0b10100);
    }
}
