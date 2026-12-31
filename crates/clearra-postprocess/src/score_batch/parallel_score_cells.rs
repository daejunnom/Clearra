//! Independent graph/pattern cells share immutable source data and one score
//! profile. Results return to their original ordinal before public reduction.
use super::score_words::{WordWorkspace, LANES};
use super::*;
use clearra_core_domain::parallel_work::{try_for_each_chunk, ParallelWorkError};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Mutex,
};

pub(super) fn workspace_count(cells: usize, parallelism: usize) -> usize {
    #[cfg(target_family = "wasm")]
    let parallelism = {
        let _ = parallelism;
        1
    };
    parallelism.max(1).min(cells.max(1))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn materialize(
    batch: &ExactScoringExecutionBatch,
    policy: ScoreObjectivePolicy,
    profile: &ScoreProfile,
    projection: ExactScoreCellMemoryProjection,
    source_start: usize,
    control: &ExecutionControl,
    already_retained_bytes: u128,
    max_memory_bytes: u128,
) -> Result<
    (ExactScoreCellMaterialization, ExactScoreCellMemoryReport),
    ExactScoreCellMaterializationError,
> {
    let (mut scored_executions, complete) = collect(
        batch,
        policy,
        profile,
        projection,
        source_start,
        control,
        |output, graph, patterns, bands| {
            for band in bands {
                let mut lanes = band.lanes;
                while lanes != 0 {
                    let source_ordinal = band.start + lanes.trailing_zeros() as usize;
                    lanes &= lanes - 1;
                    let pattern_id = source_ordinal % patterns;
                    output.push(ExactScoredExecution {
                        source_ordinal,
                        candidate_identity: graph.identity(),
                        pattern_id,
                        trace_identity: compact_score_cell_trace_identity(
                            graph.candidate_id(),
                            pattern_id,
                        )?,
                        score: band.score,
                        attack: band.attack,
                    });
                }
            }
            Ok(())
        },
    )?;
    scored_executions.sort_unstable_by_key(|execution| execution.source_ordinal);
    if control.is_cancelled() {
        return Err(ExactScoreCellMaterializationError::Cancelled);
    }
    let materialized = ExactScoreCellMaterialization {
        scored_executions,
        complete,
    };
    let retained_bytes = materialized
        .checked_retained_bytes()
        .ok_or(ExactScoreCellMaterializationError::ProjectionOverflow)?;
    let required_memory_bytes = already_retained_bytes
        .checked_add(retained_bytes)
        .ok_or(ExactScoreCellMaterializationError::ProjectionOverflow)?;
    if required_memory_bytes > max_memory_bytes {
        return Err(ExactScoreCellMaterializationError::LimitExceeded {
            required_memory_bytes,
            max_memory_bytes,
        });
    }
    Ok((
        materialized,
        ExactScoreCellMemoryReport {
            projection,
            retained_bytes,
        },
    ))
}

pub(super) fn bands(
    batch: &ExactScoringExecutionBatch,
    policy: ScoreObjectivePolicy,
    profile: &ScoreProfile,
    projection: ExactScoreCellMemoryProjection,
    source_start: usize,
    control: &ExecutionControl,
) -> Result<(ExactScoreBands, ExactScoreCellMemoryReport), ExactScoreCellMaterializationError> {
    let (mut bands, complete) = collect(
        batch,
        policy,
        profile,
        projection,
        source_start,
        control,
        |output, _, _, word| {
            output.extend_from_slice(word);
            Ok(())
        },
    )?;
    bands.sort_unstable_by_key(|b| b.start);
    if control.is_cancelled() {
        return Err(ExactScoreCellMaterializationError::Cancelled);
    }
    let retained_bytes = (bands.capacity() as u128) * size_of::<score_bands::Band>() as u128;
    if retained_bytes > projection.outer_storage_bytes {
        return Err(ExactScoreCellMaterializationError::ProjectionOverflow);
    }
    Ok((
        ExactScoreBands { bands, complete },
        ExactScoreCellMemoryReport {
            projection,
            retained_bytes,
        },
    ))
}

fn collect<T: Send>(
    batch: &ExactScoringExecutionBatch,
    policy: ScoreObjectivePolicy,
    profile: &ScoreProfile,
    projection: ExactScoreCellMemoryProjection,
    source_start: usize,
    control: &ExecutionControl,
    append: impl Fn(
            &mut Vec<T>,
            &ExactScoringExecutionGraph,
            usize,
            &[score_bands::Band],
        ) -> Result<(), ExactScoreCellMaterializationError>
        + Sync,
) -> Result<(Vec<T>, bool), ExactScoreCellMaterializationError> {
    let mut output = Vec::new();
    output
        .try_reserve_exact(projection.cell_capacity)
        .map_err(|_| ExactScoreCellMaterializationError::AllocationFailed)?;
    let output = Mutex::new(output);
    let complete = AtomicBool::new(batch.complete());
    let done = AtomicUsize::new(0);
    let evaluation_policy = ScoreEvaluationPolicy::tetrio_pc(policy.initial_b2b());
    let cells = projection.cell_capacity;
    let workers = workspace_count(cells, control.parallelism());
    let patterns = projection.pattern_count;
    let width = (cells / workers).min(patterns).clamp(1, LANES);
    // Give adjacent words of the same graph to one worker. Split even a
    // single large graph across workers when graph-level work is scarce.
    // Partial ranges keep the caller's sparse ordinals, even across a graph
    // boundary, without scheduling work outside the requested range.
    let aligned =
        patterns != 0 && source_start.is_multiple_of(patterns) && cells.is_multiple_of(patterns);
    let graphs = if aligned { cells / patterns } else { 1 };
    let locks = batch
        .graphs()
        .get(source_start.checked_div(patterns).unwrap_or(0))
        .map_or(0, |graph| graph.identity().placement_count());
    let span = width
        * (if aligned { patterns } else { cells })
            .div_ceil(width)
            .div_ceil(workers.div_ceil(graphs.max(1)))
            .min(super::score_deadlines::Deadlines::tile_words(locks));
    let parts = patterns.div_ceil(span.max(1));
    let jobs = if aligned {
        graphs * parts
    } else {
        cells.div_ceil(span.max(1))
    };
    try_for_each_chunk(
        control,
        jobs,
        1,
        || WordWorkspace::try_new(projection),
        |workspace, range| {
            let job = range.start;
            let (mut ordinal, count) = if aligned {
                let start = job / graphs * span;
                (
                    source_start + job % graphs * patterns + start,
                    span.min(patterns - start),
                )
            } else {
                let offset = job * span;
                (source_start + offset, span.min(cells - offset))
            };
            let end = ordinal + count;
            while ordinal < end {
                let graph = &batch.graphs()[ordinal / patterns];
                let start = ordinal % patterns;
                let n = (end - ordinal).min(patterns - start).min(width);
                if !workspace.run(
                    batch,
                    ordinal / patterns,
                    start,
                    n,
                    profile,
                    ScoreModelEvaluator::initial_state(evaluation_policy),
                    control,
                )? {
                    complete.store(false, Ordering::Relaxed);
                }
                if !workspace.bands.is_empty() {
                    let mut output = output
                        .lock()
                        .map_err(|_| ExactScoreCellMaterializationError::ParallelWorkerFailed)?;
                    // Words partition the range. Even the scalar sink emits at
                    // most n elements from this word.
                    if output.capacity() - output.len() < n {
                        return Err(ExactScoreCellMaterializationError::ProjectionOverflow);
                    }
                    append(&mut output, graph, patterns, &workspace.bands)?;
                }
                ordinal += n;
            }
            let completed = done.fetch_add(count, Ordering::AcqRel) + count;
            control.report_progress(
                "score-cell-execution",
                completed as u64,
                Some(projection.cell_capacity as u64),
            );
            Ok(())
        },
    )
    .map_err(|error| match error {
        ParallelWorkError::Worker(error) => error,
        ParallelWorkError::Cancelled => ExactScoreCellMaterializationError::Cancelled,
        ParallelWorkError::ThreadSpawnFailed => {
            ExactScoreCellMaterializationError::AllocationFailed
        }
        ParallelWorkError::WorkerPanicked => {
            ExactScoreCellMaterializationError::ParallelWorkerFailed
        }
    })?;
    Ok((
        output
            .into_inner()
            .map_err(|_| ExactScoreCellMaterializationError::ParallelWorkerFailed)?,
        complete.load(Ordering::Relaxed),
    ))
}
