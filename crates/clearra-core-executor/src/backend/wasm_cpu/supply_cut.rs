//! Necessary inventory at the end of the first complete bag. A lock can
//! consume one extra draw through an initially empty Hold. Thus the first
//! (draws - Hold) locks form a submultiset of this inventory, regardless of
//! their order, movement or clear frames.

use clearra_objectives::policy::objective_policy::ObjectivePolicy;
use clearra_pc_graph::request::PcCountPolicy;
use clearra_problem::{goal::SearchGoal, SearchProblem, SearchProblemPreset};
use clearra_supply::{
    pattern_universe::materialized_pattern_universe::UniformCompactPatternSource,
    queue::queue_pattern_expression::FactorizedPatternAtomShape, QueueObservationPolicy,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct SupplyCut {
    pub depth: usize,
    // If the supply begins with a partial permutation and ends with whole
    // bags, subtract the known suffix from the complete candidate inventory.
    suffix_bags: u8,
    partial_draws: u8,
}

impl SupplyCut {
    pub(super) fn distinct(depth: usize) -> Self {
        Self {
            depth,
            suffix_bags: 0,
            partial_draws: 0,
        }
    }

    pub(super) fn for_problem(problem: &SearchProblem) -> Option<Self> {
        let initial = problem.initial_hold();
        let locks = problem.exact_pieces()?;
        if !matches!(
            problem.preset(),
            SearchProblemPreset::OpeningPc | SearchProblemPreset::ScenarioPc
        ) || !matches!(problem.search_goal(), SearchGoal::ClearToEmpty)
            || problem.objective() != ObjectivePolicy::unique()
            || problem.count_policy() != PcCountPolicy::CountUnique
            || problem.queue_observation_policy() != QueueObservationPolicy::FullQueueOracle
            || initial.cursor() != 0
        {
            return None;
        }
        if !initial.hold_empty() || initial.hold_piece().is_some() {
            // A preloaded Hold plus seven draws supplies the same seven
            // locks as storing a fixed lead before drawing the first bag.
            problem.held_then_two_full_bags()?;
            return Some(Self {
                depth: 7,
                suffix_bags: 1,
                partial_draws: 1,
            });
        }
        let universe = problem.piece_source().materialized_universe()?;
        let mut cut = Self::distinct(7 - usize::from(problem.supply().hold_enabled()));
        match universe.uniform_compact_source()? {
            UniformCompactPatternSource::Standard7Bag { sequence_len, .. } => {
                if sequence_len < 7 {
                    return None;
                }
            }
            UniformCompactPatternSource::FactorizedExpression(shape) => {
                let mut atoms = shape.atoms();
                let first = atoms.next()?;
                // Consult the stored permutations, never the expression text.
                let full = |atom: FactorizedPatternAtomShape<'_>| {
                    atom.draw_count() == 7
                        && atom.choices().len() == 7
                        && atom
                            .choices()
                            .iter()
                            .fold(0_u8, |seen, &piece| seen | (1 << super::piece_index(piece)))
                            == 0x7f
                };
                if full(first) {
                    if shape.visible_sequence_len() < 7 {
                        return None;
                    }
                } else {
                    // All draws must be used to infer the leading inventory.
                    if !(1..7).contains(&first.draw_count())
                        || shape.full_sequence_len() != locks
                        || shape.visible_sequence_len() != locks
                        || !full(atoms.next()?)
                    {
                        return None;
                    }
                    cut.partial_draws = first.draw_count() as u8;
                    cut.depth += usize::from(cut.partial_draws);
                    cut.suffix_bags = u8::try_from(atoms.len()).ok()?;
                    if !atoms.all(full) {
                        return None;
                    }
                }
            }
        }
        (cut.depth < locks).then_some(cut)
    }

    pub(super) fn counts_for(self, totals: [u8; 7]) -> Option<[u8; 7]> {
        if self.partial_draws == 0 {
            return Some([1; 7]);
        }
        let mut inventory = totals;
        let mut extra = 0_usize;
        for count in &mut inventory {
            *count = count.checked_sub(self.suffix_bags)?;
            if !(1..=2).contains(count) {
                return None;
            }
            extra += usize::from(*count - 1);
        }
        (extra == usize::from(self.partial_draws)).then_some(inventory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clearra_core_domain::pc::pc_target::PcTarget;
    use clearra_pc_graph::request::{OpeningPcSearchQuery, PcHoldPolicy, PcQueueInput};
    use clearra_problem::ProblemCompiler;

    #[test]
    fn supply_cut_uses_initial_hold_and_complete_permutation_inventory() {
        for (hold, depth) in [(PcHoldPolicy::EnabledEmpty, 6), (PcHoldPolicy::Disabled, 7)] {
            let query = OpeningPcSearchQuery::new(PcTarget::four_lines())
                .with_queue(PcQueueInput::standard_7_bag())
                .with_hold_policy(hold)
                .with_objective(ObjectivePolicy::unique());
            let problem = ProblemCompiler::compile_opening_pc(&query).unwrap();
            let cut = SupplyCut::for_problem(&problem).unwrap();
            assert_eq!(cut.depth, depth);
            assert_eq!(cut.counts_for([2, 2, 2, 1, 1, 1, 1]), Some([1; 7]));
        }

        // Compact source metadata only. Do not materialize the 6L search.
        let problem = super::super::geometry::prefix_pruning_tests::p1p7p7_problem();
        let cut = SupplyCut::for_problem(&problem).unwrap();
        assert_eq!(cut.depth, 7);
        for kind in 0..7 {
            let mut totals = [2; 7];
            let mut inventory = [1; 7];
            totals[kind] += 1;
            inventory[kind] += 1;
            assert_eq!(cut.counts_for(totals), Some(inventory));
        }
        assert_eq!(cut.counts_for([2; 7]), None);
        assert_eq!(cut.counts_for([3, 3, 1, 2, 2, 2, 2]), None);
    }
}
