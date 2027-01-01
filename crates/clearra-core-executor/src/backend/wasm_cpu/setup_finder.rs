// SRP rationale: one change reason owns the exact single-worker Setup Finder product state machine.
// It spans residue-aware coverage traversal through canonical setup result
// assembly; shared graph construction and parallel transport remain separate
// owners.
use std::{cmp::Ordering, sync::Arc};

#[cfg(not(target_family = "wasm"))]
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

use clearra_core_domain::{
    execution_cancellation::ExecutionControl, piece::piece_kind::PieceKind,
    solution::normalized_tiling_solution::StandardBoard64TilingIdentity,
};
use clearra_coverage::pattern::pattern_bitset::PatternBitSet;
use clearra_problem::{
    SetupCandidatePriority, SetupCycleResetBorrowPolicy, SetupLengthPreference,
    SetupSearchCondition, SetupSearchQuery, SetupTerminalSupplyTarget,
};
use clearra_supply::{
    execution_automaton::{
        SupplyBranchKind, SupplyExecutionAutomaton, SupplyExecutionState,
        SupplyObservationIdentity, SupplyProvenanceId,
    },
    hold::hold_policy::HoldPolicy,
    pattern_universe::{
        MaterializedPatternUniverse, PatternPiecePositionIndex,
        PatternPiecePositionIndexCompileAdvance, PatternPiecePositionIndexCompileSession,
    },
    piece_source::{PieceSourceId, PieceSourceKind},
    queue::queue_pattern_expression::QueuePatternExpression,
};

use crate::{
    CoreExecutionResult, SetupCandidateReport, SetupFinderReport, SetupHoldConditionReport,
};

use super::{
    coverage_product::SupplyLayout,
    exact_collections::{ExactHashMap, ExactHashSet},
    piece_index,
    queue_observation_policy::QueueObservationPolicyEvaluator,
    setup_all_paths::{enumerate_setup_completion_paths, SetupSolutionPath},
    setup_coverage_graph::SetupCoverageGraph,
    setup_graph_builder::{
        cache_setup_coverage_result, SetupGraphBuildAdvance, SetupGraphBuildSession,
        SetupSharedGraph,
    },
    setup_observation_language::{
        SetupJointSeenLanguageClasses, SetupTargetBuildLanguage, SetupTargetJointLanguage,
        SetupTargetLanguageReachability,
    },
    setup_partial_build::{PartialBuildGraph, SetupShape},
    setup_representative::{SetupRepresentativeResolver, SetupWitness as RepresentativeWitness},
    terminal_hold_projection::terminal_release_pattern_word,
    WasmExactSearchError,
};

#[cfg(not(target_arch = "wasm32"))]
use super::queue_observation_policy::QueueObservationCoverage;

#[cfg(test)]
use super::geometry::add_packed_piece;

pub(super) const HOLD_STATE_COUNT: usize = 9;
pub(super) const EXTRA_DRAW_STATE_COUNT: usize = 2;
pub(super) const COVERAGE_WORD_LANES: usize = 2;
pub(super) const TERMINAL_USED_HELD_CODE: u8 = 8;
const EMPTY_COVERAGE_WORDS: [u64; COVERAGE_WORD_LANES] = [0; COVERAGE_WORD_LANES];

#[cfg(all(test, not(target_family = "wasm")))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ObservationParallelTestInjection {
    Panic,
    CancelBarrier,
}

#[cfg(all(test, not(target_family = "wasm")))]
struct ObservationParallelTestHook {
    injection: ObservationParallelTestInjection,
    worker_count: usize,
    active_workers: AtomicUsize,
}

#[cfg(all(test, not(target_family = "wasm")))]
impl ObservationParallelTestHook {
    fn new(injection: ObservationParallelTestInjection, worker_count: usize) -> Arc<Self> {
        assert!(worker_count > 0, "test hook requires at least one worker");
        Arc::new(Self {
            injection,
            worker_count,
            active_workers: AtomicUsize::new(0),
        })
    }

    fn enter(self: &Arc<Self>) -> ObservationParallelTestWorkerGuard {
        self.active_workers.fetch_add(1, AtomicOrdering::SeqCst);
        ObservationParallelTestWorkerGuard {
            hook: Arc::clone(self),
        }
    }

    fn active_worker_count(&self) -> usize {
        self.active_workers.load(AtomicOrdering::SeqCst)
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
struct ObservationParallelTestWorkerGuard {
    hook: Arc<ObservationParallelTestHook>,
}

#[cfg(all(test, not(target_family = "wasm")))]
impl Drop for ObservationParallelTestWorkerGuard {
    fn drop(&mut self) {
        self.hook
            .active_workers
            .fetch_sub(1, AtomicOrdering::SeqCst);
    }
}

// The completed product result is transferred without another heap allocation.
#[allow(clippy::large_enum_variant)]
pub(crate) enum WasmSetupSearchAdvance {
    Pending,
    Completed(CoreExecutionResult),
    Cancelled,
}

// A setup session retains exactly one stage for its lifetime and transitions by move.
#[allow(clippy::large_enum_variant)]
enum SetupSearchStage {
    Building(SetupGraphBuildSession),
    Coverage {
        query: SetupSearchQuery,
        conditions: Vec<SetupSearchCondition>,
        pattern_indices: Vec<Arc<PatternPiecePositionIndex>>,
        graph: Arc<PartialBuildGraph>,
        coverage_graph: Arc<SetupCoverageGraph>,
        next_condition: usize,
        active: Option<SetupCoverageSession>,
        completed: Vec<CompletedSetupCoverage>,
        geometry_family_count: String,
        geometry_expanded_nodes: usize,
    },
    Finished,
}

pub(crate) struct WasmSetupSearchSession {
    stage: SetupSearchStage,
    observation_worker_count: usize,
}

impl WasmSetupSearchSession {
    // Kept as the single-worker embedding adapter; product execution selects an explicit count.
    #[allow(dead_code)]
    pub fn new(query: &SetupSearchQuery) -> Result<Self, WasmExactSearchError> {
        Self::new_with_observation_workers(query, 1)
    }

    pub fn new_with_observation_workers(
        query: &SetupSearchQuery,
        observation_worker_count: usize,
    ) -> Result<Self, WasmExactSearchError> {
        Ok(Self {
            stage: SetupSearchStage::Building(SetupGraphBuildSession::new(query)?),
            observation_worker_count: observation_worker_count.max(1),
        })
    }

    pub fn new_with_complete_precomputed_pc_candidates(
        query: &SetupSearchQuery,
        candidates: Arc<[StandardBoard64TilingIdentity]>,
        observation_worker_count: usize,
    ) -> Result<Self, WasmExactSearchError> {
        Ok(Self {
            stage: SetupSearchStage::Building(
                SetupGraphBuildSession::new_with_complete_candidates(query, candidates)?,
            ),
            observation_worker_count: observation_worker_count.max(1),
        })
    }

    pub fn advance(
        &mut self,
        work_budget: usize,
        control: &ExecutionControl,
    ) -> Result<WasmSetupSearchAdvance, WasmExactSearchError> {
        if control.is_cancelled() {
            self.stage = SetupSearchStage::Finished;
            return Ok(WasmSetupSearchAdvance::Cancelled);
        }
        let budget = work_budget.max(1);
        let observation_worker_count = self.observation_worker_count;
        let stage = std::mem::replace(&mut self.stage, SetupSearchStage::Finished);
        match stage {
            SetupSearchStage::Building(mut builder) => match builder.advance(budget, control)? {
                SetupGraphBuildAdvance::Pending => {
                    self.stage = SetupSearchStage::Building(builder);
                    Ok(WasmSetupSearchAdvance::Pending)
                }
                SetupGraphBuildAdvance::Cancelled => Ok(WasmSetupSearchAdvance::Cancelled),
                SetupGraphBuildAdvance::Complete(shared) => {
                    let cached_result = match finish_cached_setup_path_detail(&shared, control) {
                        Ok(result) => result,
                        Err(WasmExactSearchError::Cancelled) => {
                            return Ok(WasmSetupSearchAdvance::Cancelled)
                        }
                        Err(error) => return Err(error),
                    };
                    if let Some(result) = cached_result {
                        self.stage = SetupSearchStage::Finished;
                        return Ok(WasmSetupSearchAdvance::Completed(result));
                    }
                    let SetupSharedGraph {
                        query,
                        conditions,
                        graph,
                        coverage_graph,
                        geometry_family_count,
                        geometry_expanded_nodes,
                        cached_coverage: _,
                        condition_pattern_word_counts: _,
                        condition_pattern_indices,
                    } = shared;
                    if condition_pattern_indices.len() != conditions.len() {
                        return Err(WasmExactSearchError::InvalidProblem(
                            "setup_pattern_index_condition_count_mismatch",
                        ));
                    }
                    self.stage = SetupSearchStage::Coverage {
                        query,
                        conditions,
                        pattern_indices: condition_pattern_indices,
                        graph,
                        coverage_graph,
                        next_condition: 0,
                        active: None,
                        completed: Vec::new(),
                        geometry_family_count,
                        geometry_expanded_nodes,
                    };
                    Ok(WasmSetupSearchAdvance::Pending)
                }
            },
            SetupSearchStage::Coverage {
                query,
                conditions,
                pattern_indices,
                graph,
                coverage_graph,
                mut next_condition,
                mut active,
                mut completed,
                geometry_family_count,
                geometry_expanded_nodes,
            } => {
                if active.is_none() {
                    if next_condition == conditions.len() {
                        let workers_used = completed
                            .iter()
                            .map(|result| result.observation_workers_used)
                            .max()
                            .unwrap_or(1);
                        let observation_parallel = query
                            .queue_observation_policy()
                            .requires_observation_policy()
                            && workers_used > 1;
                        let result = finish_setup_result(
                            &query,
                            &graph,
                            completed,
                            geometry_family_count,
                            geometry_expanded_nodes,
                            workers_used,
                            observation_parallel,
                            if observation_parallel {
                                "setup-observation-target-parallel"
                            } else {
                                "setup-family-quotient-serial"
                            },
                            control,
                        );
                        let result = match result {
                            Ok(result) => result,
                            Err(WasmExactSearchError::Cancelled) => {
                                return Ok(WasmSetupSearchAdvance::Cancelled)
                            }
                            Err(error) => return Err(error),
                        };
                        self.stage = SetupSearchStage::Finished;
                        return Ok(WasmSetupSearchAdvance::Completed(result));
                    }
                    active = Some(SetupCoverageSession::new(
                        &conditions[next_condition],
                        Arc::clone(pattern_indices.get(next_condition).ok_or(
                            WasmExactSearchError::InvalidProblem(
                                "setup_pattern_index_condition_out_of_range",
                            ),
                        )?),
                        Arc::clone(&graph),
                        Arc::clone(&coverage_graph),
                        query.candidate_priority(),
                        query.length_preference(),
                        query.max_setup_pieces(),
                        query.queue_observation_policy(),
                        query.path_detail(),
                        observation_worker_count,
                        control,
                    )?);
                }
                let mut session = active.take().expect("coverage session exists");
                match session.advance(budget, control)? {
                    SetupCoverageAdvance::Pending => {
                        self.stage = SetupSearchStage::Coverage {
                            query,
                            conditions,
                            pattern_indices,
                            graph,
                            coverage_graph,
                            next_condition,
                            active: Some(session),
                            completed,
                            geometry_family_count,
                            geometry_expanded_nodes,
                        };
                        Ok(WasmSetupSearchAdvance::Pending)
                    }
                    SetupCoverageAdvance::Cancelled => Ok(WasmSetupSearchAdvance::Cancelled),
                    SetupCoverageAdvance::Complete(result) => {
                        completed.push(result);
                        next_condition += 1;
                        self.stage = SetupSearchStage::Coverage {
                            query,
                            conditions,
                            pattern_indices,
                            graph,
                            coverage_graph,
                            next_condition,
                            active: None,
                            completed,
                            geometry_family_count,
                            geometry_expanded_nodes,
                        };
                        Ok(WasmSetupSearchAdvance::Pending)
                    }
                }
            }
            SetupSearchStage::Finished => Err(WasmExactSearchError::InvalidProblem(
                "setup_search_session_already_finished",
            )),
        }
    }

    pub(crate) fn coarse_progress(&self) -> (&'static str, u64) {
        match &self.stage {
            SetupSearchStage::Building(builder) => {
                setup_build_progress_phase(builder.progress().pass_index)
            }
            SetupSearchStage::Coverage { .. } => ("setup-coverage", 3),
            SetupSearchStage::Finished => ("setup-finalize", 4),
        }
    }
}

fn setup_build_progress_phase(pass_index: usize) -> (&'static str, u64) {
    if pass_index == 0 {
        ("setup-geometry", 1)
    } else {
        ("setup-graph", 2)
    }
}

// Finalization receives independently owned graph, telemetry, and execution policy surfaces.
#[allow(clippy::too_many_arguments)]
pub(super) fn finish_setup_result(
    query: &SetupSearchQuery,
    graph: &PartialBuildGraph,
    completed: Vec<CompletedSetupCoverage>,
    geometry_family_count: String,
    geometry_expanded_nodes: usize,
    workers_used: usize,
    parallel: bool,
    parallel_decision_reason: &'static str,
    control: &ExecutionControl,
) -> Result<CoreExecutionResult, WasmExactSearchError> {
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    cache_setup_coverage_result(query, &completed);
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    let solution_found = completed
        .iter()
        .any(|result| result.report.candidate_count() != 0);
    let result_count = completed
        .iter()
        .map(|result| result.report.candidate_count())
        .sum::<usize>();
    let normalized_solution_set_hash = setup_candidate_set_hash(&completed, control)?;
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    let reports = completed.into_iter().map(|result| result.report).collect();
    let remaining_pieces = query
        .residue()
        .pieces()
        .iter()
        .map(|piece| piece.as_ascii())
        .collect::<String>();
    let queue_based_pieces = query
        .queue()
        .queue_based_source()
        .map(|source| source.into_owned())
        .unwrap_or_default();
    let next_cycle_remaining_pieces = query
        .next_cycle_remaining_pieces()
        .unwrap_or(&[])
        .iter()
        .map(|piece| piece.as_ascii())
        .collect::<String>();
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    let report = SetupFinderReport::new(
        query.search_mode(),
        query.queue_observation_policy(),
        query.residue().cycle().unwrap_or_default(),
        remaining_pieces.clone(),
        queue_based_pieces.clone(),
        next_cycle_remaining_pieces.clone(),
        query.cycle_reset_borrow_policy() == SetupCycleResetBorrowPolicy::AllowPostCyclePieceUse,
        geometry_family_count.clone(),
        graph.nodes.len(),
        true,
        reports,
    );
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    let result = CoreExecutionResult::new(
        vec![
            ("status".to_owned(), "setup-finder-complete".to_owned()),
            (
                "backend_selected".to_owned(),
                "wasm-cpu-setup-family-quotient".to_owned(),
            ),
            ("workers_used".to_owned(), workers_used.to_string()),
            ("cpu_parallel_execution".to_owned(), parallel.to_string()),
            (
                "cpu_parallel_decision_reason".to_owned(),
                parallel_decision_reason.to_owned(),
            ),
            ("solution_found".to_owned(), solution_found.to_string()),
            ("count_complete".to_owned(), "true".to_owned()),
            ("probability_complete".to_owned(), "true".to_owned()),
            (
                "setup_coverage_semantics".to_owned(),
                query
                    .queue_observation_policy()
                    .coverage_semantics()
                    .to_owned(),
            ),
            (
                "queue_knowledge".to_owned(),
                query.queue_observation_policy().keyword().to_owned(),
            ),
            (
                "visible_piece_count".to_owned(),
                query
                    .queue_observation_policy()
                    .visible_piece_count()
                    .map_or_else(|| "all".to_owned(), |count| count.to_string()),
            ),
            (
                "setup_search_mode".to_owned(),
                query.search_mode().keyword().to_owned(),
            ),
            ("remaining_pieces".to_owned(), remaining_pieces),
            ("queue_based_pieces".to_owned(), queue_based_pieces),
            (
                "next_cycle_remaining_pieces".to_owned(),
                next_cycle_remaining_pieces,
            ),
            (
                "setup_cycle".to_owned(),
                query.residue().cycle().unwrap_or_default().to_string(),
            ),
            (
                "setup_candidate_priority".to_owned(),
                query.candidate_priority().keyword().to_owned(),
            ),
            (
                "setup_length_preference".to_owned(),
                query.length_preference().keyword().to_owned(),
            ),
            (
                "geometry_candidate_family_count".to_owned(),
                geometry_family_count,
            ),
            (
                "searched_nodes".to_owned(),
                geometry_expanded_nodes.to_string(),
            ),
            (
                "partial_build_node_count".to_owned(),
                graph.nodes.len().to_string(),
            ),
            ("unique_solution_count".to_owned(), result_count.to_string()),
            (
                "normalized_unique_solution_count".to_owned(),
                result_count.to_string(),
            ),
            (
                "normalized_solution_key_algorithm".to_owned(),
                "clearra-setup-candidate-key-v2-exact-partial-state".to_owned(),
            ),
            (
                "normalized_solution_set_hash_algorithm".to_owned(),
                "clearra-setup-candidate-set-fnv64-v1".to_owned(),
            ),
            (
                "normalized_solution_set_hash".to_owned(),
                normalized_solution_set_hash.clone(),
            ),
            (
                "actual_normalized_solution_set_hash".to_owned(),
                normalized_solution_set_hash,
            ),
            (
                "resource_truncated".to_owned(),
                graph.resource_truncated.to_string(),
            ),
            (
                "resource_truncation_reason".to_owned(),
                if graph.resource_truncated {
                    "setup_partial_graph_storage_unavailable"
                } else {
                    "none"
                }
                .to_owned(),
            ),
        ],
        Vec::new(),
    )
    .with_setup_finder_report(report);
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    Ok(result)
}

fn cached_path_detail_result(
    query: &SetupSearchQuery,
    graph: &PartialBuildGraph,
    coverage: Option<&[CompletedSetupCoverage]>,
    control: &ExecutionControl,
) -> Result<Option<Vec<CompletedSetupCoverage>>, WasmExactSearchError> {
    let Some(detail) = query.path_detail() else {
        return Ok(None);
    };
    let Some(coverage) = coverage else {
        return Ok(None);
    };
    let setup_id = detail.setup_id();
    let Some(completed) = coverage
        .iter()
        .find(|completed| completed.report.condition_id() == detail.condition_id())
    else {
        return Ok(None);
    };
    if !completed
        .report
        .candidates()
        .iter()
        .any(|candidate| candidate.setup_id() == setup_id)
    {
        return Ok(None);
    }
    let solution_paths = enumerate_setup_completion_paths(graph, detail, control)?
        .into_iter()
        .map(SetupSolutionPath::into_core_path)
        .collect();
    let report = completed
        .report
        .path_detail(&setup_id, solution_paths)
        .ok_or(WasmExactSearchError::InvalidProblem(
            "setup_cached_path_detail_candidate_missing",
        ))?;
    Ok(Some(vec![CompletedSetupCoverage {
        report,
        candidate_boards: vec![detail.board_mask()],
        observation_workers_used: 1,
    }]))
}

pub(super) fn finish_cached_setup_path_detail(
    shared: &SetupSharedGraph,
    control: &ExecutionControl,
) -> Result<Option<CoreExecutionResult>, WasmExactSearchError> {
    let Some(completed) = cached_path_detail_result(
        &shared.query,
        &shared.graph,
        shared.cached_coverage.as_deref(),
        control,
    )?
    else {
        return Ok(None);
    };
    Ok(Some(finish_setup_result(
        &shared.query,
        &shared.graph,
        completed,
        shared.geometry_family_count.clone(),
        shared.geometry_expanded_nodes,
        1,
        false,
        "setup-path-detail-graph-cache",
        control,
    )?))
}

struct ShapeCoverageAccumulator {
    build_covered_patterns: usize,
    joint_covered_patterns: usize,
    min_covered_locks: u8,
    max_covered_locks: u8,
    witness: Option<SetupWitness>,
}

impl Default for ShapeCoverageAccumulator {
    fn default() -> Self {
        Self {
            build_covered_patterns: 0,
            joint_covered_patterns: 0,
            min_covered_locks: u8::MAX,
            max_covered_locks: 0,
            witness: None,
        }
    }
}

#[derive(Clone, Copy)]
struct SetupWitness {
    word_index: usize,
    pattern_bit: u64,
}

enum SetupCoverageAdvance {
    Pending,
    Complete(CompletedSetupCoverage),
    Cancelled,
}

#[derive(Clone)]
pub(super) struct CompletedSetupCoverage {
    pub(super) report: SetupHoldConditionReport,
    pub(super) candidate_boards: Vec<u64>,
    pub(super) observation_workers_used: usize,
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub(super) enum SetupHoldAction {
    #[default]
    UseCurrent = 0,
    SwapHeld = 1,
    StoreCurrentUseNext = 2,
    UseHeldTerminal = 3,
}

impl SetupHoldAction {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::UseCurrent => "use-current",
            Self::SwapHeld => "swap-held",
            Self::StoreCurrentUseNext => "store-current-use-next",
            Self::UseHeldTerminal => "use-held-terminal",
        }
    }
}

/// Store is the only way to consume one extra draw. It is possible once,
/// only from an initially empty Hold. Swap never empties it. Release keeps
/// that offset and uses the separate nonzero terminal code. Thus (node,
/// hold_code) uniquely determines the old (node, extra_draw, hold_code).
/// The only zero-offset code before a Store is zero itself, so compact
/// indices also preserve the order of every reachable pair of states.
#[derive(Clone, Copy)]
pub(super) struct SetupSupplyStateLayout(SupplyLayout<HOLD_STATE_COUNT>);

impl SetupSupplyStateLayout {
    pub(super) fn new(hold_enabled: bool, initial_hold: u8) -> Self {
        Self(SupplyLayout::new(hold_enabled, initial_hold))
    }

    pub(super) fn for_condition(condition: &SetupSearchCondition) -> Self {
        Self::new(
            condition.problem().supply().hold_enabled(),
            condition
                .initial_hold()
                .map_or(0, |p| piece_index(p) as u8 + 1),
        )
    }

    pub(super) fn slots(self) -> usize {
        self.0.slots()
    }

    pub(super) fn state_capacity(self, node_count: usize) -> Option<usize> {
        node_count.checked_mul(self.slots())
    }

    pub(super) fn encode(self, node: usize, extra_draw: u8, hold_code: u8) -> usize {
        let index = self.0.index(node, hold_code);
        debug_assert_eq!(self.decode(index), (node, extra_draw, hold_code));
        index
    }

    pub(super) fn decode(self, index: usize) -> (usize, u8, u8) {
        let (node, extra, hold_code) = self.0.decode(index);
        (node, extra as u8, hold_code)
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct SetupSupplyPrefixState {
    packed_counts: u32,
    hold_code: u8,
    extra_draw: u8,
}

#[derive(Clone, Copy, Default)]
pub(super) struct SetupSupplyTransition {
    pub(super) extra_draw: u8,
    pub(super) hold_code: u8,
    pub(super) mask: u64,
    pub(super) hold_action: SetupHoldAction,
}

#[derive(Clone, Copy)]
pub(super) struct SetupSupplyTransitionSet {
    entries: [SetupSupplyTransition; 9],
    len: u8,
}

impl SetupSupplyTransitionSet {
    fn new() -> Self {
        Self {
            entries: [SetupSupplyTransition::default(); 9],
            len: 0,
        }
    }

    fn push(&mut self, extra_draw: u8, hold_code: u8, mask: u64, hold_action: SetupHoldAction) {
        if mask == 0 {
            return;
        }
        debug_assert!((self.len as usize) < self.entries.len());
        self.entries[self.len as usize] = SetupSupplyTransition {
            extra_draw,
            hold_code,
            mask,
            hold_action,
        };
        self.len += 1;
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = SetupSupplyTransition> + '_ {
        self.entries[..self.len as usize].iter().copied()
    }
}

pub(super) struct SetupSupplyTransitionCatalog<'a> {
    pattern_index: &'a PatternPiecePositionIndex,
    initial_cursor: u16,
    hold_enabled: bool,
    projects_unplaced_lookahead: bool,
    projects_standard_bag_lookahead: bool,
    word_start: usize,
    root_bits: [u64; COVERAGE_WORD_LANES],
    // Zero is absent. The largest possible index is 11 * 7 * 8 * 2.
    slots: Vec<u16>,
    sets: Vec<SetupSupplyTransitionSet>,
    supply: SupplyLayout,
    lanes: usize,
}

impl<'a> SetupSupplyTransitionCatalog<'a> {
    const DEPTH_COUNT: usize = 11;
    const PIECE_COUNT: usize = 7;

    #[allow(clippy::too_many_arguments)]
    pub(super) fn compile(
        pattern_index: &'a PatternPiecePositionIndex,
        initial_cursor: u16,
        hold_enabled: bool,
        projects_unplaced_lookahead: bool,
        projects_standard_bag_lookahead: bool,
        word_start: usize,
        root_bits: [u64; COVERAGE_WORD_LANES],
        lane_count: usize,
        initial_hold: u8,
    ) -> Result<Self, WasmExactSearchError> {
        let supply: SupplyLayout = SupplyLayout::new(hold_enabled, initial_hold);
        let states = Self::DEPTH_COUNT * Self::PIECE_COUNT * supply.slots();
        let mut sets = Vec::new();
        sets.try_reserve_exact(states * lane_count).map_err(|_| {
            WasmExactSearchError::InvalidProblem(
                "setup_supply_transition_catalog_storage_unavailable",
            )
        })?;
        let mut slots = Vec::new();
        slots.try_reserve_exact(states * lane_count).map_err(|_| {
            WasmExactSearchError::InvalidProblem(
                "setup_supply_transition_catalog_storage_unavailable",
            )
        })?;
        slots.resize(states * lane_count, 0);
        Ok(Self {
            pattern_index,
            initial_cursor,
            hold_enabled,
            projects_unplaced_lookahead,
            projects_standard_bag_lookahead,
            word_start,
            root_bits,
            slots,
            sets,
            supply,
            lanes: lane_count,
        })
    }

    #[inline]
    pub(super) fn get(
        &mut self,
        depth: u8,
        desired_piece: u8,
        extra_draw: u8,
        hold_code: u8,
        terminal: bool,
        lane: usize,
    ) -> &[SetupSupplyTransition] {
        if hold_code == TERMINAL_USED_HELD_CODE {
            return &[];
        }
        let key = usize::from(depth) * Self::PIECE_COUNT + usize::from(desired_piece - 1);
        let slot = self.supply.index(key, hold_code);
        debug_assert_eq!(
            self.supply.decode(slot),
            (key, usize::from(extra_draw), hold_code)
        );
        // The graph may use only a small subset of the depth/piece/Hold
        // product. Cache a transition on the first live edge in each lane.
        // Build it against the *whole* lane, not the requesting state's
        // alpha bits: later siblings and the beta pass may need other bits.
        let index = &mut self.slots[slot * self.lanes + lane];
        if *index == 0 {
            self.sets.push(setup_supply_transitions(
                self.pattern_index,
                self.initial_cursor,
                self.hold_enabled,
                self.projects_unplaced_lookahead,
                self.projects_standard_bag_lookahead,
                depth,
                desired_piece,
                extra_draw,
                hold_code,
                self.root_bits[lane],
                self.word_start + lane,
                true,
            ));
            *index = u16::try_from(self.sets.len()).expect("bounded setup supply product");
        }
        let set = &self.sets[usize::from(*index) - 1];
        let skip = !terminal
            && set.len != 0
            && set.entries[0].hold_action == SetupHoldAction::UseHeldTerminal;
        &set.entries[usize::from(skip)..set.len as usize]
    }

    /// Terminal states already contain the inventory-filtered result. For
    /// other states beta is a union, so only still-uncovered alpha bits can
    /// change it. This does not apply to the forward pass: each child must
    /// receive its own complete build coverage, even when siblings overlap.
    #[inline]
    pub(super) fn backward_words(
        &mut self,
        graph: &SetupCoverageGraph,
        layout: SetupSupplyStateLayout,
        state: usize,
        active: [u64; COVERAGE_WORD_LANES],
        mut child_word: impl FnMut(usize, usize) -> u64,
        mut poll: impl FnMut() -> Result<(), WasmExactSearchError>,
    ) -> Result<Option<[u64; COVERAGE_WORD_LANES]>, WasmExactSearchError> {
        let (node_index, extra_draw, hold_code) = layout.decode(state);
        let node = graph.nodes[node_index];
        if node.accepting() {
            return Ok(None);
        }
        let mut remaining = active;
        for edge in graph.edges_for_node(node) {
            poll()?;
            let child = edge.child() as usize;
            let terminal = graph.nodes[child].accepting();
            for (lane, pending) in remaining[..self.lanes].iter_mut().enumerate() {
                if *pending == 0 {
                    continue;
                }
                for transition in self.get(
                    node.depth,
                    edge.piece_code(),
                    extra_draw,
                    hold_code,
                    terminal,
                    lane,
                ) {
                    let possible = *pending & transition.mask;
                    if possible == 0 {
                        continue;
                    }
                    let target = layout.encode(child, transition.extra_draw, transition.hold_code);
                    *pending &= !(possible & child_word(target, lane));
                    if *pending == 0 {
                        break;
                    }
                }
            }
            if remaining == EMPTY_COVERAGE_WORDS {
                break;
            }
        }
        Ok(Some(std::array::from_fn(|i| active[i] ^ remaining[i])))
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn setup_supply_transitions(
    pattern_index: &PatternPiecePositionIndex,
    initial_cursor: u16,
    hold_enabled: bool,
    projects_unplaced_lookahead: bool,
    projects_standard_bag_lookahead: bool,
    depth: u8,
    desired_piece: u8,
    extra_draw: u8,
    hold_code: u8,
    active: u64,
    word_index: usize,
    terminal: bool,
) -> SetupSupplyTransitionSet {
    let mut transitions = SetupSupplyTransitionSet::new();
    if hold_code == TERMINAL_USED_HELD_CODE {
        return transitions;
    }
    let Some(queue_position) = usize::from(initial_cursor)
        .checked_add(usize::from(depth))
        .and_then(|position| position.checked_add(usize::from(extra_draw)))
    else {
        return transitions;
    };
    if terminal && hold_enabled && projects_unplaced_lookahead && hold_code == desired_piece {
        transitions.push(
            extra_draw,
            TERMINAL_USED_HELD_CODE,
            terminal_release_pattern_word(
                pattern_index,
                queue_position,
                word_index,
                active,
                projects_standard_bag_lookahead,
            ),
            SetupHoldAction::UseHeldTerminal,
        );
    }

    let use_current = active
        & pattern_index.piece_word_with_projected_standard_bag_lookahead(
            queue_position,
            desired_piece,
            word_index,
            projects_standard_bag_lookahead,
        );
    if use_current != 0 {
        if let Some(step) = setup_supply_step(
            pattern_index,
            queue_position,
            hold_enabled,
            hold_code,
            SupplyBranchKind::Current,
            desired_piece,
            None,
        ) {
            if let Some(next_extra_draw) =
                projected_extra_draw(extra_draw, step.evidence.queue_advances)
            {
                transitions.push(
                    next_extra_draw,
                    step.next_state
                        .hold_piece
                        .map_or(0, |piece| piece_index(piece) as u8 + 1),
                    use_current,
                    SetupHoldAction::UseCurrent,
                );
            }
        }
    }
    if !hold_enabled {
        return transitions;
    }
    if hold_code != 0 && hold_code == desired_piece {
        for current_piece in 1..=7 {
            let swap_bits = active
                & pattern_index.piece_word_with_projected_standard_bag_lookahead(
                    queue_position,
                    current_piece,
                    word_index,
                    projects_standard_bag_lookahead,
                );
            if swap_bits == 0 {
                continue;
            }
            if let Some(step) = setup_supply_step(
                pattern_index,
                queue_position,
                hold_enabled,
                hold_code,
                SupplyBranchKind::SwapHeld,
                current_piece,
                None,
            ) {
                if let Some(next_extra_draw) =
                    projected_extra_draw(extra_draw, step.evidence.queue_advances)
                {
                    transitions.push(
                        next_extra_draw,
                        step.next_state
                            .hold_piece
                            .map_or(0, |piece| piece_index(piece) as u8 + 1),
                        swap_bits,
                        SetupHoldAction::SwapHeld,
                    );
                }
            }
        }
    } else if hold_code == 0 && extra_draw == 0 {
        let next = active
            & pattern_index.piece_word_with_projected_standard_bag_lookahead(
                queue_position + 1,
                desired_piece,
                word_index,
                projects_standard_bag_lookahead,
            );
        if next == 0 {
            return transitions;
        }
        for current_piece in 1..=7 {
            let store_bits = next
                & pattern_index.piece_word_with_projected_standard_bag_lookahead(
                    queue_position,
                    current_piece,
                    word_index,
                    projects_standard_bag_lookahead,
                );
            if store_bits == 0 {
                continue;
            }
            if let Some(step) = setup_supply_step(
                pattern_index,
                queue_position,
                hold_enabled,
                hold_code,
                SupplyBranchKind::StoreCurrent,
                current_piece,
                Some(desired_piece),
            ) {
                if let Some(next_extra_draw) =
                    projected_extra_draw(extra_draw, step.evidence.queue_advances)
                {
                    transitions.push(
                        next_extra_draw,
                        step.next_state
                            .hold_piece
                            .map_or(0, |piece| piece_index(piece) as u8 + 1),
                        store_bits,
                        SetupHoldAction::StoreCurrentUseNext,
                    );
                }
            }
        }
    }
    transitions
}

fn setup_supply_step(
    pattern_index: &PatternPiecePositionIndex,
    queue_position: usize,
    hold_enabled: bool,
    hold_code: u8,
    branch_kind: SupplyBranchKind,
    current_piece: u8,
    next_piece: Option<u8>,
) -> Option<clearra_supply::SupplyExecutionStep> {
    let cursor = u16::try_from(queue_position).ok()?;
    let hold_piece = match hold_code {
        0 => None,
        1..=7 => Some(PieceKind::STANDARD_TETROMINOES[usize::from(hold_code - 1)]),
        _ => return None,
    };
    let identity = ((pattern_index.sequence_len() as u64) << 32)
        ^ pattern_index.global_pattern_count() as u64
        ^ 0x5355_5050_4c59;
    let state = SupplyExecutionState::with_contract(
        PieceSourceId::new(identity),
        PieceSourceKind::MaterializedPatternUniverse,
        cursor,
        hold_piece,
        if hold_enabled {
            HoldPolicy::Allowed
        } else {
            HoldPolicy::Forbidden
        },
        0,
        0,
        SupplyObservationIdentity::full_queue_oracle(),
        SupplyProvenanceId(identity),
    );
    let current_piece =
        *PieceKind::STANDARD_TETROMINOES.get(usize::from(current_piece.checked_sub(1)?))?;
    let next_piece = match next_piece {
        Some(piece) => {
            Some(*PieceKind::STANDARD_TETROMINOES.get(usize::from(piece.checked_sub(1)?))?)
        }
        None => None,
    };
    SupplyExecutionAutomaton::sequence()
        .transition(state, branch_kind, current_piece, next_piece)
        .ok()
}

fn projected_extra_draw(extra_draw: u8, queue_advances: u8) -> Option<u8> {
    extra_draw.checked_add(queue_advances.checked_sub(1)?)
}

pub(super) fn compile_setup_pattern_index(
    condition: &SetupSearchCondition,
) -> Result<PatternPiecePositionIndex, WasmExactSearchError> {
    let mut session = SetupPatternIndexCompileSession::new(condition)?;
    loop {
        match session.advance(8_192, &ExecutionControl::default())? {
            SetupPatternIndexCompileAdvance::Pending => {}
            SetupPatternIndexCompileAdvance::Complete(index) => return Ok(index),
            SetupPatternIndexCompileAdvance::Cancelled => {
                return Err(WasmExactSearchError::Cancelled)
            }
        }
    }
}

pub(super) enum SetupPatternIndexCompileAdvance {
    Pending,
    Complete(PatternPiecePositionIndex),
    Cancelled,
}

enum SetupPatternIndexCompileStage {
    Full(PatternPiecePositionIndexCompileSession),
    Filter {
        index: PatternPiecePositionIndex,
        compatible_words: Vec<u64>,
        next_word: usize,
        compatible_count: usize,
        qb_compatible_count: usize,
    },
    CollectIds {
        index: PatternPiecePositionIndex,
        compatible_words: Vec<u64>,
        next_word: usize,
        compatible_pattern_ids: Vec<u32>,
    },
    Subset(PatternPiecePositionIndexCompileSession),
    Finished,
}

pub(super) struct SetupPatternIndexCompileSession {
    universe: MaterializedPatternUniverse,
    terminal_supply_target: Option<SetupTerminalSupplyTarget>,
    queue_based_expression: Option<QueuePatternExpression>,
    queue_based_start: usize,
    expected_qb_pattern_count: usize,
    max_patterns: usize,
    hold_enabled: bool,
    initial_cursor: u16,
    sequence: Vec<PieceKind>,
    stage: SetupPatternIndexCompileStage,
}

impl SetupPatternIndexCompileSession {
    pub(super) fn new(condition: &SetupSearchCondition) -> Result<Self, WasmExactSearchError> {
        let problem = condition.problem();
        let universe = problem
            .piece_source()
            .materialized_universe()
            .cloned()
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_pattern_universe_not_materialized",
            ))?;
        let compiler =
            PatternPiecePositionIndexCompileSession::new(universe.clone()).map_err(|_| {
                WasmExactSearchError::InvalidProblem("setup_pattern_index_compile_failed")
            })?;
        Ok(Self {
            universe,
            terminal_supply_target: condition.terminal_supply_target(),
            queue_based_expression: condition.queue_based_expression().cloned(),
            queue_based_start: condition.queue_based_start(),
            expected_qb_pattern_count: condition.probability_pattern_count(),
            max_patterns: condition.max_patterns(),
            hold_enabled: problem.supply().hold_enabled(),
            initial_cursor: problem.initial_hold().cursor(),
            sequence: Vec::new(),
            stage: SetupPatternIndexCompileStage::Full(compiler),
        })
    }

    pub(super) fn progress(&self) -> (usize, usize, usize, usize) {
        match &self.stage {
            SetupPatternIndexCompileStage::Full(session) => {
                (0, 4, session.completed_patterns(), session.pattern_count())
            }
            SetupPatternIndexCompileStage::Filter {
                index, next_word, ..
            } => (1, 4, *next_word, index.word_count()),
            SetupPatternIndexCompileStage::CollectIds {
                index, next_word, ..
            } => (2, 4, *next_word, index.word_count()),
            SetupPatternIndexCompileStage::Subset(session) => {
                (3, 4, session.completed_patterns(), session.pattern_count())
            }
            SetupPatternIndexCompileStage::Finished => (4, 4, 0, 0),
        }
    }

    pub(super) fn advance(
        &mut self,
        work_budget: usize,
        control: &ExecutionControl,
    ) -> Result<SetupPatternIndexCompileAdvance, WasmExactSearchError> {
        if control.is_cancelled() {
            self.stage = SetupPatternIndexCompileStage::Finished;
            return Ok(SetupPatternIndexCompileAdvance::Cancelled);
        }
        let budget = work_budget.max(1);
        let stage = std::mem::replace(&mut self.stage, SetupPatternIndexCompileStage::Finished);
        match stage {
            SetupPatternIndexCompileStage::Full(mut compiler) => {
                match compiler.advance(budget).map_err(|_| {
                    WasmExactSearchError::InvalidProblem("setup_pattern_index_compile_failed")
                })? {
                    PatternPiecePositionIndexCompileAdvance::Pending => {
                        self.stage = SetupPatternIndexCompileStage::Full(compiler);
                        Ok(SetupPatternIndexCompileAdvance::Pending)
                    }
                    PatternPiecePositionIndexCompileAdvance::Complete(index) => {
                        if self.terminal_supply_target.is_none()
                            && self.queue_based_expression.is_none()
                        {
                            return Ok(SetupPatternIndexCompileAdvance::Complete(index));
                        }
                        let mut compatible_words = Vec::new();
                        compatible_words
                            .try_reserve_exact(index.word_count())
                            .map_err(|_| {
                                WasmExactSearchError::InvalidProblem(
                                    "setup_terminal_supply_pattern_filter_storage_unavailable",
                                )
                            })?;
                        compatible_words.resize(index.word_count(), 0);
                        self.stage = SetupPatternIndexCompileStage::Filter {
                            index,
                            compatible_words,
                            next_word: 0,
                            compatible_count: 0,
                            qb_compatible_count: 0,
                        };
                        Ok(SetupPatternIndexCompileAdvance::Pending)
                    }
                }
            }
            SetupPatternIndexCompileStage::Filter {
                index,
                mut compatible_words,
                mut next_word,
                mut compatible_count,
                mut qb_compatible_count,
            } => {
                let end = next_word.saturating_add(budget).min(index.word_count());
                while next_word < end {
                    let active = index.active_word(next_word);
                    let qb_compatible = if let Some(expression) = &self.queue_based_expression {
                        queue_based_condition_word(
                            &self.universe,
                            &index,
                            expression,
                            self.queue_based_start,
                            next_word,
                            active,
                            &mut self.sequence,
                        )?
                    } else {
                        active
                    };
                    qb_compatible_count =
                        qb_compatible_count.saturating_add(qb_compatible.count_ones() as usize);
                    let mut compatible = if let Some(target) = self.terminal_supply_target {
                        let mut terminal_compatible = 0_u64;
                        if self.hold_enabled {
                            for extra_draw in 0..EXTRA_DRAW_STATE_COUNT as u8 {
                                for hold_code in 0..HOLD_STATE_COUNT as u8 {
                                    terminal_compatible |= terminal_supply_target_word(
                                        &index,
                                        target,
                                        self.initial_cursor,
                                        10,
                                        extra_draw,
                                        hold_code,
                                        next_word,
                                        qb_compatible,
                                    );
                                }
                            }
                        } else {
                            terminal_compatible = terminal_supply_target_word(
                                &index,
                                target,
                                self.initial_cursor,
                                10,
                                0,
                                0,
                                next_word,
                                qb_compatible,
                            );
                        }
                        terminal_compatible
                    } else {
                        qb_compatible
                    };
                    compatible &= qb_compatible;
                    compatible_count =
                        compatible_count.saturating_add(compatible.count_ones() as usize);
                    if self.max_patterns != 0 && compatible_count > self.max_patterns {
                        return Err(WasmExactSearchError::InvalidProblem(
                            "setup_terminal_supply_compatible_pattern_limit_exceeded",
                        ));
                    }
                    compatible_words[next_word] = compatible;
                    next_word += 1;
                }
                if next_word != index.word_count() {
                    self.stage = SetupPatternIndexCompileStage::Filter {
                        index,
                        compatible_words,
                        next_word,
                        compatible_count,
                        qb_compatible_count,
                    };
                    return Ok(SetupPatternIndexCompileAdvance::Pending);
                }
                if self.queue_based_expression.is_some()
                    && qb_compatible_count != self.expected_qb_pattern_count
                {
                    return Err(WasmExactSearchError::InvalidProblem(
                        "setup_qb_supply_pattern_incompatible",
                    ));
                }
                if compatible_count == index.local_pattern_count() {
                    return Ok(SetupPatternIndexCompileAdvance::Complete(index));
                }
                let mut compatible_pattern_ids = Vec::new();
                compatible_pattern_ids
                    .try_reserve_exact(compatible_count)
                    .map_err(|_| {
                        WasmExactSearchError::InvalidProblem(
                            "setup_terminal_supply_pattern_filter_storage_unavailable",
                        )
                    })?;
                self.stage = SetupPatternIndexCompileStage::CollectIds {
                    index,
                    compatible_words,
                    next_word: 0,
                    compatible_pattern_ids,
                };
                Ok(SetupPatternIndexCompileAdvance::Pending)
            }
            SetupPatternIndexCompileStage::CollectIds {
                index,
                compatible_words,
                mut next_word,
                mut compatible_pattern_ids,
            } => {
                let end = next_word.saturating_add(budget).min(index.word_count());
                while next_word < end {
                    let mut word = compatible_words[next_word] & index.active_word(next_word);
                    while word != 0 {
                        let bit = word.trailing_zeros() as usize;
                        word &= word - 1;
                        let local_pattern_id = next_word * u64::BITS as usize + bit;
                        let global_pattern_id = index
                            .global_pattern_index(local_pattern_id)
                            .ok_or(WasmExactSearchError::InvalidProblem(
                                "setup_terminal_supply_pattern_filter_expand_failed",
                            ))?;
                        compatible_pattern_ids.push(u32::try_from(global_pattern_id).map_err(
                            |_| {
                                WasmExactSearchError::InvalidProblem(
                                    "setup_terminal_supply_pattern_filter_expand_failed",
                                )
                            },
                        )?);
                    }
                    next_word += 1;
                }
                if next_word != index.word_count() {
                    self.stage = SetupPatternIndexCompileStage::CollectIds {
                        index,
                        compatible_words,
                        next_word,
                        compatible_pattern_ids,
                    };
                    return Ok(SetupPatternIndexCompileAdvance::Pending);
                }
                drop(index);
                drop(compatible_words);
                let compiler = PatternPiecePositionIndexCompileSession::new_for_pattern_ids(
                    self.universe.clone(),
                    compatible_pattern_ids,
                )
                .map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "setup_terminal_supply_pattern_subset_compile_failed",
                    )
                })?;
                self.stage = SetupPatternIndexCompileStage::Subset(compiler);
                Ok(SetupPatternIndexCompileAdvance::Pending)
            }
            SetupPatternIndexCompileStage::Subset(mut compiler) => {
                match compiler.advance(budget).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "setup_terminal_supply_pattern_subset_compile_failed",
                    )
                })? {
                    PatternPiecePositionIndexCompileAdvance::Pending => {
                        self.stage = SetupPatternIndexCompileStage::Subset(compiler);
                        Ok(SetupPatternIndexCompileAdvance::Pending)
                    }
                    PatternPiecePositionIndexCompileAdvance::Complete(index) => {
                        Ok(SetupPatternIndexCompileAdvance::Complete(index))
                    }
                }
            }
            SetupPatternIndexCompileStage::Finished => Err(WasmExactSearchError::InvalidProblem(
                "setup_pattern_index_compile_session_finished",
            )),
        }
    }
}

fn queue_based_condition_word(
    universe: &MaterializedPatternUniverse,
    index: &PatternPiecePositionIndex,
    expression: &QueuePatternExpression,
    start: usize,
    word_index: usize,
    active: u64,
    sequence: &mut Vec<PieceKind>,
) -> Result<u64, WasmExactSearchError> {
    let end = start.checked_add(expression.sequence_len()).ok_or(
        WasmExactSearchError::InvalidProblem("setup_qb_supply_window_overflow"),
    )?;
    if end > index.sequence_len() {
        return Err(WasmExactSearchError::InvalidProblem(
            "setup_qb_supply_window_out_of_range",
        ));
    }
    let mut remaining = active;
    let mut compatible = 0_u64;
    while remaining != 0 {
        let bit = remaining.trailing_zeros() as usize;
        remaining &= remaining - 1;
        let local_pattern = word_index * u64::BITS as usize + bit;
        let global_pattern = index.global_pattern_index(local_pattern).ok_or(
            WasmExactSearchError::InvalidProblem("setup_qb_supply_pattern_id_missing"),
        )?;
        universe.write_sequence_at(global_pattern, sequence);
        if expression.matches_sequence(&sequence[start..end]) {
            compatible |= 1_u64 << bit;
        }
    }
    Ok(compatible)
}

#[cfg(test)]
fn compile_setup_pattern_index_legacy(
    condition: &SetupSearchCondition,
) -> Result<PatternPiecePositionIndex, WasmExactSearchError> {
    let problem = condition.problem();
    let universe = problem.piece_source().materialized_universe().ok_or(
        WasmExactSearchError::InvalidProblem("setup_pattern_universe_not_materialized"),
    )?;
    let full_index = PatternPiecePositionIndex::compile(universe)
        .map_err(|_| WasmExactSearchError::InvalidProblem("setup_pattern_index_compile_failed"))?;
    let target = condition.terminal_supply_target();
    let queue_based_expression = condition.queue_based_expression();
    if target.is_none() && queue_based_expression.is_none() {
        return Ok(full_index);
    }

    let mut compatible_words = Vec::new();
    compatible_words
        .try_reserve_exact(full_index.word_count())
        .map_err(|_| {
            WasmExactSearchError::InvalidProblem(
                "setup_terminal_supply_pattern_filter_storage_unavailable",
            )
        })?;
    let hold_enabled = problem.supply().hold_enabled();
    let initial_cursor = problem.initial_hold().cursor();
    let mut compatible_count = 0_usize;
    let mut qb_compatible_count = 0_usize;
    let mut sequence = Vec::new();
    for word_index in 0..full_index.word_count() {
        let active = full_index.active_word(word_index);
        let qb_compatible = if let Some(expression) = queue_based_expression {
            queue_based_condition_word(
                universe,
                &full_index,
                expression,
                condition.queue_based_start(),
                word_index,
                active,
                &mut sequence,
            )?
        } else {
            active
        };
        qb_compatible_count =
            qb_compatible_count.saturating_add(qb_compatible.count_ones() as usize);
        let mut compatible = if let Some(target) = target {
            let mut terminal_compatible = 0_u64;
            if hold_enabled {
                for extra_draw in 0..EXTRA_DRAW_STATE_COUNT as u8 {
                    for hold_code in 0..HOLD_STATE_COUNT as u8 {
                        terminal_compatible |= terminal_supply_target_word(
                            &full_index,
                            target,
                            initial_cursor,
                            10,
                            extra_draw,
                            hold_code,
                            word_index,
                            qb_compatible,
                        );
                    }
                }
            } else {
                terminal_compatible = terminal_supply_target_word(
                    &full_index,
                    target,
                    initial_cursor,
                    10,
                    0,
                    0,
                    word_index,
                    qb_compatible,
                );
            }
            terminal_compatible
        } else {
            qb_compatible
        };
        compatible &= qb_compatible;
        compatible_count = compatible_count.saturating_add(compatible.count_ones() as usize);
        if condition.max_patterns() != 0 && compatible_count > condition.max_patterns() {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_terminal_supply_compatible_pattern_limit_exceeded",
            ));
        }
        compatible_words.push(compatible);
    }
    if queue_based_expression.is_some()
        && qb_compatible_count != condition.probability_pattern_count()
    {
        return Err(WasmExactSearchError::InvalidProblem(
            "setup_qb_supply_pattern_incompatible",
        ));
    }
    if compatible_count == full_index.local_pattern_count() {
        return Ok(full_index);
    }
    let compatible_patterns = full_index
        .expand_coverage_words(&compatible_words)
        .map_err(|_| {
            WasmExactSearchError::InvalidProblem(
                "setup_terminal_supply_pattern_filter_expand_failed",
            )
        })?;
    drop(full_index);
    PatternPiecePositionIndex::compile_subset_before(
        universe,
        &compatible_patterns,
        universe.pattern_count(),
    )
    .map_err(|_| {
        WasmExactSearchError::InvalidProblem("setup_terminal_supply_pattern_subset_compile_failed")
    })
}

// This bitset hot path stays scalar to avoid constructing a per-word request object.
#[allow(clippy::too_many_arguments)]
pub(super) fn terminal_supply_target_word(
    pattern_index: &PatternPiecePositionIndex,
    target: SetupTerminalSupplyTarget,
    initial_cursor: u16,
    depth: u8,
    extra_draw: u8,
    hold_code: u8,
    word_index: usize,
    active: u64,
) -> u64 {
    if active == 0 || hold_code >= HOLD_STATE_COUNT as u8 {
        return 0;
    }
    let mut queue_position =
        usize::from(initial_cursor) + usize::from(depth) + usize::from(extra_draw);
    let logical_hold = if hold_code == TERMINAL_USED_HELD_CODE {
        let Some(adjusted) = queue_position.checked_sub(1) else {
            return 0;
        };
        queue_position = adjusted;
        0
    } else {
        hold_code
    };
    let mut suffix_counts = target.counts();
    if logical_hold != 0 {
        let slot = usize::from(logical_hold - 1);
        let Some(count) = suffix_counts.get_mut(slot) else {
            return 0;
        };
        if *count == 0 {
            return 0;
        }
        *count -= 1;
    }

    let first_boundary = usize::from(target.first_bag_boundary());
    if queue_position < first_boundary {
        let suffix_len = first_boundary - queue_position;
        if suffix_counts
            .iter()
            .map(|count| usize::from(*count))
            .sum::<usize>()
            != suffix_len
            || suffix_counts.iter().any(|count| *count > 1)
        {
            return 0;
        }
        return unordered_positions_word(
            pattern_index,
            queue_position,
            first_boundary,
            suffix_counts,
            word_index,
            active,
        );
    }

    let consumed_in_bag = (queue_position - first_boundary) % 7;
    if consumed_in_bag == 0 {
        let expected = if logical_hold == 0 { 1 } else { 0 };
        return if suffix_counts.iter().all(|count| *count == expected) {
            active
        } else {
            0
        };
    }
    if suffix_counts.iter().any(|count| *count > 1)
        || suffix_counts
            .iter()
            .map(|count| usize::from(*count))
            .sum::<usize>()
            != 7 - consumed_in_bag
    {
        return 0;
    }
    let mut consumed_counts = [0_u8; 7];
    for (index, count) in suffix_counts.into_iter().enumerate() {
        consumed_counts[index] = 1 - count;
    }
    unordered_positions_word(
        pattern_index,
        queue_position - consumed_in_bag,
        queue_position,
        consumed_counts,
        word_index,
        active,
    )
}

fn unordered_positions_word(
    pattern_index: &PatternPiecePositionIndex,
    start: usize,
    end: usize,
    allowed_counts: [u8; 7],
    word_index: usize,
    mut active: u64,
) -> u64 {
    if allowed_counts
        .iter()
        .map(|count| usize::from(*count))
        .sum::<usize>()
        != end - start
        || allowed_counts.iter().any(|count| *count > 1)
    {
        return 0;
    }
    for position in start..end {
        let mut allowed = 0_u64;
        for (piece_index, count) in allowed_counts.iter().copied().enumerate() {
            if count != 0 {
                allowed |= pattern_index.piece_word(position, piece_index as u8 + 1, word_index);
            }
        }
        active &= allowed;
        if active == 0 {
            break;
        }
    }
    active
}

// Compiled prefix state is a one-shot transfer into the search session.
#[allow(clippy::large_enum_variant)]
pub(super) enum SetupAdmissiblePrefixCompileAdvance {
    Pending,
    Complete {
        prefixes: Vec<u32>,
        word_counts: Vec<usize>,
        pattern_indices: Vec<Arc<PatternPiecePositionIndex>>,
    },
    Cancelled,
}

// Prefix compilation owns one stage in place and transitions it exactly once.
#[allow(clippy::large_enum_variant)]
enum SetupAdmissiblePrefixCompileStage {
    PatternIndex(SetupPatternIndexCompileSession),
    Prefixes(SetupConditionPrefixSession),
    Finished,
}

pub(super) struct SetupAdmissiblePrefixCompileSession {
    conditions: Vec<SetupSearchCondition>,
    condition_index: usize,
    prefixes: Vec<u32>,
    word_counts: Vec<usize>,
    pattern_indices: Vec<Arc<PatternPiecePositionIndex>>,
    retain_pattern_indices: bool,
    stage: SetupAdmissiblePrefixCompileStage,
}

impl SetupAdmissiblePrefixCompileSession {
    #[cfg(test)]
    pub(super) fn new(conditions: &[SetupSearchCondition]) -> Result<Self, WasmExactSearchError> {
        Self::new_with_retained_indices(conditions, true)
    }

    pub(super) fn new_with_retained_indices(
        conditions: &[SetupSearchCondition],
        retain_pattern_indices: bool,
    ) -> Result<Self, WasmExactSearchError> {
        let mut word_counts = Vec::new();
        word_counts
            .try_reserve_exact(conditions.len())
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem("setup_pattern_word_count_storage_unavailable")
            })?;
        let stage = match conditions.first() {
            Some(condition) => SetupAdmissiblePrefixCompileStage::PatternIndex(
                SetupPatternIndexCompileSession::new(condition)?,
            ),
            None => SetupAdmissiblePrefixCompileStage::Finished,
        };
        Ok(Self {
            conditions: conditions.to_vec(),
            condition_index: 0,
            prefixes: vec![0],
            word_counts,
            pattern_indices: Vec::new(),
            retain_pattern_indices,
            stage,
        })
    }

    pub(super) fn progress(&self) -> (usize, usize, usize, usize) {
        const STAGES_PER_CONDITION: usize = 5;
        let layer_count = self
            .conditions
            .len()
            .saturating_mul(STAGES_PER_CONDITION)
            .max(1);
        match &self.stage {
            SetupAdmissiblePrefixCompileStage::PatternIndex(session) => {
                let (stage, _, done, total) = session.progress();
                (
                    self.condition_index
                        .saturating_mul(STAGES_PER_CONDITION)
                        .saturating_add(stage.min(STAGES_PER_CONDITION - 1)),
                    layer_count,
                    done,
                    total,
                )
            }
            SetupAdmissiblePrefixCompileStage::Prefixes(session) => {
                let (done, total) = session.progress();
                (
                    self.condition_index
                        .saturating_mul(STAGES_PER_CONDITION)
                        .saturating_add(STAGES_PER_CONDITION - 1),
                    layer_count,
                    done,
                    total,
                )
            }
            SetupAdmissiblePrefixCompileStage::Finished => (layer_count, layer_count, 0, 0),
        }
    }

    pub(super) fn advance(
        &mut self,
        work_budget: usize,
        control: &ExecutionControl,
    ) -> Result<SetupAdmissiblePrefixCompileAdvance, WasmExactSearchError> {
        if control.is_cancelled() {
            self.stage = SetupAdmissiblePrefixCompileStage::Finished;
            return Ok(SetupAdmissiblePrefixCompileAdvance::Cancelled);
        }
        if self.conditions.is_empty() {
            self.stage = SetupAdmissiblePrefixCompileStage::Finished;
            return Ok(SetupAdmissiblePrefixCompileAdvance::Complete {
                prefixes: std::mem::take(&mut self.prefixes),
                word_counts: std::mem::take(&mut self.word_counts),
                pattern_indices: std::mem::take(&mut self.pattern_indices),
            });
        }
        let stage = std::mem::replace(&mut self.stage, SetupAdmissiblePrefixCompileStage::Finished);
        match stage {
            SetupAdmissiblePrefixCompileStage::PatternIndex(mut session) => {
                match session.advance(work_budget, control)? {
                    SetupPatternIndexCompileAdvance::Pending => {
                        self.stage = SetupAdmissiblePrefixCompileStage::PatternIndex(session);
                        Ok(SetupAdmissiblePrefixCompileAdvance::Pending)
                    }
                    SetupPatternIndexCompileAdvance::Cancelled => {
                        Ok(SetupAdmissiblePrefixCompileAdvance::Cancelled)
                    }
                    SetupPatternIndexCompileAdvance::Complete(pattern_index) => {
                        let condition = self.conditions.get(self.condition_index).ok_or(
                            WasmExactSearchError::InvalidProblem(
                                "setup_prefix_condition_index_out_of_range",
                            ),
                        )?;
                        self.stage = SetupAdmissiblePrefixCompileStage::Prefixes(
                            SetupConditionPrefixSession::new(
                                condition,
                                pattern_index,
                                std::mem::take(&mut self.prefixes),
                            )?,
                        );
                        Ok(SetupAdmissiblePrefixCompileAdvance::Pending)
                    }
                }
            }
            SetupAdmissiblePrefixCompileStage::Prefixes(mut session) => {
                match session.advance(work_budget, control)? {
                    SetupConditionPrefixAdvance::Pending => {
                        self.stage = SetupAdmissiblePrefixCompileStage::Prefixes(session);
                        Ok(SetupAdmissiblePrefixCompileAdvance::Pending)
                    }
                    SetupConditionPrefixAdvance::Cancelled => {
                        Ok(SetupAdmissiblePrefixCompileAdvance::Cancelled)
                    }
                    SetupConditionPrefixAdvance::Complete {
                        prefixes,
                        word_count,
                    } => {
                        if self.retain_pattern_indices {
                            self.pattern_indices
                                .push(Arc::new(session.into_pattern_index()));
                        }
                        self.prefixes = prefixes;
                        self.word_counts.push(word_count);
                        self.condition_index += 1;
                        if let Some(condition) = self.conditions.get(self.condition_index) {
                            self.stage = SetupAdmissiblePrefixCompileStage::PatternIndex(
                                SetupPatternIndexCompileSession::new(condition)?,
                            );
                            Ok(SetupAdmissiblePrefixCompileAdvance::Pending)
                        } else {
                            Ok(SetupAdmissiblePrefixCompileAdvance::Complete {
                                prefixes: std::mem::take(&mut self.prefixes),
                                word_counts: std::mem::take(&mut self.word_counts),
                                pattern_indices: std::mem::take(&mut self.pattern_indices),
                            })
                        }
                    }
                }
            }
            SetupAdmissiblePrefixCompileStage::Finished => {
                Err(WasmExactSearchError::InvalidProblem(
                    "setup_prefix_compile_session_already_finished",
                ))
            }
        }
    }
}

enum SetupConditionPrefixAdvance {
    Pending,
    Complete {
        prefixes: Vec<u32>,
        word_count: usize,
    },
    Cancelled,
}

// Setup geometry needs counts, not a particular lock order. Split a word
// by the inventory drawn so far. Only the choice of a spare piece is left.
struct SetupConditionPrefixSession {
    pattern_index: PatternPiecePositionIndex,
    terminal_supply_target: Option<SetupTerminalSupplyTarget>,
    hold_enabled: bool,
    projects_unplaced_lookahead: bool,
    projects_standard_bag_lookahead: bool,
    initial_cursor: u16,
    initial_hold_code: u8,
    prefixes: ExactHashSet<u32>,
    word_index: usize,
    drawn: u8,
    groups: Vec<(u32, u64)>,
    next: ExactHashMap<u32, u64>,
    next_group: usize,
    pieces: [u64; 7],
}

impl SetupConditionPrefixSession {
    const LOCKS: u8 = 10;
    fn new(
        condition: &SetupSearchCondition,
        pattern_index: PatternPiecePositionIndex,
        prefixes: Vec<u32>,
    ) -> Result<Self, WasmExactSearchError> {
        let problem = condition.problem();
        let mut unique = ExactHashSet::default();
        unique
            .try_reserve(prefixes.len())
            .map_err(|_| Self::storage_error())?;
        unique.extend(prefixes);
        let mut session = Self {
            pattern_index,
            terminal_supply_target: condition.terminal_supply_target(),
            hold_enabled: problem.supply().hold_enabled(),
            projects_unplaced_lookahead: problem.supply().projects_unplaced_lookahead(),
            projects_standard_bag_lookahead: problem.supply().projects_standard_bag_lookahead(),
            initial_cursor: problem.initial_hold().cursor(),
            initial_hold_code: condition
                .initial_hold()
                .map_or(0, |piece| piece_index(piece) as u8 + 1),
            prefixes: unique,
            word_index: 0,
            drawn: 0,
            groups: Vec::new(),
            next: ExactHashMap::default(),
            next_group: 0,
            pieces: [0; 7],
        };
        session.start_word()?;
        Ok(session)
    }
    fn storage_error() -> WasmExactSearchError {
        WasmExactSearchError::InvalidProblem("setup_supply_prefix_storage_unavailable")
    }
    fn start_word(&mut self) -> Result<(), WasmExactSearchError> {
        self.drawn = 0;
        self.next_group = 0;
        self.groups.clear();
        if self.word_index < self.pattern_index.word_count() {
            self.groups
                .try_reserve(1)
                .map_err(|_| Self::storage_error())?;
            self.groups
                .push((0, self.pattern_index.active_word(self.word_index)));
        }
        Ok(())
    }
    fn draw_limit(&self) -> u8 {
        Self::LOCKS + u8::from(self.hold_enabled && self.initial_hold_code == 0)
    }
    fn progress(&self) -> (usize, usize) {
        let limit = usize::from(self.draw_limit());
        (
            self.word_index
                .saturating_mul(limit)
                .saturating_add(usize::from(self.drawn)),
            self.pattern_index.word_count().saturating_mul(limit),
        )
    }
    fn into_pattern_index(self) -> PatternPiecePositionIndex {
        self.pattern_index
    }
    fn emit(
        &mut self,
        counts: u32,
        depth: u8,
        extra: u8,
        held: u8,
        active: u64,
    ) -> Result<(), WasmExactSearchError> {
        if depth == Self::LOCKS {
            if let Some(target) = self.terminal_supply_target {
                if terminal_supply_target_word(
                    &self.pattern_index,
                    target,
                    self.initial_cursor,
                    depth,
                    extra,
                    held,
                    self.word_index,
                    active,
                ) == 0
                {
                    return Ok(());
                }
            }
        }
        self.prefixes
            .try_reserve(1)
            .map_err(|_| Self::storage_error())?;
        self.prefixes.insert(counts);
        Ok(())
    }
    fn project(&mut self, draws: u32, active: u64) -> Result<(), WasmExactSearchError> {
        let n = self.drawn;
        let empty = self.initial_hold_code == 0;
        if empty && n <= Self::LOCKS {
            self.emit(draws, n, 0, 0, active)?;
        }
        if !self.hold_enabled {
            return Ok(());
        }
        let extra = u8::from(empty);
        let depth = n - extra;
        if depth == 0 {
            return Ok(());
        }
        // At most eleven pieces per inventory, so four-bit counters cannot carry.
        let inventory = if empty {
            draws
        } else {
            draws + (1u32 << (4 * (self.initial_hold_code - 1)))
        };
        // Keep any earlier draw by storing it and using current thereafter.
        // The last draw can be kept by swapping on the last lock. With
        // empty hold and just one lock, omitting draw two yields exactly
        // the no-store prefix already emitted above, with no terminal filter.
        for j in 0..7 {
            let unit = 1u32 << (4 * j);
            if inventory & (unit * 15) != 0 {
                self.emit(inventory - unit, depth, extra, j + 1, active)?;
            }
        }
        // A final release plays the whole inventory without drawing.
        if self.projects_unplaced_lookahead && depth + 1 == Self::LOCKS {
            let mask = terminal_release_pattern_word(
                &self.pattern_index,
                usize::from(self.initial_cursor) + usize::from(n),
                self.word_index,
                active,
                self.projects_standard_bag_lookahead,
            );
            if mask != 0 {
                self.emit(inventory, Self::LOCKS, extra, TERMINAL_USED_HELD_CODE, mask)?;
            }
        }
        Ok(())
    }
    fn advance(
        &mut self,
        work_budget: usize,
        control: &ExecutionControl,
    ) -> Result<SetupConditionPrefixAdvance, WasmExactSearchError> {
        for _ in 0..work_budget.max(1) {
            if control.is_cancelled() {
                return Ok(SetupConditionPrefixAdvance::Cancelled);
            }
            if self.word_index == self.pattern_index.word_count() {
                let mut prefixes = Vec::new();
                prefixes
                    .try_reserve_exact(self.prefixes.len())
                    .map_err(|_| Self::storage_error())?;
                prefixes.extend(self.prefixes.drain());
                prefixes.sort_unstable();
                return Ok(SetupConditionPrefixAdvance::Complete {
                    prefixes,
                    word_count: self.pattern_index.word_count(),
                });
            }
            if self.next_group == 0 {
                let pos = usize::from(self.initial_cursor) + usize::from(self.drawn);
                self.pieces = std::array::from_fn(|i| {
                    if pos >= usize::from(u16::MAX)
                        || (!self.hold_enabled && self.initial_hold_code != 0)
                    {
                        0
                    } else {
                        self.pattern_index
                            .piece_word_with_projected_standard_bag_lookahead(
                                pos,
                                i as u8 + 1,
                                self.word_index,
                                self.projects_standard_bag_lookahead,
                            )
                    }
                });
            }
            let (counts, active) = self.groups[self.next_group];
            for (j, &available) in self.pieces.iter().enumerate() {
                let mask = active & available;
                if mask != 0 {
                    self.next
                        .try_reserve(1)
                        .map_err(|_| Self::storage_error())?;
                    *self.next.entry(counts + (1 << (4 * j))).or_default() |= mask;
                }
            }
            self.next_group += 1;
            if self.next_group == self.groups.len() {
                self.drawn += 1;
                self.next_group = 0;
                self.groups.clear();
                self.groups
                    .try_reserve(self.next.len())
                    .map_err(|_| Self::storage_error())?;
                self.groups.extend(self.next.drain());
                for i in 0..self.groups.len() {
                    let (counts, mask) = self.groups[i];
                    self.project(counts, mask)?;
                }
                if self.drawn == self.draw_limit() || self.groups.is_empty() {
                    self.word_index += 1;
                    self.start_word()?;
                }
            }
        }
        Ok(SetupConditionPrefixAdvance::Pending)
    }
}

#[cfg(test)]
pub(super) fn compile_setup_admissible_prefixes(
    conditions: &[SetupSearchCondition],
) -> Result<Vec<u32>, WasmExactSearchError> {
    compile_setup_admissible_prefixes_with_word_counts(conditions).map(|(prefixes, _)| prefixes)
}

#[cfg(test)]
pub(super) fn compile_setup_admissible_prefixes_with_word_counts(
    conditions: &[SetupSearchCondition],
) -> Result<(Vec<u32>, Vec<usize>), WasmExactSearchError> {
    let mut session = SetupAdmissiblePrefixCompileSession::new(conditions)?;
    loop {
        match session.advance(8_192, &ExecutionControl::default())? {
            SetupAdmissiblePrefixCompileAdvance::Pending => {}
            SetupAdmissiblePrefixCompileAdvance::Complete {
                prefixes,
                word_counts,
                pattern_indices: _,
            } => return Ok((prefixes, word_counts)),
            SetupAdmissiblePrefixCompileAdvance::Cancelled => {
                return Err(WasmExactSearchError::Cancelled)
            }
        }
    }
}

#[cfg(test)]
fn compile_setup_admissible_prefixes_with_word_counts_legacy(
    conditions: &[SetupSearchCondition],
) -> Result<(Vec<u32>, Vec<usize>), WasmExactSearchError> {
    let mut prefixes = vec![0_u32];
    let mut word_counts = Vec::new();
    word_counts
        .try_reserve_exact(conditions.len())
        .map_err(|_| {
            WasmExactSearchError::InvalidProblem("setup_pattern_word_count_storage_unavailable")
        })?;
    for condition in conditions {
        let problem = condition.problem();
        let pattern_index = compile_setup_pattern_index(condition)?;
        word_counts.push(pattern_index.word_count());
        let hold_enabled = problem.supply().hold_enabled();
        let projects_unplaced_lookahead = problem.supply().projects_unplaced_lookahead();
        let projects_standard_bag_lookahead = problem.supply().projects_standard_bag_lookahead();
        let initial_cursor = problem.initial_hold().cursor();
        let initial_hold_code = condition
            .initial_hold()
            .map_or(0, |piece| piece_index(piece) as u8 + 1);
        let mut current = ExactHashMap::<SetupSupplyPrefixState, u64>::default();
        let mut next = ExactHashMap::<SetupSupplyPrefixState, u64>::default();
        for word_index in 0..pattern_index.word_count() {
            current.clear();
            current.insert(
                SetupSupplyPrefixState {
                    packed_counts: 0,
                    hold_code: initial_hold_code,
                    extra_draw: 0,
                },
                pattern_index.active_word(word_index),
            );
            for depth in 0..10_u8 {
                next.clear();
                for (state, active) in current.iter().map(|(state, mask)| (*state, *mask)) {
                    for desired_piece in 1..=7_u8 {
                        let Some(packed_counts) =
                            add_packed_piece(state.packed_counts, usize::from(desired_piece - 1))
                        else {
                            return Err(WasmExactSearchError::InvalidProblem(
                                "setup_supply_prefix_piece_count_overflow",
                            ));
                        };
                        let transitions = setup_supply_transitions(
                            &pattern_index,
                            initial_cursor,
                            hold_enabled,
                            projects_unplaced_lookahead,
                            projects_standard_bag_lookahead,
                            depth,
                            desired_piece,
                            state.extra_draw,
                            state.hold_code,
                            active,
                            word_index,
                            depth + 1 == 10,
                        );
                        next.try_reserve(usize::from(transitions.len))
                            .map_err(|_| {
                                WasmExactSearchError::InvalidProblem(
                                    "setup_supply_prefix_storage_unavailable",
                                )
                            })?;
                        for transition in transitions.iter() {
                            let target = SetupSupplyPrefixState {
                                packed_counts,
                                hold_code: transition.hold_code,
                                extra_draw: transition.extra_draw,
                            };
                            *next.entry(target).or_default() |= transition.mask;
                        }
                    }
                }
                if depth + 1 == 10 {
                    if let Some(target) = condition.terminal_supply_target() {
                        prefixes.extend(next.iter().filter_map(|(state, active)| {
                            (terminal_supply_target_word(
                                &pattern_index,
                                target,
                                initial_cursor,
                                10,
                                state.extra_draw,
                                state.hold_code,
                                word_index,
                                *active,
                            ) != 0)
                                .then_some(state.packed_counts)
                        }));
                    } else {
                        prefixes.extend(next.keys().map(|state| state.packed_counts));
                    }
                } else {
                    prefixes.extend(next.keys().map(|state| state.packed_counts));
                }
                std::mem::swap(&mut current, &mut next);
                if current.is_empty() {
                    break;
                }
            }
        }
    }
    prefixes.sort_unstable();
    prefixes.dedup();
    Ok((prefixes, word_counts))
}

struct SetupCoverageSession {
    condition: SetupSearchCondition,
    condition_id: String,
    initial_hold: Option<PieceKind>,
    pattern_expression: String,
    graph: Arc<PartialBuildGraph>,
    coverage_graph: Arc<SetupCoverageGraph>,
    pattern_index: Arc<PatternPiecePositionIndex>,
    hold_enabled: bool,
    projects_unplaced_lookahead: bool,
    projects_standard_bag_lookahead: bool,
    initial_cursor: u16,
    terminal_supply_target: Option<SetupTerminalSupplyTarget>,
    state_layout: SetupSupplyStateLayout,
    next_word: usize,
    alpha: Vec<[u64; COVERAGE_WORD_LANES]>,
    beta: Vec<[u64; COVERAGE_WORD_LANES]>,
    depth_states: Vec<Vec<usize>>,
    touched_alpha: Vec<usize>,
    touched_beta: Vec<usize>,
    shape_build_words: Vec<[u64; COVERAGE_WORD_LANES]>,
    shape_joint_words: Vec<[u64; COVERAGE_WORD_LANES]>,
    touched_shapes: Vec<usize>,
    shape_touched: Vec<bool>,
    accumulators: Vec<ShapeCoverageAccumulator>,
    candidate_priority: SetupCandidatePriority,
    length_preference: SetupLengthPreference,
    max_setup_pieces: u8,
    path_target_shape_index: Option<usize>,
    solution_paths: Option<Vec<SetupSolutionPath>>,
    observation_evaluator: Option<QueueObservationPolicyEvaluator>,
    #[cfg(not(target_family = "wasm"))]
    observation_worker_count: usize,
    observation_workers_used: usize,
}

impl SetupCoverageSession {
    // Constructor inputs expose all graph ownership and observation-policy boundaries.
    #[allow(clippy::too_many_arguments)]
    fn new(
        condition: &SetupSearchCondition,
        pattern_index: Arc<PatternPiecePositionIndex>,
        graph: Arc<PartialBuildGraph>,
        coverage_graph: Arc<SetupCoverageGraph>,
        candidate_priority: SetupCandidatePriority,
        length_preference: SetupLengthPreference,
        max_setup_pieces: u8,
        queue_observation_policy: clearra_supply::QueueObservationPolicy,
        path_detail: Option<&clearra_problem::SetupPathDetail>,
        _observation_worker_count: usize,
        control: &ExecutionControl,
    ) -> Result<Self, WasmExactSearchError> {
        let problem = condition.problem();
        let state_layout = SetupSupplyStateLayout::for_condition(condition);
        let state_capacity = state_layout
            .state_capacity(coverage_graph.nodes.len())
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_coverage_state_capacity_overflow",
            ))?;
        let shape_count = graph.shapes.len();
        let path_target_shape_index =
            path_detail
                .map(|detail| {
                    graph.shape_index_for_detail(detail).ok_or(
                        WasmExactSearchError::InvalidProblem("setup_path_detail_shape_not_found"),
                    )
                })
                .transpose()?;
        let solution_paths = if let Some(detail) = path_detail {
            Some(enumerate_setup_completion_paths(&graph, detail, control)?)
        } else {
            None
        };
        let observation_evaluator = queue_observation_policy
            .requires_observation_policy()
            .then(|| {
                setup_observation_evaluator(condition, &pattern_index, queue_observation_policy)
            })
            .transpose()?;
        Ok(Self {
            condition: condition.clone(),
            condition_id: condition.condition_id().to_owned(),
            initial_hold: condition.initial_hold(),
            pattern_expression: condition.pattern_expression().to_owned(),
            graph,
            coverage_graph,
            pattern_index,
            hold_enabled: problem.supply().hold_enabled(),
            projects_unplaced_lookahead: problem.supply().projects_unplaced_lookahead(),
            projects_standard_bag_lookahead: problem.supply().projects_standard_bag_lookahead(),
            initial_cursor: problem.initial_hold().cursor(),
            terminal_supply_target: condition.terminal_supply_target(),
            state_layout,
            next_word: 0,
            alpha: vec![EMPTY_COVERAGE_WORDS; state_capacity],
            beta: vec![EMPTY_COVERAGE_WORDS; state_capacity],
            depth_states: (0..=10).map(|_| Vec::new()).collect(),
            touched_alpha: Vec::new(),
            touched_beta: Vec::new(),
            shape_build_words: vec![EMPTY_COVERAGE_WORDS; shape_count],
            shape_joint_words: vec![EMPTY_COVERAGE_WORDS; shape_count],
            touched_shapes: Vec::new(),
            shape_touched: vec![false; shape_count],
            accumulators: (0..shape_count)
                .map(|_| ShapeCoverageAccumulator::default())
                .collect(),
            candidate_priority,
            length_preference,
            max_setup_pieces,
            path_target_shape_index,
            solution_paths,
            observation_evaluator,
            #[cfg(not(target_family = "wasm"))]
            observation_worker_count: _observation_worker_count.max(1),
            observation_workers_used: 1,
        })
    }

    fn advance(
        &mut self,
        _work_budget: usize,
        control: &ExecutionControl,
    ) -> Result<SetupCoverageAdvance, WasmExactSearchError> {
        if control.is_cancelled() {
            return Ok(SetupCoverageAdvance::Cancelled);
        }
        if self.next_word == self.pattern_index.word_count() {
            return match self.finish(control) {
                Ok(result) => Ok(SetupCoverageAdvance::Complete(result)),
                Err(WasmExactSearchError::Cancelled) => Ok(SetupCoverageAdvance::Cancelled),
                Err(error) => Err(error),
            };
        }
        let lane_count =
            (self.pattern_index.word_count() - self.next_word).min(COVERAGE_WORD_LANES);
        match self.process_word_block(self.next_word, lane_count, control) {
            Ok(()) => {}
            Err(WasmExactSearchError::Cancelled) => {
                return Ok(SetupCoverageAdvance::Cancelled);
            }
            Err(error) => return Err(error),
        }
        self.next_word += lane_count;
        Ok(SetupCoverageAdvance::Pending)
    }

    fn process_word_block(
        &mut self,
        word_start: usize,
        lane_count: usize,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        let mut cancellation_work = 0_usize;
        for queue in &mut self.depth_states {
            queue.clear();
        }
        let hold_code = self
            .initial_hold
            .map_or(0, |piece| piece_index(piece) as u8 + 1);
        let mut root_bits = EMPTY_COVERAGE_WORDS;
        for (lane, bits) in root_bits.iter_mut().enumerate().take(lane_count) {
            *bits = self.pattern_index.active_word(word_start + lane);
        }
        let index = Arc::clone(&self.pattern_index);
        let mut transition_catalog = SetupSupplyTransitionCatalog::compile(
            &index,
            self.initial_cursor,
            self.hold_enabled,
            self.projects_unplaced_lookahead,
            self.projects_standard_bag_lookahead,
            word_start,
            root_bits,
            lane_count,
            hold_code,
        )?;
        self.activate_alpha(self.coverage_graph.root as usize, 0, hold_code, root_bits);

        for depth in 0..self.depth_states.len() {
            let mut cursor = 0;
            while cursor < self.depth_states[depth].len() {
                check_setup_coverage_cancel(control, &mut cancellation_work)?;
                let state_index = self.depth_states[depth][cursor];
                cursor += 1;
                let active = self.alpha[state_index];
                let (node_index, extra_draw, hold_code) = self.state_layout.decode(state_index);
                let node = self.coverage_graph.nodes[node_index];
                if node.accepting() {
                    continue;
                }
                let edge_start = node.edge_start as usize;
                let edge_end = edge_start + node.edge_count as usize;
                for edge_index in edge_start..edge_end {
                    check_setup_coverage_cancel(control, &mut cancellation_work)?;
                    let edge = self.coverage_graph.edges[edge_index];
                    let target_node = edge.child() as usize;
                    let terminal = self.coverage_graph.nodes[target_node].accepting();
                    for (lane, active_word) in active[..lane_count].iter().copied().enumerate() {
                        if active_word == 0 {
                            continue;
                        }
                        let transitions = transition_catalog.get(
                            node.depth,
                            edge.piece_code(),
                            extra_draw,
                            hold_code,
                            terminal,
                            lane,
                        );
                        for transition in transitions {
                            self.activate_alpha_lane(
                                self.state_layout.encode(
                                    target_node,
                                    transition.extra_draw,
                                    transition.hold_code,
                                ),
                                lane,
                                active_word & transition.mask,
                            );
                        }
                    }
                }
            }
        }

        for cursor in 0..self.touched_alpha.len() {
            let state_index = self.touched_alpha[cursor];
            let (node_index, extra_draw, hold_code) = self.state_layout.decode(state_index);
            if self.coverage_graph.nodes[node_index].accepting() {
                let mut terminal = self.alpha[state_index];
                if let Some(target) = self.terminal_supply_target {
                    for (lane, terminal_word) in terminal[..lane_count].iter_mut().enumerate() {
                        *terminal_word &= terminal_supply_target_word(
                            &self.pattern_index,
                            target,
                            self.initial_cursor,
                            self.coverage_graph.nodes[node_index].depth,
                            extra_draw,
                            hold_code,
                            word_start + lane,
                            *terminal_word,
                        );
                    }
                }
                self.activate_beta(state_index, terminal);
            }
        }
        for depth in (0..self.depth_states.len()).rev() {
            for cursor in 0..self.depth_states[depth].len() {
                check_setup_coverage_cancel(control, &mut cancellation_work)?;
                let state_index = self.depth_states[depth][cursor];
                let active = self.alpha[state_index];
                if let Some(successful) = transition_catalog.backward_words(
                    &self.coverage_graph,
                    self.state_layout,
                    state_index,
                    active,
                    |target, lane| self.beta[target][lane],
                    || check_setup_coverage_cancel(control, &mut cancellation_work),
                )? {
                    self.activate_beta(state_index, successful);
                }
            }
        }

        for cursor in 0..self.touched_alpha.len() {
            let state_index = self.touched_alpha[cursor];
            let (node_index, _, _) = self.state_layout.decode(state_index);
            let node = self.coverage_graph.nodes[node_index];
            if node.depth > self.max_setup_pieces {
                continue;
            }
            let Some(shape_index) = node.shape_index().map(|index| index as usize) else {
                continue;
            };
            // A detail request returns a single shape and never populates
            // the full-ranking cache. Keep all graph transitions for its
            // witnesses, but only accumulate that shape's output words.
            if self
                .path_target_shape_index
                .is_some_and(|target| target != shape_index)
            {
                continue;
            }
            if !self.shape_touched[shape_index] {
                self.shape_touched[shape_index] = true;
                self.touched_shapes.push(shape_index);
            }
            for (lane, root_bit) in root_bits[..lane_count].iter().copied().enumerate() {
                let joint = merge_exact_state_coverage(
                    &mut self.shape_build_words[shape_index][lane],
                    &mut self.shape_joint_words[shape_index][lane],
                    self.alpha[state_index][lane],
                    self.beta[state_index][lane],
                    root_bit,
                );
                let accumulator = &mut self.accumulators[shape_index];
                if joint != 0 && accumulator.witness.is_none() {
                    accumulator.witness = Some(SetupWitness {
                        word_index: word_start + lane,
                        pattern_bit: 1_u64 << joint.trailing_zeros(),
                    });
                }
                if joint != 0 {
                    include_setup_depth_range(
                        &mut accumulator.min_covered_locks,
                        &mut accumulator.max_covered_locks,
                        node.depth,
                    );
                }
            }
        }
        for shape_index in self.touched_shapes.drain(..) {
            let build = self.shape_build_words[shape_index];
            let joint = self.shape_joint_words[shape_index];
            let accumulator = &mut self.accumulators[shape_index];
            for lane in 0..lane_count {
                accumulator.build_covered_patterns += build[lane].count_ones() as usize;
                accumulator.joint_covered_patterns += joint[lane].count_ones() as usize;
            }
            self.shape_build_words[shape_index] = EMPTY_COVERAGE_WORDS;
            self.shape_joint_words[shape_index] = EMPTY_COVERAGE_WORDS;
            self.shape_touched[shape_index] = false;
        }

        for state in self.touched_alpha.drain(..) {
            self.alpha[state] = EMPTY_COVERAGE_WORDS;
        }
        for state in self.touched_beta.drain(..) {
            self.beta[state] = EMPTY_COVERAGE_WORDS;
        }
        Ok(())
    }

    fn activate_alpha(
        &mut self,
        node: usize,
        extra_draw: u8,
        hold_code: u8,
        mask: [u64; COVERAGE_WORD_LANES],
    ) {
        self.activate_alpha_index(self.state_layout.encode(node, extra_draw, hold_code), mask);
    }

    fn activate_alpha_index(&mut self, state: usize, mask: [u64; COVERAGE_WORD_LANES]) {
        if mask == EMPTY_COVERAGE_WORDS {
            return;
        }
        if self.alpha[state] == EMPTY_COVERAGE_WORDS {
            let (node, _, _) = self.state_layout.decode(state);
            self.depth_states[self.coverage_graph.nodes[node].depth as usize].push(state);
            self.touched_alpha.push(state);
        }
        for (alpha_word, mask_word) in self.alpha[state].iter_mut().zip(mask) {
            *alpha_word |= mask_word;
        }
    }

    fn activate_alpha_lane(&mut self, state: usize, lane: usize, mask: u64) {
        if mask == 0 {
            return;
        }
        if self.alpha[state] == EMPTY_COVERAGE_WORDS {
            let (node, _, _) = self.state_layout.decode(state);
            self.depth_states[self.coverage_graph.nodes[node].depth as usize].push(state);
            self.touched_alpha.push(state);
        }
        self.alpha[state][lane] |= mask;
    }

    fn activate_beta(&mut self, state: usize, mask: [u64; COVERAGE_WORD_LANES]) {
        if mask == EMPTY_COVERAGE_WORDS {
            return;
        }
        if self.beta[state] == EMPTY_COVERAGE_WORDS {
            self.touched_beta.push(state);
        }
        for (beta_word, mask_word) in self.beta[state].iter_mut().zip(mask) {
            *beta_word |= mask_word;
        }
    }

    fn apply_observation_policy(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        let Some(evaluator) = self.observation_evaluator.as_mut() else {
            return Ok(());
        };
        let shape_indexes: Vec<_> = self
            .accumulators
            .iter()
            .enumerate()
            .filter(|(_, coverage)| {
                coverage.joint_covered_patterns != 0
                    && coverage.min_covered_locks <= self.max_setup_pieces
            })
            .map(|(i, _)| i)
            .collect();
        if shape_indexes.is_empty() {
            return Ok(());
        }
        evaluator.prepare_trie(control)?;
        evaluator.set_terminal_supply_target(self.terminal_supply_target);
        let graph = self.coverage_graph.as_ref();
        let targets = ObservationTargets {
            graph,
            pattern_index: &self.pattern_index,
            joint_seen: &SetupJointSeenLanguageClasses::compile(graph, control)?,
            #[cfg(not(target_arch = "wasm32"))]
            diagnostics: std::env::var_os("CLEARRA_SETUP_POLICY_DIAGNOSTICS").is_some(),
            #[cfg(not(target_arch = "wasm32"))]
            count: shape_indexes.len(),
        };
        #[cfg(not(target_family = "wasm"))]
        if self.observation_worker_count > 1
            && shape_indexes.len() > 1
            && (!control.has_parallelism_binding() || control.parallelism() > 1)
        {
            let failed = Arc::new(AtomicBool::new(false));
            let (participating, completed) = run_setup_observation_worker_jobs(
                self.observation_worker_count,
                shape_indexes.len(),
                Arc::clone(&failed),
                control,
                #[cfg(test)]
                None,
                |_| {
                    let mut worker = evaluator.fork_empty()?;
                    worker.set_peer_abort(Arc::clone(&failed));
                    let domain = worker.begin_reusable_memo_domain();
                    Ok((worker, domain))
                },
                |_, (worker, domain), ordinal| {
                    targets.evaluate(worker, *domain, ordinal, shape_indexes[ordinal], control)
                },
            )?;
            self.observation_workers_used = participating;
            for (shape, result) in shape_indexes.into_iter().zip(completed) {
                self.accumulators[shape] = result;
            }
            return Ok(());
        }
        let domain = evaluator.begin_reusable_memo_domain();
        for (ordinal, shape) in shape_indexes.into_iter().enumerate() {
            self.accumulators[shape] =
                targets.evaluate(evaluator, domain, ordinal, shape, control)?;
        }
        Ok(())
    }

    fn finish(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<CompletedSetupCoverage, WasmExactSearchError> {
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let mut cancellation_work = 0_usize;
        self.apply_observation_policy(control)?;
        let mut shape_indexes = Vec::new();
        for shape_index in 0..self.graph.shapes.len() {
            check_setup_coverage_cancel(control, &mut cancellation_work)?;
            if self.accumulators[shape_index].joint_covered_patterns != 0 {
                shape_indexes.push(shape_index);
            }
        }
        if let Some(target_shape_index) = self.path_target_shape_index {
            shape_indexes.retain(|shape_index| *shape_index == target_shape_index);
        }
        if shape_indexes.iter().any(|shape_index| {
            let coverage = &self.accumulators[*shape_index];
            coverage.min_covered_locks == u8::MAX
                || coverage.min_covered_locks > coverage.max_covered_locks
        }) {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_covered_depth_range_missing",
            ));
        }
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        shape_indexes.sort_by(|left, right| {
            let left_shape = &self.graph.shapes[*left];
            let right_shape = &self.graph.shapes[*right];
            let left_coverage = &self.accumulators[*left];
            let right_coverage = &self.accumulators[*right];
            compare_setup_candidates(
                self.candidate_priority,
                self.length_preference,
                left_coverage.build_covered_patterns,
                left_coverage.joint_covered_patterns,
                left_coverage.min_covered_locks,
                left_coverage.max_covered_locks,
                left_shape.board,
                right_coverage.build_covered_patterns,
                right_coverage.joint_covered_patterns,
                right_coverage.min_covered_locks,
                right_coverage.max_covered_locks,
                right_shape.board,
            )
            .then_with(|| left.cmp(right))
        });
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        retain_best_setup_state_per_board(&mut shape_indexes, &self.graph.shapes)?;
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let candidate_count = shape_indexes.len();
        let mut candidate_boards = Vec::with_capacity(candidate_count);
        for shape_index in &shape_indexes {
            check_setup_coverage_cancel(control, &mut cancellation_work)?;
            candidate_boards.push(self.graph.shapes[*shape_index].board);
        }
        candidate_boards.sort_unstable();
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let representative_paths = self.representative_paths(&shape_indexes, control)?;
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let mut all_solution_paths = self
            .solution_paths
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|path| path.into_core_path())
            .collect::<Vec<_>>();
        let detail_requested = self.path_target_shape_index.is_some();
        let mut candidates = Vec::with_capacity(candidate_count);
        for (shape_index, representative_path) in
            shape_indexes.into_iter().zip(representative_paths)
        {
            check_setup_coverage_cancel(control, &mut cancellation_work)?;
            let shape = &self.graph.shapes[shape_index];
            let coverage = &self.accumulators[shape_index];
            let build = coverage.build_covered_patterns;
            let joint = coverage.joint_covered_patterns;
            let denominator = self.condition.probability_pattern_count();
            let setup_id = self.graph.setup_id_for_shape(shape_index).ok_or(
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
            candidates.push(if detail_requested {
                candidate.with_solution_paths(std::mem::take(&mut all_solution_paths))
            } else {
                candidate
            });
        }
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        Ok(CompletedSetupCoverage {
            report: SetupHoldConditionReport::new(
                self.condition_id.clone(),
                self.initial_hold,
                self.pattern_expression.clone(),
                self.condition.probability_pattern_count(),
                candidate_count,
                false,
                true,
                candidates,
            ),
            candidate_boards,
            observation_workers_used: self.observation_workers_used,
        })
    }

    fn representative_paths(
        &self,
        shape_indexes: &[usize],
        control: &ExecutionControl,
    ) -> Result<Vec<Vec<crate::CorePathStep>>, WasmExactSearchError> {
        let resolver = SetupRepresentativeResolver::new(
            &self.condition,
            Some(&self.pattern_index),
            &self.graph,
            &self.coverage_graph,
            self.candidate_priority,
            self.length_preference,
            self.max_setup_pieces,
        )?;
        let targets = shape_indexes
            .iter()
            .copied()
            .map(|shape_index| {
                let witness = self.accumulators[shape_index].witness.ok_or(
                    WasmExactSearchError::InvalidProblem("setup_joint_coverage_missing_witness"),
                )?;
                let pattern_id = witness
                    .word_index
                    .checked_mul(u64::BITS as usize)
                    .and_then(|base| {
                        base.checked_add(witness.pattern_bit.trailing_zeros() as usize)
                    })
                    .and_then(|pattern| u32::try_from(pattern).ok())
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "setup_witness_pattern_id_overflow",
                    ))?;
                Ok((shape_index, RepresentativeWitness { pattern_id }))
            })
            .collect::<Result<Vec<_>, WasmExactSearchError>>()?;
        resolver.paths_with_control(&targets, control)
    }
}

fn setup_observation_evaluator(
    condition: &SetupSearchCondition,
    pattern_index: &PatternPiecePositionIndex,
    policy: clearra_supply::QueueObservationPolicy,
) -> Result<QueueObservationPolicyEvaluator, WasmExactSearchError> {
    let problem = condition.problem();
    let universe = problem.piece_source().materialized_universe().ok_or(
        WasmExactSearchError::InvalidProblem("setup_pattern_universe_not_materialized"),
    )?;
    QueueObservationPolicyEvaluator::new(
        universe,
        pattern_index,
        policy,
        problem.initial_hold().cursor(),
        condition.initial_hold(),
        problem.supply().hold_enabled(),
        problem.supply().projects_unplaced_lookahead(),
        problem.supply().projects_standard_bag_lookahead(),
        None,
    )
}

/// A browser verifier owns one whole observation trie and memo domain per
/// active condition. Splitting a visible-window decision by queue would
/// permit different moves for indistinguishable futures.
pub(super) struct SetupObservationWorker {
    evaluator: QueueObservationPolicyEvaluator,
    domain: u64,
    joint_seen: SetupJointSeenLanguageClasses,
}

impl SetupObservationWorker {
    pub(super) fn new(
        graph: &SetupCoverageGraph,
        condition: &SetupSearchCondition,
        pattern_index: &PatternPiecePositionIndex,
        policy: clearra_supply::QueueObservationPolicy,
        control: &ExecutionControl,
    ) -> Result<Self, WasmExactSearchError> {
        let mut evaluator = setup_observation_evaluator(condition, pattern_index, policy)?;
        evaluator.prepare_trie(control)?;
        evaluator.set_terminal_supply_target(condition.terminal_supply_target());
        let domain = evaluator.begin_reusable_memo_domain();
        Ok(Self {
            evaluator,
            domain,
            joint_seen: SetupJointSeenLanguageClasses::compile(graph, control)?,
        })
    }

    pub(super) fn evaluate(
        &mut self,
        graph: &SetupCoverageGraph,
        pattern_index: &PatternPiecePositionIndex,
        denominator: usize,
        shape: u32,
        control: &ExecutionControl,
    ) -> Result<super::setup_parallel_wire::SetupParallelShapeResult, WasmExactSearchError> {
        use super::setup_parallel_wire::SetupParallelShapeResult;
        let targets = ObservationTargets {
            graph,
            pattern_index,
            joint_seen: &self.joint_seen,
            #[cfg(not(target_arch = "wasm32"))]
            diagnostics: false,
            #[cfg(not(target_arch = "wasm32"))]
            count: 1,
        };
        let row = targets.evaluate(&mut self.evaluator, self.domain, 0, shape as usize, control)?;
        let checked = |n| {
            u32::try_from(n).map_err(|_| {
                WasmExactSearchError::InvalidProblem("setup_parallel_pattern_count_overflow")
            })
        };
        let mut output = SetupParallelShapeResult {
            shape_index: shape,
            build_covered_patterns: checked(row.build_covered_patterns)?,
            joint_covered_patterns: checked(row.joint_covered_patterns)?,
            build_weight: row.build_covered_patterns as f64 / denominator as f64,
            joint_weight: row.joint_covered_patterns as f64 / denominator as f64,
            ..SetupParallelShapeResult::default()
        };
        if row.joint_covered_patterns != 0 {
            let witness = row.witness.ok_or(WasmExactSearchError::InvalidProblem(
                "setup_joint_coverage_missing_witness",
            ))?;
            output.witness_pattern_id = witness
                .word_index
                .checked_mul(64)
                .and_then(|id| id.checked_add(witness.pattern_bit.trailing_zeros() as usize))
                .and_then(|id| u32::try_from(id).ok())
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "setup_witness_pattern_id_overflow",
                ))?;
            output.min_covered_locks = row.min_covered_locks;
            output.max_covered_locks = row.max_covered_locks;
        }
        Ok(output)
    }
}

// One target owns both evaluations. The reverse flags are valid for this
// graph and shape only. Retain them through the joint decision, then drop
// them before taking another target, independent of the number of workers.
struct ObservationTargets<'a> {
    graph: &'a SetupCoverageGraph,
    pattern_index: &'a PatternPiecePositionIndex,
    joint_seen: &'a SetupJointSeenLanguageClasses,
    #[cfg(not(target_arch = "wasm32"))]
    diagnostics: bool,
    #[cfg(not(target_arch = "wasm32"))]
    count: usize,
}

impl ObservationTargets<'_> {
    fn evaluate(
        &self,
        evaluator: &mut QueueObservationPolicyEvaluator,
        domain: u64,
        _ordinal: usize,
        shape: usize,
        control: &ExecutionControl,
    ) -> Result<ShapeCoverageAccumulator, WasmExactSearchError> {
        let target = u32::try_from(shape).map_err(|_| {
            WasmExactSearchError::InvalidProblem("setup_observation_shape_index_overflow")
        })?;
        let reachable = SetupTargetLanguageReachability::compile(self.graph, target, control)?;
        let mut result = ShapeCoverageAccumulator::default();
        {
            let language =
                SetupTargetBuildLanguage::compile(self.graph, target, &reachable, control)?;
            #[cfg(not(target_arch = "wasm32"))]
            let started = self.diagnostics.then(Instant::now);
            let build = evaluator.evaluate_setup_build(&language, control)?;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(started) = started {
                report_setup_policy_diagnostics(
                    "build", _ordinal, self.count, shape, started, &build,
                );
            }
            if build.covered_pattern_count == 0 {
                return Ok(result);
            }
            result.build_covered_patterns = build.covered_pattern_count;
            result.min_covered_locks = build.min_accepted_depth.unwrap_or(u8::MAX);
            result.max_covered_locks = build.max_accepted_depth.unwrap_or(0);
        }
        let language = SetupTargetJointLanguage::compile(
            self.graph,
            target,
            &reachable,
            self.joint_seen,
            domain,
            control,
        )?;
        #[cfg(not(target_arch = "wasm32"))]
        let started = self.diagnostics.then(Instant::now);
        let joint = evaluator.evaluate(&language, control)?;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(started) = started {
            report_setup_policy_diagnostics("joint", _ordinal, self.count, shape, started, &joint);
        }
        result.joint_covered_patterns = joint.covered_pattern_count;
        result.witness = setup_witness_for_coverage(self.pattern_index, &joint.covered_patterns);
        Ok(result)
    }
}

#[cfg(not(target_family = "wasm"))]
fn run_setup_observation_worker_jobs<State, Output, Initialize, RunJob>(
    worker_count: usize,
    target_count: usize,
    failed: Arc<AtomicBool>,
    control: &ExecutionControl,
    #[cfg(test)] test_hook: Option<Arc<ObservationParallelTestHook>>,
    initialize: Initialize,
    run_job: RunJob,
) -> Result<(usize, Vec<Output>), WasmExactSearchError>
where
    State: Send,
    Output: Send + Sync,
    Initialize: Fn(usize) -> Result<State, WasmExactSearchError> + Sync,
    RunJob: Fn(usize, &mut State, usize) -> Result<Output, WasmExactSearchError> + Sync,
{
    if worker_count == 0 || target_count == 0 {
        return Err(WasmExactSearchError::InvalidProblem(
            "setup_observation_parallel_worker_count_invalid",
        ));
    }
    #[cfg(test)]
    if let Some(test_hook) = test_hook.as_ref() {
        if test_hook.worker_count != worker_count {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_observation_parallel_test_hook_worker_count_mismatch",
            ));
        }
    }
    use clearra_core_domain::parallel_work::{try_for_each_chunk_with_limit, ParallelWorkError};
    use std::sync::OnceLock;
    let control = control.clone().with_parallelism_if_unbound(worker_count);
    let initialized = AtomicUsize::new(0);
    let participating = AtomicUsize::new(0);
    let mut outcomes = Vec::new();
    outcomes.try_reserve_exact(target_count).map_err(|_| {
        WasmExactSearchError::InvalidProblem(
            "setup_observation_parallel_result_storage_unavailable",
        )
    })?;
    outcomes.resize_with(target_count, OnceLock::new);
    struct AbortPeersOnUnwind<'a>(&'a AtomicBool);
    impl Drop for AbortPeersOnUnwind<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                self.0.store(true, AtomicOrdering::Release);
            }
        }
    }
    // The shared scheduler owns the only queue. Workers initialize once
    // before claiming an ordinal, so a slow initializer pins no work.
    let execution = try_for_each_chunk_with_limit(
        &control,
        target_count,
        1,
        worker_count,
        || {
            let _abort = AbortPeersOnUnwind(&failed);
            let id = initialized.fetch_add(1, AtomicOrdering::Relaxed);
            let worker = initialize(id).map_err(|err| {
                failed.store(true, AtomicOrdering::Release);
                err
            })?;
            #[cfg(test)]
            let active = test_hook.as_ref().map(ObservationParallelTestHook::enter);
            #[cfg(test)]
            if let Some(hook) = test_hook.as_ref() {
                if hook.injection == ObservationParallelTestInjection::Panic && id == 0 {
                    panic!("injected setup observation worker panic");
                }
                if hook.injection == ObservationParallelTestInjection::CancelBarrier {
                    while !control.is_cancelled() {
                        std::thread::yield_now();
                    }
                }
            }
            Ok((
                id,
                worker,
                false,
                #[cfg(test)]
                active,
            ))
        },
        |state, range| {
            let _abort = AbortPeersOnUnwind(&failed);
            if failed.load(AtomicOrdering::Acquire) {
                // The originating worker will stop the scheduler. Reporting
                // its peer's cancellation first would mask an init error or
                // a panic still unwinding into the scheduler.
                return Ok(());
            }
            if !state.2 {
                participating.fetch_add(1, AtomicOrdering::Relaxed);
                state.2 = true;
            }
            for ordinal in range {
                let result = run_job(state.0, &mut state.1, ordinal);
                let stop = result.is_err();
                outcomes[ordinal].set(result).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "setup_observation_parallel_duplicate_result",
                    )
                })?;
                if stop && !failed.swap(true, AtomicOrdering::AcqRel) {
                    // Retrieve the error by source ordinal after joining all
                    // workers. Only the first failing worker signals stop.
                    return Err(WasmExactSearchError::Cancelled);
                }
            }
            Ok(())
        },
    );
    let mut completed = Vec::new();
    completed.try_reserve_exact(target_count).map_err(|_| {
        WasmExactSearchError::InvalidProblem(
            "setup_observation_parallel_result_storage_unavailable",
        )
    })?;
    for slot in outcomes {
        match slot.into_inner() {
            Some(Ok(output)) => completed.push(output),
            Some(Err(WasmExactSearchError::Cancelled)) | None => {}
            Some(Err(error)) => return Err(error),
        }
    }
    match execution {
        Ok(()) => {}
        Err(ParallelWorkError::Worker(error)) => return Err(error),
        Err(ParallelWorkError::Cancelled) => return Err(WasmExactSearchError::Cancelled),
        Err(ParallelWorkError::ThreadSpawnFailed) => {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_observation_parallel_worker_spawn_failed",
            ))
        }
        Err(ParallelWorkError::WorkerPanicked) => {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_observation_parallel_worker_panicked",
            ))
        }
    }
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    if completed.len() != target_count {
        return Err(WasmExactSearchError::InvalidProblem(
            "setup_observation_parallel_result_incomplete",
        ));
    }
    Ok((participating.into_inner(), completed))
}

fn setup_witness_for_coverage(
    pattern_index: &PatternPiecePositionIndex,
    coverage: &PatternBitSet,
) -> Option<SetupWitness> {
    let global_pattern_index = coverage.first_pattern()?.index();
    let local_pattern_index = pattern_index.local_pattern_index(global_pattern_index)?;
    Some(SetupWitness {
        word_index: local_pattern_index / 64,
        pattern_bit: 1_u64 << (local_pattern_index % 64),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn report_setup_policy_diagnostics(
    phase: &str,
    ordinal: usize,
    total: usize,
    shape_index: usize,
    started: Instant,
    coverage: &QueueObservationCoverage,
) {
    let metrics = coverage.metrics;
    eprintln!(
        "SETUP_POLICY phase={phase} target={}/{} shape={} elapsed_ms={} covered={} original_weight={} actions={} shared_hits={} local_values={}/{} local_zero={}/{} shared_values={}/{} shared_zero={}/{} retained_bytes={}",
        ordinal + 1,
        total,
        shape_index,
        started.elapsed().as_millis(),
        coverage.covered_pattern_count,
        coverage.covered_weight,
        metrics.action_checks,
        metrics.shared_hits,
        metrics.local_values,
        metrics.local_value_capacity,
        metrics.local_zero_scores,
        metrics.local_zero_score_capacity,
        metrics.shared_values,
        metrics.shared_value_capacity,
        metrics.shared_zero_scores,
        metrics.shared_zero_score_capacity,
        metrics.retained_bytes,
    );
}

pub(super) fn retain_best_setup_state_per_board(
    sorted_shape_indexes: &mut Vec<usize>,
    shapes: &[SetupShape],
) -> Result<(), WasmExactSearchError> {
    let mut seen_boards = ExactHashMap::<u64, ()>::default();
    seen_boards
        .try_reserve(sorted_shape_indexes.len())
        .map_err(|_| {
            WasmExactSearchError::InvalidProblem("setup_candidate_board_dedupe_storage_unavailable")
        })?;
    sorted_shape_indexes
        .retain(|shape_index| seen_boards.insert(shapes[*shape_index].board, ()).is_none());
    Ok(())
}

fn merge_exact_state_coverage(
    shape_build: &mut u64,
    shape_joint: &mut u64,
    forward: u64,
    backward: u64,
    active_patterns: u64,
) -> u64 {
    let build = forward & active_patterns;
    let joint = build & backward;
    *shape_build |= build;
    *shape_joint |= joint;
    joint
}

#[inline]
fn check_setup_coverage_cancel(
    control: &ExecutionControl,
    work: &mut usize,
) -> Result<(), WasmExactSearchError> {
    *work = work.wrapping_add(1);
    if *work & 4095 == 0 && control.is_cancelled() {
        Err(WasmExactSearchError::Cancelled)
    } else {
        Ok(())
    }
}

/// SetupSearchCondition is compiled from an equiprobable bag expression.
/// Each original ordinal contributes one unit, even when queue words repeat.
/// QB restricts the denominator, while terminal inventory restricts only
/// the numerator. Round once for display, after merging all worker counts.
pub(super) fn setup_probability(hits: usize, denominator: usize) -> String {
    debug_assert!(hits <= denominator && denominator > 0);
    let value = hits as f64 / denominator as f64;
    let mut output = format!("{:.12}", value.clamp(0.0, 1.0));
    while output.ends_with('0') {
        output.pop();
    }
    if output.ends_with('.') {
        output.push('0');
    }
    output
}

#[inline]
pub(super) fn include_setup_depth_range(min_depth: &mut u8, max_depth: &mut u8, depth: u8) {
    *min_depth = (*min_depth).min(depth);
    *max_depth = (*max_depth).max(depth);
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub(super) fn compare_setup_candidates(
    priority: SetupCandidatePriority,
    length_preference: SetupLengthPreference,
    left_build: usize,
    left_joint: usize,
    left_min_locks: u8,
    left_max_locks: u8,
    left_board: u64,
    right_build: usize,
    right_joint: usize,
    right_min_locks: u8,
    right_max_locks: u8,
    right_board: u64,
) -> Ordering {
    let length_preference = length_preference.resolve(priority);
    let length_order = || match length_preference {
        SetupLengthPreference::Longer => right_max_locks.cmp(&left_max_locks),
        SetupLengthPreference::Shorter => left_min_locks.cmp(&right_min_locks),
        SetupLengthPreference::Auto => unreachable!("setup length preference is resolved"),
    };
    // Only candidates with positive joint coverage are ranked. Compare
    // joint/build without rounding. Two usize factors fit in a u128.
    let conditional_order = || {
        (right_joint as u128 * left_build as u128).cmp(&(left_joint as u128 * right_build as u128))
    };
    let candidate_order = match priority {
        SetupCandidatePriority::All => right_joint
            .cmp(&left_joint)
            .then_with(length_order)
            .then_with(|| right_build.cmp(&left_build)),
        SetupCandidatePriority::BuildProbabilityFirst => right_build
            .cmp(&left_build)
            .then_with(length_order)
            .then_with(conditional_order),
        SetupCandidatePriority::PcProbabilityFirst => conditional_order()
            .then_with(length_order)
            .then_with(|| right_build.cmp(&left_build)),
    };
    candidate_order.then_with(|| left_board.cmp(&right_board))
}

pub(super) const fn prefers_setup_representative_depth(
    priority: SetupCandidatePriority,
    length_preference: SetupLengthPreference,
    candidate_depth: u8,
    selected_depth: u8,
) -> bool {
    match length_preference.resolve(priority) {
        SetupLengthPreference::Longer => candidate_depth > selected_depth,
        SetupLengthPreference::Shorter => candidate_depth < selected_depth,
        SetupLengthPreference::Auto => false,
    }
}

fn setup_candidate_set_hash(
    results: &[CompletedSetupCoverage],
    control: &ExecutionControl,
) -> Result<String, WasmExactSearchError> {
    const FNV_OFFSET: u64 = 14_695_981_039_346_656_037;
    const FNV_PRIME: u64 = 1_099_511_628_211;

    let mut condition_order = (0..results.len()).collect::<Vec<_>>();
    condition_order.sort_unstable_by(|left, right| {
        results[*left]
            .report
            .condition_id()
            .cmp(results[*right].report.condition_id())
    });
    let mut hash = FNV_OFFSET;
    let mut cancellation_work = 0_usize;
    for condition_index in condition_order {
        check_setup_coverage_cancel(control, &mut cancellation_work)?;
        let result = &results[condition_index];
        let condition_id = result.report.condition_id();
        for board in &result.candidate_boards {
            check_setup_coverage_cancel(control, &mut cancellation_work)?;
            for byte in condition_id.bytes().chain(core::iter::once(b'|')) {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(FNV_PRIME);
            }
            for shift in (0..10).rev() {
                let nibble = ((board >> (shift * 4)) & 0x0f) as u8;
                let byte = if nibble < 10 {
                    b'0' + nibble
                } else {
                    b'a' + nibble - 10
                };
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(FNV_PRIME);
            }
            hash ^= 0;
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    }
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    Ok(format!("css1:{hash:016x}"))
}

#[cfg(test)]
mod supply_automaton_tests {
    use clearra_supply::PatternUniverseMaterializer;

    use super::*;

    fn pattern_index() -> PatternPiecePositionIndex {
        let universe =
            PatternUniverseMaterializer::standard_7_bag(2, 2, 0x55).expect("test pattern universe");
        PatternPiecePositionIndex::compile(&universe).expect("test pattern index")
    }

    #[test]
    fn setup_projection_matches_disabled_empty_and_occupied_hold_transitions() {
        let index = pattern_index();
        let current = setup_supply_step(&index, 0, false, 0, SupplyBranchKind::Current, 1, None)
            .expect("disabled hold still consumes current");
        assert_eq!(current.next_state.cursor, 1);
        assert_eq!(current.next_state.hold_piece, None);
        assert!(
            setup_supply_step(&index, 0, false, 3, SupplyBranchKind::SwapHeld, 1, None,).is_none()
        );

        let stored = setup_supply_step(
            &index,
            0,
            true,
            0,
            SupplyBranchKind::StoreCurrent,
            1,
            Some(2),
        )
        .expect("empty hold stores current");
        assert_eq!(stored.used_piece, PieceKind::O);
        assert_eq!(stored.next_state.cursor, 2);
        assert_eq!(stored.next_state.hold_piece, Some(PieceKind::I));
        assert_eq!(stored.evidence.queue_advances, 2);

        let swapped = setup_supply_step(&index, 0, true, 3, SupplyBranchKind::SwapHeld, 1, None)
            .expect("occupied hold swaps");
        assert_eq!(swapped.used_piece, PieceKind::T);
        assert_eq!(swapped.next_state.hold_piece, Some(PieceKind::I));
    }

    #[test]
    fn setup_projection_rejects_cursor_overflow() {
        let index = pattern_index();
        assert!(setup_supply_step(
            &index,
            usize::from(u16::MAX) + 1,
            true,
            0,
            SupplyBranchKind::Current,
            1,
            None,
        )
        .is_none());
    }
}

#[cfg(test)]
#[path = "setup_finder_tests.rs"]
mod tests;
