//! Reduce graph-major ordinal ranges without retaining the full score product.
//! The source batch, its dependency graphs and the profile remain borrowed.
use super::{
    checked_score_product, checked_score_sum, checked_solution_field_average_retained_bytes,
    map_score_cell_materialization_error, CoreExecutionError, CoreExecutionResult,
    ExactScoringExecutionMaterializer, ExecutionControl, PcScoreSolutionFieldAverageV1, ScoreCell,
    ScoreMatrix, ScoreObjectivePolicy,
};
use clearra_replay::ExactScoringExecutionBatch;
use clearra_scoring::profile::ScoreProfile;

// A range spans both graph and pattern boundaries. At 271 bytes per
// successful compact cell the dense range reservation is under 68 MiB.
pub(super) const TILE_CELLS: usize = 1 << 18;
const OVERFLOW: &str = "pc_score_cell_memory_projection_overflow";

pub(super) fn eligible(
    batch: &ExactScoringExecutionBatch,
    result: &CoreExecutionResult,
    patterns: usize,
    tile_cells: usize,
) -> bool {
    // A single maximum per (field, pattern) requires an injective graph
    // mapping. Remapped and repeated graphs retain the general reducer.
    batch.complete()
        && result.postprocess_execution_complete()
        && batch.patterns().len() == patterns
        && batch
            .graphs()
            .len()
            .checked_mul(patterns)
            .is_some_and(|n| n > tile_cells)
        && batch.graphs().len() == result.normalized_identity_count()
        && {
            let identities = result.normalized_solution_identities();
            identities.windows(2).all(|pair| pair[0] < pair[1])
                && batch.graphs().iter().enumerate().all(|(index, graph)| {
                    graph.candidate_id() == index as u64 + 1
                        && identities.get(index) == Some(&graph.identity())
                })
        }
}

pub(super) struct Reduction {
    pub(super) winners: Vec<ScoreCell>,
    pub(super) averages: Vec<PcScoreSolutionFieldAverageV1>,
    pub(super) successful_cells: usize,
    pub(super) trace_bytes: u128,
}

fn failed(component: &'static str) -> CoreExecutionError {
    CoreExecutionError::RuntimeUnavailable { component }
}

fn storage<T>(slots: usize) -> Result<u128, CoreExecutionError> {
    checked_score_product(slots, size_of::<T>(), OVERFLOW)
}

impl Reduction {
    pub(super) fn retained_bytes(&self) -> Result<u128, CoreExecutionError> {
        checked_score_sum(
            &[
                storage::<ScoreCell>(self.winners.capacity())?,
                self.trace_bytes,
                checked_solution_field_average_retained_bytes(self.averages.capacity())?,
            ],
            OVERFLOW,
        )
    }

    fn compact(&mut self, best: &[u64], profile: &ScoreProfile) -> Result<(), CoreExecutionError> {
        self.winners
            .retain(|cell| cell.score() == best[cell.pattern_id()]);
        self.trace_bytes = ScoreMatrix::checked_materialized_cells_memory_projection(
            &self.winners,
            self.winners.capacity(),
            profile,
        )
        .ok_or_else(|| failed(OVERFLOW))?
        .cell_string_storage_bytes;
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn reduce(
    batch: &ExactScoringExecutionBatch,
    weights: &[f64],
    policy: ScoreObjectivePolicy,
    profile: &ScoreProfile,
    profile_bytes: u128,
    control: &ExecutionControl,
    tile_cells: usize,
    mut guard: impl FnMut(u128) -> Result<(), CoreExecutionError>,
) -> Result<Reduction, CoreExecutionError> {
    let patterns = weights.len();
    let graphs = batch.graphs();
    let pairs = graphs
        .len()
        .checked_mul(patterns)
        .ok_or_else(|| failed(OVERFLOW))?;
    let cancelled = || {
        if control.is_cancelled() {
            Err(CoreExecutionError::Cancelled)
        } else {
            Ok(())
        }
    };
    cancelled()?;
    let allocation = || failed("pc_score_cell_allocation_failed");
    // The caller's live input and result are immutable throughout the loop.
    // A previously admitted peak therefore covers all smaller ranges.
    let mut admitted = 0;
    let mut admit = |bytes| {
        if bytes > admitted {
            guard(bytes)?;
            admitted = bytes;
        }
        Ok::<(), CoreExecutionError>(())
    };
    let mut best = Vec::new();
    let mut reduced = Reduction {
        winners: Vec::new(),
        averages: Vec::new(),
        successful_cells: 0,
        trace_bytes: 0,
    };
    admit(checked_score_sum(
        &[
            profile_bytes,
            storage::<u64>(patterns)?,
            checked_solution_field_average_retained_bytes(graphs.len())?,
        ],
        OVERFLOW,
    )?)?;
    best.try_reserve_exact(patterns).map_err(|_| allocation())?;
    reduced
        .averages
        .try_reserve_exact(graphs.len())
        .map_err(|_| allocation())?;
    let best_bytes = storage::<u64>(best.capacity())?;
    admit(checked_score_sum(
        &[profile_bytes, best_bytes, reduced.retained_bytes()?],
        OVERFLOW,
    )?)?;
    best.resize(patterns, 0_u64);
    for (index, graph) in graphs.iter().enumerate() {
        if index % 1024 == 0 {
            cancelled()?;
        }
        reduced.averages.push(
            PcScoreSolutionFieldAverageV1::empty(graph.identity(), patterns, true)
                .ok_or_else(|| failed("pc_score_solution_field_average_universe_mismatch"))?,
        );
    }

    // Report progress in the original product, never restarting at zero
    // for each range. Cloning shares the request's permits and cancellation.
    let mut tile_control = control.clone();
    tile_control.progress_sink = None;
    // Prefer whole graphs in each tile so the worker keeps its compiled
    // dependency plan over adjacent words. Very long graphs still split.
    let tile_cells = if patterns <= tile_cells {
        tile_cells / patterns * patterns
    } else {
        tile_cells
    };
    for start in (0..pairs).step_by(tile_cells) {
        cancelled()?;
        let range = start..start.saturating_add(tile_cells).min(pairs);
        let projection =
            ExactScoringExecutionMaterializer::checked_score_cell_range_memory_projection(
                batch,
                range.clone(),
                profile_bytes,
                control.parallelism(),
            )
            .ok_or_else(|| failed(OVERFLOW))?;
        let external = checked_score_sum(&[best_bytes, reduced.retained_bytes()?], OVERFLOW)?;
        let peak = checked_score_sum(&[external, projection.required_peak_bytes], OVERFLOW)?;
        admit(peak)?;
        let (tile, report) = ExactScoringExecutionMaterializer::materialize_score_cell_range_with_profile_and_memory_limit(
            batch, range.clone(), policy, profile, profile_bytes, &tile_control, external, peak,
        ).map_err(map_score_cell_materialization_error)?;
        if !tile.complete() {
            return Err(failed("pc_score_cell_materialization_incomplete"));
        }
        let records = tile.scored_executions();
        reduced.successful_cells = reduced
            .successful_cells
            .checked_add(records.len())
            .ok_or_else(|| failed(OVERFLOW))?;
        // One record per successful ordinal. Graph-major traversal presents
        // each field in increasing pattern order, preserving f64 addition.
        let mut previous = None;
        for (index, execution) in records.iter().enumerate() {
            if index % 1024 == 0 {
                cancelled()?;
            }
            let ordinal = execution.source_ordinal();
            let pattern = execution.pattern_id();
            if !range.contains(&ordinal)
                || previous.is_some_and(|p| p >= ordinal)
                || ordinal % patterns != pattern
                || graphs[ordinal / patterns].identity() != execution.candidate_identity()
            {
                return Err(failed("pc_score_matrix_candidate_identity_missing"));
            }
            previous = Some(ordinal);
            if !reduced.averages[ordinal / patterns]
                .add_pattern_score(weights[pattern], execution.score())
            {
                return Err(failed(
                    "pc_score_solution_field_average_accumulation_invalid",
                ));
            }
            best[pattern] = best[pattern].max(execution.score());
        }

        // Discard losing traces within this tile first. Older maxima are
        // reclaimed before enlarging storage and once more at completion.
        let incoming = records
            .iter()
            .filter(|r| r.score() == best[r.pattern_id()])
            .count();
        if incoming > reduced.winners.capacity() - reduced.winners.len() {
            reduced.compact(&best, profile)?;
        }
        if incoming > reduced.winners.capacity() - reduced.winners.len() {
            let needed = reduced
                .winners
                .len()
                .checked_add(incoming)
                .ok_or_else(|| failed(OVERFLOW))?;
            let live = checked_score_sum(
                &[
                    profile_bytes,
                    best_bytes,
                    report.retained_bytes,
                    reduced.retained_bytes()?,
                ],
                OVERFLOW,
            )?;
            // Both vector allocations can coexist during relocation.
            admit(checked_score_sum(
                &[live, storage::<ScoreCell>(needed)?],
                OVERFLOW,
            )?)?;
            reduced
                .winners
                .try_reserve_exact(incoming)
                .map_err(|_| allocation())?;
            admit(checked_score_sum(
                &[live, storage::<ScoreCell>(reduced.winners.capacity())?],
                OVERFLOW,
            )?)?;
        }
        for (index, execution) in tile.into_scored_executions().into_iter().enumerate() {
            if index % 1024 == 0 {
                cancelled()?;
            }
            if execution.score() != best[execution.pattern_id()] {
                continue;
            }
            let candidate = (execution.source_ordinal() / patterns) as u64 + 1;
            let (_, pattern, trace, score, attack) = execution.into_parts();
            reduced.trace_bytes = reduced
                .trace_bytes
                .checked_add(trace.capacity() as u128)
                .ok_or_else(|| failed(OVERFLOW))?;
            reduced.winners.push(ScoreCell::new_with_static_accuracy(
                candidate,
                pattern,
                trace,
                score,
                attack,
                profile.accuracy_level().as_str(),
            ));
        }
        control.report_progress("score-cell-execution", range.end as u64, Some(pairs as u64));
    }
    cancelled()?;
    reduced.compact(&best, profile)?;
    // The shared matrix constructor can accept the already sorted slice.
    reduced
        .winners
        .sort_unstable_by_key(|cell| (cell.pattern_id(), cell.candidate_id()));
    cancelled()?;
    Ok(reduced)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clearra_core_domain::{
        piece::{
            piece_kind::PieceKind::{I, O},
            rotation::RotationState,
        },
        solution::normalized_tiling_solution::{PiecePlacementMask, StandardBoard64TilingIdentity},
    };
    use clearra_geometry::layout::board64_layout::Board64Layout;
    use clearra_replay::{
        ExactScoringExecutionGraph, ScoringExecutionEdge, ScoringExecutionNode, ScoringLockEvidence,
    };

    fn fixture() -> CoreExecutionResult {
        let mut identities = (0..4)
            .map(|x| {
                StandardBoard64TilingIdentity::from_placements(
                    0,
                    [PiecePlacementMask::new(I, 0xf << x)],
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        identities.sort_unstable();
        let graphs = identities
            .iter()
            .enumerate()
            .map(|(index, &id)| {
                let high = index >= 2;
                let edge = ScoringExecutionEdge::new(
                    1,
                    0,
                    I,
                    RotationState::Zero,
                    index as i8,
                    0,
                    if high { 2 } else { 1 },
                    0,
                    0,
                    ScoringLockEvidence::no_rotation(RotationState::Zero),
                )
                .with_perfect_clear(high);
                ExactScoringExecutionGraph::new(
                    index as u64 + 1,
                    id,
                    0,
                    vec![
                        ScoringExecutionNode::new(0, 1, false),
                        ScoringExecutionNode::new(1, 0, true),
                    ],
                    vec![edge],
                )
            })
            .collect();
        let batch = ExactScoringExecutionBatch::new(
            Board64Layout::standard_10_by_lines(4).unwrap(),
            0,
            [I, O, I, I, O, I]
                .into_iter()
                .map(|piece| vec![piece])
                .collect(),
            0,
            None,
            false,
            false,
            false,
            1,
            1,
            graphs,
            true,
        );
        CoreExecutionResult::new(
            [
                ("postprocess_scoring_requested", "true"),
                ("coverage_pattern_count", "6"),
                ("score_objective_mode", "summary"),
                ("objective_search_complete", "true"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
            vec![],
        )
        .with_postprocess_execution_batch(
            vec![],
            true,
            ["0.15", "0.1", "0.25", "0.2", "0.1", "0.2"]
                .map(String::from)
                .to_vec(),
        )
        .with_normalized_solution_identities(identities)
        .with_exact_scoring_execution_batch(Some(batch))
    }

    #[test]
    fn score_tiles_keep_cross_range_ties_counts_gaps_and_weight_order() {
        let control = ExecutionControl::default().with_parallelism(2);
        let run = |tile| {
            super::super::apply_with_tile_size(fixture(), &control, &mut |_, _| Ok(()), tile)
                .unwrap()
                .into_parts()
        };
        let (expected, derivation) = run(usize::MAX);
        assert_eq!(expected.field("score_matrix_cell_count"), Some("16"));
        assert_eq!(derivation.as_ref().unwrap().pattern_winners().len(), 8);
        for tile in [1, 5, 7, 11, 16] {
            let (actual, reduced) = run(tile);
            assert_eq!(actual.summary_fields(), expected.summary_fields());
            assert_eq!(reduced, derivation);
        }
    }

    #[test]
    fn score_tiles_cancel_after_first_range_without_returning_partial_results() {
        use clearra_core_domain::execution_cancellation::{
            CancellationHandle, ExecutionProgress, ProgressSink,
        };
        struct Stop(CancellationHandle, u64);
        impl ProgressSink for Stop {
            fn report(&self, progress: ExecutionProgress) {
                assert_eq!(
                    progress,
                    ExecutionProgress::new("score-cell-execution", self.1, Some(24))
                );
                self.0.cancel();
            }
        }
        // A range shorter than one graph cuts it. Longer ranges end at
        // the last whole graph (six patterns each) that fits the limit.
        for (limit, completed) in [(5, 5), (7, 6), (13, 12)] {
            let control = ExecutionControl::default().with_parallelism(2);
            let stop = Stop(control.cancellation.handle(), completed);
            let control = control.with_progress_sink(std::sync::Arc::new(stop));
            let result =
                super::super::apply_with_tile_size(fixture(), &control, &mut |_, _| Ok(()), limit);
            assert!(matches!(result, Err(CoreExecutionError::Cancelled)));
        }
    }
}
