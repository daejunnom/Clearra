// SRP rationale: one change reason owns the exact multiworker Setup Finder execution protocol.
// It includes deterministic task partitioning, worker-local coverage
// evaluation, and ordered coordinator reduction; wire encoding and segmented
// storage remain separate owners.
use std::sync::Arc;

#[cfg(not(target_family = "wasm"))]
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Mutex,
};

use clearra_core_domain::execution_cancellation::ExecutionControl;
#[cfg(not(target_family = "wasm"))]
use clearra_core_domain::parallel_work::{
    try_for_each_chunk, try_for_each_chunk_with_limit, ParallelWorkError,
};
#[cfg(not(target_family = "wasm"))]
use clearra_core_domain::solution::normalized_tiling_solution::StandardBoard64TilingIdentity;
use clearra_problem::{
    compile_setup_search_condition, setup_search_condition_count, SetupSearchCondition,
    SetupSearchQuery, SetupTerminalSupplyTarget,
};
use clearra_supply::pattern_universe::PatternPiecePositionIndex;

use crate::{CoreExecutionResult, SetupCandidateReport, SetupHoldConditionReport};

use super::{
    piece_index,
    setup_all_paths::{enumerate_setup_completion_paths, SetupSolutionPath},
    setup_coverage_graph::SetupCoverageGraph,
    setup_finder::{
        compare_setup_candidates, finish_cached_setup_path_detail, finish_setup_result,
        include_setup_depth_range, retain_best_setup_state_per_board, setup_probability,
        terminal_supply_target_word, CompletedSetupCoverage, SetupObservationWorker,
        SetupPatternIndexCompileAdvance, SetupPatternIndexCompileSession, SetupSupplyStateLayout,
        SetupSupplyTransitionCatalog, COVERAGE_WORD_LANES,
    },
    setup_graph_builder::{SetupGraphBuildAdvance, SetupGraphBuildSession, SetupSharedGraph},
    setup_parallel_segmented::{SegmentedArray, SegmentedGenerationArray},
    setup_parallel_wire::{
        decode_initialization, decode_results, decode_tasks, encode_initialization, encode_results,
        encode_tasks, is_setup_parallel_initialization, SetupParallelShapeResult,
        SetupParallelTask, SetupParallelTaskResult,
    },
    setup_representative::{SetupRepresentativeResolver, SetupWitness},
    WasmExactSearchError,
};

#[cfg(not(target_family = "wasm"))]
use super::setup_graph_builder::replace_setup_graph_cache;

const EMPTY_WORDS: [u64; COVERAGE_WORD_LANES] = [0; COVERAGE_WORD_LANES];
const NO_WITNESS: u32 = u32::MAX;
// At most u32::MAX original patterns fit the wire, hence at most 2^26
// words. Reserve the high bit for a whole-policy task over one target.
const OBSERVATION_TARGET: u32 = 1 << 31;

pub(crate) enum WasmSetupParallelProduce {
    Pending,
    Initialization(Vec<u8>),
    Batch(Vec<u8>),
    Completed,
    Cancelled,
}

pub(crate) enum WasmSetupParallelWorkerAdvance {
    Pending,
    Complete {
        candidate_count: usize,
        partial: Vec<u8>,
    },
    Cancelled,
}

pub(crate) struct WasmSetupParallelCoordinator {
    builder: Option<SetupGraphBuildSession>,
    shared: Option<SetupSharedGraph>,
    tasks: Vec<SetupParallelTask>,
    next_task: usize,
    pending_results: Vec<Option<SetupParallelTaskResult>>,
    received_task_flags: Vec<bool>,
    received_tasks: usize,
    next_merge_task: usize,
    condition_merges: Option<Vec<SetupConditionMerge>>,
    ready_result: Option<CoreExecutionResult>,
    solution_paths: Vec<SetupSolutionPath>,
    worker_count: usize,
    task_count_hint: usize,
    observation_pending: bool,
    path_target_shape_index: Option<usize>,
}

impl WasmSetupParallelCoordinator {
    pub(crate) fn new(
        query: &SetupSearchQuery,
        worker_count: usize,
    ) -> Result<Self, WasmExactSearchError> {
        let builder = SetupGraphBuildSession::new_parallel(query)?;
        Self::from_builder(builder, worker_count)
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn new_with_complete_candidates(
        query: &SetupSearchQuery,
        worker_count: usize,
        candidates: Arc<[StandardBoard64TilingIdentity]>,
    ) -> Result<Self, WasmExactSearchError> {
        let builder =
            SetupGraphBuildSession::new_parallel_with_complete_candidates(query, candidates)?;
        Self::from_builder(builder, worker_count)
    }

    fn from_builder(
        builder: SetupGraphBuildSession,
        worker_count: usize,
    ) -> Result<Self, WasmExactSearchError> {
        let task_count_hint = if builder.parallel_task_count_hint() < 2 {
            1
        } else {
            worker_count.max(2)
        };
        Ok(Self {
            builder: Some(builder),
            shared: None,
            tasks: Vec::new(),
            next_task: 0,
            pending_results: Vec::new(),
            received_task_flags: Vec::new(),
            received_tasks: 0,
            next_merge_task: 0,
            condition_merges: None,
            ready_result: None,
            solution_paths: Vec::new(),
            worker_count: worker_count.max(1),
            task_count_hint,
            observation_pending: false,
            path_target_shape_index: None,
        })
    }

    pub(crate) fn condition_count(&self) -> usize {
        self.builder.as_ref().map_or_else(
            || {
                self.condition_merges.as_ref().map_or_else(
                    || {
                        self.shared
                            .as_ref()
                            .map_or(0, |shared| shared.conditions.len())
                    },
                    Vec::len,
                )
            },
            SetupGraphBuildSession::condition_count,
        )
    }

    pub(crate) fn final_task_count(&self) -> Option<usize> {
        // Word counts are only a hint until filtered observation targets
        // have been appended. Do not publish 100% between the two stages.
        (self.builder.is_none() && !self.observation_pending).then_some(self.tasks.len())
    }

    pub(crate) fn task_count(&self) -> usize {
        if self.builder.is_some() && self.tasks.is_empty() {
            self.task_count_hint
        } else {
            self.tasks.len()
        }
    }

    pub fn geometry_nodes(&self) -> usize {
        self.builder.as_ref().map_or_else(
            || {
                self.shared
                    .as_ref()
                    .map_or(0, |shared| shared.geometry_expanded_nodes)
            },
            SetupGraphBuildSession::geometry_nodes,
        )
    }

    pub fn partial_build_nodes(&self) -> usize {
        self.builder.as_ref().map_or_else(
            || {
                self.shared
                    .as_ref()
                    .map_or(0, |shared| shared.graph.nodes.len())
            },
            SetupGraphBuildSession::partial_build_nodes,
        )
    }

    pub fn build_progress(&self) -> (usize, usize, usize, usize, usize, usize) {
        self.builder.as_ref().map_or((3, 4, 0, 0, 0, 0), |builder| {
            let progress = builder.progress();
            (
                progress.pass_index,
                progress.pass_count,
                progress.layer_index,
                progress.layer_count,
                progress.layer_done,
                progress.layer_total,
            )
        })
    }

    pub(crate) fn advance(
        &mut self,
        work_budget: usize,
        batch_capacity: usize,
        control: &ExecutionControl,
    ) -> Result<WasmSetupParallelProduce, WasmExactSearchError> {
        if control.is_cancelled() {
            return Ok(WasmSetupParallelProduce::Cancelled);
        }
        if let Some(builder) = &mut self.builder {
            return match builder.advance(work_budget, control)? {
                SetupGraphBuildAdvance::Pending => Ok(WasmSetupParallelProduce::Pending),
                SetupGraphBuildAdvance::Cancelled => Ok(WasmSetupParallelProduce::Cancelled),
                SetupGraphBuildAdvance::Complete(shared) => {
                    let initialization = encode_initialization(
                        &shared.query,
                        &shared.coverage_graph,
                        &shared.graph.shapes,
                    )?;
                    self.install_shared(shared, control)?;
                    Ok(WasmSetupParallelProduce::Initialization(initialization))
                }
            };
        }
        if self.waiting_for_results() {
            return Ok(WasmSetupParallelProduce::Pending);
        }
        if self.observation_pending && self.next_task == self.tasks.len() {
            self.plan_observation_targets(control)?;
        }
        if self.next_task == self.tasks.len() {
            return Ok(WasmSetupParallelProduce::Completed);
        }
        let count = batch_capacity
            .max(1)
            .min(self.tasks.len() - self.next_task)
            .min(
                if self.tasks[self.next_task].word_start & OBSERVATION_TARGET != 0 {
                    // Each target owns an entire strategy. Amortize the
                    // worker round trip over adjacent targets, keeping
                    // enough packets in the tail for two full waves.
                    let remaining = self.tasks.len() - self.next_task;
                    remaining
                        .div_ceil(self.worker_count.saturating_mul(2))
                        .clamp(1, 32)
                } else {
                    1
                },
            );
        let start = self.next_task;
        self.next_task += count;
        Ok(WasmSetupParallelProduce::Batch(encode_tasks(
            &self.tasks[start..start + count],
        )))
    }

    fn install_shared(
        &mut self,
        shared: SetupSharedGraph,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        // A compact cached prefix must rebuild the detail graph to enumerate
        // paths. Its nonzero word counts do not imply coverage needs rerunning.
        if let Some(result) = finish_cached_setup_path_detail(&shared, control)? {
            if !self.tasks.is_empty()
                || !self.pending_results.is_empty()
                || !self.received_task_flags.is_empty()
            {
                return Err(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_cached_result_task_plan_not_empty",
                ));
            }
            self.task_count_hint = 0;
            self.ready_result = Some(result);
            self.shared = Some(shared);
            self.builder = None;
            return Ok(());
        }
        self.install_task_plan(&shared.condition_pattern_word_counts)?;
        self.observation_pending = shared
            .query
            .queue_observation_policy()
            .requires_observation_policy();
        self.path_target_shape_index = shared
            .query
            .path_detail()
            .map(|detail| {
                shared.graph.shape_index_for_detail(detail).ok_or(
                    WasmExactSearchError::InvalidProblem("setup_path_detail_shape_not_found"),
                )
            })
            .transpose()?;
        self.solution_paths = shared
            .query
            .path_detail()
            .map(|detail| enumerate_setup_completion_paths(&shared.graph, detail, control))
            .transpose()?
            .unwrap_or_default();
        let mut condition_task_counts = vec![0_usize; shared.conditions.len()];
        for task in &self.tasks {
            let count = condition_task_counts
                .get_mut(task.condition_index as usize)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_task_condition_out_of_range",
                ))?;
            *count += 1;
        }
        let shape_count = shared.graph.shapes.len();
        let condition_merges = condition_task_counts
            .into_iter()
            .zip(&shared.conditions)
            .map(|(task_count, condition)| {
                let global_pattern_count = condition
                    .problem()
                    .piece_source()
                    .materialized_universe()
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "setup_pattern_universe_not_materialized",
                    ))?
                    .pattern_count();
                SetupConditionMerge::new(
                    shape_count,
                    task_count,
                    u32::try_from(global_pattern_count).map_err(|_| {
                        WasmExactSearchError::InvalidProblem(
                            "setup_parallel_pattern_count_overflow",
                        )
                    })?,
                    condition.probability_pattern_count(),
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.shared = Some(shared);
        self.condition_merges = Some(condition_merges);
        self.builder = None;
        Ok(())
    }

    pub(crate) fn waiting_for_results(&self) -> bool {
        self.observation_pending
            && self.next_task == self.tasks.len()
            && self.next_merge_task < self.tasks.len()
    }

    // The first sweep is a necessary filter only: any strategy that succeeds
    // under partial information also has a witness with full information.
    // Replace all raw coverage before evaluating the complete observation
    // language. Keep IDs monotone so late first-sweep receipts cannot replay.
    fn plan_observation_targets(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        let shared = self
            .shared
            .as_ref()
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_parallel_graph_not_ready",
            ))?;
        let merges = self
            .condition_merges
            .as_mut()
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_parallel_condition_merges_missing",
            ))?;
        let mut work = 0;
        let invalid =
            WasmExactSearchError::InvalidProblem("setup_parallel_observation_task_overflow");
        let path_target_shape_index = self.path_target_shape_index;
        for (condition, merge) in merges.iter_mut().enumerate() {
            let start = self.tasks.len();
            for &shape in &merge.covered_shapes {
                check_cancel(control, &mut work)?;
                // Detail has exactly one output shape. Other shapes still
                // participate in the graph language but need no independent
                // visible-seven strategy or witness.
                if path_target_shape_index.is_some_and(|target| target != shape) {
                    continue;
                }
                if !merge.accumulators.get(shape).is_some_and(|a| {
                    a.joint_covered_patterns != 0
                        && a.min_covered_locks <= shared.query.max_setup_pieces()
                }) {
                    continue;
                }
                if shape >= (OBSERVATION_TARGET - 1) as usize
                    || self.tasks.len() >= u32::MAX as usize
                {
                    return Err(invalid);
                }
                let word_start = OBSERVATION_TARGET | shape as u32;
                self.tasks.try_reserve(1).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "setup_parallel_observation_task_storage_unavailable",
                    )
                })?;
                self.tasks.push(SetupParallelTask {
                    task_index: self.tasks.len() as u32,
                    condition_index: condition as u32,
                    word_start,
                    word_end: word_start + 1,
                });
            }
            let peak = merge.peak_segment_pages;
            *merge = SetupConditionMerge::new(
                shared.graph.shapes.len(),
                self.tasks.len() - start,
                merge.global_pattern_count,
                merge.probability_pattern_count,
            )?;
            merge.peak_segment_pages = peak;
        }
        let additional = self.tasks.len() - self.pending_results.len();
        self.pending_results
            .try_reserve_exact(additional)
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "setup_parallel_observation_task_storage_unavailable",
                )
            })?;
        self.received_task_flags
            .try_reserve_exact(additional)
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "setup_parallel_observation_task_storage_unavailable",
                )
            })?;
        self.pending_results.resize_with(self.tasks.len(), || None);
        self.received_task_flags.resize(self.tasks.len(), false);
        self.observation_pending = false;
        Ok(())
    }

    fn install_task_plan(
        &mut self,
        condition_pattern_word_counts: &[usize],
    ) -> Result<(), WasmExactSearchError> {
        if !self.tasks.is_empty()
            || !self.pending_results.is_empty()
            || !self.received_task_flags.is_empty()
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_task_plan_already_installed",
            ));
        }
        self.tasks = plan_parallel_tasks(condition_pattern_word_counts, self.worker_count)?;
        self.task_count_hint = self.tasks.len();
        self.pending_results = (0..self.tasks.len()).map(|_| None).collect();
        self.received_task_flags = vec![false; self.tasks.len()];
        Ok(())
    }

    pub(crate) fn absorb(&mut self, input: &[u8]) -> Result<(), WasmExactSearchError> {
        for result in decode_results(input)? {
            self.absorb_result(result)?;
        }
        self.merge_ready_results()?;
        Ok(())
    }

    fn absorb_result(
        &mut self,
        result: SetupParallelTaskResult,
    ) -> Result<(), WasmExactSearchError> {
        let task_index = result.task_index as usize;
        let expected = self
            .tasks
            .get(task_index)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_parallel_result_task_out_of_range",
            ))?;
        if expected.condition_index != result.condition_index
            || expected.word_start != result.word_start
            || expected.word_end != result.word_end
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_result_task_mismatch",
            ));
        }
        if expected.word_start & OBSERVATION_TARGET != 0
            && (result.covered_shapes.len() != 1
                || result.covered_shapes[0].shape_index
                    != (expected.word_start & !OBSERVATION_TARGET))
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_observation_target_mismatch",
            ));
        }
        let received = self.received_task_flags.get_mut(task_index).ok_or(
            WasmExactSearchError::InvalidProblem("setup_parallel_result_task_out_of_range"),
        )?;
        if *received {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_duplicate_task_result",
            ));
        }
        *received = true;
        self.pending_results[task_index] = Some(result);
        self.received_tasks += 1;
        Ok(())
    }

    fn merge_ready_results(&mut self) -> Result<(), WasmExactSearchError> {
        let shape_count = self
            .shared
            .as_ref()
            .map_or(0, |shared| shared.graph.shapes.len());
        while self.next_merge_task < self.pending_results.len() {
            let Some(result) = self.pending_results[self.next_merge_task].take() else {
                break;
            };
            let merge = self
                .condition_merges
                .as_mut()
                .and_then(|merges| merges.get_mut(result.condition_index as usize))
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_result_condition_out_of_range",
                ))?;
            merge.absorb(result, shape_count)?;
            self.next_merge_task += 1;
        }
        Ok(())
    }

    pub(crate) fn finish(
        self,
        workers_used: usize,
    ) -> Result<CoreExecutionResult, WasmExactSearchError> {
        self.finish_with_control(workers_used, &ExecutionControl::default())
    }

    pub(crate) fn finish_with_control(
        self,
        workers_used: usize,
        control: &ExecutionControl,
    ) -> Result<CoreExecutionResult, WasmExactSearchError> {
        // Distributed hosts report their own worker usage. Preserve their
        // existing distinction between a task plan and an empty result.
        let parallel = !self.tasks.is_empty();
        self.finish_with_worker_usage(workers_used, parallel, control)
    }

    fn finish_with_worker_usage(
        mut self,
        workers_used: usize,
        parallel: bool,
        control: &ExecutionControl,
    ) -> Result<CoreExecutionResult, WasmExactSearchError> {
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        if let Some(result) = self.ready_result.take() {
            if self.builder.is_some()
                || self.shared.is_none()
                || !self.tasks.is_empty()
                || self.next_task != 0
                || !self.pending_results.is_empty()
                || !self.received_task_flags.is_empty()
                || self.received_tasks != 0
                || self.next_merge_task != 0
                || self.condition_merges.is_some()
            {
                return Err(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_cached_result_state_invalid",
                ));
            }
            return Ok(result);
        }
        let mut cancellation_work = 0_usize;
        let shared = self
            .shared
            .take()
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_parallel_graph_not_ready",
            ))?;
        if self.observation_pending
            || self.next_task != self.tasks.len()
            || self.received_tasks != self.tasks.len()
            || self.next_merge_task != self.tasks.len()
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_task_results_incomplete",
            ));
        }
        let condition_merges =
            self.condition_merges
                .take()
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_condition_merges_missing",
                ))?;
        let mut completed = Vec::new();
        completed
            .try_reserve_exact(condition_merges.len())
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "setup_parallel_completed_result_storage_unavailable",
                )
            })?;
        let mut peak_segment_pages = 0_u32;
        let mut solution_paths = Some(
            std::mem::take(&mut self.solution_paths)
                .into_iter()
                .map(SetupSolutionPath::into_core_path)
                .collect::<Vec<_>>(),
        );
        let path_target_shape_index = self.path_target_shape_index;
        for (condition_index, merge) in condition_merges.into_iter().enumerate() {
            check_cancel(control, &mut cancellation_work)?;
            let condition = &shared.conditions[condition_index];
            peak_segment_pages = peak_segment_pages.max(merge.peak_segment_pages);
            let result = merge.finish(
                &shared.graph.shapes,
                shared.query.candidate_priority(),
                shared.query.length_preference(),
                path_target_shape_index,
                control,
            )?;
            // Task IDs and wire validation use the original universe. The
            // user-facing denominator is the compatible queue subset, before
            // applying any terminal inventory requirement.
            let denominator = condition.probability_pattern_count();
            if denominator > result.global_pattern_count as usize {
                return Err(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_global_pattern_count_mismatch",
                ));
            }
            let targets = result
                .selected_shapes
                .iter()
                .map(|shape| {
                    (
                        shape.shape_index as usize,
                        SetupWitness {
                            pattern_id: shape.witness_pattern_id,
                        },
                    )
                })
                .collect::<Vec<_>>();
            let paths = if targets.is_empty() {
                Vec::new()
            } else {
                SetupRepresentativeResolver::new(
                    condition,
                    shared.condition_pattern_indices.get(condition_index),
                    &shared.graph,
                    &shared.coverage_graph,
                    shared.query.candidate_priority(),
                    shared.query.length_preference(),
                    shared.query.max_setup_pieces(),
                )?
                .paths_with_control(&targets, control)?
            };
            if control.is_cancelled() {
                return Err(WasmExactSearchError::Cancelled);
            }
            let mut candidates = Vec::with_capacity(result.selected_shapes.len());
            for (coverage, representative_path) in result.selected_shapes.into_iter().zip(paths) {
                check_cancel(control, &mut cancellation_work)?;
                let shape_index = coverage.shape_index as usize;
                let shape = &shared.graph.shapes[shape_index];
                let build = coverage.build_covered_patterns as usize;
                let joint = coverage.joint_covered_patterns as usize;
                let setup_id = shared.graph.setup_id_for_shape(shape_index).ok_or(
                    WasmExactSearchError::InvalidProblem("setup_candidate_identity_missing"),
                )?;
                let candidate = SetupCandidateReport::new(
                    setup_id,
                    shape.board,
                    coverage.min_covered_locks,
                    coverage.max_covered_locks,
                    build,
                    joint,
                    setup_probability(build, denominator),
                    setup_probability(joint, denominator),
                    setup_probability(joint, build),
                    representative_path,
                );
                candidates.push(if path_target_shape_index == Some(shape_index) {
                    candidate.with_solution_paths(solution_paths.take().unwrap_or_default())
                } else {
                    candidate
                });
            }
            completed.push(CompletedSetupCoverage {
                report: SetupHoldConditionReport::new(
                    condition.condition_id().to_owned(),
                    condition.initial_hold(),
                    condition.pattern_expression().to_owned(),
                    denominator,
                    result.candidate_count,
                    false,
                    true,
                    candidates,
                ),
                candidate_boards: result.candidate_boards,
                observation_workers_used: 1,
            });
        }
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let result = finish_setup_result(
            &shared.query,
            &shared.graph,
            completed,
            shared.geometry_family_count,
            shared.geometry_expanded_nodes,
            if parallel {
                workers_used.min(self.worker_count).max(1)
            } else {
                1
            },
            parallel,
            if parallel
                && shared
                    .query
                    .queue_observation_policy()
                    .requires_observation_policy()
            {
                "setup-observation-target-parallel"
            } else if parallel {
                "setup-family-quotient-segmented-task-multiworker"
            } else if self.tasks.is_empty() {
                "setup-empty-pattern-task-plan"
            } else {
                "setup-family-quotient-segmented-task-single-worker"
            },
            control,
        )?;
        Ok(result.with_additional_fields(vec![
            (
                "setup_parallel_task_count".to_owned(),
                self.tasks.len().to_string(),
            ),
            (
                "setup_parallel_peak_segment_pages".to_owned(),
                peak_segment_pages.to_string(),
            ),
        ]))
    }

    pub(crate) fn producer_completed(&self) -> bool {
        self.builder.is_none() && !self.observation_pending && self.next_task == self.tasks.len()
    }

    pub(crate) fn dispatched_conditions(&self) -> usize {
        self.next_task
    }

    pub(crate) fn received_conditions(&self) -> usize {
        self.received_tasks
    }
}

#[cfg(not(target_family = "wasm"))]
const NATIVE_SETUP_GRAPH_WORK_BUDGET: usize = 8_192;

#[cfg(not(target_family = "wasm"))]
const NATIVE_SETUP_TASK_RETRY_LIMIT: u8 = 1;

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy)]
struct NativeSetupTaskLease {
    task_index: usize,
    retry_count: u8,
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn execute_setup_parallel_native(
    query: &SetupSearchQuery,
    worker_count: usize,
    control: &ExecutionControl,
) -> Result<CoreExecutionResult, WasmExactSearchError> {
    execute_setup_parallel_native_owned(query, worker_count, None, control)
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn execute_setup_parallel_native_with_complete_candidates(
    query: &SetupSearchQuery,
    worker_count: usize,
    candidates: Arc<[StandardBoard64TilingIdentity]>,
    control: &ExecutionControl,
) -> Result<CoreExecutionResult, WasmExactSearchError> {
    execute_setup_parallel_native_owned(query, worker_count, Some(candidates), control)
}

#[cfg(not(target_family = "wasm"))]
fn execute_setup_parallel_native_owned(
    query: &SetupSearchQuery,
    worker_count: usize,
    candidates: Option<Arc<[StandardBoard64TilingIdentity]>>,
    control: &ExecutionControl,
) -> Result<CoreExecutionResult, WasmExactSearchError> {
    let control = control.clone().with_parallelism_if_unbound(worker_count);
    let worker_limit = worker_count.max(1).min(control.parallelism());
    let result = Mutex::new(None);
    // The graph cache belongs to the caller's continuation, not the temporary
    // OS worker. Transfer it in both directions, including failed execution.
    let cache = Mutex::new(replace_setup_graph_cache(None));
    // Preparation and final reduction are compute work too. A request caller
    // owns no permit and only waits; a nested compute worker reuses its slot.
    let execution = try_for_each_chunk(
        &control,
        1,
        1,
        || Ok::<_, WasmExactSearchError>(()),
        |_, _| {
            let incoming = cache
                .lock()
                .map_err(|_| native_setup_result_lock_error())?
                .take();
            let previous = replace_setup_graph_cache(incoming);
            let completed = catch_unwind(AssertUnwindSafe(|| {
                let coordinator = if let Some(candidates) = &candidates {
                    WasmSetupParallelCoordinator::new_with_complete_candidates(
                        query,
                        worker_limit,
                        Arc::clone(candidates),
                    )?
                } else {
                    WasmSetupParallelCoordinator::new(query, worker_limit)?
                };
                execute_setup_parallel_native_coordinator(coordinator, &control)
            }))
            .unwrap_or_else(|_| {
                Err(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_worker_panicked",
                ))
            });
            *cache.lock().map_err(|_| native_setup_result_lock_error())? =
                replace_setup_graph_cache(previous);
            let completed = completed?;
            *result
                .lock()
                .map_err(|_| native_setup_result_lock_error())? = Some(completed);
            Ok(())
        },
    );
    replace_setup_graph_cache(
        cache
            .into_inner()
            .map_err(|_| native_setup_result_lock_error())?,
    );
    execution.map_err(native_setup_parallel_error)?;
    result
        .into_inner()
        .map_err(|_| native_setup_result_lock_error())?
        .ok_or(WasmExactSearchError::InvalidProblem(
            "setup_parallel_result_missing",
        ))
}

#[cfg(not(target_family = "wasm"))]
fn execute_setup_parallel_native_coordinator(
    mut coordinator: WasmSetupParallelCoordinator,
    control: &ExecutionControl,
) -> Result<CoreExecutionResult, WasmExactSearchError> {
    prepare_native_setup_graph(&mut coordinator, control)?;
    if coordinator.tasks.is_empty() {
        control.report_progress("setup-finalize", 4, Some(4));
        return coordinator.finish_with_control(1, control);
    }
    let tasks = coordinator.tasks.clone();
    let worker_limit = coordinator.worker_count;
    let initialization = native_setup_worker_initialization(&coordinator)?;
    let owner = Mutex::new((&mut coordinator, 0_usize));
    try_for_each_chunk_with_limit(
        control,
        tasks.len(),
        1,
        worker_limit,
        || create_native_setup_worker(&initialization).map(|workspace| (workspace, false)),
        |(workspace, counted), range| {
            for task_index in range {
                let mut lease = NativeSetupTaskLease {
                    task_index,
                    retry_count: 0,
                };
                let result = loop {
                    match consume_native_setup_task(
                        workspace,
                        lease,
                        &tasks,
                        &initialization.runtimes,
                        control,
                    ) {
                        NativeSetupTaskAttempt::Result(result) => break result,
                        NativeSetupTaskAttempt::Retry(retry) => {
                            lease = retry;
                            *workspace = create_native_setup_worker(&initialization)?;
                        }
                        NativeSetupTaskAttempt::Failed(error) => return Err(error),
                    }
                };
                // Reduce in original task order while holding a compute slot.
                // This preserves streaming retirement without adding an N+1th
                // calculating coordinator or retaining every result at once.
                let mut owner = owner.lock().map_err(|_| native_setup_result_lock_error())?;
                absorb_native_setup_result(owner.0, result)?;
                // A ready owner can drain the queue before another owner
                // claims any work. Retry replaces only its private workspace.
                if !*counted {
                    owner.1 += 1;
                    *counted = true;
                }
            }
            Ok(())
        },
    )
    .map_err(native_setup_parallel_error)?;
    let (_, workers_used) = owner
        .into_inner()
        .map_err(|_| native_setup_result_lock_error())?;

    control.report_progress("setup-finalize", 4, Some(4));
    coordinator.next_task = coordinator.tasks.len();
    coordinator.merge_ready_results()?;
    coordinator.finish_with_worker_usage(workers_used, workers_used > 1, control)
}

#[cfg(not(target_family = "wasm"))]
fn prepare_native_setup_graph(
    coordinator: &mut WasmSetupParallelCoordinator,
    control: &ExecutionControl,
) -> Result<(), WasmExactSearchError> {
    let mut last_progress = None;
    while coordinator.builder.is_some() {
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let pass_index = coordinator.build_progress().0;
        let progress = native_setup_build_progress_phase(pass_index);
        if last_progress != Some(progress) {
            control.report_progress(progress.0, progress.1, Some(4));
            last_progress = Some(progress);
        }
        let advance = coordinator
            .builder
            .as_mut()
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_parallel_builder_missing",
            ))?
            .advance(NATIVE_SETUP_GRAPH_WORK_BUDGET, control)?;
        match advance {
            SetupGraphBuildAdvance::Pending => {}
            SetupGraphBuildAdvance::Cancelled => return Err(WasmExactSearchError::Cancelled),
            SetupGraphBuildAdvance::Complete(shared) => {
                coordinator.install_shared(shared, control)?;
            }
        }
    }
    control.report_progress("setup-coverage", 3, Some(4));
    Ok(())
}

#[cfg(not(target_family = "wasm"))]
fn native_setup_build_progress_phase(pass_index: usize) -> (&'static str, u64) {
    if pass_index == 0 {
        ("setup-geometry", 1)
    } else {
        ("setup-graph", 2)
    }
}

#[cfg(not(target_family = "wasm"))]
fn native_setup_worker_initialization(
    coordinator: &WasmSetupParallelCoordinator,
) -> Result<NativeSetupWorkerInitialization, WasmExactSearchError> {
    let shared = coordinator
        .shared
        .as_ref()
        .ok_or(WasmExactSearchError::InvalidProblem(
            "setup_parallel_graph_not_ready",
        ))?;
    if shared.condition_pattern_indices.len() != shared.conditions.len() {
        return Err(WasmExactSearchError::InvalidProblem(
            "setup_parallel_shared_pattern_index_count_mismatch",
        ));
    }
    let runtimes = shared
        .conditions
        .iter()
        .zip(&shared.condition_pattern_indices)
        .enumerate()
        .map(|(condition_index, (condition, pattern_index))| {
            SetupParallelConditionRuntime::from_pattern_index(
                condition_index,
                condition,
                shared.query.max_setup_pieces(),
                Arc::clone(pattern_index),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(NativeSetupWorkerInitialization {
        state_layout: SetupSupplyStateLayout::new(shared.query.hold_policy().is_enabled(), 0),
        graph: Arc::clone(&shared.coverage_graph),
        shape_count: shared.graph.shapes.len(),
        runtimes,
    })
}

#[cfg(not(target_family = "wasm"))]
enum NativeSetupTaskAttempt {
    Result(SetupParallelTaskResult),
    Retry(NativeSetupTaskLease),
    Failed(WasmExactSearchError),
}

#[cfg(not(target_family = "wasm"))]
fn create_native_setup_worker(
    initialization: &NativeSetupWorkerInitialization,
) -> Result<SegmentedCoverageWorkspace, WasmExactSearchError> {
    SegmentedCoverageWorkspace::new(
        Arc::clone(&initialization.graph),
        initialization.shape_count,
        initialization.state_layout,
    )
}

#[cfg(not(target_family = "wasm"))]
fn consume_native_setup_task(
    workspace: &mut SegmentedCoverageWorkspace,
    lease: NativeSetupTaskLease,
    tasks: &[SetupParallelTask],
    runtimes: &[SetupParallelConditionRuntime],
    control: &ExecutionControl,
) -> NativeSetupTaskAttempt {
    let Some(task) = tasks.get(lease.task_index).copied() else {
        return NativeSetupTaskAttempt::Failed(WasmExactSearchError::InvalidProblem(
            "setup_parallel_task_lease_out_of_range",
        ));
    };
    if control.is_cancelled() {
        return NativeSetupTaskAttempt::Failed(WasmExactSearchError::Cancelled);
    }
    let Some(runtime) = runtimes.get(task.condition_index as usize) else {
        return NativeSetupTaskAttempt::Failed(WasmExactSearchError::InvalidProblem(
            "setup_parallel_worker_condition_out_of_range",
        ));
    };
    match catch_unwind(AssertUnwindSafe(|| {
        workspace.run_task(task, runtime, control)
    })) {
        Ok(Ok(result)) => NativeSetupTaskAttempt::Result(result),
        Ok(Err(error)) => NativeSetupTaskAttempt::Failed(error),
        Err(_) if lease.retry_count < NATIVE_SETUP_TASK_RETRY_LIMIT => {
            NativeSetupTaskAttempt::Retry(NativeSetupTaskLease {
                task_index: lease.task_index,
                retry_count: lease.retry_count.saturating_add(1),
            })
        }
        Err(_) => NativeSetupTaskAttempt::Failed(WasmExactSearchError::InvalidProblem(
            "setup_parallel_worker_panicked_after_retry",
        )),
    }
}

#[cfg(not(target_family = "wasm"))]
fn absorb_native_setup_result(
    coordinator: &mut WasmSetupParallelCoordinator,
    result: SetupParallelTaskResult,
) -> Result<(), WasmExactSearchError> {
    coordinator.absorb_result(result)?;
    coordinator.merge_ready_results()
}

#[cfg(not(target_family = "wasm"))]
fn native_setup_result_lock_error() -> WasmExactSearchError {
    WasmExactSearchError::InvalidProblem("setup_parallel_result_lock_poisoned")
}

#[cfg(not(target_family = "wasm"))]
fn native_setup_parallel_error(
    error: ParallelWorkError<WasmExactSearchError>,
) -> WasmExactSearchError {
    match error {
        ParallelWorkError::Worker(error) => error,
        ParallelWorkError::Cancelled => WasmExactSearchError::Cancelled,
        ParallelWorkError::ThreadSpawnFailed => {
            WasmExactSearchError::InvalidProblem("setup_parallel_worker_spawn_failed")
        }
        ParallelWorkError::WorkerPanicked => {
            WasmExactSearchError::InvalidProblem("setup_parallel_worker_panicked")
        }
    }
}

struct SetupConditionMerge {
    expected_tasks: usize,
    received_tasks: usize,
    global_pattern_count: u32,
    probability_pattern_count: usize,
    accumulators: SegmentedArray<ShapeAccumulator>,
    covered_shapes: Vec<usize>,
    peak_segment_pages: u32,
}

impl SetupConditionMerge {
    fn new(
        shape_count: usize,
        expected_tasks: usize,
        global_pattern_count: u32,
        probability_pattern_count: usize,
    ) -> Result<Self, WasmExactSearchError> {
        if probability_pattern_count == 0
            || probability_pattern_count > global_pattern_count as usize
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_global_pattern_count_mismatch",
            ));
        }
        Ok(Self {
            probability_pattern_count,
            expected_tasks,
            received_tasks: 0,
            global_pattern_count,
            accumulators: SegmentedArray::new(shape_count)?,
            covered_shapes: Vec::new(),
            peak_segment_pages: 0,
        })
    }

    fn absorb(
        &mut self,
        result: SetupParallelTaskResult,
        shape_count: usize,
    ) -> Result<(), WasmExactSearchError> {
        if self.global_pattern_count != result.global_pattern_count {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_global_pattern_count_mismatch",
            ));
        }
        for shape in result.covered_shapes {
            let shape_index = shape.shape_index as usize;
            if shape_index >= shape_count {
                return Err(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_result_shape_out_of_range",
                ));
            }
            let accumulator = self.accumulators.get_mut_or_default(shape_index)?;
            if accumulator.build_covered_patterns == 0 {
                self.covered_shapes.push(shape_index);
            }
            accumulator.build_covered_patterns = accumulator
                .build_covered_patterns
                .checked_add(shape.build_covered_patterns)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_build_coverage_count_overflow",
                ))?;
            accumulator.joint_covered_patterns = accumulator
                .joint_covered_patterns
                .checked_add(shape.joint_covered_patterns)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_joint_coverage_count_overflow",
                ))?;
            if accumulator.build_covered_patterns as usize > self.probability_pattern_count
                || accumulator.joint_covered_patterns > accumulator.build_covered_patterns
            {
                return Err(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_merged_coverage_invalid",
                ));
            }
            accumulator.build_weight += shape.build_weight;
            accumulator.joint_weight += shape.joint_weight;
            if shape.joint_covered_patterns != 0 {
                include_setup_depth_range(
                    &mut accumulator.min_covered_locks,
                    &mut accumulator.max_covered_locks,
                    shape.min_covered_locks,
                );
                include_setup_depth_range(
                    &mut accumulator.min_covered_locks,
                    &mut accumulator.max_covered_locks,
                    shape.max_covered_locks,
                );
            }
            let weight_tolerance =
                f64::EPSILON * f64::from(result.global_pattern_count.max(1)) * 2.0;
            if !accumulator.build_weight.is_finite()
                || !accumulator.joint_weight.is_finite()
                || accumulator.joint_weight > accumulator.build_weight + weight_tolerance
                || accumulator.build_weight > 1.0 + weight_tolerance
            {
                return Err(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_merged_weight_invalid",
                ));
            }
            if shape.witness_pattern_id != NO_WITNESS {
                accumulator.witness_pattern_id =
                    accumulator.witness_pattern_id.min(shape.witness_pattern_id);
            }
        }
        self.received_tasks += 1;
        self.peak_segment_pages = self.peak_segment_pages.max(result.peak_segment_pages);
        Ok(())
    }

    fn finish(
        mut self,
        shapes: &[super::setup_partial_build::SetupShape],
        candidate_priority: clearra_problem::SetupCandidatePriority,
        length_preference: clearra_problem::SetupLengthPreference,
        path_target_shape_index: Option<usize>,
        control: &ExecutionControl,
    ) -> Result<CompletedParallelCondition, WasmExactSearchError> {
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let mut cancellation_work = 0_usize;
        if self.received_tasks != self.expected_tasks {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_condition_tasks_incomplete",
            ));
        }
        let global_pattern_count = self.global_pattern_count;
        self.covered_shapes.retain(|shape_index| {
            self.accumulators
                .get(*shape_index)
                .is_some_and(|coverage| coverage.joint_covered_patterns != 0)
        });
        if let Some(target_shape_index) = path_target_shape_index {
            self.covered_shapes
                .retain(|shape_index| *shape_index == target_shape_index);
        }
        if self.covered_shapes.iter().any(|shape_index| {
            self.accumulators.get(*shape_index).is_none_or(|coverage| {
                coverage.min_covered_locks == u8::MAX
                    || coverage.min_covered_locks > coverage.max_covered_locks
            })
        }) {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_covered_depth_range_missing",
            ));
        }
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        self.covered_shapes.sort_unstable_by(|left, right| {
            let left_shape = &shapes[*left];
            let right_shape = &shapes[*right];
            let left_coverage = self.accumulators.get(*left).copied().unwrap_or_default();
            let right_coverage = self.accumulators.get(*right).copied().unwrap_or_default();
            compare_setup_candidates(
                candidate_priority,
                length_preference,
                left_coverage.build_covered_patterns as usize,
                left_coverage.joint_covered_patterns as usize,
                left_coverage.min_covered_locks,
                left_coverage.max_covered_locks,
                left_shape.board,
                right_coverage.build_covered_patterns as usize,
                right_coverage.joint_covered_patterns as usize,
                right_coverage.min_covered_locks,
                right_coverage.max_covered_locks,
                right_shape.board,
            )
            .then_with(|| left.cmp(right))
        });
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        retain_best_setup_state_per_board(&mut self.covered_shapes, shapes)?;
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let candidate_count = self.covered_shapes.len();
        let mut candidate_boards = Vec::with_capacity(candidate_count);
        for shape_index in &self.covered_shapes {
            check_cancel(control, &mut cancellation_work)?;
            candidate_boards.push(shapes[*shape_index].board);
        }
        candidate_boards.sort_unstable();
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let mut selected_shapes = Vec::with_capacity(candidate_count);
        for shape_index in self.covered_shapes {
            check_cancel(control, &mut cancellation_work)?;
            let coverage = self.accumulators.get(shape_index).copied().ok_or(
                WasmExactSearchError::InvalidProblem(
                    "setup_parallel_candidate_accumulator_missing",
                ),
            )?;
            selected_shapes.push(SetupParallelShapeResult {
                shape_index: u32::try_from(shape_index).map_err(|_| {
                    WasmExactSearchError::InvalidProblem("setup_parallel_shape_index_overflow")
                })?,
                build_covered_patterns: coverage.build_covered_patterns,
                joint_covered_patterns: coverage.joint_covered_patterns,
                build_weight: coverage.build_weight,
                joint_weight: coverage.joint_weight,
                min_covered_locks: coverage.min_covered_locks,
                max_covered_locks: coverage.max_covered_locks,
                witness_pattern_id: coverage.witness_pattern_id,
            });
        }
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        Ok(CompletedParallelCondition {
            global_pattern_count,
            candidate_count,
            candidate_boards,
            selected_shapes,
        })
    }
}

struct CompletedParallelCondition {
    global_pattern_count: u32,
    candidate_count: usize,
    candidate_boards: Vec<u64>,
    selected_shapes: Vec<SetupParallelShapeResult>,
}

const TARGET_TASKS_PER_VERIFIER: usize = 4;
const HIGH_CONCURRENCY_TARGET_TASKS_PER_VERIFIER: usize = 2;
const HIGH_CONCURRENCY_VERIFIER_THRESHOLD: usize = 32;
const MIN_WORDS_PER_TASK: usize = COVERAGE_WORD_LANES;

fn plan_parallel_tasks(
    condition_word_counts: &[usize],
    worker_count: usize,
) -> Result<Vec<SetupParallelTask>, WasmExactSearchError> {
    let total_words = condition_word_counts
        .iter()
        .try_fold(0_usize, |sum, count| {
            sum.checked_add(*count)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_pattern_word_count_overflow",
                ))
        })?;
    let verifier_count = worker_count.max(1);
    let tasks_per_verifier = if verifier_count >= HIGH_CONCURRENCY_VERIFIER_THRESHOLD {
        HIGH_CONCURRENCY_TARGET_TASKS_PER_VERIFIER
    } else {
        TARGET_TASKS_PER_VERIFIER
    };
    let target_tasks = verifier_count.saturating_mul(tasks_per_verifier);
    let mut words_per_task = total_words
        .div_ceil(target_tasks.max(1))
        .max(MIN_WORDS_PER_TASK);
    words_per_task = words_per_task.div_ceil(COVERAGE_WORD_LANES) * COVERAGE_WORD_LANES;
    let mut tasks = Vec::new();
    for (condition_index, word_count) in condition_word_counts.iter().copied().enumerate() {
        let mut word_start = 0;
        while word_start < word_count {
            let word_end = (word_start + words_per_task).min(word_count);
            tasks.push(SetupParallelTask {
                task_index: u32::try_from(tasks.len()).map_err(|_| {
                    WasmExactSearchError::InvalidProblem("setup_parallel_task_index_overflow")
                })?,
                condition_index: u32::try_from(condition_index).map_err(|_| {
                    WasmExactSearchError::InvalidProblem("setup_parallel_condition_index_overflow")
                })?,
                word_start: u32::try_from(word_start).map_err(|_| {
                    WasmExactSearchError::InvalidProblem("setup_parallel_word_index_overflow")
                })?,
                word_end: u32::try_from(word_end).map_err(|_| {
                    WasmExactSearchError::InvalidProblem("setup_parallel_word_index_overflow")
                })?,
            });
            word_start = word_end;
        }
    }
    Ok(tasks)
}

pub(crate) struct WasmSetupParallelWorker {
    query: SetupSearchQuery,
    runtimes: Vec<Option<SetupParallelConditionRuntime>>,
    runtime_compilers: Vec<Option<SetupParallelConditionCompileSession>>,
    observation: Option<(usize, SetupObservationWorker)>,
    conditions: Vec<Option<SetupSearchCondition>>,
    shape_count: usize,
    workspace: SegmentedCoverageWorkspace,
    pending_tasks: Vec<SetupParallelTask>,
    pending_task_cursor: usize,
    pending_results: Vec<SetupParallelTaskResult>,
}

#[cfg(not(target_family = "wasm"))]
struct NativeSetupWorkerInitialization {
    state_layout: SetupSupplyStateLayout,
    graph: Arc<SetupCoverageGraph>,
    shape_count: usize,
    runtimes: Vec<SetupParallelConditionRuntime>,
}

impl WasmSetupParallelWorker {
    pub(crate) fn accepts_initialization(input: &[u8]) -> bool {
        is_setup_parallel_initialization(input)
    }

    pub(crate) fn new(input: &[u8]) -> Result<Self, WasmExactSearchError> {
        let initialization = decode_initialization(input)?;
        Self::from_shared(
            initialization.query,
            initialization.graph,
            initialization.shape_count,
        )
    }

    fn from_shared(
        query: SetupSearchQuery,
        graph: Arc<SetupCoverageGraph>,
        shape_count: usize,
    ) -> Result<Self, WasmExactSearchError> {
        let condition_count = setup_search_condition_count(&query).map_err(|_| {
            WasmExactSearchError::InvalidProblem("setup_parallel_worker_condition_count_failed")
        })?;
        let runtimes = (0..condition_count).map(|_| None).collect();
        let runtime_compilers = (0..condition_count).map(|_| None).collect();
        // All conditions inherit the query's Hold policy. The initial piece
        // affects the cursor offset but not the number of slots.
        let workspace = SegmentedCoverageWorkspace::new(
            graph,
            shape_count,
            SetupSupplyStateLayout::new(query.hold_policy().is_enabled(), 0),
        )?;
        Ok(Self {
            query,
            runtimes,
            runtime_compilers,
            observation: None,
            conditions: (0..condition_count).map(|_| None).collect(),
            shape_count,
            workspace,
            pending_tasks: Vec::new(),
            pending_task_cursor: 0,
            pending_results: Vec::new(),
        })
    }

    pub(crate) fn consume(
        &mut self,
        input: &[u8],
        control: &ExecutionControl,
    ) -> Result<(usize, Vec<u8>), WasmExactSearchError> {
        self.enqueue(input)?;
        loop {
            match self.advance_pending(8_192, control)? {
                WasmSetupParallelWorkerAdvance::Pending => {}
                WasmSetupParallelWorkerAdvance::Complete {
                    candidate_count,
                    partial,
                } => return Ok((candidate_count, partial)),
                WasmSetupParallelWorkerAdvance::Cancelled => {
                    return Err(WasmExactSearchError::Cancelled)
                }
            }
        }
    }

    pub(crate) fn enqueue(&mut self, input: &[u8]) -> Result<(), WasmExactSearchError> {
        if self.has_pending_work() {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_worker_batch_still_pending",
            ));
        }
        let tasks = decode_tasks(input)?;
        self.pending_results.clear();
        self.pending_results
            .try_reserve_exact(tasks.len())
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "setup_parallel_worker_result_storage_unavailable",
                )
            })?;
        self.pending_tasks = tasks;
        self.pending_task_cursor = 0;
        Ok(())
    }

    pub(crate) fn has_pending_work(&self) -> bool {
        self.pending_task_cursor < self.pending_tasks.len()
    }

    pub(crate) fn advance_pending(
        &mut self,
        work_budget: usize,
        control: &ExecutionControl,
    ) -> Result<WasmSetupParallelWorkerAdvance, WasmExactSearchError> {
        if control.is_cancelled() {
            return Ok(WasmSetupParallelWorkerAdvance::Cancelled);
        }
        let Some(task) = self.pending_tasks.get(self.pending_task_cursor).copied() else {
            let candidate_count = self.pending_tasks.len();
            let partial = encode_results(&std::mem::take(&mut self.pending_results))?;
            self.pending_tasks.clear();
            self.pending_task_cursor = 0;
            return Ok(WasmSetupParallelWorkerAdvance::Complete {
                candidate_count,
                partial,
            });
        };
        let condition_index = task.condition_index as usize;
        let runtime_slot =
            self.runtimes
                .get_mut(condition_index)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_worker_condition_out_of_range",
                ))?;
        if runtime_slot.is_none() {
            let compiler_slot = self.runtime_compilers.get_mut(condition_index).ok_or(
                WasmExactSearchError::InvalidProblem(
                    "setup_parallel_worker_condition_out_of_range",
                ),
            )?;
            if compiler_slot.is_none() {
                *compiler_slot = Some(SetupParallelConditionCompileSession::new(
                    &self.query,
                    condition_index,
                )?);
            }
            let compiler = compiler_slot
                .as_mut()
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_worker_compiler_missing",
                ))?;
            match compiler.advance(work_budget, control)? {
                SetupParallelConditionCompileAdvance::Pending => {
                    return Ok(WasmSetupParallelWorkerAdvance::Pending)
                }
                SetupParallelConditionCompileAdvance::Cancelled => {
                    return Ok(WasmSetupParallelWorkerAdvance::Cancelled)
                }
                SetupParallelConditionCompileAdvance::Complete(runtime) => {
                    *runtime_slot = Some(runtime);
                    if self
                        .query
                        .queue_observation_policy()
                        .requires_observation_policy()
                    {
                        self.conditions[condition_index] =
                            compiler_slot.take().map(|c| c.condition);
                    } else {
                        *compiler_slot = None;
                    }
                    return Ok(WasmSetupParallelWorkerAdvance::Pending);
                }
            }
        }
        let runtime = runtime_slot
            .as_ref()
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_parallel_worker_runtime_missing",
            ))?;
        let result = if task.word_start & OBSERVATION_TARGET != 0 {
            let shape = task.word_start & !OBSERVATION_TARGET;
            if shape as usize >= self.shape_count || task.word_end != task.word_start + 1 {
                return Err(WasmExactSearchError::InvalidProblem(
                    "setup_parallel_observation_target_invalid",
                ));
            }
            if self.observation.as_ref().map(|(id, _)| *id) != Some(condition_index) {
                let condition = self.conditions[condition_index].as_ref().ok_or(
                    WasmExactSearchError::InvalidProblem(
                        "setup_parallel_observation_condition_missing",
                    ),
                )?;
                self.observation = None;
                self.observation = Some((
                    condition_index,
                    SetupObservationWorker::new(
                        &self.workspace.graph,
                        condition,
                        &runtime.pattern_index,
                        self.query.queue_observation_policy(),
                        control,
                    )?,
                ));
            }
            let worker = &mut self.observation.as_mut().expect("condition installed").1;
            let row = worker.evaluate(
                &self.workspace.graph,
                &runtime.pattern_index,
                runtime.probability_pattern_count,
                shape,
                control,
            )?;
            SetupParallelTaskResult {
                task_index: task.task_index,
                condition_index: task.condition_index,
                word_start: task.word_start,
                word_end: task.word_end,
                global_pattern_count: u32::try_from(runtime.pattern_index.global_pattern_count())
                    .map_err(|_| {
                    WasmExactSearchError::InvalidProblem("setup_parallel_pattern_count_overflow")
                })?,
                covered_shapes: vec![row],
                peak_segment_pages: 0,
            }
        } else {
            self.workspace.run_task(task, runtime, control)?
        };
        self.pending_results.push(result);
        self.pending_task_cursor += 1;
        if self.has_pending_work() {
            Ok(WasmSetupParallelWorkerAdvance::Pending)
        } else {
            self.advance_pending(work_budget, control)
        }
    }
}

enum SetupParallelConditionCompileAdvance {
    Pending,
    Complete(SetupParallelConditionRuntime),
    Cancelled,
}

struct SetupParallelConditionCompileSession {
    condition_index: usize,
    condition: SetupSearchCondition,
    max_setup_pieces: u8,
    pattern_index: SetupPatternIndexCompileSession,
}

impl SetupParallelConditionCompileSession {
    fn new(query: &SetupSearchQuery, condition_index: usize) -> Result<Self, WasmExactSearchError> {
        let condition = compile_setup_search_condition(query, condition_index)
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "setup_parallel_worker_condition_compile_failed",
                )
            })?
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_parallel_worker_condition_out_of_range",
            ))?;
        let pattern_index = SetupPatternIndexCompileSession::new(&condition)?;
        Ok(Self {
            condition_index,
            condition,
            max_setup_pieces: query.max_setup_pieces(),
            pattern_index,
        })
    }

    fn advance(
        &mut self,
        work_budget: usize,
        control: &ExecutionControl,
    ) -> Result<SetupParallelConditionCompileAdvance, WasmExactSearchError> {
        match self.pattern_index.advance(work_budget, control)? {
            SetupPatternIndexCompileAdvance::Pending => {
                Ok(SetupParallelConditionCompileAdvance::Pending)
            }
            SetupPatternIndexCompileAdvance::Cancelled => {
                Ok(SetupParallelConditionCompileAdvance::Cancelled)
            }
            SetupPatternIndexCompileAdvance::Complete(pattern_index) => {
                Ok(SetupParallelConditionCompileAdvance::Complete(
                    SetupParallelConditionRuntime::from_pattern_index(
                        self.condition_index,
                        &self.condition,
                        self.max_setup_pieces,
                        Arc::new(pattern_index),
                    )?,
                ))
            }
        }
    }
}

struct SetupParallelConditionRuntime {
    condition_index: u32,
    initial_hold_code: u8,
    pattern_index: Arc<PatternPiecePositionIndex>,
    probability_pattern_count: usize,
    hold_enabled: bool,
    projects_unplaced_lookahead: bool,
    projects_standard_bag_lookahead: bool,
    initial_cursor: u16,
    terminal_supply_target: Option<SetupTerminalSupplyTarget>,
    max_setup_pieces: u8,
    state_layout: SetupSupplyStateLayout,
}

impl SetupParallelConditionRuntime {
    fn from_pattern_index(
        condition_index: usize,
        condition: &SetupSearchCondition,
        max_setup_pieces: u8,
        pattern_index: Arc<PatternPiecePositionIndex>,
    ) -> Result<Self, WasmExactSearchError> {
        let problem = condition.problem();
        Ok(Self {
            condition_index: u32::try_from(condition_index).map_err(|_| {
                WasmExactSearchError::InvalidProblem("setup_parallel_condition_index_overflow")
            })?,
            initial_hold_code: condition
                .initial_hold()
                .map_or(0, |piece| piece_index(piece) as u8 + 1),
            pattern_index,
            probability_pattern_count: condition.probability_pattern_count(),
            hold_enabled: problem.supply().hold_enabled(),
            projects_unplaced_lookahead: problem.supply().projects_unplaced_lookahead(),
            projects_standard_bag_lookahead: problem.supply().projects_standard_bag_lookahead(),
            initial_cursor: problem.initial_hold().cursor(),
            terminal_supply_target: condition.terminal_supply_target(),
            max_setup_pieces,
            state_layout: SetupSupplyStateLayout::for_condition(condition),
        })
    }
}

#[derive(Clone, Copy, Default)]
struct StateCoverage {
    words: [u64; COVERAGE_WORD_LANES],
}

const _: () = assert!(core::mem::size_of::<StateCoverage>() == 16);

#[derive(Clone, Copy)]
struct ShapeWords {
    build: [u64; COVERAGE_WORD_LANES],
    joint: [u64; COVERAGE_WORD_LANES],
    min_covered_locks: u8,
    max_covered_locks: u8,
}

impl Default for ShapeWords {
    fn default() -> Self {
        Self {
            build: EMPTY_WORDS,
            joint: EMPTY_WORDS,
            min_covered_locks: u8::MAX,
            max_covered_locks: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct ShapeAccumulator {
    build_covered_patterns: u32,
    joint_covered_patterns: u32,
    build_weight: f64,
    joint_weight: f64,
    min_covered_locks: u8,
    max_covered_locks: u8,
    witness_pattern_id: u32,
}

impl Default for ShapeAccumulator {
    fn default() -> Self {
        Self {
            build_covered_patterns: 0,
            joint_covered_patterns: 0,
            build_weight: 0.0,
            joint_weight: 0.0,
            min_covered_locks: u8::MAX,
            max_covered_locks: 0,
            witness_pattern_id: NO_WITNESS,
        }
    }
}

struct SegmentedCoverageWorkspace {
    graph: Arc<SetupCoverageGraph>,
    state_layout: SetupSupplyStateLayout,
    state_values: SegmentedGenerationArray<StateCoverage>,
    shape_words: SegmentedGenerationArray<ShapeWords>,
    accumulators: SegmentedGenerationArray<ShapeAccumulator>,
    depth_states: Vec<Vec<usize>>,
    terminal_states: Vec<usize>,
    touched_shapes: Vec<usize>,
    covered_shapes: Vec<usize>,
    peak_segment_pages: usize,
}

impl SegmentedCoverageWorkspace {
    fn new(
        graph: Arc<SetupCoverageGraph>,
        shape_count: usize,
        state_layout: SetupSupplyStateLayout,
    ) -> Result<Self, WasmExactSearchError> {
        let state_capacity = state_layout.state_capacity(graph.nodes.len()).ok_or(
            WasmExactSearchError::InvalidProblem("setup_parallel_state_capacity_overflow"),
        )?;
        Ok(Self {
            graph,
            state_layout,
            state_values: SegmentedGenerationArray::new(state_capacity)?,
            shape_words: SegmentedGenerationArray::new(shape_count)?,
            accumulators: SegmentedGenerationArray::new(shape_count)?,
            depth_states: (0..=10).map(|_| Vec::new()).collect(),
            terminal_states: Vec::new(),
            touched_shapes: Vec::new(),
            covered_shapes: Vec::new(),
            peak_segment_pages: 0,
        })
    }

    fn run_task(
        &mut self,
        task: SetupParallelTask,
        runtime: &SetupParallelConditionRuntime,
        control: &ExecutionControl,
    ) -> Result<SetupParallelTaskResult, WasmExactSearchError> {
        if task.condition_index != runtime.condition_index
            || task.word_start >= task.word_end
            || task.word_end as usize > runtime.pattern_index.word_count()
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_task_word_range_invalid",
            ));
        }
        if runtime.state_layout.slots() != self.state_layout.slots() {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_parallel_condition_hold_policy_mismatch",
            ));
        }
        self.state_layout = runtime.state_layout;
        self.accumulators.begin_generation();
        self.covered_shapes.clear();
        self.peak_segment_pages = 0;
        let mut word_start = task.word_start as usize;
        let word_end = task.word_end as usize;
        while word_start < word_end {
            if control.is_cancelled() {
                return Err(WasmExactSearchError::Cancelled);
            }
            let lane_count = (word_end - word_start).min(COVERAGE_WORD_LANES);
            self.process_word_block(runtime, word_start, lane_count, control)?;
            word_start += lane_count;
        }
        self.finish_task(task, runtime)
    }

    fn process_word_block(
        &mut self,
        runtime: &SetupParallelConditionRuntime,
        word_start: usize,
        lane_count: usize,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        self.state_values.begin_generation();
        self.shape_words.begin_generation();
        self.terminal_states.clear();
        self.touched_shapes.clear();
        for queue in &mut self.depth_states {
            queue.clear();
        }
        let mut root_bits = EMPTY_WORDS;
        for (lane, bits) in root_bits.iter_mut().enumerate().take(lane_count) {
            *bits = runtime.pattern_index.active_word(word_start + lane);
        }
        let mut transition_catalog = SetupSupplyTransitionCatalog::compile(
            &runtime.pattern_index,
            runtime.initial_cursor,
            runtime.hold_enabled,
            runtime.projects_unplaced_lookahead,
            runtime.projects_standard_bag_lookahead,
            word_start,
            root_bits,
            lane_count,
            runtime.initial_hold_code,
        )?;
        self.activate_alpha(
            runtime
                .state_layout
                .encode(self.graph.root as usize, 0, runtime.initial_hold_code),
            root_bits,
        )?;
        let mut cancellation_work = 0_usize;

        for depth in 0..self.depth_states.len() {
            let mut cursor = 0;
            while cursor < self.depth_states[depth].len() {
                check_cancel(control, &mut cancellation_work)?;
                let state_index = self.depth_states[depth][cursor];
                cursor += 1;
                let active = self
                    .state_values
                    .get(state_index)
                    .map_or(EMPTY_WORDS, |state| state.words);
                let (node_index, extra_draw, hold_code) = runtime.state_layout.decode(state_index);
                let node = self.graph.nodes[node_index];
                debug_assert!(!node.accepting());
                let edge_start = node.edge_start as usize;
                let edge_end = edge_start + node.edge_count as usize;
                for edge_index in edge_start..edge_end {
                    let edge = self.graph.edges[edge_index];
                    let target_node = edge.child() as usize;
                    let terminal = self.graph.nodes[target_node].accepting();
                    for (lane, active_word) in active[..lane_count].iter().copied().enumerate() {
                        if active_word == 0 {
                            continue;
                        }
                        for transition in transition_catalog.get(
                            node.depth,
                            edge.piece_code(),
                            extra_draw,
                            hold_code,
                            terminal,
                            lane,
                        ) {
                            self.activate_alpha_lane(
                                runtime.state_layout.encode(
                                    target_node,
                                    transition.extra_draw,
                                    transition.hold_code,
                                ),
                                lane,
                                active_word & transition.mask,
                            )?;
                        }
                    }
                }
            }
        }

        for cursor in 0..self.terminal_states.len() {
            check_cancel(control, &mut cancellation_work)?;
            let state_index = self.terminal_states[cursor];
            let (node_index, extra_draw, hold_code) = runtime.state_layout.decode(state_index);
            debug_assert!(self.graph.nodes[node_index].accepting());
            let alpha = self
                .state_values
                .get(state_index)
                .map_or(EMPTY_WORDS, |state| state.words);
            let mut beta = alpha;
            if let Some(target) = runtime.terminal_supply_target {
                for lane in 0..lane_count {
                    beta[lane] &= terminal_supply_target_word(
                        &runtime.pattern_index,
                        target,
                        runtime.initial_cursor,
                        self.graph.nodes[node_index].depth,
                        extra_draw,
                        hold_code,
                        word_start + lane,
                        alpha[lane],
                    );
                }
            }
            self.accumulate_shape_state(
                state_index,
                alpha,
                beta,
                root_bits,
                lane_count,
                runtime.max_setup_pieces,
            )?;
            self.replace_with_beta(state_index, beta)?;
        }
        for depth in (0..self.depth_states.len()).rev() {
            for cursor in 0..self.depth_states[depth].len() {
                check_cancel(control, &mut cancellation_work)?;
                let state_index = self.depth_states[depth][cursor];
                let active = self
                    .state_values
                    .get(state_index)
                    .map_or(EMPTY_WORDS, |state| state.words);
                let Some(successful) = transition_catalog.backward_words(
                    &self.graph,
                    runtime.state_layout,
                    state_index,
                    active,
                    |target, lane| self.state_values.get(target).map_or(0, |s| s.words[lane]),
                    || check_cancel(control, &mut cancellation_work),
                )?
                else {
                    continue;
                };
                self.accumulate_shape_state(
                    state_index,
                    active,
                    successful,
                    root_bits,
                    lane_count,
                    runtime.max_setup_pieces,
                )?;
                self.replace_with_beta(state_index, successful)?;
            }
        }
        for cursor in 0..self.touched_shapes.len() {
            let shape_index = self.touched_shapes[cursor];
            let words = self
                .shape_words
                .get(shape_index)
                .copied()
                .unwrap_or_default();
            let (accumulator, first_accumulator) =
                self.accumulators.get_mut_or_default(shape_index)?;
            let previously_empty = first_accumulator || accumulator.build_covered_patterns == 0;
            if words.min_covered_locks != u8::MAX {
                include_setup_depth_range(
                    &mut accumulator.min_covered_locks,
                    &mut accumulator.max_covered_locks,
                    words.min_covered_locks,
                );
                include_setup_depth_range(
                    &mut accumulator.min_covered_locks,
                    &mut accumulator.max_covered_locks,
                    words.max_covered_locks,
                );
            }
            for lane in 0..lane_count {
                accumulator.build_covered_patterns = accumulator
                    .build_covered_patterns
                    .checked_add(words.build[lane].count_ones())
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "setup_parallel_build_coverage_count_overflow",
                    ))?;
                accumulator.joint_covered_patterns = accumulator
                    .joint_covered_patterns
                    .checked_add(words.joint[lane].count_ones())
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "setup_parallel_joint_coverage_count_overflow",
                    ))?;

                if words.joint[lane] != 0 && accumulator.witness_pattern_id == NO_WITNESS {
                    let local = words.joint[lane].trailing_zeros() as usize;
                    accumulator.witness_pattern_id =
                        u32::try_from((word_start + lane) * 64 + local).map_err(|_| {
                            WasmExactSearchError::InvalidProblem(
                                "setup_parallel_witness_pattern_overflow",
                            )
                        })?;
                }
            }
            if previously_empty && accumulator.build_covered_patterns != 0 {
                self.covered_shapes.push(shape_index);
            }
        }
        self.peak_segment_pages = self.peak_segment_pages.max(
            self.state_values.active_page_count()
                + self.shape_words.active_page_count()
                + self.accumulators.active_page_count(),
        );
        Ok(())
    }

    fn activate_alpha(
        &mut self,
        state_index: usize,
        mask: [u64; COVERAGE_WORD_LANES],
    ) -> Result<(), WasmExactSearchError> {
        if mask == EMPTY_WORDS {
            return Ok(());
        }
        let (state, first) = self.state_values.get_mut_or_default(state_index)?;
        let was_empty = first || state.words == EMPTY_WORDS;
        for (state_word, mask_word) in state.words.iter_mut().zip(mask) {
            *state_word |= mask_word;
        }
        if was_empty {
            self.enqueue_state(state_index);
        }
        Ok(())
    }

    fn activate_alpha_lane(
        &mut self,
        state_index: usize,
        lane: usize,
        mask: u64,
    ) -> Result<(), WasmExactSearchError> {
        if mask == 0 {
            return Ok(());
        }
        let (state, first) = self.state_values.get_mut_or_default(state_index)?;
        let was_empty = first || state.words == EMPTY_WORDS;
        state.words[lane] |= mask;
        if was_empty {
            self.enqueue_state(state_index);
        }
        Ok(())
    }

    // Accepting states have no outgoing transitions. They still need the
    // union from every parent before terminal inventory is filtered, but
    // never need to be queued in either of the two graph traversals.
    fn enqueue_state(&mut self, state_index: usize) {
        let (node, _, _) = self.state_layout.decode(state_index);
        let node = self.graph.nodes[node];
        if node.accepting() {
            self.terminal_states.push(state_index);
        } else {
            self.depth_states[node.depth as usize].push(state_index);
        }
    }

    fn replace_with_beta(
        &mut self,
        state_index: usize,
        mask: [u64; COVERAGE_WORD_LANES],
    ) -> Result<(), WasmExactSearchError> {
        let (state, _) = self.state_values.get_mut_or_default(state_index)?;
        state.words = mask;
        Ok(())
    }

    fn accumulate_shape_state(
        &mut self,
        state_index: usize,
        alpha: [u64; COVERAGE_WORD_LANES],
        beta: [u64; COVERAGE_WORD_LANES],
        root_bits: [u64; COVERAGE_WORD_LANES],
        lane_count: usize,
        max_setup_pieces: u8,
    ) -> Result<(), WasmExactSearchError> {
        let (node_index, _, _) = self.state_layout.decode(state_index);
        let node = self.graph.nodes[node_index];
        if node.depth > max_setup_pieces {
            return Ok(());
        }
        let Some(shape_index) = node.shape_index().map(|index| index as usize) else {
            return Ok(());
        };
        let (words, first) = self.shape_words.get_mut_or_default(shape_index)?;
        if first {
            self.touched_shapes.push(shape_index);
        }
        for lane in 0..lane_count {
            let build = alpha[lane] & root_bits[lane];
            let joint = build & beta[lane];
            words.build[lane] |= build;
            words.joint[lane] |= joint;
            if joint != 0 {
                include_setup_depth_range(
                    &mut words.min_covered_locks,
                    &mut words.max_covered_locks,
                    node.depth,
                );
            }
        }
        Ok(())
    }

    fn finish_task(
        &mut self,
        task: SetupParallelTask,
        runtime: &SetupParallelConditionRuntime,
    ) -> Result<SetupParallelTaskResult, WasmExactSearchError> {
        self.covered_shapes.sort_unstable();
        self.covered_shapes.dedup();
        let covered_shapes = self
            .covered_shapes
            .iter()
            .copied()
            .map(|shape_index| {
                let coverage = self.accumulators.get(shape_index).copied().ok_or(
                    WasmExactSearchError::InvalidProblem("setup_parallel_task_accumulator_missing"),
                )?;
                Ok(SetupParallelShapeResult {
                    shape_index: u32::try_from(shape_index).map_err(|_| {
                        WasmExactSearchError::InvalidProblem("setup_parallel_shape_index_overflow")
                    })?,
                    build_covered_patterns: coverage.build_covered_patterns,
                    joint_covered_patterns: coverage.joint_covered_patterns,
                    // Preserve the task wire format. Ranking and reporting use the exact counts.
                    build_weight: f64::from(coverage.build_covered_patterns)
                        / runtime.probability_pattern_count as f64,
                    joint_weight: f64::from(coverage.joint_covered_patterns)
                        / runtime.probability_pattern_count as f64,
                    min_covered_locks: coverage.min_covered_locks,
                    max_covered_locks: coverage.max_covered_locks,
                    witness_pattern_id: coverage.witness_pattern_id,
                })
            })
            .collect::<Result<Vec<_>, WasmExactSearchError>>()?;
        Ok(SetupParallelTaskResult {
            task_index: task.task_index,
            condition_index: task.condition_index,
            word_start: task.word_start,
            word_end: task.word_end,
            global_pattern_count: u32::try_from(runtime.pattern_index.global_pattern_count())
                .map_err(|_| {
                    WasmExactSearchError::InvalidProblem("setup_parallel_pattern_count_overflow")
                })?,
            covered_shapes,
            peak_segment_pages: u32::try_from(self.peak_segment_pages).unwrap_or(u32::MAX),
        })
    }
}

#[inline]
fn check_cancel(control: &ExecutionControl, work: &mut usize) -> Result<(), WasmExactSearchError> {
    *work = work.wrapping_add(1);
    if *work & 4095 == 0 && control.is_cancelled() {
        Err(WasmExactSearchError::Cancelled)
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "setup_parallel_tests.rs"]
mod tests;
