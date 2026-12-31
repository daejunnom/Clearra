//! Reduce verified field-major cells without cloning and transposing the
//! complete trace matrix. The original execution evidence remains borrowed.
use super::{
    checked_score_product, checked_score_sum, checked_solution_field_average_retained_bytes,
    tiles::Reduction, CoreExecutionError, ExecutionControl, PcScoreSolutionFieldAverageV1,
    ScoreCell, StandardBoard64TilingIdentity,
};
use clearra_core_executor::CorePostProcessScoreCell as Cell;
use clearra_scoring::profile::ScoreProfile;

const OVERFLOW: &str = "pc_score_matrix_memory_projection_overflow";

fn failed(component: &'static str) -> CoreExecutionError {
    CoreExecutionError::RuntimeUnavailable { component }
}

#[derive(Clone, Copy, Default)]
struct Maximum {
    score: u64,
    ties: usize,
    next: usize,
    bytes: u128,
}

fn groups(cells: &[Cell]) -> impl Iterator<Item = &[Cell]> {
    cells.chunk_by(|a, b| a.candidate_identity() == b.candidate_identity())
}

/// The merger sorts on (identity, pattern, trace, score, attack). Thus each
/// field sees patterns in the same order as the old pattern-major matrix.
/// Max over traces, then max over fields, equals max over all cells. Only
/// final ties need owned traces for the shared processor and minimum cover.
pub(super) fn reduce(
    cells: &[Cell],
    identities: &[StandardBoard64TilingIdentity],
    weights: &[f64],
    profile: &ScoreProfile,
    control: &ExecutionControl,
    mut admit: impl FnMut(u128) -> Result<(), CoreExecutionError>,
) -> Result<Option<Reduction>, CoreExecutionError> {
    if !identities.windows(2).all(|w| w[0] < w[1])
        || !weights.iter().all(|w| (0.0..=1.0).contains(w))
    {
        return Ok(None);
    }
    let allocation = || failed("pc_score_matrix_cell_allocation_failed");
    let cancelled = || {
        if control.is_cancelled() {
            Err(CoreExecutionError::Cancelled)
        } else {
            Ok(())
        }
    };
    cancelled()?;
    let scratch = |patterns, fields| {
        checked_score_sum(
            &[
                checked_score_product(patterns, size_of::<Maximum>(), OVERFLOW)?,
                checked_solution_field_average_retained_bytes(fields)?,
            ],
            OVERFLOW,
        )
    };
    admit(scratch(weights.len(), identities.len())?)?;
    let mut best = Vec::new();
    best.try_reserve_exact(weights.len())
        .map_err(|_| allocation())?;
    let mut averages = Vec::new();
    averages
        .try_reserve_exact(identities.len())
        .map_err(|_| allocation())?;
    let base = scratch(best.capacity(), averages.capacity())?;
    admit(base)?;
    best.resize(weights.len(), Maximum::default());
    for (i, &identity) in identities.iter().enumerate() {
        if i % 1024 == 0 {
            cancelled()?;
        }
        averages.push(
            PcScoreSolutionFieldAverageV1::empty(identity, weights.len(), true)
                .ok_or_else(|| failed("pc_score_solution_field_average_universe_mismatch"))?,
        );
    }

    let mut previous = None;
    let mut since_poll = 0;
    for field in groups(cells) {
        cancelled()?;
        let index = identities
            .binary_search(&field[0].candidate_identity())
            .map_err(|_| failed("pc_score_matrix_candidate_identity_missing"))?;
        if previous.is_some_and(|prev| prev >= index) {
            return Ok(None);
        }
        previous = Some(index);
        let mut last_pattern = None;
        for traces in field.chunk_by(|a, b| a.pattern_id() == b.pattern_id()) {
            let mut chosen = &traces[0];
            let pattern = chosen.pattern_id();
            // Keep the full conflict and deduplication checks for noncanonical
            // input. A conflicting losing trace must never be hidden by max.
            if last_pattern.is_some_and(|prev| prev >= pattern) {
                return Ok(None);
            }
            last_pattern = Some(pattern);
            let mut last_trace = chosen.trace_identity();
            for cell in &traces[1..] {
                if last_trace >= cell.trace_identity() {
                    return Ok(None);
                }
                last_trace = cell.trace_identity();
                if cell.score() > chosen.score() {
                    chosen = cell;
                }
            }
            since_poll += traces.len();
            if since_poll >= 1024 {
                cancelled()?;
                since_poll = 0;
            }
            let max = best
                .get_mut(pattern)
                .ok_or_else(|| failed("pc_score_matrix_pattern_id_invalid"))?;
            if !averages[index].add_pattern_score(weights[pattern], chosen.score()) {
                return Err(failed(
                    "pc_score_solution_field_average_accumulation_invalid",
                ));
            }
            if chosen.score() > max.score {
                *max = Maximum {
                    score: chosen.score(),
                    ..Default::default()
                };
            }
            if chosen.score() == max.score {
                max.ties += 1;
                max.bytes = max
                    .bytes
                    .checked_add(chosen.trace_identity().len() as u128)
                    .ok_or_else(|| failed(OVERFLOW))?;
            }
        }
    }
    // Prefix sums assign each pattern a disjoint output range. Traversing
    // fields in identity order fills each range by increasing candidate ID,
    // leaving the canonical matrix already sorted, even for a dense tie.
    let mut n = 0;
    for m in &mut best {
        m.next = n;
        n += m.ties;
    }
    debug_assert!(n <= cells.len());
    let bytes = best
        .iter()
        .try_fold(0_u128, |v, m| v.checked_add(m.bytes))
        .ok_or_else(|| failed(OVERFLOW))?;
    let peak = |capacity, strings| {
        checked_score_sum(
            &[
                base,
                checked_score_product(capacity, size_of::<ScoreCell>(), OVERFLOW)?,
                strings,
            ],
            OVERFLOW,
        )
    };
    admit(peak(n, bytes)?)?;
    let mut winners = Vec::new();
    winners.try_reserve_exact(n).map_err(|_| allocation())?;
    admit(peak(winners.capacity(), bytes)?)?;
    let accuracy = profile.accuracy_level().as_str();
    winners.resize_with(n, || {
        ScoreCell::new_with_static_accuracy(0, 0, String::new(), 0, 0, accuracy)
    });
    let mut trace_bytes = 0_u128;
    let mut projected = bytes;
    for field in groups(cells) {
        cancelled()?;
        let index = identities
            .binary_search(&field[0].candidate_identity())
            .map_err(|_| failed("pc_score_matrix_candidate_identity_missing"))?;
        for traces in field.chunk_by(|a, b| a.pattern_id() == b.pattern_id()) {
            since_poll += traces.len();
            if since_poll >= 1024 {
                cancelled()?;
                since_poll = 0;
            }
            let pattern = traces[0].pattern_id();
            let Some(cell) = traces.iter().find(|c| c.score() == best[pattern].score) else {
                continue;
            };
            let mut trace = String::new();
            let len = cell.trace_identity().len();
            trace.try_reserve_exact(len).map_err(|_| allocation())?;
            if trace.capacity() > len {
                projected = projected
                    .checked_add((trace.capacity() - len) as u128)
                    .ok_or_else(|| failed(OVERFLOW))?;
                admit(peak(winners.capacity(), projected)?)?;
            }
            trace_bytes += trace.capacity() as u128;
            trace.push_str(cell.trace_identity());
            let offset = &mut best[pattern].next;
            winners[*offset] = ScoreCell::new_with_static_accuracy(
                index as u64 + 1,
                pattern,
                trace,
                cell.score(),
                cell.attack(),
                accuracy,
            );
            *offset += 1;
        }
    }
    debug_assert!(winners.iter().all(|cell| cell.candidate_id() != 0));
    debug_assert_eq!(trace_bytes, projected);
    cancelled()?;
    Ok(Some(Reduction {
        winners,
        averages,
        successful_cells: cells.len(),
        trace_bytes,
    }))
}

#[cfg(test)]
mod tests {
    use super::super::{
        pattern_winners, score_profile_for_policy, try_materialize_solution_field_averages,
        ScoreMatrix, ScoreObjectivePolicy,
    };
    use super::*;

    #[test]
    fn distributed_reduction_matches_full_matrix_for_weights_ties_and_gaps() {
        let profile = score_profile_for_policy(ScoreObjectivePolicy::default());
        let mut ids =
            [0, 1, 2].map(|mask| StandardBoard64TilingIdentity::from_placements(mask, []).unwrap());
        ids.sort_unstable();
        let weights = [0.1, 0.15, 0.5, 0.2, 0.05];
        let cells = [
            Cell::new(ids[0], 0, "a", 1, 0),
            Cell::new(ids[0], 0, "b", 90, 5),
            Cell::new(ids[0], 0, "c", 90, 9),
            Cell::new(ids[0], 1, "d", 201, 1),
            Cell::new(ids[0], 3, "e", 0, 4),
            Cell::new(ids[0], 4, "f", 512, 4),
            Cell::new(ids[2], 0, "g", 90, 3),
            Cell::new(ids[2], 1, "h", 202, 0),
        ];
        let reference = ScoreMatrix::from_materialized_cells(
            cells
                .iter()
                .map(|cell| {
                    ScoreCell::new_with_static_accuracy(
                        ids.binary_search(&cell.candidate_identity()).unwrap() as u64 + 1,
                        cell.pattern_id(),
                        cell.trace_identity(),
                        cell.score(),
                        cell.attack(),
                        profile.accuracy_level().as_str(),
                    )
                })
                .collect(),
            &profile,
            weights.len(),
            true,
        );
        let averages =
            try_materialize_solution_field_averages(&reference, ids.as_slice(), &weights, |_| {
                Ok(())
            })
            .unwrap();
        let reduced = reduce(
            &cells,
            &ids,
            &weights,
            &profile,
            &ExecutionControl::default(),
            |_| Ok(()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(reduced.successful_cells, cells.len());
        assert_eq!(reduced.averages, averages);
        assert_eq!(
            reduced.winners,
            pattern_winners(&reference).cloned().collect::<Vec<_>>()
        );
    }

    #[test]
    fn distributed_reduction_keeps_conflicting_losers_for_full_validation_and_honors_guards() {
        let profile = score_profile_for_policy(ScoreObjectivePolicy::default());
        let id = StandardBoard64TilingIdentity::from_placements(0, []).unwrap();
        let cells = [
            Cell::new(id, 0, "a", 3, 1),
            Cell::new(id, 0, "a", 4, 1),
            Cell::new(id, 0, "b", 100, 6),
        ];
        let control = ExecutionControl::default();
        assert!(
            reduce(&cells, &[id], &[1.0], &profile, &control, |_| Ok(()))
                .unwrap()
                .is_none()
        );
        assert!(
            reduce(&cells[1..], &[id], &[1.0], &profile, &control, |_| Err(
                failed("budget")
            ))
            .is_err()
        );
        control.cancellation.handle().cancel();
        assert!(matches!(
            reduce(&cells[1..], &[id], &[1.0], &profile, &control, |_| Ok(())),
            Err(CoreExecutionError::Cancelled)
        ));
    }
}
