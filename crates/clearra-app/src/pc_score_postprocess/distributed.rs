//! Reduce verified field-major cells without cloning and transposing the
//! complete trace matrix. The original execution evidence remains borrowed.
use super::{
    checked_score_product, checked_score_sum, checked_solution_field_average_retained_bytes,
    tiles::Reduction, CoreExecutionError, ExecutionControl, PcScoreSolutionFieldAverageV1,
    ScoreCell, StandardBoard64TilingIdentity,
};
use clearra_core_executor::{CorePostProcessScoreCell as Cell, CoreScoreBand};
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

// A tag is the worker-local candidate ordinal. Its fixed-width lowercase
// hex encoding has numeric lexicographic order for any fixed pattern.
#[derive(Clone, Copy)]
enum Trace<'a> {
    Label(&'a str),
    Tag(u64),
}
impl Trace<'_> {
    fn len(self) -> usize {
        match self {
            Self::Label(label) => label.len(),
            Self::Tag(_) => clearra_postprocess::score_batch::COMPACT_SCORE_CELL_TRACE_ID_BYTES,
        }
    }

    fn materialize(self, pattern: usize) -> Result<String, CoreExecutionError> {
        match self {
            Self::Label(label) => super::try_score_string(label),
            Self::Tag(tag) => {
                clearra_postprocess::score_batch::compact_score_cell_trace_identity(tag, pattern)
                    .map_err(super::map_score_cell_materialization_error)
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    Cells(&'a [Cell]),
    Bands(&'a [CoreScoreBand]),
}

impl<'a> Source<'a> {
    // Emit at most one best trace per field and pattern. The first pass
    // accumulates field averages, the second creates only actual witnesses.
    fn visit(
        self,
        identities: &[StandardBoard64TilingIdentity],
        control: &ExecutionControl,
        mut emit: impl FnMut(usize, usize, u64, u32, Trace<'a>) -> Result<(), CoreExecutionError>,
    ) -> Result<bool, CoreExecutionError> {
        let index_of = |id| {
            identities
                .binary_search(&id)
                .map_err(|_| failed("pc_score_matrix_candidate_identity_missing"))
        };
        let mut since_poll = 0;
        let mut poll = |n: usize| {
            since_poll += n;
            if since_poll >= 1024 {
                since_poll = 0;
                if control.is_cancelled() {
                    return Err(CoreExecutionError::Cancelled);
                }
            }
            Ok(())
        };
        match self {
            Self::Cells(cells) => {
                let mut previous = None;
                for field in cells.chunk_by(|a, b| a.candidate_identity() == b.candidate_identity())
                {
                    let index = index_of(field[0].candidate_identity())?;
                    if previous.is_some_and(|prev| prev >= index) {
                        return Ok(false);
                    }
                    previous = Some(index);
                    let mut last_pattern = None;
                    for traces in field.chunk_by(|a, b| a.pattern_id() == b.pattern_id()) {
                        let mut chosen = &traces[0];
                        let pattern = chosen.pattern_id();
                        if last_pattern.is_some_and(|prev| prev >= pattern) {
                            return Ok(false);
                        }
                        last_pattern = Some(pattern);
                        // Conflicting labels must reach full validation, even
                        // when neither trace is optimal.
                        let mut last_trace = chosen.trace_identity();
                        for cell in &traces[1..] {
                            if last_trace >= cell.trace_identity() {
                                return Ok(false);
                            }
                            last_trace = cell.trace_identity();
                            if cell.score() > chosen.score() {
                                chosen = cell;
                            }
                        }
                        poll(traces.len())?;
                        emit(
                            index,
                            pattern,
                            chosen.score(),
                            chosen.attack(),
                            Trace::Label(chosen.trace_identity()),
                        )?;
                    }
                }
            }
            Self::Bands(bands) => {
                for field in bands.chunk_by(|a, b| a.identity == b.identity) {
                    let index = index_of(field[0].identity)?;
                    for word in field.chunk_by(|a, b| a.base == b.base) {
                        let base = word[0].base;
                        // Bands of one tag are disjoint. The same field can
                        // reappear in another partition with a different tag.
                        // Keep the first tag on a tie, and sum in pattern order
                        // rather than in worker arrival or score order.
                        let mut selected = [0usize; 64];
                        let mut union = word[0].lanes;
                        for (i, b) in word.iter().enumerate().skip(1) {
                            let mut bits = b.lanes;
                            while bits != 0 {
                                let lane = bits.trailing_zeros() as usize;
                                let bit = 1u64 << lane;
                                if union & bit == 0 || b.score > word[selected[lane]].score {
                                    selected[lane] = i;
                                }
                                bits &= bits - 1;
                            }
                            union |= b.lanes;
                        }
                        poll(64)?;
                        while union != 0 {
                            let lane = union.trailing_zeros() as usize;
                            let b = &word[selected[lane]];
                            emit(index, base + lane, b.score, b.attack, Trace::Tag(b.tag))?;
                            union &= union - 1;
                        }
                    }
                }
            }
        }
        Ok(true)
    }
}
/// The merger sorts on (identity, pattern, trace, score, attack). Thus each
/// field sees patterns in the same order as the old pattern-major matrix.
/// Max over traces, then max over fields, equals max over all cells. Only
/// final ties need owned traces for the shared processor and minimum cover.
pub(super) fn reduce(
    source: Source,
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

    let successful_cells = match source {
        Source::Cells(cells) => cells.len(),
        Source::Bands(bands) => bands
            .iter()
            .try_fold(0usize, |n, b| n.checked_add(b.lanes.count_ones() as usize))
            .ok_or_else(|| failed(OVERFLOW))?,
    };
    if !source.visit(identities, control, |index, pattern, score, _, trace| {
        let max = best
            .get_mut(pattern)
            .ok_or_else(|| failed("pc_score_matrix_pattern_id_invalid"))?;
        if !averages[index].add_pattern_score(weights[pattern], score) {
            return Err(failed(
                "pc_score_solution_field_average_accumulation_invalid",
            ));
        }
        if score > max.score {
            *max = Maximum {
                score,
                ..Default::default()
            };
        }
        if score == max.score {
            max.ties += 1;
            max.bytes = max
                .bytes
                .checked_add(trace.len() as u128)
                .ok_or_else(|| failed(OVERFLOW))?;
        }
        Ok(())
    })? {
        return Ok(None);
    }
    // Prefix sums assign each pattern a disjoint output range. Traversing
    // fields in identity order fills each range by increasing candidate ID,
    // leaving the canonical matrix already sorted, even for a dense tie.
    let mut n = 0;
    for m in &mut best {
        m.next = n;
        n += m.ties;
    }
    debug_assert!(n <= successful_cells);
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
    if !source.visit(
        identities,
        control,
        |index, pattern, score, attack, trace| {
            if score != best[pattern].score {
                return Ok(());
            }
            let len = trace.len();
            let trace = trace.materialize(pattern)?;
            if trace.capacity() > len {
                projected = projected
                    .checked_add((trace.capacity() - len) as u128)
                    .ok_or_else(|| failed(OVERFLOW))?;
                admit(peak(winners.capacity(), projected)?)?;
            }
            trace_bytes += trace.capacity() as u128;

            let offset = &mut best[pattern].next;
            winners[*offset] = ScoreCell::new_with_static_accuracy(
                index as u64 + 1,
                pattern,
                trace,
                score,
                attack,
                accuracy,
            );
            *offset += 1;
            Ok(())
        },
    )? {
        return Ok(None);
    }
    debug_assert!(winners.iter().all(|cell| cell.candidate_id() != 0));
    debug_assert_eq!(trace_bytes, projected);
    cancelled()?;
    Ok(Some(Reduction {
        winners,
        averages,
        successful_cells,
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
    fn distributed_score_bands_keep_weight_order_zero_and_first_local_tag_across_workers() {
        use clearra_postprocess::score_batch::compact_score_cell_trace_identity;
        let profile = score_profile_for_policy(ScoreObjectivePolicy::default());
        let mut ids =
            [0, 1, 2].map(|mask| StandardBoard64TilingIdentity::from_placements(mask, []).unwrap());
        ids.sort_unstable();
        let band = |field: usize, base, tag, lanes, score, attack| CoreScoreBand {
            identity: ids[field],
            base,
            tag,
            lanes,
            score,
            attack,
        };
        // Worker ordinals vary. Field 1 has a higher later trace on pattern 0,
        // a tie with a different attack on pattern 63, and a legal zero on 64.
        let bands = [
            band(0, 0, 1, 0b11, 500, 7),
            band(1, 0, 1, 1 | (1 << 63), 450, 9),
            band(1, 0, 1, 0b110, 250, 1),
            band(1, 0, 2, 1, 500, 2),
            band(1, 0, 2, 1 << 63, 450, 12),
            band(1, 64, 2, 1, 0, 0),
            band(2, 0, 1, 0b10, 500, 4),
            band(2, 64, 2, 2, 1, 1),
        ];
        let mut cells = Vec::new();
        for b in &bands {
            let mut lanes = b.lanes;
            while lanes != 0 {
                let p = b.base + lanes.trailing_zeros() as usize;
                cells.push(Cell::new(
                    b.identity,
                    p,
                    compact_score_cell_trace_identity(b.tag, p).unwrap(),
                    b.score,
                    b.attack,
                ));
                lanes &= lanes - 1;
            }
        }
        cells.sort_unstable();
        let weights: Vec<_> = (1..=66).map(|i| i as f64 / 2211.).collect();
        let control = ExecutionControl::default();
        let scalar = reduce(
            Source::Cells(&cells),
            &ids,
            &weights,
            &profile,
            &control,
            |_| Ok(()),
        )
        .unwrap()
        .unwrap();
        let mut peak = 0;
        let masked = reduce(
            Source::Bands(&bands),
            &ids,
            &weights,
            &profile,
            &control,
            |n| {
                peak = peak.max(n);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(masked.winners, scalar.winners);
        assert_eq!(masked.averages, scalar.averages);
        assert_eq!(masked.successful_cells, cells.len());
        assert_eq!(masked.trace_bytes, scalar.trace_bytes);
        assert!(reduce(
            Source::Bands(&bands),
            &ids,
            &weights,
            &profile,
            &control,
            |n| if n < peak {
                Ok(())
            } else {
                Err(failed("budget"))
            }
        )
        .is_err());
    }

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
            Source::Cells(&cells),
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
        assert!(reduce(
            Source::Cells(&cells),
            &[id],
            &[1.0],
            &profile,
            &control,
            |_| Ok(())
        )
        .unwrap()
        .is_none());
        assert!(reduce(
            Source::Cells(&cells[1..]),
            &[id],
            &[1.0],
            &profile,
            &control,
            |_| Err(failed("budget"))
        )
        .is_err());
        control.cancellation.handle().cancel();
        assert!(matches!(
            reduce(
                Source::Cells(&cells[1..]),
                &[id],
                &[1.0],
                &profile,
                &control,
                |_| Ok(())
            ),
            Err(CoreExecutionError::Cancelled)
        ));
    }
}
