// SRP rationale: the single change reason is executing one compact native branch
// worker, including its private frontier, memory accounting and mergeable result evidence.
use std::collections::{BTreeMap, VecDeque};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use clearra_core_domain::{
    execution_cancellation::ExecutionControl, objective::objective_kind::ObjectiveKind,
    solution::normalized_tiling_solution::StandardBoard64TilingIdentity,
};
use clearra_coverage::pattern::pattern_bitset::PatternBitSet;
use clearra_problem::SearchProblem;

use crate::performance::{profile_sample_scale, ExecutorSearchStage, SearchStageSpan};
use crate::tiling_solution_store::{
    pack_tiling_row_ids, PackedTilingRows, PACKED_TILING_MAX_ROW_ID,
};

#[cfg(any(test, feature = "local-search-ab"))]
use super::result::{capture_candidate_solution_coverage, SolutionCoverageCapture};
use super::{
    buildup::{
        verify_candidate_for_completion_mode, BuildCompletion, BuildUpMemoryComponents,
        BuildUpWorkspace, CandidateBuildResult, CandidateIlcWork, CandidateWitnessMode,
    },
    catalog::GeometryCatalog,
    coverage_product::CoverageProductEvaluator,
    geometry::{
        GeometryAdvance, GeometryCandidate, GeometrySearch, PhysicalPrefixMode, TargetGroup,
    },
    ordered_candidate_digest::OrderedCandidateDigest,
    parallel_coverage::SharedCoverage,
    reachability::{ReachabilityMetrics, SharedReachabilityTemplates},
    result::retains_buildable_identity_evidence,
    standard_bag_coverage::{SharedStandardBagRequest, StandardBagMemoAccounting},
    WasmExactSearchError,
};

pub(super) struct ParallelBranchTask {
    pub canonical_index: usize,
    pub priority: usize,
    pub search: GeometrySearch,
}

pub(super) struct ParallelBranchQueue {
    tasks: Mutex<BranchSource>,
    streaming: bool,
    state: AtomicU8,
    #[cfg(test)]
    lock_attempts: AtomicUsize,
}

struct BranchSource {
    ready: VecDeque<ParallelBranchTask>,
    producer: Option<Box<GeometrySearch>>,
    dispatched: usize,
    peak_family_bytes: usize,
    live: Vec<LiveBatch>,
    summary: Option<Box<BranchSearchOutcome>>,
}

// Keep completion evidence only for batches that still have work in flight.
// A slow branch can overlap newer snapshots, but each such snapshot must
// own at least one worker or be the single batch currently being dispatched.
struct LiveBatch {
    first: usize,
    pending: Vec<bool>,
    bytes: usize,
}

pub(super) struct DispatchTotals {
    pub count: usize,
    pub peak_family_bytes: usize,
    pub summary: Option<Box<BranchSearchOutcome>>,
}

#[repr(u8)]
enum BranchQueueState {
    Available,
    Exhausted,
    Aborted,
}

impl ParallelBranchQueue {
    fn sort(tasks: &mut [ParallelBranchTask]) {
        tasks.sort_unstable_by(|left, right| {
            right
                .priority
                .cmp(&left.priority)
                .then_with(|| left.canonical_index.cmp(&right.canonical_index))
        });
    }

    #[cfg(test)]
    fn new(tasks: Vec<ParallelBranchTask>) -> Self {
        Self::from_plan(tasks, None, 0)
    }

    pub fn from_plan(
        mut tasks: Vec<ParallelBranchTask>,
        producer: Option<Box<GeometrySearch>>,
        shared_family_bytes: usize,
    ) -> Self {
        Self::sort(&mut tasks);
        let streaming = producer.is_some();
        let state = if tasks.is_empty() && !streaming {
            BranchQueueState::Exhausted
        } else {
            BranchQueueState::Available
        };
        Self {
            tasks: Mutex::new(BranchSource {
                dispatched: tasks.len(),
                ready: tasks.into(),
                producer,
                peak_family_bytes: shared_family_bytes,
                live: Vec::new(),
                summary: None,
            }),
            streaming,
            state: AtomicU8::new(state as u8),
            #[cfg(test)]
            lock_attempts: AtomicUsize::new(0),
        }
    }

    fn record_completed(
        &self,
        mut branch: BranchSearchOutcome,
    ) -> Result<(), WasmExactSearchError> {
        let mut source = self.tasks.lock().map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_parallel_branch_queue_poisoned")
        })?;
        if !matches!(branch.candidate_digest, CandidateDigestEvidence::Disabled)
            || !branch.failed_queue_rows.is_empty()
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "geometry_stream_ordered_evidence",
            ));
        }
        let index = branch.canonical_index;
        let missing =
            || WasmExactSearchError::InvalidProblem("wasm_parallel_branch_result_incomplete");
        let position = source
            .live
            .iter()
            .position(|batch| {
                index
                    .checked_sub(batch.first)
                    .is_some_and(|offset| batch.pending.get(offset) == Some(&true))
            })
            .ok_or_else(missing)?;
        let batch = &mut source.live[position];
        batch.pending[index - batch.first] = false;
        if !batch.pending.contains(&true) {
            source.live.swap_remove(position);
        }
        if let Some(summary) = source.summary.as_mut() {
            summary.candidate_count = summary
                .candidate_count
                .checked_add(branch.candidate_count)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "geometry_stream_count_overflow",
                ))?;
            summary.geometry.add_parallel_branch(&branch.geometry);
            summary.truncated_reason = summary.truncated_reason.or(branch.truncated_reason);
        } else {
            // Only order-independent totals are reduced here. Workers retain
            // representative ranks and all solution/coverage evidence.
            branch.canonical_index = 0;
            source.summary = Some(Box::new(branch));
        }
        Ok(())
    }

    pub fn dispatch_totals(&self) -> Result<DispatchTotals, WasmExactSearchError> {
        let mut source = self.tasks.lock().map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_parallel_branch_queue_poisoned")
        })?;
        if source.producer.is_some()
            || !source.ready.is_empty()
            || !source.live.is_empty()
            || (self.streaming && source.summary.is_none())
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_branch_result_incomplete",
            ));
        }
        Ok(DispatchTotals {
            count: if self.streaming { 1 } else { source.dispatched },
            peak_family_bytes: source.peak_family_bytes,
            summary: source.summary.take(),
        })
    }

    #[cfg(test)]
    fn pop(&self) -> Result<Option<ParallelBranchTask>, WasmExactSearchError> {
        self.claim(|_| unreachable!())
    }

    fn claim(
        &self,
        refill: impl FnOnce(
            &mut GeometrySearch,
        )
            -> Result<super::geometry::ParallelGeometryPlan, WasmExactSearchError>,
    ) -> Result<Option<ParallelBranchTask>, WasmExactSearchError> {
        if self.state.load(Ordering::Acquire) != BranchQueueState::Available as u8 {
            return Ok(None);
        }
        #[cfg(test)]
        self.lock_attempts.fetch_add(1, Ordering::Relaxed);
        let mut source = self.tasks.lock().map_err(|_| {
            self.abort();
            WasmExactSearchError::InvalidProblem("wasm_parallel_branch_queue_poisoned")
        })?;
        if self.is_aborted() {
            return Ok(None);
        }
        // The empty-list claimant compiles one batch while its peers verify
        // already claimed subtrees. No second compiler, queue growth or new
        // thread. Canonical indices depend on DFS order, never completion order.
        if source.ready.is_empty() {
            if let Some(producer) = source.producer.as_mut() {
                let plan = refill(producer).inspect_err(|_| self.abort())?;
                if !producer.has_pending_compiler() {
                    source.producer = None;
                }
                let start = source.dispatched;
                source.live.push(LiveBatch {
                    first: start,
                    pending: vec![true; plan.searches.len()],
                    bytes: plan.shared_family_bytes,
                });
                let live_bytes = source
                    .live
                    .iter()
                    .fold(0usize, |bytes, batch| bytes.saturating_add(batch.bytes));
                source.peak_family_bytes = source.peak_family_bytes.max(live_bytes);
                source.dispatched = start.checked_add(plan.searches.len()).ok_or(
                    WasmExactSearchError::InvalidProblem("geometry_stream_branch_overflow"),
                )?;
                for (index, search) in plan.searches.into_iter().enumerate() {
                    source.ready.push_back(ParallelBranchTask {
                        canonical_index: start + index,
                        priority: search.parallel_priority(),
                        search,
                    });
                }
                Self::sort(source.ready.make_contiguous());
            }
        }
        let task = source.ready.pop_front();
        if source.ready.is_empty() && source.producer.is_none() {
            self.mark_exhausted();
        }
        Ok(task)
    }

    fn mark_exhausted(&self) {
        // The final claim and cancellation can race. Exhaustion must never
        // replace Aborted, since it does not cancel an in-flight branch.
        let _ = self.state.compare_exchange(
            BranchQueueState::Available as u8,
            BranchQueueState::Exhausted as u8,
            Ordering::Release,
            Ordering::Relaxed,
        );
    }

    pub fn abort(&self) {
        self.state
            .store(BranchQueueState::Aborted as u8, Ordering::Release);
    }

    pub fn is_aborted(&self) -> bool {
        self.state.load(Ordering::Acquire) == BranchQueueState::Aborted as u8
    }
}

pub(super) struct BranchSearchOutcome {
    pub canonical_index: usize,
    pub geometry: GeometrySearch,
    pub candidate_count: usize,
    pub candidate_digest: CandidateDigestEvidence,
    pub failed_queue_rows: Vec<(usize, PatternBitSet)>,
    pub truncated_reason: Option<&'static str>,
}

/// Ordered products retain their exact stream. The established PC multiset
/// digest is a sum of independently mixed members, so retaining one hash per
/// candidate adds no evidence and can be replaced by the identical scalar fold.
pub(super) enum CandidateDigestEvidence {
    Disabled,
    Ordered(OrderedCandidateDigest),
    Multiset(u64),
}

impl CandidateDigestEvidence {
    fn new(enabled: bool, order_independent: bool) -> Self {
        if !enabled {
            Self::Disabled
        } else if order_independent {
            Self::Multiset(0)
        } else {
            Self::Ordered(OrderedCandidateDigest::default())
        }
    }

    fn observe(&mut self, hash: u64) -> Result<(), WasmExactSearchError> {
        match self {
            Self::Disabled => {}
            Self::Ordered(hashes) => {
                hashes.try_push(hash).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_parallel_candidate_digest_storage_unavailable",
                    )
                })?;
            }
            Self::Multiset(digest) => {
                *digest = super::mix_order_independent_candidate_digest(*digest, hash);
            }
        }
        Ok(())
    }

    pub fn fold_into(
        &self,
        digest: u64,
        order_independent: bool,
    ) -> Result<u64, WasmExactSearchError> {
        match self {
            Self::Disabled => Ok(digest),
            Self::Ordered(hashes) if !order_independent => Ok(hashes
                .iter()
                .fold(digest, |digest, &hash| super::mix_digest(digest, hash))),
            Self::Multiset(branch_digest) if order_independent => {
                // The stored value already includes member mixing. Mixing it
                // again would change the accepted multiset digest contract.
                Ok(digest.wrapping_add(*branch_digest))
            }
            _ => Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_candidate_digest_mode_mismatch",
            )),
        }
    }

    pub fn retained_bytes(&self) -> usize {
        match self {
            Self::Ordered(hashes) => hashes.retained_bytes(),
            Self::Disabled | Self::Multiset(_) => 0,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct RepresentativeCandidate {
    pub branch_index: usize,
    pub local_ordinal: usize,
    pub candidate: GeometryCandidate,
}

impl RepresentativeCandidate {
    fn rank(self) -> (usize, usize) {
        (self.branch_index, self.local_ordinal)
    }
}

/// Sum of exit-time private retained logical payloads, not a concurrent
/// allocator/OS peak. Immutable supply tables are counted separately once;
/// accelerator Arc owners are not replicated or charged per worker here.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct WorkerMemoryComponents {
    pub buildup: BuildUpMemoryComponents,
    pub evaluator_bytes: usize,
    pub solution_identity_bytes: usize,
    pub solution_coverage_bytes: usize,
    pub candidate_digest_bytes: usize,
    /// Included in buildup.standard_bag_bytes, not an additional allocation.
    pub standard_bag_memo_payload_bytes: usize,
    /// Split memo/directory detail, also nested in buildup.standard_bag_bytes.
    pub standard_bag_memo: StandardBagMemoAccounting,
    /// One request-owned cursor/suffix payload, max-folded rather than summed.
    /// Excluded from buildup.standard_bag_bytes and total_bytes().
    pub shared_standard_bag_request_bytes: usize,
    /// Request-owned immutable transitions and lazy sky entries, never summed.
    pub shared_reachability_template_bytes: usize,
    #[cfg(any(test, feature = "local-search-ab"))]
    pub exit_snapshot_count: usize,
    /// Largest sampled per-worker scratch at return, not a time-series peak.
    #[cfg(any(test, feature = "local-search-ab"))]
    pub max_exit_scratch_bytes: usize,
    /// Reserved inline branch outcome slots sent to the coordinator; excludes
    /// nested geometry and digest allocations.
    #[cfg(any(test, feature = "local-search-ab"))]
    pub returned_branch_slots_bytes: usize,
}

impl WorkerMemoryComponents {
    pub fn total_bytes(self) -> usize {
        self.private_scratch_bytes()
            .saturating_add(self.returned_payload_bytes())
    }

    pub fn private_scratch_bytes(self) -> usize {
        self.buildup
            .piece_language_bytes
            .saturating_add(self.buildup.standard_bag_bytes)
            .saturating_add(self.buildup.reachability_bytes)
            .saturating_add(self.buildup.graph_projection_bytes)
            .saturating_add(self.buildup.other_bytes)
            .saturating_add(self.evaluator_bytes)
    }

    pub fn returned_payload_bytes(self) -> usize {
        self.solution_identity_bytes
            .saturating_add(self.solution_coverage_bytes)
            .saturating_add(self.candidate_digest_bytes)
    }

    fn merge(&mut self, other: Self) {
        self.buildup.piece_language_bytes = self
            .buildup
            .piece_language_bytes
            .saturating_add(other.buildup.piece_language_bytes);
        self.buildup.standard_bag_bytes = self
            .buildup
            .standard_bag_bytes
            .saturating_add(other.buildup.standard_bag_bytes);
        self.buildup.reachability_bytes = self
            .buildup
            .reachability_bytes
            .saturating_add(other.buildup.reachability_bytes);
        self.buildup.graph_projection_bytes = self
            .buildup
            .graph_projection_bytes
            .saturating_add(other.buildup.graph_projection_bytes);
        self.buildup.other_bytes = self
            .buildup
            .other_bytes
            .saturating_add(other.buildup.other_bytes);
        self.evaluator_bytes = self.evaluator_bytes.saturating_add(other.evaluator_bytes);
        self.solution_identity_bytes = self
            .solution_identity_bytes
            .saturating_add(other.solution_identity_bytes);
        self.solution_coverage_bytes = self
            .solution_coverage_bytes
            .saturating_add(other.solution_coverage_bytes);
        self.candidate_digest_bytes = self
            .candidate_digest_bytes
            .saturating_add(other.candidate_digest_bytes);
        self.standard_bag_memo_payload_bytes = self
            .standard_bag_memo_payload_bytes
            .saturating_add(other.standard_bag_memo_payload_bytes);
        self.standard_bag_memo.merge(other.standard_bag_memo);
        self.shared_standard_bag_request_bytes = self
            .shared_standard_bag_request_bytes
            .max(other.shared_standard_bag_request_bytes);
        self.shared_reachability_template_bytes = self
            .shared_reachability_template_bytes
            .max(other.shared_reachability_template_bytes);
        #[cfg(any(test, feature = "local-search-ab"))]
        {
            self.exit_snapshot_count = self
                .exit_snapshot_count
                .saturating_add(other.exit_snapshot_count);
            self.max_exit_scratch_bytes = self
                .max_exit_scratch_bytes
                .max(other.max_exit_scratch_bytes);
            self.returned_branch_slots_bytes = self
                .returned_branch_slots_bytes
                .saturating_add(other.returned_branch_slots_bytes);
        }
    }
}

// Keep the unused tail below 96 KiB per worker, even for millions of
// solutions. Completed runs move to the coordinator without copying rows.
const PACKED_RUN_ROWS: usize = 4096;

#[derive(Default)]
pub(super) struct PackedWorkerRows {
    pub runs: Vec<Vec<PackedTilingRows>>,
    sealed_capacity: usize,
}

impl PackedWorkerRows {
    fn push(&mut self, rows: PackedTilingRows) -> Result<(), std::collections::TryReserveError> {
        if self
            .runs
            .last()
            .is_none_or(|run| run.len() == PACKED_RUN_ROWS)
        {
            let mut next = Vec::new();
            self.runs.try_reserve(1)?;
            if let Some(full) = self.runs.last() {
                next.try_reserve_exact(PACKED_RUN_ROWS)?;
                self.sealed_capacity += full.capacity();
            }
            self.runs.push(next);
        }
        let run = self.runs.last_mut().expect("run opened above");
        run.try_reserve(1)?;
        run.push(rows);
        Ok(())
    }

    fn retained_bytes(&self) -> usize {
        self.runs.capacity() * core::mem::size_of::<Vec<PackedTilingRows>>()
            + (self.sealed_capacity + self.runs.last().map_or(0, Vec::capacity))
                * core::mem::size_of::<PackedTilingRows>()
    }

    #[cfg(any(test, all(feature = "local-search-ab", target_os = "linux")))]
    fn used_bytes(&self) -> usize {
        (self.runs.len().saturating_sub(1) * PACKED_RUN_ROWS + self.runs.last().map_or(0, Vec::len))
            * core::mem::size_of::<PackedTilingRows>()
    }
}

#[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
#[path = "parallel_archive.rs"]
pub(super) mod archive;

#[derive(Default)]
pub(super) struct WorkerAggregate {
    #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
    pub(super) archive: Option<archive::Runs>,
    pub buildable_identities: Vec<StandardBoard64TilingIdentity>,
    // All workers use the same immutable catalog. Keep only its original
    // row numbers until the family and the private search arenas are gone.
    pub packed_identities: Option<PackedWorkerRows>,
    pub solution_coverage: BTreeMap<StandardBoard64TilingIdentity, PatternBitSet>,
    pub coverage_row_count: usize,
    pub pattern_verified_execution_count: usize,
    pub build_variant_count: u128,
    pub count_complete: bool,
    pub representative: Option<RepresentativeCandidate>,
    pub peak_build_nodes: usize,
    pub total_build_nodes: usize,
    pub coverage_product_words: usize,
    pub coverage_product_states: usize,
    pub coverage_product_edge_checks: usize,
    pub feasibility_states: usize,
    pub feasibility_rejected_candidates: usize,
    pub candidate_ilc_work: CandidateIlcWork,
    pub peak_reachability_states: usize,
    pub total_reachability_states: usize,
    pub worker_retained_bytes: usize,
    pub candidate_digest_retained_bytes: usize,
    pub worker_memory_components: WorkerMemoryComponents,
    pub standard_bag_memo_storage: &'static str,
    pub piece_language_cache_hits: usize,
    pub piece_language_cache_misses: usize,
    pub standard_bag_cache_hits: usize,
    pub standard_bag_cache_misses: usize,
    pub reachability_metrics: ReachabilityMetrics,
    pub legal_board_verified_negative_prunes: usize,
}

impl WorkerAggregate {
    fn identity_bytes(&self) -> usize {
        #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
        if let Some(runs) = &self.archive {
            return runs.bytes().0;
        }
        self.buildable_identities.capacity() * core::mem::size_of::<StandardBoard64TilingIdentity>()
            + self
                .packed_identities
                .as_ref()
                .map_or(0, PackedWorkerRows::retained_bytes)
    }

    #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
    fn used_identity_bytes(&self) -> usize {
        if let Some(runs) = &self.archive {
            return runs.bytes().1;
        }
        self.buildable_identities.len() * core::mem::size_of::<StandardBoard64TilingIdentity>()
            + self
                .packed_identities
                .as_ref()
                .map_or(0, PackedWorkerRows::used_bytes)
    }

    fn retain_candidate(
        &mut self,
        candidate: &GeometryCandidate,
    ) -> Result<(), WasmExactSearchError> {
        let unavailable =
            |_| WasmExactSearchError::InvalidProblem("wasm_parallel_solution_storage_unavailable");
        if let Some(packed) = self.packed_identities.as_mut() {
            // A catalog may also have a zero-piece solution. A non-packable
            // identity keeps its original representation and participates
            // in the same exact terminal sort and deduplication.
            if let Some(rows) = pack_tiling_row_ids(candidate.row_ids()) {
                packed.push(rows).map_err(unavailable)?;
                return Ok(());
            }
        }
        self.buildable_identities
            .try_reserve(1)
            .map_err(unavailable)?;
        self.buildable_identities.push(candidate.identity);
        Ok(())
    }

    fn observe_tiling(
        &mut self,
        branch_index: usize,
        local_ordinal: usize,
        candidate: GeometryCandidate,
    ) -> Result<(), WasmExactSearchError> {
        self.buildable_identities.try_reserve(1).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_parallel_solution_storage_unavailable")
        })?;
        self.buildable_identities.push(candidate.identity);
        let representative = RepresentativeCandidate {
            branch_index,
            local_ordinal,
            candidate,
        };
        if self
            .representative
            .is_none_or(|current| representative.rank() < current.rank())
        {
            self.representative = Some(representative);
        }
        Ok(())
    }

    // Worker telemetry mirrors the shared progress contract without allocation.
    #[allow(clippy::too_many_arguments)]
    fn observe(
        &mut self,
        branch_index: usize,
        local_ordinal: usize,
        candidate: GeometryCandidate,
        result: CandidateBuildResult,
        solution_coverage: Option<PatternBitSet>,
        retain_solution_set: bool,
        retain_representative: bool,
    ) -> Result<(), WasmExactSearchError> {
        self.peak_build_nodes = self.peak_build_nodes.max(result.graph_nodes);
        self.total_build_nodes = self.total_build_nodes.saturating_add(result.graph_nodes);
        self.coverage_product_words = self
            .coverage_product_words
            .saturating_add(result.coverage_product_words);
        self.coverage_product_states = self
            .coverage_product_states
            .saturating_add(result.coverage_product_states);
        self.coverage_product_edge_checks = self
            .coverage_product_edge_checks
            .saturating_add(result.coverage_product_edge_checks);
        self.feasibility_states = self
            .feasibility_states
            .saturating_add(result.feasibility_states);
        self.feasibility_rejected_candidates = self
            .feasibility_rejected_candidates
            .saturating_add(usize::from(result.feasibility_rejected));
        self.peak_reachability_states = self
            .peak_reachability_states
            .max(result.reachability_states);
        self.total_reachability_states = self
            .total_reachability_states
            .saturating_add(result.reachability_states);
        self.coverage_row_count = self.coverage_row_count.saturating_add(usize::from(
            result.covered_patterns.is_some() || result.symbolic_coverage_root.is_some(),
        ));
        self.pattern_verified_execution_count = self
            .pattern_verified_execution_count
            .saturating_add(
                result
                    .covered_patterns
                    .as_ref()
                    .map_or(0, |coverage| coverage.count_ones() as usize),
            )
            .saturating_add(result.symbolic_covered_pattern_count);
        if !result.buildable {
            return Ok(());
        }

        if let Some(coverage) = solution_coverage {
            merge_owned_coverage(&mut self.solution_coverage, candidate.identity, coverage)?;
        }

        if retain_solution_set {
            self.retain_candidate(&candidate)?;
        }
        let next = self
            .build_variant_count
            .checked_add(result.build_variant_count);
        self.build_variant_count = next.unwrap_or(u128::MAX);
        self.count_complete &= next.is_some() && result.count_complete;
        if retain_representative {
            let representative = RepresentativeCandidate {
                branch_index,
                local_ordinal,
                candidate,
            };
            if self
                .representative
                .is_none_or(|current| representative.rank() < current.rank())
            {
                self.representative = Some(representative);
            }
        }
        Ok(())
    }

    pub fn merge(&mut self, mut other: Self) -> Result<(), WasmExactSearchError> {
        // The coordinator drains packed runs before merging worker state.
        if other.packed_identities.is_some() {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_undrained_packed_solutions",
            ));
        }
        if self.buildable_identities.is_empty() {
            // Adopt the first payload. Appending to an empty vector allocated
            // another complete identity array while its producer stayed live.
            self.buildable_identities = std::mem::take(&mut other.buildable_identities);
        } else {
            self.buildable_identities
                .try_reserve(other.buildable_identities.len())
                .map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_parallel_solution_storage_unavailable",
                    )
                })?;
            self.buildable_identities
                .append(&mut other.buildable_identities);
        }
        if self.solution_coverage.is_empty() {
            // A BTreeMap ownership transfer also preserves canonical key order.
            self.solution_coverage = other.solution_coverage;
        } else {
            for (identity, coverage) in other.solution_coverage {
                merge_owned_coverage(&mut self.solution_coverage, identity, coverage)?;
            }
        }
        self.coverage_row_count = self
            .coverage_row_count
            .saturating_add(other.coverage_row_count);
        self.pattern_verified_execution_count = self
            .pattern_verified_execution_count
            .saturating_add(other.pattern_verified_execution_count);
        let next = self
            .build_variant_count
            .checked_add(other.build_variant_count);
        self.build_variant_count = next.unwrap_or(u128::MAX);
        self.count_complete &= other.count_complete && next.is_some();
        if let Some(candidate) = other.representative {
            if self
                .representative
                .is_none_or(|current| candidate.rank() < current.rank())
            {
                self.representative = Some(candidate);
            }
        }
        self.peak_build_nodes = self.peak_build_nodes.max(other.peak_build_nodes);
        self.total_build_nodes = self
            .total_build_nodes
            .saturating_add(other.total_build_nodes);
        self.coverage_product_words = self
            .coverage_product_words
            .saturating_add(other.coverage_product_words);
        self.coverage_product_states = self
            .coverage_product_states
            .saturating_add(other.coverage_product_states);
        self.coverage_product_edge_checks = self
            .coverage_product_edge_checks
            .saturating_add(other.coverage_product_edge_checks);
        self.feasibility_states = self
            .feasibility_states
            .saturating_add(other.feasibility_states);
        self.feasibility_rejected_candidates = self
            .feasibility_rejected_candidates
            .saturating_add(other.feasibility_rejected_candidates);
        self.candidate_ilc_work.accumulate(other.candidate_ilc_work);
        self.peak_reachability_states = self
            .peak_reachability_states
            .max(other.peak_reachability_states);
        self.total_reachability_states = self
            .total_reachability_states
            .saturating_add(other.total_reachability_states);
        self.worker_retained_bytes = self
            .worker_retained_bytes
            .saturating_add(other.worker_retained_bytes);
        self.candidate_digest_retained_bytes = self
            .candidate_digest_retained_bytes
            .saturating_add(other.candidate_digest_retained_bytes);
        self.worker_memory_components
            .merge(other.worker_memory_components);
        self.standard_bag_memo_storage = merge_memo_storage_labels(
            self.standard_bag_memo_storage,
            other.standard_bag_memo_storage,
        );
        self.piece_language_cache_hits = self
            .piece_language_cache_hits
            .saturating_add(other.piece_language_cache_hits);
        self.piece_language_cache_misses = self
            .piece_language_cache_misses
            .saturating_add(other.piece_language_cache_misses);
        self.standard_bag_cache_hits = self
            .standard_bag_cache_hits
            .saturating_add(other.standard_bag_cache_hits);
        self.standard_bag_cache_misses = self
            .standard_bag_cache_misses
            .saturating_add(other.standard_bag_cache_misses);
        add_reachability_metrics(&mut self.reachability_metrics, other.reachability_metrics);
        self.legal_board_verified_negative_prunes = self
            .legal_board_verified_negative_prunes
            .saturating_add(other.legal_board_verified_negative_prunes);
        Ok(())
    }
}

fn merge_memo_storage_labels(left: &'static str, right: &'static str) -> &'static str {
    match (left, right) {
        ("" | "not-used", label) => label,
        (label, "" | "not-used") => label,
        (left, right) if left == right => left,
        _ => "mixed",
    }
}

fn merge_owned_coverage(
    rows: &mut BTreeMap<StandardBoard64TilingIdentity, PatternBitSet>,
    identity: StandardBoard64TilingIdentity,
    coverage: PatternBitSet,
) -> Result<(), WasmExactSearchError> {
    match rows.entry(identity) {
        std::collections::btree_map::Entry::Vacant(entry) => {
            // The row already owns its exact words. Move that owner instead of
            // allocating and zeroing a second dense bitset before copying it.
            entry.insert(coverage);
        }
        std::collections::btree_map::Entry::Occupied(mut entry) => {
            entry.get_mut().union_with(&coverage).map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "wasm_parallel_solution_coverage_universe_mismatch",
                )
            })?;
        }
    }
    Ok(())
}

pub(super) struct ParallelWorkerResult {
    pub branches: Vec<BranchSearchOutcome>,
    pub aggregate: WorkerAggregate,
    pub candidate_count: usize,
}

pub(super) struct SharedWorkerRequest {
    pub standard_bag: Option<Arc<SharedStandardBagRequest>>,
    pub reachability: Arc<SharedReachabilityTemplates>,
    #[cfg(any(test, feature = "local-search-ab"))]
    pub solution_coverage_capture: Option<SolutionCoverageCapture>,
    #[cfg(feature = "local-search-ab")]
    pub operation_masks: Option<super::buildup::OperationMaskExperiment>,
    #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
    pub strict_prefix: Option<super::symbolic_prefix_parallel::StrictParallelPrefixRequest>,
}

/// One owner for immutable inputs and the explicitly shared work/coverage
/// queues. Pooled jobs pin this owner once; scratch remains worker-local.
pub(super) struct BranchWorkerInputs {
    pub problem: Arc<SearchProblem>,
    pub catalog: Arc<GeometryCatalog>,
    pub targets: Arc<[TargetGroup]>,
    pub control: ExecutionControl,
    pub queue: ParallelBranchQueue,
    pub coverage: SharedCoverage,
    pub request: SharedWorkerRequest,
}

pub(super) fn run_branch_worker(
    inputs: &BranchWorkerInputs,
    #[cfg(all(feature = "local-search-ab", target_os = "linux"))] memory_probe: Option<(
        &super::parallel_memory_peak::MemoryProbe,
        usize,
    )>,
) -> Result<ParallelWorkerResult, WasmExactSearchError> {
    let run = || {
        run_branch_worker_inner(
            inputs,
            #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
            memory_probe,
        )
    };
    #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
    if let Some(request) = &inputs.request.strict_prefix {
        use super::symbolic_prefix_orders::{
            with_catalog_static_guards, with_legacy_upper, with_packed_upper_target,
            with_strict_prefix_order,
        };

        let catalog_table = request.catalog_static_guards(&inputs.catalog, &inputs.control);
        let catalog_table = match catalog_table {
            Ok(table) => table,
            Err(error) => {
                inputs.queue.abort();
                return Err(error);
            }
        };
        let strict = || {
            with_legacy_upper(request.legacy_upper(), || {
                with_packed_upper_target(|| with_strict_prefix_order(run))
            })
        };
        let (outcome, work) = match catalog_table {
            Some(table) => with_catalog_static_guards(table, strict),
            None => strict(),
        };
        let outcome = outcome?;
        request.publish_worker(outcome.candidate_count, work)?;
        return Ok(outcome);
    }
    run()
}

fn run_branch_worker_inner(
    inputs: &BranchWorkerInputs,
    #[cfg(all(feature = "local-search-ab", target_os = "linux"))] memory_probe: Option<(
        &super::parallel_memory_peak::MemoryProbe,
        usize,
    )>,
) -> Result<ParallelWorkerResult, WasmExactSearchError> {
    let BranchWorkerInputs {
        problem,
        catalog,
        targets,
        control,
        queue,
        coverage: shared_coverage,
        request: shared_request,
    } = inputs;
    let mut workspace = BuildUpWorkspace::default();
    #[cfg(feature = "local-search-ab")]
    if let Some(experiment) = &shared_request.operation_masks {
        workspace.begin_operation_mask_worker(experiment);
    }
    workspace.set_shared_reachability_templates(Arc::clone(&shared_request.reachability))?;
    if let Some(shared_standard_bag) = &shared_request.standard_bag {
        workspace.set_shared_standard_bag_request(Arc::clone(shared_standard_bag))?;
    }
    let mut evaluator = CoverageProductEvaluator::default();
    let pack = problem.objective().kind() == ObjectiveKind::Unique
        && problem.backend_request().max_memory_mib().is_none()
        && catalog.skeleton_count() <= PACKED_TILING_MAX_ROW_ID as usize + 1;
    #[cfg(feature = "local-search-ab")]
    let pack = pack && std::env::var_os("CLEARRA_AB_NO_PACKED_WORKER_ROWS").is_none();
    let mut aggregate = WorkerAggregate {
        packed_identities: pack.then(PackedWorkerRows::default),
        count_complete: true,
        ..WorkerAggregate::default()
    };
    #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
    if problem.output_policy() == clearra_problem::SearchOutputPolicy::CoverageSummary
        && archive::enabled()
    {
        aggregate.archive = Some(archive::Runs::new(catalog)?);
    }
    let mut outcomes = Vec::new();
    let mut worker_candidate_count = 0usize;

    #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
    if let Some((probe, worker)) = memory_probe {
        probe.worker(worker, Default::default(), false);
    }
    while let Some(task) = queue
        .claim(|producer| producer.next_parallel_batch(catalog, control, control.parallelism()))?
    {
        if control.is_cancelled() {
            queue.abort();
            return Err(WasmExactSearchError::Cancelled);
        }
        let (outcome, candidate_count) = run_branch(
            problem,
            catalog,
            targets,
            control,
            queue,
            shared_coverage,
            task,
            &mut workspace,
            &mut evaluator,
            &mut aggregate,
            #[cfg(any(test, feature = "local-search-ab"))]
            shared_request.solution_coverage_capture.as_ref(),
            #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
            memory_probe.map(|(probe, worker)| (probe, worker, branch_storage_bytes(&outcomes))),
        )?;
        worker_candidate_count = worker_candidate_count.saturating_add(candidate_count);
        if queue.streaming {
            queue.record_completed(outcome)?;
        } else {
            outcomes.try_reserve(1).map_err(|_| {
                WasmExactSearchError::InvalidProblem("wasm_parallel_branch_result_unavailable")
            })?;
            outcomes.push(outcome);
        }
        #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
        if let Some((probe, worker)) = memory_probe {
            probe.worker(
                worker,
                worker_storage(
                    &workspace,
                    &evaluator,
                    &aggregate,
                    branch_storage_bytes(&outcomes),
                ),
                false,
            );
        }
    }

    #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
    if let Some(mut runs) = aggregate.archive.take() {
        runs.flush()?;
    }
    let publish_union = problem.objective().kind() != ObjectiveKind::Tiling;
    // This flush only updates the global bitset. Candidate evidence and
    // representative selection are owned separately by the aggregate.
    #[cfg(feature = "placement-dependency-pc")]
    let publish_union = publish_union && !workspace.coverage_only_complete(shared_coverage);
    if publish_union {
        workspace.publish_worker_standard_bag_coverage(shared_coverage)?;
    }
    #[cfg(feature = "local-search-ab")]
    if let Some(experiment) = &shared_request.operation_masks {
        workspace.finish_operation_mask_worker(experiment)?;
    }
    aggregate.candidate_digest_retained_bytes = outcomes
        .iter()
        .map(|branch: &BranchSearchOutcome| branch.candidate_digest.retained_bytes())
        .sum();
    let shared_standard_bag_request_bytes = workspace.shared_standard_bag_request_retained_bytes();
    let mut buildup_memory = workspace.memory_components();
    buildup_memory.standard_bag_bytes = buildup_memory
        .standard_bag_bytes
        .saturating_sub(shared_standard_bag_request_bytes);
    aggregate.worker_memory_components = WorkerMemoryComponents {
        buildup: buildup_memory,
        evaluator_bytes: evaluator.retained_bytes(),
        solution_identity_bytes: aggregate.identity_bytes(),
        solution_coverage_bytes: aggregate
            .solution_coverage
            .values()
            .map(PatternBitSet::retained_bytes)
            .sum::<usize>()
            .saturating_add(outcomes.iter().fold(0usize, |bytes, branch| {
                let rows = &branch.failed_queue_rows;
                let backing = rows
                    .capacity()
                    .saturating_mul(core::mem::size_of::<(usize, PatternBitSet)>());
                rows.iter()
                    .fold(bytes.saturating_add(backing), |total, (_, bits)| {
                        total.saturating_add(bits.retained_bytes())
                    })
            })),
        candidate_digest_bytes: aggregate.candidate_digest_retained_bytes,
        standard_bag_memo_payload_bytes: workspace.standard_bag_memo_retained_payload_bytes(),
        standard_bag_memo: workspace.standard_bag_memo_accounting(),
        shared_standard_bag_request_bytes,
        shared_reachability_template_bytes: shared_request.reachability.retained_bytes(),
        #[cfg(any(test, feature = "local-search-ab"))]
        exit_snapshot_count: 1,
        #[cfg(any(test, feature = "local-search-ab"))]
        max_exit_scratch_bytes: 0,
        #[cfg(any(test, feature = "local-search-ab"))]
        returned_branch_slots_bytes: outcomes
            .capacity()
            .saturating_mul(core::mem::size_of::<BranchSearchOutcome>()),
    };
    #[cfg(any(test, feature = "local-search-ab"))]
    {
        aggregate.worker_memory_components.max_exit_scratch_bytes =
            aggregate.worker_memory_components.private_scratch_bytes();
    }
    aggregate.worker_retained_bytes = aggregate.worker_memory_components.total_bytes();
    aggregate.standard_bag_memo_storage = workspace.standard_bag_memo_storage_label();
    aggregate.piece_language_cache_hits = workspace.piece_language_coverage_hits();
    aggregate.piece_language_cache_misses = workspace.piece_language_coverage_misses();
    aggregate.standard_bag_cache_hits = workspace.standard_bag_coverage_hits();
    aggregate.standard_bag_cache_misses = workspace.standard_bag_coverage_misses();
    aggregate.candidate_ilc_work = workspace.candidate_ilc_work();
    aggregate.reachability_metrics = workspace.reachability_metrics();
    aggregate.legal_board_verified_negative_prunes =
        workspace.legal_board_verified_negative_prunes();
    #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
    if let Some((probe, worker)) = memory_probe {
        drop(workspace);
        drop(evaluator);
        probe.worker(
            worker,
            super::parallel_memory_peak::WorkerStorage {
                solution_identity_bytes: aggregate.worker_memory_components.solution_identity_bytes,
                used_identity_bytes: aggregate.used_identity_bytes(),
                branch_and_digest_bytes: branch_storage_bytes(&outcomes),
                ..Default::default()
            },
            true,
        );
    }
    Ok(ParallelWorkerResult {
        branches: outcomes,
        aggregate,
        candidate_count: worker_candidate_count,
    })
}

#[cfg(all(feature = "local-search-ab", target_os = "linux"))]
fn branch_storage_bytes(branches: &Vec<BranchSearchOutcome>) -> usize {
    branches.capacity() * core::mem::size_of::<BranchSearchOutcome>()
        + branches
            .iter()
            .map(|branch| branch.candidate_digest.retained_bytes())
            .sum::<usize>()
}

#[cfg(all(feature = "local-search-ab", target_os = "linux"))]
fn worker_storage(
    workspace: &BuildUpWorkspace,
    evaluator: &CoverageProductEvaluator,
    aggregate: &WorkerAggregate,
    branch_and_digest_bytes: usize,
) -> super::parallel_memory_peak::WorkerStorage {
    let buildup = workspace.memory_components();
    let memo = workspace.standard_bag_memo_accounting();
    // Read after memory_components(): shared bag initialization is one-way,
    // so an initialization race can undercount the private estimate by at
    // most one shared-payload amount and cannot charge the common table per worker.
    let shared_bag = workspace.shared_standard_bag_request_retained_bytes();
    super::parallel_memory_peak::WorkerStorage {
        standard_bag_bytes: buildup.standard_bag_bytes.saturating_sub(shared_bag),
        bag_product_memo_bytes: memo.product_payload_bytes,
        bag_union_memo_bytes: memo.union_payload_bytes,
        piece_language_bytes: buildup.piece_language_bytes,
        reachability_bytes: buildup.reachability_bytes,
        graph_projection_bytes: buildup.graph_projection_bytes,
        other_buildup_bytes: buildup.other_bytes,
        evaluator_bytes: evaluator.retained_bytes(),
        solution_identity_bytes: aggregate.identity_bytes(),
        used_identity_bytes: aggregate.used_identity_bytes(),
        branch_and_digest_bytes,
    }
}

// Each branch owns a disjoint range. Record original ordinals before
// unwinding so timeout measurements never include unclaimed branches.
struct BranchTraversal<'a>(&'a mut GeometrySearch);

impl Drop for BranchTraversal<'_> {
    fn drop(&mut self) {
        if let Some(raw) = self.0.raw_candidate_progress() {
            let stats = self.0.physical_prefix_stats();
            SearchStageSpan::count(ExecutorSearchStage::WasmVisitedRaw, raw as u64);
            SearchStageSpan::count(
                ExecutorSearchStage::WasmEmitted,
                stats.emitted_candidates as u64,
            );
            SearchStageSpan::count(
                ExecutorSearchStage::WasmNegativePrefixes,
                stats.negative_prefixes as u64,
            );
            SearchStageSpan::count(
                ExecutorSearchStage::WasmDependencyChecks,
                stats.dependency_checks as u64,
            );
        }
    }
}

// Count only successful verifier returns, including an unfinished branch.
struct VerificationProgress {
    span: Option<SearchStageSpan>,
    screened_out: u64,
    verified: u64,
    buildable: u64,
}

impl Drop for VerificationProgress {
    fn drop(&mut self) {
        SearchStageSpan::count(ExecutorSearchStage::WasmLeafRejected, self.screened_out);
        SearchStageSpan::count(ExecutorSearchStage::WasmVerified, self.verified);
        SearchStageSpan::count(ExecutorSearchStage::WasmBuildable, self.buildable);
        if let Some(span) = self.span.take() {
            span.finish(self.verified);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_branch(
    problem: &SearchProblem,
    catalog: &GeometryCatalog,
    targets: &[TargetGroup],
    control: &ExecutionControl,
    queue: &ParallelBranchQueue,
    shared_coverage: &SharedCoverage,
    task: ParallelBranchTask,
    workspace: &mut BuildUpWorkspace,
    evaluator: &mut CoverageProductEvaluator,
    aggregate: &mut WorkerAggregate,
    #[cfg(any(test, feature = "local-search-ab"))] solution_coverage_capture: Option<
        &SolutionCoverageCapture,
    >,
    #[cfg(all(feature = "local-search-ab", target_os = "linux"))] memory_probe: Option<(
        &super::parallel_memory_peak::MemoryProbe,
        usize,
        usize,
    )>,
) -> Result<(BranchSearchOutcome, usize), WasmExactSearchError> {
    let mut branch = task.search;
    let traversal = BranchTraversal(&mut branch);
    let search = &mut *traversal.0;
    let mut progress = VerificationProgress {
        span: queue
            .streaming
            .then(|| SearchStageSpan::begin(ExecutorSearchStage::WasmParallelStreamVerify)),
        screened_out: 0,
        verified: 0,
        buildable: 0,
    };
    let mut candidate_digest = CandidateDigestEvidence::new(
        problem.retains_candidate_digest(),
        super::uses_order_independent_pc_candidate_digest(problem),
    );
    let mut local_ordinal = 0usize;
    // Keep worker progress separate from the original weight of a retired seed.
    #[cfg(feature = "placement-dependency-pc")]
    let mut covered_family_count = None;
    #[cfg(not(feature = "placement-dependency-pc"))]
    let covered_family_count = None;
    let mut truncated_reason = None;
    let retain_failed_queue_rows = problem
        .pc_chance_evidence_policy()
        .pc_failed_queue_example_limit()
        .is_some()
        || problem
            .pc_chance_evidence_policy()
            .retains_pc_probability_v2_evidence();
    let mut failed_queue_rows = Vec::new();
    let solution_coverage_required = retains_solution_coverage_evidence(problem);
    let exact_candidate_coverage = solution_coverage_required || retain_failed_queue_rows;
    #[cfg(any(test, feature = "local-search-ab"))]
    let exact_candidate_coverage = exact_candidate_coverage || solution_coverage_capture.is_some();
    #[cfg(feature = "placement-dependency-pc")]
    let shared_saturation_scope =
        BuildUpWorkspace::shared_saturation_request_eligible(problem, exact_candidate_coverage);
    #[cfg(feature = "placement-dependency-pc")]
    let leaf_cut = if shared_saturation_scope
        // With multiple inventories the covered draw and verification
        // workload vary by target. Keep screening after target selection
        // there: moving it earlier regressed the mixed-inventory probe.
        && targets.len() == 1
        && !problem.retains_candidate_digest()
        && search.physical_prefix_mode() == PhysicalPrefixMode::SkipSubtrees
        && super::grounded_cut::screen_mode() == 3
        && (
            catalog.width(),
            catalog.height(),
            catalog.initial_board(),
            problem.exact_pieces(),
        ) == (10, 6, 0, Some(15))
    {
        super::supply_cut::SupplyCut::for_problem(problem)
    } else {
        None
    };
    #[cfg(all(feature = "placement-dependency-pc", feature = "local-search-ab"))]
    let leaf_cut =
        leaf_cut.filter(|_| std::env::var("CLEARRA_AB_LEAF_SCREEN").as_deref() != Ok("0"));
    #[cfg(feature = "placement-dependency-pc")]
    #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
    let archive = aggregate.archive.is_some();
    #[cfg(all(
        feature = "placement-dependency-pc",
        not(all(feature = "local-search-ab", not(target_family = "wasm")))
    ))]
    let archive = false;
    #[cfg(feature = "placement-dependency-pc")]
    let coverage_only_count = if !archive
        && !queue.streaming
        && workspace.coverage_only_request_eligible(problem, exact_candidate_coverage, control)
    {
        search
            .candidate_family_count()
            .and_then(|n| usize::try_from(n).ok())
    } else {
        None
    };
    #[cfg(feature = "placement-dependency-pc")]
    let publish_shared = shared_saturation_scope || coverage_only_count.is_some();
    #[cfg(any(feature = "search-stage-profiling", feature = "wasm-stage-profiling"))]
    let mut geometry_advance_calls = 0_usize;
    loop {
        if control.is_cancelled() {
            queue.abort();
            return Err(WasmExactSearchError::Cancelled);
        }
        if queue.is_aborted() {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_branch_queue_aborted",
            ));
        }
        #[cfg(feature = "placement-dependency-pc")]
        if let Some(count) = coverage_only_count {
            if workspace.coverage_only_complete(shared_coverage) {
                // This seed's exact weight includes all original ordinals.
                // Do not report the suffix as verified or physically rejected.
                let visited = search.raw_candidate_progress().unwrap_or(local_ordinal);
                if count > visited {
                    SearchStageSpan::begin(ExecutorSearchStage::WasmCoverageOnlyRetire)
                        .finish((count - visited) as u64);
                }
                local_ordinal = visited;
                covered_family_count = Some(count);
                break;
            }
        }
        #[cfg(any(feature = "search-stage-profiling", feature = "wasm-stage-profiling"))]
        let geometry_profile_scale = {
            geometry_advance_calls = geometry_advance_calls.saturating_add(1);
            profile_sample_scale(geometry_advance_calls)
        };
        #[cfg(not(any(feature = "search-stage-profiling", feature = "wasm-stage-profiling")))]
        let geometry_profile_scale = 0;
        let geometry_span = SearchStageSpan::begin_scaled(
            ExecutorSearchStage::WasmGeometryAdvance,
            geometry_profile_scale,
        );
        // Reset at each poll. A rejected leaf cannot donate a mask to
        // its sibling, an interrupted poll or a different worker.
        #[cfg(feature = "placement-dependency-pc")]
        let mut screened = None;
        #[cfg(feature = "placement-dependency-pc")]
        let advancement = if let Some(cut) = leaf_cut {
            search.advance_screened(catalog, &mut |rows| {
                use super::grounded_cut::{screen_rows, Decision};
                if control.is_cancelled() {
                    // Leave traversal immediately, then report cancellation
                    // outside the filter. Cancellation is never a proof.
                    return false;
                }
                let (decision, inventory) = screen_rows(catalog, rows, cut, false);
                if decision == Decision::Impossible {
                    progress.screened_out += 1;
                    return true;
                }
                screened = inventory;
                false
            })
        } else {
            search.advance(catalog)
        };
        #[cfg(not(feature = "placement-dependency-pc"))]
        let (advancement, screened) = (search.advance(catalog), None);
        geometry_span.finish(1);
        if control.is_cancelled() {
            queue.abort();
            return Err(WasmExactSearchError::Cancelled);
        }
        match advancement {
            GeometryAdvance::Pending => {}
            GeometryAdvance::Complete => {
                if let Some(raw_count) = search.raw_candidate_progress() {
                    local_ordinal = raw_count;
                }
                break;
            }
            GeometryAdvance::ResourceIncomplete(reason) => {
                truncated_reason = Some(reason);
                break;
            }
            GeometryAdvance::Candidate(candidate) => {
                if search.physical_prefix_mode() == PhysicalPrefixMode::SkipSubtrees {
                    local_ordinal = search.last_original_candidate_ordinal().ok_or(
                        WasmExactSearchError::InvalidProblem(
                            "physical_prefix_candidate_ordinal_missing",
                        ),
                    )?;
                }
                if !problem.allows_solution_identity(&candidate.identity) {
                    continue;
                }
                if problem.retains_candidate_digest() {
                    candidate_digest.observe(candidate.identity.bucket_hash())?;
                }
                if problem.objective().kind() == ObjectiveKind::Tiling {
                    aggregate.observe_tiling(task.canonical_index, local_ordinal, candidate)?;
                    local_ordinal = local_ordinal.saturating_add(1);
                    continue;
                }
                if candidate.physical_prefix_impossible() {
                    aggregate.feasibility_rejected_candidates =
                        aggregate.feasibility_rejected_candidates.saturating_add(1);
                    local_ordinal = local_ordinal.saturating_add(1);
                    #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
                    sample_branch_memory(
                        memory_probe,
                        local_ordinal,
                        workspace,
                        evaluator,
                        aggregate,
                        candidate_digest.retained_bytes(),
                    );
                    continue;
                }
                let target = targets.get(candidate.target_index as usize).ok_or(
                    WasmExactSearchError::InvalidProblem(
                        "wasm_geometry_candidate_target_out_of_range",
                    ),
                )?;
                #[cfg(feature = "placement-dependency-pc")]
                let shared_boolean_complete = if shared_saturation_scope {
                    workspace.adopt_shared_standard_bag_saturation(shared_coverage, control)?;
                    workspace.shared_boolean_saturation_available()
                } else {
                    false
                };
                #[cfg(not(feature = "placement-dependency-pc"))]
                let shared_boolean_complete = false;
                let witness_mode = CandidateWitnessMode::for_candidate(
                    problem,
                    target,
                    || {
                        workspace.standard_bag_coverage_complete()
                            || shared_boolean_complete
                            || shared_coverage.is_superset(target.possible_patterns.as_ref())
                    },
                    exact_candidate_coverage,
                    workspace.can_use_first_pattern_witness() || shared_boolean_complete,
                );
                #[cfg(feature = "placement-dependency-pc")]
                let witness_mode =
                    if shared_saturation_scope && witness_mode == CandidateWitnessMode::Disabled {
                        workspace
                            .covered_draw(shared_coverage, target)
                            .map_or(witness_mode, CandidateWitnessMode::CoveredDraw)
                    } else {
                        witness_mode
                    };
                let mut result = verify_candidate_for_completion_mode(
                    problem,
                    catalog,
                    &candidate,
                    target,
                    workspace,
                    evaluator,
                    witness_mode,
                    false,
                    profile_sample_scale(local_ordinal.saturating_add(1)),
                    BuildCompletion::ClearToEmpty,
                    false,
                    false,
                    screened,
                    control,
                )?;
                progress.verified += 1;
                progress.buildable += u64::from(result.buildable);
                let mut solution_coverage = None;
                #[cfg(any(test, feature = "local-search-ab"))]
                if let Some(capture) = solution_coverage_capture {
                    capture_candidate_solution_coverage(
                        capture,
                        candidate.identity,
                        &result,
                        workspace,
                    )?;
                }
                if let Some(coverage) = result.covered_patterns.as_ref() {
                    workspace.publish_worker_concrete_coverage(shared_coverage, coverage)?;
                    if solution_coverage_required {
                        solution_coverage = Some(coverage.clone());
                    }
                }
                if let Some(root) = result.symbolic_coverage_root {
                    if solution_coverage_required || retain_failed_queue_rows {
                        let materialized = workspace.materialize_standard_bag_root(root)?;
                        if retain_failed_queue_rows {
                            // Concrete and symbolic results are disjoint; a
                            // second row for one candidate is not valid proof.
                            if result.covered_patterns.is_some() {
                                return Err(WasmExactSearchError::InvalidProblem(
                                    "wasm_parallel_failed_queue_candidate_row_ambiguous",
                                ));
                            }
                            if solution_coverage_required {
                                solution_coverage = Some(materialized.clone());
                            }
                            record_failed_queue_branch_row(
                                &mut failed_queue_rows,
                                local_ordinal,
                                materialized,
                            )?;
                        } else if let Some(solution_coverage) = solution_coverage.as_mut() {
                            solution_coverage.union_with(&materialized).map_err(|_| {
                                WasmExactSearchError::InvalidProblem(
                                    "wasm_parallel_solution_coverage_universe_mismatch",
                                )
                            })?;
                        } else {
                            solution_coverage = Some(materialized);
                        }
                    }
                    #[cfg(feature = "placement-dependency-pc")]
                    workspace.merge_worker_coverage(shared_coverage, root, publish_shared)?;
                    #[cfg(not(feature = "placement-dependency-pc"))]
                    workspace.merge_standard_bag_coverage(root)?;
                }
                if retain_failed_queue_rows {
                    if let Some(coverage) = result.covered_patterns.take() {
                        // Account the row and covered ordinals exactly as
                        // WorkerAggregate::observe would, then move the bits.
                        aggregate.coverage_row_count =
                            aggregate.coverage_row_count.saturating_add(1);
                        aggregate.pattern_verified_execution_count = aggregate
                            .pattern_verified_execution_count
                            .saturating_add(coverage.count_ones() as usize);
                        record_failed_queue_branch_row(
                            &mut failed_queue_rows,
                            local_ordinal,
                            coverage,
                        )?;
                    }
                }
                #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
                if result.buildable {
                    if let Some(runs) = aggregate.archive.as_mut() {
                        runs.push(&candidate)?;
                    }
                }
                let retain_identity = retains_buildable_identity_evidence(problem);
                #[cfg(any(test, feature = "local-search-ab"))]
                let retain_identity = retain_identity || solution_coverage_capture.is_some();
                aggregate.observe(
                    task.canonical_index,
                    local_ordinal,
                    candidate,
                    result,
                    solution_coverage,
                    retain_identity,
                    problem.output_policy().retains_representative_trace(),
                )?;
                #[cfg(feature = "placement-dependency-pc")]
                if publish_shared {
                    workspace.publish_early_standard_bag_saturation(shared_coverage, control)?;
                }
                local_ordinal = local_ordinal.saturating_add(1);
                #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
                sample_branch_memory(
                    memory_probe,
                    local_ordinal,
                    workspace,
                    evaluator,
                    aggregate,
                    candidate_digest.retained_bytes(),
                );
            }
        }
    }
    drop(traversal);
    Ok((
        BranchSearchOutcome {
            canonical_index: task.canonical_index,
            geometry: branch,
            candidate_count: covered_family_count.unwrap_or(local_ordinal),
            candidate_digest,
            failed_queue_rows,
            truncated_reason,
        },
        local_ordinal,
    ))
}

#[cfg(all(feature = "local-search-ab", target_os = "linux"))]
fn sample_branch_memory(
    memory_probe: Option<(&super::parallel_memory_peak::MemoryProbe, usize, usize)>,
    local_ordinal: usize,
    workspace: &BuildUpWorkspace,
    evaluator: &CoverageProductEvaluator,
    aggregate: &WorkerAggregate,
    candidate_digest_bytes: usize,
) {
    if let Some((probe, worker, branch_bytes)) = memory_probe {
        if local_ordinal & super::parallel_memory_peak::WORKER_SAMPLE_MASK == 0 {
            probe.worker(
                worker,
                worker_storage(
                    workspace,
                    evaluator,
                    aggregate,
                    branch_bytes.saturating_add(candidate_digest_bytes),
                ),
                false,
            );
        }
    }
}

fn record_failed_queue_branch_row(
    rows: &mut Vec<(usize, PatternBitSet)>,
    local_ordinal: usize,
    coverage: PatternBitSet,
) -> Result<(), WasmExactSearchError> {
    rows.try_reserve(1).map_err(|_| {
        WasmExactSearchError::InvalidProblem("wasm_parallel_failed_queue_row_storage_unavailable")
    })?;
    rows.push((local_ordinal, coverage));
    Ok(())
}

fn retains_solution_coverage_evidence(problem: &SearchProblem) -> bool {
    problem.solution_probability_policy().requested()
        || problem.objective().kind() == ObjectiveKind::MinimumCover
        || (problem.objective().execution_constraints().requested()
            && !super::pc_chance_constraints::filters_pc_chance_constraints(problem))
}

fn add_reachability_metrics(total: &mut ReachabilityMetrics, next: ReachabilityMetrics) {
    total.static_influence.accumulate(next.static_influence);
    total.lock_queries = total.lock_queries.saturating_add(next.lock_queries);
    total.harddrop_queries = total.harddrop_queries.saturating_add(next.harddrop_queries);
    total.harddrop_hits = total.harddrop_hits.saturating_add(next.harddrop_hits);
    total.cache_reachable_hits = total
        .cache_reachable_hits
        .saturating_add(next.cache_reachable_hits);
    total.cache_unreachable_hits = total
        .cache_unreachable_hits
        .saturating_add(next.cache_unreachable_hits);
    total.cache_key_misses = total.cache_key_misses.saturating_add(next.cache_key_misses);
    total.conditioned_complete_hits = total
        .conditioned_complete_hits
        .saturating_add(next.conditioned_complete_hits);
    total.conditioned_misses = total
        .conditioned_misses
        .saturating_add(next.conditioned_misses);
    total.conditioned_lookup_attempts = total
        .conditioned_lookup_attempts
        .saturating_add(next.conditioned_lookup_attempts);
    total.conditioned_empty_entry_sets = total
        .conditioned_empty_entry_sets
        .saturating_add(next.conditioned_empty_entry_sets);
    total.conditioned_no_query_context = total
        .conditioned_no_query_context
        .saturating_add(next.conditioned_no_query_context);
    total.conditioned_cache_short_circuits = total
        .conditioned_cache_short_circuits
        .saturating_add(next.conditioned_cache_short_circuits);
    total.conditioned_out_of_scope = total
        .conditioned_out_of_scope
        .saturating_add(next.conditioned_out_of_scope);
    total.conditioned_unknown = total
        .conditioned_unknown
        .saturating_add(next.conditioned_unknown);
    total.conditioned_snapshot_mismatch = total
        .conditioned_snapshot_mismatch
        .saturating_add(next.conditioned_snapshot_mismatch);
    total.conditioned_invalid_asset = total
        .conditioned_invalid_asset
        .saturating_add(next.conditioned_invalid_asset);
    total.conditioned_requested |= next.conditioned_requested;
    total.conditioned_policy_enabled |= next.conditioned_policy_enabled;
    total.conditioned_snapshot_active |= next.conditioned_snapshot_active;
    total.partial_searches = total.partial_searches.saturating_add(next.partial_searches);
    total.exhaustive_searches = total
        .exhaustive_searches
        .saturating_add(next.exhaustive_searches);
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::thread;

    use clearra_core_domain::piece::piece_kind::PieceKind;
    use clearra_core_domain::solution::normalized_tiling_solution::StandardBoard64TilingIdentity;
    use clearra_coverage::pattern::pattern_bitset::PatternBitSet;
    use clearra_objectives::policy::{
        objective_policy::ObjectivePolicy, score_objective_policy::SpinProfileSelection,
    };
    use clearra_pc_graph::request::{
        PcCountPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow,
    };
    use clearra_problem::ProblemCompiler;
    use clearra_supply::queue::fixed_sequence::FixedSequence;

    use super::{
        retains_buildable_identity_evidence, retains_solution_coverage_evidence,
        CandidateBuildResult, CandidateDigestEvidence, GeometryCandidate, GeometryCatalog,
        GeometrySearch, ParallelBranchQueue, ParallelBranchTask, StandardBagMemoAccounting,
        WasmExactSearchError, WorkerAggregate,
    };

    fn branch_task(canonical_index: usize, priority: usize) -> ParallelBranchTask {
        ParallelBranchTask {
            canonical_index,
            priority,
            search: GeometrySearch::placeholder(),
        }
    }

    #[test]
    fn packed_worker_rows_seal_full_runs_without_reallocation() {
        use super::{PackedWorkerRows, PACKED_RUN_ROWS};
        let mut packed = PackedWorkerRows::default();
        for i in 0..PACKED_RUN_ROWS {
            packed.push([i as u64, 0, 0]).unwrap();
        }
        let first = packed.runs[0].as_ptr();
        packed.push([9999, 0, 0]).unwrap();
        assert_eq!(packed.runs[0].as_ptr(), first);
        assert_eq!(packed.runs[0].len(), PACKED_RUN_ROWS);
        assert_eq!(packed.runs[1].as_slice(), &[[9999, 0, 0]]);
        assert_eq!(packed.used_bytes(), (PACKED_RUN_ROWS + 1) * 24);
        assert_eq!(
            packed.retained_bytes(),
            packed.runs.capacity() * core::mem::size_of::<Vec<super::PackedTilingRows>>()
                + packed.runs.iter().map(|r| r.capacity() * 24).sum::<usize>()
        );
    }

    #[test]
    fn stream_reduction_rejects_missing_or_repeated_branches() {
        let queue = ParallelBranchQueue::from_plan(
            Vec::new(),
            Some(Box::new(GeometrySearch::placeholder())),
            0,
        );
        let first = queue
            .claim(|_| {
                Ok(super::super::geometry::ParallelGeometryPlan {
                    targets: std::sync::Arc::from([]),
                    searches: vec![GeometrySearch::placeholder(), GeometrySearch::placeholder()],
                    producer: None,
                    group_pattern_index_bytes: 0,
                    shared_family_bytes: 123,
                })
            })
            .unwrap()
            .unwrap();
        let last = queue.pop().unwrap().unwrap();
        let outcome = |index| super::BranchSearchOutcome {
            canonical_index: index,
            geometry: GeometrySearch::placeholder(),
            candidate_count: index + 1,
            candidate_digest: CandidateDigestEvidence::Disabled,
            failed_queue_rows: Vec::new(),
            truncated_reason: None,
        };
        queue
            .record_completed(outcome(last.canonical_index))
            .unwrap();
        assert!(queue.dispatch_totals().is_err());
        assert!(queue
            .record_completed(outcome(last.canonical_index))
            .is_err());
        queue
            .record_completed(outcome(first.canonical_index))
            .unwrap();
        let totals = queue.dispatch_totals().unwrap();
        assert_eq!(totals.peak_family_bytes, 123);
        assert_eq!(totals.summary.unwrap().candidate_count, 3);
    }

    #[test]
    fn parallel_branch_queue_skips_the_lock_after_the_last_claim() {
        let queue = ParallelBranchQueue::new(vec![
            branch_task(0, 1),
            branch_task(2, 10),
            branch_task(1, 10),
        ]);
        for expected in [1, 2, 0] {
            assert_eq!(
                queue
                    .pop()
                    .expect("healthy queue")
                    .expect("queued branch")
                    .canonical_index,
                expected,
                "available branches retain priority and canonical tie order"
            );
        }
        assert_eq!(queue.lock_attempts.load(Ordering::Relaxed), 3);
        for _ in 0..11 {
            assert!(queue.pop().expect("healthy queue").is_none());
        }
        assert_eq!(queue.lock_attempts.load(Ordering::Relaxed), 3);
        assert!(!queue.is_aborted(), "in-flight final branch is still valid");

        queue.abort();
        assert!(queue.is_aborted(), "a later cancellation remains visible");
        assert!(queue.pop().expect("aborted queue").is_none());
        assert_eq!(queue.lock_attempts.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn parallel_branch_queue_final_claim_cannot_clear_an_abort() {
        let queue = ParallelBranchQueue::new(vec![branch_task(0, 1)]);
        queue.abort();
        // The abort can be published after a worker's available check, but
        // before it changes the state for the final claim.
        queue.mark_exhausted();
        assert!(queue.is_aborted());
        assert!(queue.pop().expect("aborted queue").is_none());
        assert_eq!(queue.lock_attempts.load(Ordering::Relaxed), 0);

        let empty = ParallelBranchQueue::new(Vec::new());
        assert!(!empty.is_aborted());
        assert!(empty.pop().expect("initially empty queue").is_none());
        assert_eq!(empty.lock_attempts.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn parallel_branch_queue_ready_worker_can_claim_while_early_branch_expands() {
        let queue = ParallelBranchQueue::new(vec![
            branch_task(0, 10),
            branch_task(1, 1),
            branch_task(2, 1),
        ]);
        thread::scope(|scope| {
            let (claimed_sender, claimed_receiver) = mpsc::channel();
            let (release_sender, release_receiver) = mpsc::channel();
            let owner_queue = &queue;
            let initial_worker = scope.spawn(move || {
                let branch = owner_queue
                    .pop()
                    .expect("healthy queue")
                    .expect("first branch");
                claimed_sender
                    .send(branch.canonical_index)
                    .expect("notify ready worker");
                // The branch remains owned while another worker drains the
                // queue; its in-flight work is not cancelled by exhaustion.
                release_receiver.recv().expect("release first branch");
                (
                    owner_queue.pop().expect("healthy queue").is_none(),
                    owner_queue.is_aborted(),
                )
            });
            let first = claimed_receiver
                .recv()
                .expect("initial claim was published");
            let next = queue.pop();
            let last = queue.pop();
            let tail = queue.pop();
            release_sender.send(()).expect("release initial worker");
            let initial_worker_exit = initial_worker.join().expect("initial worker joined");

            assert_eq!(first, 0);
            assert_eq!(
                next.expect("healthy queue")
                    .expect("second branch")
                    .canonical_index,
                1
            );
            assert_eq!(
                last.expect("healthy queue")
                    .expect("third branch")
                    .canonical_index,
                2
            );
            assert!(tail.expect("healthy queue").is_none());
            assert_eq!(initial_worker_exit, (true, false));
            assert_eq!(queue.lock_attempts.load(Ordering::Relaxed), 3);
        });
    }

    #[test]
    fn parallel_branch_queue_poison_aborts_without_claiming_work() {
        let queue = ParallelBranchQueue::new(vec![branch_task(0, 1)]);
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let _tasks = queue.tasks.lock().expect("initially healthy queue");
                panic!("inject branch queue poison");
            });
            assert!(worker.join().is_err());
        });
        assert!(matches!(
            queue.pop(),
            Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_branch_queue_poisoned"
            ))
        ));
        assert!(queue.is_aborted());
        assert!(queue.pop().expect("skip poisoned aborted queue").is_none());
        assert_eq!(queue.lock_attempts.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn scalar_multiset_digest_preserves_duplicates_overflow_and_worker_partitioning() {
        let hashes = [0, u64::MAX, 3, 3, 1_u64 << 63, u64::MAX, 42, 42];
        let reference = hashes.iter().fold(0, |digest, &hash| {
            super::super::mix_order_independent_candidate_digest(digest, hash)
        });
        for workers in [1, 2, 11] {
            let mut branches = (0..workers)
                .map(|_| CandidateDigestEvidence::new(true, true))
                .collect::<Vec<_>>();
            for (index, hash) in hashes.iter().copied().enumerate() {
                branches[index % workers]
                    .observe(hash)
                    .expect("scalar fold");
            }
            for reverse in [false, true] {
                let order = if reverse {
                    (0..workers).rev().collect::<Vec<_>>()
                } else {
                    (0..workers).collect::<Vec<_>>()
                };
                let mut digest = 0;
                for index in order {
                    digest = branches[index].fold_into(digest, true).expect("same mode");
                    assert_eq!(branches[index].retained_bytes(), 0);
                }
                assert_eq!(digest, reference);
            }
        }
    }

    #[test]
    fn ordered_digest_keeps_the_complete_stream_and_rejects_mode_mismatch() {
        let hashes = [u64::MAX, 0, 19, 19, 42];
        let mut evidence = CandidateDigestEvidence::new(true, false);
        for hash in hashes {
            evidence.observe(hash).expect("ordered hash");
        }
        let reference = hashes
            .iter()
            .fold(0, |digest, &hash| super::super::mix_digest(digest, hash));
        assert_eq!(
            evidence.fold_into(0, false).expect("ordered fold"),
            reference
        );
        assert!(evidence.retained_bytes() >= hashes.len() * core::mem::size_of::<u64>());
        assert!(evidence.fold_into(0, true).is_err());
        assert!(CandidateDigestEvidence::new(true, true)
            .fold_into(0, false)
            .is_err());
        let mut disabled = CandidateDigestEvidence::new(false, false);
        disabled.observe(1).expect("not retained");
        assert_eq!(disabled.fold_into(17, false).expect("disabled fold"), 17);
        assert_eq!(disabled.retained_bytes(), 0);
    }

    #[test]
    fn coverage_owner_moves_for_new_identity_and_only_unions_duplicates() {
        let identity = clearra_core_domain::solution::normalized_tiling_solution::
            StandardBoard64TilingIdentity::from_placements(
                0,
                std::iter::empty(),
            )
            .expect("empty identity");
        let coverage = PatternBitSet::from_words(128, vec![u64::MAX, 0xff]).expect("coverage");
        let retained_owner = coverage.clone();
        let mut rows = std::collections::BTreeMap::new();
        super::merge_owned_coverage(&mut rows, identity, coverage).expect("owned first row");
        assert!(rows[&identity].shares_storage_with(&retained_owner));
        let duplicate = PatternBitSet::from_words(128, vec![0, 0xff00]).expect("duplicate");
        let reference = retained_owner.union(&duplicate).expect("reference union");
        super::merge_owned_coverage(&mut rows, identity, duplicate).expect("duplicate union");
        assert_eq!(rows[&identity], reference);
        assert_eq!(rows.len(), 1);
        assert!(super::merge_owned_coverage(&mut rows, identity, PatternBitSet::new(1)).is_err());
        assert_eq!(rows[&identity], reference);
    }

    #[test]
    fn v081_worker_component_accounting_preserves_sum_and_nested_memo_bytes() {
        let component = super::WorkerMemoryComponents {
            buildup: super::BuildUpMemoryComponents {
                piece_language_bytes: 100,
                standard_bag_bytes: 200,
                reachability_bytes: 300,
                graph_projection_bytes: 400,
                other_bytes: 500,
            },
            evaluator_bytes: 600,
            solution_identity_bytes: 700,
            solution_coverage_bytes: 800,
            candidate_digest_bytes: 900,
            // Nested memo payload must not be added to the total again.
            standard_bag_memo_payload_bytes: 184,
            standard_bag_memo: StandardBagMemoAccounting {
                product_policy: "adaptive",
                product_layout: "state-major",
                product_storage: "state-major",
                union_storage: "reference",
                product_payload_bytes: 80,
                union_payload_bytes: 64,
                product_directory_bytes: 16,
                product_entries: 5,
                union_entries: 3,
                product_capacity: 10,
                union_capacity: 4,
                product_active_rows: 2,
                product_allocated_rows: 3,
                product_row_slots: 1024,
                product_promotion_attempts: 2,
                product_promotions: 1,
                global_merge_calls: 17,
                global_merge_saturated_skips: 9,
                first_witness_calls: 0,
                first_witness_mode_transitions: 0,
                boolean_membership_calls: 13,
                boolean_membership_mode_transitions: 1,
                boolean_certified_membership_calls: 4,
                boolean_negative_cache_hits: 7,
                boolean_negative_roots: 3,
                boolean_negative_capacity: 10,
                boolean_negative_payload_bytes: 40,
                shared_early_publications: 1,
                shared_saturation_adoptions: 2,
                shared_retire_transitions: 2,
            },
            // Eleven workers share this exact request owner once.
            shared_standard_bag_request_bytes: 64,
            shared_reachability_template_bytes: 128,
            exit_snapshot_count: 1,
            max_exit_scratch_bytes: 2_100,
            returned_branch_slots_bytes: 512,
        };
        assert_eq!(component.total_bytes(), 4500);
        let mut total = WorkerAggregate::default();
        for _ in 0..11 {
            total
                .merge(WorkerAggregate {
                    worker_retained_bytes: component.total_bytes(),
                    worker_memory_components: component,
                    standard_bag_memo_storage: "state-major",
                    ..WorkerAggregate::default()
                })
                .expect("worker components");
        }
        assert_eq!(total.worker_retained_bytes, 49_500);
        let memory = total.worker_memory_components;
        assert_eq!(memory.total_bytes(), 49_500);
        assert_eq!(memory.private_scratch_bytes(), 23_100);
        assert_eq!(memory.returned_payload_bytes(), 26_400);
        assert_eq!(memory.exit_snapshot_count, 11);
        assert_eq!(memory.max_exit_scratch_bytes, 2_100);
        assert_eq!(memory.returned_branch_slots_bytes, 11 * 512);
        assert_eq!(
            total
                .worker_memory_components
                .shared_reachability_template_bytes,
            128,
        );
        assert_eq!(
            total
                .worker_memory_components
                .standard_bag_memo_payload_bytes,
            2024
        );
        assert_eq!(total.standard_bag_memo_storage, "state-major");
        let memo = total.worker_memory_components.standard_bag_memo;
        assert_eq!(memo.product_payload_bytes, 880);
        assert_eq!(memo.union_payload_bytes, 704);
        assert_eq!(memo.product_directory_bytes, 176);
        assert_eq!(
            memo.product_payload_bytes
                + memo.union_payload_bytes
                + memo.boolean_negative_payload_bytes,
            total
                .worker_memory_components
                .standard_bag_memo_payload_bytes
        );
        assert_eq!(memo.product_entries, 55);
        assert_eq!(memo.product_active_rows, 22);
        assert_eq!(memo.product_allocated_rows, 33);
        assert_eq!(memo.product_row_slots, 11 * 1024);
        assert_eq!(memo.product_layout, "state-major");
        assert_eq!(memo.product_policy, "adaptive");
        assert_eq!(memo.product_promotion_attempts, 22);
        assert_eq!(memo.product_promotions, 11);
        assert_eq!(memo.global_merge_calls, 187);
        assert_eq!(memo.global_merge_saturated_skips, 99);
        assert_eq!(memo.boolean_membership_calls, 143);
        assert_eq!(memo.boolean_membership_mode_transitions, 11);
        assert_eq!(memo.boolean_certified_membership_calls, 44);
        assert_eq!(memo.boolean_negative_cache_hits, 77);
        assert_eq!(memo.boolean_negative_roots, 33);
        assert_eq!(memo.boolean_negative_capacity, 110);
        assert_eq!(memo.boolean_negative_payload_bytes, 440);
        assert_eq!(memo.shared_early_publications, 11);
        assert_eq!(memo.shared_saturation_adoptions, 22);
        assert_eq!(memo.shared_retire_transitions, 22);
        assert_eq!(memo.product_storage, "state-major");
        assert_eq!(memo.union_storage, "reference");
        let mut mixed = memo;
        mixed.merge(StandardBagMemoAccounting {
            product_policy: "adaptive",
            product_layout: "flat",
            product_storage: "reference",
            union_storage: "reference",
            ..Default::default()
        });
        assert_eq!(mixed.product_policy, "adaptive");
        assert_eq!(mixed.product_layout, "mixed");
        assert_eq!(mixed.product_storage, "mixed");
        assert_eq!(mixed.product_promotions, 11);
        assert_eq!(
            total
                .worker_memory_components
                .shared_standard_bag_request_bytes,
            64
        );
        assert_eq!(
            super::merge_memo_storage_labels("compact", "reference"),
            "mixed"
        );
        assert_eq!(
            super::merge_memo_storage_labels("compact", "not-used"),
            "compact"
        );
        let mut saturation = component;
        saturation.merge(super::WorkerMemoryComponents {
            evaluator_bytes: usize::MAX,
            ..Default::default()
        });
        assert_eq!(saturation.total_bytes(), usize::MAX);
    }

    #[test]
    fn v081_first_worker_merge_adopts_identity_allocation_and_coverage_backing() {
        let identity = StandardBoard64TilingIdentity::from_placements(0, std::iter::empty())
            .expect("empty identity");
        let mut identities = Vec::with_capacity(64);
        identities.push(identity);
        let allocation = identities.as_ptr();
        let coverage =
            PatternBitSet::from_pattern_indices(100_000, vec![3, 999]).expect("sparse exact row");
        let evidence_owner = coverage.clone();
        let mut source_rows = std::collections::BTreeMap::new();
        source_rows.insert(identity, coverage);
        let mut destination = WorkerAggregate::default();
        destination
            .merge(WorkerAggregate {
                buildable_identities: identities,
                solution_coverage: source_rows,
                ..Default::default()
            })
            .expect("ownership transfer");
        assert_eq!(destination.buildable_identities.as_ptr(), allocation);
        assert_eq!(destination.buildable_identities.capacity(), 64);
        assert!(destination.solution_coverage[&identity].shares_storage_with(&evidence_owner));
        assert_eq!(destination.solution_coverage[&identity], evidence_owner);
    }

    #[test]
    fn conditioned_reachability_counters_survive_worker_merge() {
        let mut total = super::ReachabilityMetrics {
            static_influence:
                super::super::reachability::static_influence::StaticInfluenceMetrics {
                    queries: 3,
                    reachable: 1,
                    unreachable: 2,
                    row_steps: 4,
                    cache_hits: 1,
                    masked_queries: 5,
                    ignored_cells: 6,
                    mask_compilations: 1,
                },
            conditioned_complete_hits: 1,
            conditioned_misses: 2,
            conditioned_lookup_attempts: 3,
            conditioned_requested: true,
            conditioned_policy_enabled: true,
            ..Default::default()
        };
        super::add_reachability_metrics(
            &mut total,
            super::ReachabilityMetrics {
                static_influence:
                    super::super::reachability::static_influence::StaticInfluenceMetrics {
                        queries: 5,
                        reachable: 3,
                        unreachable: 2,
                        row_steps: 7,
                        cache_hits: 2,
                        masked_queries: 9,
                        ignored_cells: 10,
                        mask_compilations: 2,
                    },
                conditioned_complete_hits: 3,
                conditioned_misses: 4,
                conditioned_lookup_attempts: 5,
                conditioned_snapshot_active: true,
                ..Default::default()
            },
        );
        assert_eq!(total.conditioned_complete_hits, 4);
        assert_eq!(total.conditioned_misses, 6);
        assert_eq!(total.conditioned_lookup_attempts, 8);
        assert!(total.conditioned_requested);
        assert!(total.conditioned_policy_enabled);
        assert!(total.conditioned_snapshot_active);
        assert_eq!(total.static_influence.queries, 8);
        assert_eq!(total.static_influence.reachable, 4);
        assert_eq!(total.static_influence.unreachable, 4);
        assert_eq!(total.static_influence.row_steps, 11);
        assert_eq!(total.static_influence.cache_hits, 3);
        assert_eq!(total.static_influence.masked_queries, 14);
        assert_eq!(total.static_influence.ignored_cells, 16);
        assert_eq!(total.static_influence.mask_compilations, 3);
    }

    #[test]
    fn legal_board_verified_negative_prunes_survive_worker_merge() {
        let mut total = WorkerAggregate {
            legal_board_verified_negative_prunes: 2,
            ..Default::default()
        };
        total
            .merge(WorkerAggregate {
                legal_board_verified_negative_prunes: 5,
                ..Default::default()
            })
            .expect("compatible worker counters");
        assert_eq!(total.legal_board_verified_negative_prunes, 7);
    }

    #[test]
    fn coverage_summary_b2b_worker_retains_identity_and_solution_coverage_evidence() {
        let query = PcScenarioQuery::new(
            PcScenarioBoard::standard_10(2, 0xf3fcf),
            PcQueueInput::fixed_sequence(FixedSequence::new(vec![PieceKind::O])),
            PieceWindow::new(1),
        )
        .with_allow_hold(false)
        .with_exact_pieces(Some(1))
        .with_count_policy(PcCountPolicy::CountUnique)
        .with_retained_trace_limit(0)
        .with_objective(
            ObjectivePolicy::unique().with_back_to_back_preservation(SpinProfileSelection::TSpins),
        );
        let problem = ProblemCompiler::compile_scenario_percent(&query).expect("problem");
        assert!(retains_buildable_identity_evidence(&problem));
        assert!(retains_solution_coverage_evidence(&problem));

        let catalog = GeometryCatalog::compile(&problem).expect("catalog");
        let candidate = (0..catalog.skeleton_count())
            .find_map(|row_id| {
                GeometryCandidate::from_rows(&catalog, 0, &[u32::try_from(row_id).expect("row id")])
            })
            .expect("one-row geometry candidate");
        let coverage = PatternBitSet::from_words(1, vec![1]).expect("coverage");
        let result = CandidateBuildResult {
            buildable: true,
            covered_patterns: Some(coverage.clone()),
            symbolic_coverage_root: None,
            observation_language_root: None,
            symbolic_covered_pattern_count: 0,
            witness_pattern_id: Some(0),
            build_variant_count: 1,
            count_complete: true,
            representative_path: Vec::new(),
            graph_nodes: 1,
            coverage_product_words: 1,
            coverage_product_states: 1,
            coverage_product_edge_checks: 1,
            feasibility_states: 1,
            feasibility_rejected: false,
            reachability_states: 1,
            retained_bytes: 0,
            finesse_language: None,
        };
        let mut aggregate = WorkerAggregate {
            count_complete: true,
            ..WorkerAggregate::default()
        };

        aggregate
            .observe(
                0,
                0,
                candidate,
                result,
                Some(coverage.clone()),
                retains_buildable_identity_evidence(&problem),
                false,
            )
            .expect("worker evidence");

        assert_eq!(aggregate.buildable_identities, vec![candidate.identity]);
        assert_eq!(
            aggregate.solution_coverage.get(&candidate.identity),
            Some(&coverage)
        );
        assert!(aggregate.representative.is_none());
    }
}
