use std::sync::Arc;

use clearra_core_domain::execution_cancellation::ExecutionControl;
use clearra_problem::SearchProblem;
use sha2::{Digest, Sha256};

use crate::{
    pc_failed_queue_evidence::{PcFailedQueueEvidence, PcFailedQueueExecutionAuthority},
    CoreExecutionResult, CorePostProcessScoreCell, WasmCpuSearchError,
    WasmCpuTerminalResourceAuthority,
};

use super::{
    catalog::GeometryCatalog,
    geometry::GeometryCandidate,
    mix_digest,
    result::{
        compact_pc_failed_queue, DistributedGeometryAdvance, ExactSearchAdvance, ScoringSource,
        WasmExactSearchSession,
    },
    WasmExactSearchError,
};

pub const CANONICAL_WASM_CANDIDATE_PACKET_MAGIC: u32 = 0x4342_4131;
pub const CANONICAL_WASM_CANDIDATE_PACKET_WIRE_VERSION: u32 = 8;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WasmCandidatePacket {
    ordinal: u64,
    pass_index: u8,
    target_index: u32,
    row_ids: Vec<u32>,
}

impl WasmCandidatePacket {
    const EXTENDED_TARGET_INDEX: u32 = u32::MAX;

    pub fn new(ordinal: u64, target_index: u32, row_ids: Vec<u32>) -> Self {
        Self::for_pass(ordinal, 0, target_index, row_ids)
    }

    pub fn for_pass(ordinal: u64, pass_index: u8, target_index: u32, row_ids: Vec<u32>) -> Self {
        Self {
            ordinal,
            pass_index,
            target_index,
            row_ids,
        }
    }

    pub fn for_extended_pass(ordinal: u64, pass_index: u8, row_ids: Vec<u32>) -> Self {
        Self::for_pass(ordinal, pass_index, Self::EXTENDED_TARGET_INDEX, row_ids)
    }

    pub const fn ordinal(&self) -> u64 {
        self.ordinal
    }

    pub const fn pass_index(&self) -> u8 {
        self.pass_index
    }

    pub const fn target_index(&self) -> u32 {
        self.target_index
    }

    pub const fn is_extended(&self) -> bool {
        self.target_index == Self::EXTENDED_TARGET_INDEX
    }

    pub fn row_ids(&self) -> &[u32] {
        &self.row_ids
    }

    /// Returns the heap payload retained by the private row-id buffer using
    /// its actual allocation capacity. The inline candidate packet and inline
    /// `Vec` owner are excluded.
    pub fn checked_nested_retained_bytes(&self) -> Option<u128> {
        (self.row_ids.capacity() as u128).checked_mul(core::mem::size_of::<u32>() as u128)
    }
}

/// Encodes the sole canonical candidate packet stream shared by native and
/// browser verifier transports. Callers must pass packets emitted by the
/// actual `WasmBuildProbabilityCandidateProducer`; this codec does not mint
/// candidate authority on its own.
pub fn encode_canonical_wasm_candidate_packet_batch(candidates: &[WasmCandidatePacket]) -> Vec<u8> {
    let row_count = candidates
        .iter()
        .map(|candidate| candidate.row_ids().len())
        .sum::<usize>();
    let mut output = Vec::with_capacity(12 + candidates.len() * 20 + row_count * 4);
    output.extend_from_slice(&CANONICAL_WASM_CANDIDATE_PACKET_MAGIC.to_le_bytes());
    output.extend_from_slice(&CANONICAL_WASM_CANDIDATE_PACKET_WIRE_VERSION.to_le_bytes());
    output.extend_from_slice(&(candidates.len() as u32).to_le_bytes());
    for candidate in candidates {
        output.extend_from_slice(&candidate.ordinal().to_le_bytes());
        output.extend_from_slice(&u32::from(candidate.pass_index()).to_le_bytes());
        output.extend_from_slice(&candidate.target_index().to_le_bytes());
        output.extend_from_slice(&(candidate.row_ids().len() as u32).to_le_bytes());
        for row_id in candidate.row_ids() {
            output.extend_from_slice(&row_id.to_le_bytes());
        }
    }
    output
}

pub fn canonical_wasm_candidate_packet_batch_sha256(candidates: &[WasmCandidatePacket]) -> String {
    format!(
        "{:x}",
        Sha256::digest(encode_canonical_wasm_candidate_packet_batch(candidates))
    )
}

#[cfg(test)]
mod candidate_packet_retained_bytes_tests {
    use super::WasmCandidatePacket;

    #[test]
    fn nested_retained_bytes_counts_private_row_id_capacity_not_length() {
        let mut row_ids = Vec::with_capacity(64);
        row_ids.extend([3_u32, 7]);
        assert!(row_ids.capacity() > row_ids.len());
        let expected =
            (row_ids.capacity() as u128).checked_mul(core::mem::size_of::<u32>() as u128);
        let candidate = WasmCandidatePacket::for_pass(11, 2, 5, row_ids);

        assert_eq!(candidate.checked_nested_retained_bytes(), expected);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WasmDistributedGeometrySummary {
    pub candidate_count: usize,
    pub candidate_digest: u64,
    pub candidate_family_count: Option<u128>,
    pub expanded_nodes: usize,
    pub peak_frontier: usize,
    pub domain_pruned_states: usize,
    pub hall_pruned_states: usize,
    pub column_pruned_states: usize,
    pub component_compositions: usize,
    pub truncated_reason: Option<&'static str>,
    pub backend_execution: WasmDistributedBackendExecution,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WasmDistributedProgress {
    pub geometry_nodes: usize,
    pub candidates: usize,
    pub candidate_family_count: Option<u128>,
    pub build_nodes: usize,
    pub coverage_checks: usize,
    pub pass_index: usize,
    pub pass_count: usize,
    pub layer_index: usize,
    pub layer_count: usize,
    pub layer_done: usize,
    pub layer_total: usize,
}

impl WasmDistributedProgress {
    pub fn merge(&mut self, other: Self) {
        self.geometry_nodes = self.geometry_nodes.saturating_add(other.geometry_nodes);
        self.candidates = self.candidates.saturating_add(other.candidates);
        self.build_nodes = self.build_nodes.saturating_add(other.build_nodes);
        self.coverage_checks = self.coverage_checks.saturating_add(other.coverage_checks);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WasmDistributedBackendExecution {
    Cpu,
    CpuFallback {
        reason: &'static str,
        failure_class: &'static str,
        failure_stage: &'static str,
        discarded_partial_gpu_result: bool,
        original_gpu_result_incomplete: bool,
    },
}

pub enum WasmCandidateProducerAdvance {
    Pending,
    Candidate(WasmCandidatePacket),
    Completed(WasmDistributedGeometrySummary),
    Cancelled,
}

pub struct WasmCpuCandidateProducer {
    session: WasmExactSearchSession,
    preparation_progress_steps: usize,
    candidate_count: usize,
    candidate_digest: u64,
    verification_required: bool,
    finished: bool,
    failed_queue_owner: Option<CompactFailedQueueDistributedOwner>,
}

struct CompactFailedQueueDistributedOwner {
    problem: Arc<SearchProblem>,
    example_limit: usize,
    dispatch_commitment: Option<(usize, u64)>,
    admitted_candidate_count: usize,
    admitted_candidate_commitment: u64,
    allow_completion: bool,
    _terminal_authority: WasmCpuTerminalResourceAuthority,
}

impl WasmCpuCandidateProducer {
    pub fn new(problem: &SearchProblem) -> Result<Self, &'static str> {
        Self::new_typed(problem).map_err(|error| error.reason())
    }

    pub fn new_typed(problem: &SearchProblem) -> Result<Self, WasmCpuSearchError> {
        let verification_required = problem.objective().kind()
            != clearra_core_domain::objective::objective_kind::ObjectiveKind::Tiling;
        Ok(Self {
            session: WasmExactSearchSession::new(problem).map_err(map_typed_error)?,
            preparation_progress_steps: 0,
            candidate_count: 0,
            candidate_digest: 0,
            verification_required,
            finished: false,
            failed_queue_owner: None,
        })
    }

    pub fn new_shared_under_terminal_authority(
        problem: Arc<SearchProblem>,
        checked_external_retained_upper_bound_bytes: u128,
        authority: &WasmCpuTerminalResourceAuthority,
    ) -> Result<Self, WasmCpuSearchError> {
        if !problem.objective().score().requested() {
            return Err(WasmCpuSearchError::InvalidProblem {
                reason: "wasm_terminal_authority_requires_typed_score_producer",
            });
        }
        Ok(Self {
            session: WasmExactSearchSession::new_shared_under_authority(
                problem,
                checked_external_retained_upper_bound_bytes,
                authority,
            )
            .map_err(map_typed_error)?,
            preparation_progress_steps: 0,
            candidate_count: 0,
            candidate_digest: 0,
            verification_required: true,
            finished: false,
            failed_queue_owner: None,
        })
    }

    /// Retains the coordinator's original request owner. Verifiers compute
    /// fragments; only this owner may seal the complete complement.
    pub fn new_failed_queue(
        problem: Arc<SearchProblem>,
        checked_coexisting_bytes: u128,
    ) -> Result<Self, WasmCpuSearchError> {
        let example_limit = compact_pc_failed_queue::validate_problem(&problem)?;
        let external = checked_coexisting_bytes
            .checked_add(problem.checked_pc_family_pointee_retained_bytes().ok_or(
                WasmCpuSearchError::InvalidProblem {
                    reason: "compact_pc_failed_queue_memory_projection_unavailable",
                },
            )?)
            .and_then(|bytes| {
                let inline = core::mem::size_of::<WasmDistributedResultMerger>()
                    .max(core::mem::size_of::<Self>())
                    .checked_sub(core::mem::size_of::<WasmExactSearchSession>())?
                    .checked_add(6 * core::mem::size_of::<usize>())?;
                bytes.checked_add(inline as u128)
            })
            .ok_or(WasmCpuSearchError::InvalidProblem {
                reason: "compact_pc_failed_queue_memory_projection_unavailable",
            })?;
        let terminal_authority = WasmCpuTerminalResourceAuthority::try_acquire_full_capacity()
            .map_err(WasmCpuSearchError::resource_admission)?;
        let session = compact_pc_failed_queue::new_authorized_engine(
            Arc::clone(&problem),
            external,
            &terminal_authority,
            1,
        )?;
        Ok(Self {
            session,
            preparation_progress_steps: 0,
            candidate_count: 0,
            candidate_digest: 0,
            verification_required: true,
            finished: false,
            failed_queue_owner: Some(CompactFailedQueueDistributedOwner {
                problem,
                example_limit,
                dispatch_commitment: None,
                admitted_candidate_count: 0,
                admitted_candidate_commitment: 0,
                allow_completion: true,
                _terminal_authority: terminal_authority,
            }),
        })
    }

    pub fn advance(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<WasmCandidateProducerAdvance, &'static str> {
        if self.finished {
            return Err("wasm_distributed_geometry_already_finished");
        }
        if control.is_cancelled() {
            return Ok(WasmCandidateProducerAdvance::Cancelled);
        }
        let was_preparing = self.session.geometry_target_preparation_pending();
        let advance = self
            .session
            .advance_distributed_geometry(self.candidate_count)
            .map_err(map_error)?;
        if was_preparing {
            self.preparation_progress_steps = self.preparation_progress_steps.saturating_add(1);
        }
        match advance {
            DistributedGeometryAdvance::Pending => Ok(WasmCandidateProducerAdvance::Pending),
            DistributedGeometryAdvance::Candidate {
                target_index,
                row_ids,
                identity_hash,
            } => {
                let ordinal = self
                    .session
                    .current_candidate_ordinal(self.candidate_count)
                    .map_err(map_error)?;
                let ordinal = u64::try_from(ordinal)
                    .map_err(|_| "wasm_distributed_candidate_ordinal_overflow")?;
                self.candidate_count = self
                    .candidate_count
                    .checked_add(1)
                    .ok_or("wasm_distributed_candidate_count_overflow")?;
                if self.failed_queue_owner.is_some() {
                    self.candidate_digest = compact_pc_failed_queue::mix_candidate_commitment(
                        self.candidate_digest,
                        ordinal,
                        identity_hash
                            .ok_or("wasm_distributed_pc_failed_queue_commitment_invalid")?,
                    );
                } else if let Some(identity_hash) = identity_hash {
                    self.candidate_digest = mix_digest(self.candidate_digest, identity_hash);
                }
                let candidate = WasmCandidatePacket::new(ordinal, target_index, row_ids);
                if !self.verification_required {
                    match self
                        .session
                        .process_external_candidate_with_ordinal(
                            candidate.target_index(),
                            candidate.row_ids(),
                            candidate.ordinal(),
                            control,
                        )
                        .map_err(map_error)?
                    {
                        Some(ExactSearchAdvance::Cancelled) => {
                            return Ok(WasmCandidateProducerAdvance::Cancelled);
                        }
                        Some(ExactSearchAdvance::Completed(_)) => {
                            return Err("wasm_tiling_producer_completed_early");
                        }
                        Some(ExactSearchAdvance::Pending) | None => {}
                    }
                    Ok(WasmCandidateProducerAdvance::Pending)
                } else {
                    Ok(WasmCandidateProducerAdvance::Candidate(candidate))
                }
            }
            DistributedGeometryAdvance::ResourceIncomplete(reason) => {
                self.finished = true;
                Ok(WasmCandidateProducerAdvance::Completed(
                    self.session.distributed_geometry_summary(
                        self.candidate_count,
                        self.candidate_digest,
                        Some(reason),
                    ),
                ))
            }
            DistributedGeometryAdvance::Complete => {
                self.finished = true;
                if let Some(owner) = self.failed_queue_owner.as_mut() {
                    owner.dispatch_commitment = Some((self.candidate_count, self.candidate_digest));
                }
                Ok(WasmCandidateProducerAdvance::Completed(
                    self.session.distributed_geometry_summary(
                        self.candidate_count,
                        self.candidate_digest,
                        None,
                    ),
                ))
            }
        }
    }

    pub fn into_merger(self) -> Result<WasmDistributedResultMerger, &'static str> {
        if !self.finished {
            return Err("wasm_distributed_geometry_not_finished");
        }
        let mut merger = WasmDistributedResultMerger::from_session(
            self.session
                .into_distributed_finalizer()
                .map_err(map_error)?,
        );
        merger.failed_queue_owner = self.failed_queue_owner;
        Ok(merger)
    }

    pub fn progress(&self) -> WasmDistributedProgress {
        let mut progress = self.session.distributed_progress();
        progress.geometry_nodes = progress
            .geometry_nodes
            .saturating_add(self.preparation_progress_steps);
        progress.candidates = self.candidate_count;
        progress
    }

    pub fn target_preparation_pending(&self) -> bool {
        self.session.geometry_target_preparation_pending()
    }

    pub const fn verification_required(&self) -> bool {
        self.verification_required
    }
}

pub struct WasmDistributedVerifier {
    session: WasmExactSearchSession,
    finished: bool,
}

impl WasmDistributedVerifier {
    pub(super) fn pc_coverage_snapshot(&mut self) -> Result<Option<Vec<u8>>, &'static str> {
        self.session.pc_coverage_snapshot().map_err(map_error)
    }
    pub(super) fn pc_coverage_hint(&mut self) {
        self.session.pc_coverage_hint();
    }

    pub fn new(problem: &SearchProblem) -> Result<Self, &'static str> {
        Ok(Self {
            session: WasmExactSearchSession::new_external_geometry(problem).map_err(map_error)?,
            finished: false,
        })
    }

    pub fn new_shared_under_terminal_authority(
        problem: Arc<SearchProblem>,
        checked_external_retained_upper_bound_bytes: u128,
        authority: &WasmCpuTerminalResourceAuthority,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            session: WasmExactSearchSession::new_shared_external_verifier_under_authority(
                problem,
                checked_external_retained_upper_bound_bytes,
                authority,
            )
            .map_err(map_error)?,
            finished: false,
        })
    }

    pub fn consume(
        &mut self,
        candidate: &WasmCandidatePacket,
        control: &ExecutionControl,
    ) -> Result<(), &'static str> {
        self.consume_with(control, |session| {
            session.process_external_candidate_with_ordinal(
                candidate.target_index,
                candidate.row_ids(),
                candidate.ordinal,
                control,
            )
        })
    }

    pub(super) fn account_pc_root_skips(
        &mut self,
        stats: super::geometry::PhysicalPrefixStats,
    ) -> Result<(), &'static str> {
        self.session.account_pc_root_skips(stats)
    }
    pub(super) fn pc_root_targets(&self) -> Option<super::geometry::SharedTargetGroups> {
        self.session.pc_root_targets()
    }

    pub(super) fn pc_root_catalog(&self) -> &Arc<GeometryCatalog> {
        self.session.pc_root_catalog()
    }

    pub(super) fn consume_local_pc_root(
        &mut self,
        catalog: &Arc<GeometryCatalog>,
        candidate: GeometryCandidate,
        family_index: u32,
        ordinal: u64,
        control: &ExecutionControl,
    ) -> Result<(), &'static str> {
        self.consume_with(control, |session| {
            session.process_local_pc_root_candidate(
                catalog,
                candidate,
                family_index,
                ordinal,
                control,
            )
        })
    }

    fn consume_with(
        &mut self,
        control: &ExecutionControl,
        process: impl FnOnce(
            &mut WasmExactSearchSession,
        ) -> Result<Option<ExactSearchAdvance>, WasmExactSearchError>,
    ) -> Result<(), &'static str> {
        if self.finished {
            return Err("wasm_distributed_verifier_already_finished");
        }
        // Preserve the direct Rust compatibility API. Browser workers call
        // `advance_preparation` through their resumable runtime before they
        // enter this method, while legacy in-process callers still receive the
        // same complete transaction they did before preparation was deferred.
        while self.preparation_pending() {
            self.advance_preparation(control)?;
        }
        match process(&mut self.session).map_err(map_error)? {
            Some(ExactSearchAdvance::Cancelled) => Err("wasm_cpu_search_cancelled"),
            Some(ExactSearchAdvance::Completed(_)) => {
                Err("wasm_distributed_verifier_completed_early")
            }
            Some(ExactSearchAdvance::Pending) | None => Ok(()),
        }
    }

    /// Observes one committed compact PC candidate without copying its identity.
    /// This is local reducer evidence, not transport, request, or family
    /// authority; in particular it cannot authorize a continuation by itself.
    #[doc(hidden)]
    pub fn consume_with_compact_candidate_commit(
        &mut self,
        candidate: &WasmCandidatePacket,
        control: &ExecutionControl,
        on_committed: impl FnOnce(&WasmCandidatePacket),
    ) -> Result<(), &'static str> {
        let compact = !control.is_cancelled()
            && candidate.pass_index() == 0
            && !candidate.is_extended()
            && candidate.row_ids().len() == 5;
        let before = compact.then(|| self.session.distributed_progress().candidates);
        self.consume(candidate, control)?;
        // A filtered-out candidate can return Ok without reaching the reducer.
        // A failed, cancelled, or early resource terminal returns Err above,
        // possibly after advancing the packing count, and must never commit.
        if before
            .and_then(|count| count.checked_add(1))
            .is_some_and(|expected| {
                self.session.distributed_progress().candidates == expected
                    && !control.is_cancelled()
            })
        {
            on_committed(candidate);
        }
        Ok(())
    }

    pub fn finish(&mut self) -> Result<CoreExecutionResult, &'static str> {
        if self.finished {
            return Err("wasm_distributed_verifier_already_finished");
        }
        self.finished = true;
        match self
            .session
            .complete_distributed_worker()
            .map_err(map_error)?
        {
            ExactSearchAdvance::Completed(result) => Ok(result),
            ExactSearchAdvance::Cancelled => Err("wasm_cpu_search_cancelled"),
            ExactSearchAdvance::Pending => Err("wasm_distributed_verifier_finish_pending"),
        }
    }

    pub fn progress(&self) -> WasmDistributedProgress {
        self.session.distributed_progress()
    }

    pub fn preparation_pending(&self) -> bool {
        self.session.geometry_target_preparation_pending()
    }

    pub fn advance_preparation(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<bool, &'static str> {
        if self.finished {
            return Err("wasm_distributed_verifier_already_finished");
        }
        self.session
            .advance_external_geometry_preparation(control)
            .map_err(map_error)
    }
}

pub struct WasmDistributedResultMerger {
    session: WasmExactSearchSession,
    score_cells: Vec<CorePostProcessScoreCell>,
    score_cells_complete: bool,
    score_worker_candidates: Option<usize>,
    score_profile_id: Option<String>,
    tiling_candidate_count: usize,
    tiling_candidate_family_count: Option<u128>,
    tiling_expanded_nodes: usize,
    tiling_peak_frontier: usize,
    tiling_domain_pruned_states: usize,
    tiling_hall_pruned_states: usize,
    tiling_column_pruned_states: usize,
    tiling_component_compositions: usize,
    // Drop the session's compute child before the coordinator's parent.
    failed_queue_owner: Option<CompactFailedQueueDistributedOwner>,
}

impl WasmDistributedResultMerger {
    pub(super) fn record_pc_root_deferred(&mut self, count: usize) -> Result<(), &'static str> {
        self.session.record_pc_root_deferred(count)
    }

    pub(super) fn from_session(session: WasmExactSearchSession) -> Self {
        Self {
            session,
            score_cells: Vec::new(),
            score_cells_complete: true,
            score_worker_candidates: None,
            score_profile_id: None,
            tiling_candidate_count: 0,
            tiling_candidate_family_count: Some(0),
            tiling_expanded_nodes: 0,
            tiling_peak_frontier: 0,
            tiling_domain_pruned_states: 0,
            tiling_hall_pruned_states: 0,
            tiling_column_pruned_states: 0,
            tiling_component_compositions: 0,
            failed_queue_owner: None,
        }
    }

    pub fn absorb_tiling_chunk(
        &mut self,
        chunk: &super::tiling_parallel::WasmTilingRootChunk,
    ) -> Result<(), &'static str> {
        let applied = self
            .session
            .absorb_packed_tiling_chunk(chunk)
            .map_err(map_error)?;
        if !applied {
            return Ok(());
        }
        self.tiling_candidate_count = self
            .tiling_candidate_count
            .saturating_add(chunk.identities().len());
        self.tiling_candidate_family_count = match (
            self.tiling_candidate_family_count,
            chunk.candidate_family_count(),
        ) {
            (Some(total), Some(value)) => total.checked_add(value),
            _ => None,
        };
        self.tiling_expanded_nodes = self
            .tiling_expanded_nodes
            .saturating_add(chunk.expanded_nodes());
        self.tiling_peak_frontier = self.tiling_peak_frontier.max(chunk.peak_frontier());
        self.tiling_domain_pruned_states = self
            .tiling_domain_pruned_states
            .saturating_add(chunk.domain_pruned_states());
        self.tiling_hall_pruned_states = self
            .tiling_hall_pruned_states
            .saturating_add(chunk.hall_pruned_states());
        self.tiling_column_pruned_states = self
            .tiling_column_pruned_states
            .saturating_add(chunk.column_pruned_states());
        self.tiling_component_compositions = self
            .tiling_component_compositions
            .saturating_add(chunk.component_compositions());
        Ok(())
    }

    pub(super) const fn tiling_candidate_count(&self) -> usize {
        self.tiling_candidate_count
    }

    pub fn tiling_progress(&self) -> Option<WasmDistributedProgress> {
        (self.tiling_candidate_count != 0 || self.tiling_expanded_nodes != 0).then_some(
            WasmDistributedProgress {
                geometry_nodes: self.tiling_expanded_nodes,
                candidates: self.tiling_candidate_count,
                candidate_family_count: self.tiling_candidate_family_count,
                pass_count: 1,
                ..WasmDistributedProgress::default()
            },
        )
    }

    pub fn absorb(&mut self, result: &CoreExecutionResult) -> Result<(), &'static str> {
        if self.absorb_metadata(result, false)? {
            self.session
                .distributed_score_bands
                .extend_from_slice(result.postprocess_score_bands());
            self.score_cells
                .extend(result.postprocess_score_cells().iter().cloned());
        }
        Ok(())
    }

    /// The wire reader owns its decoded results. Transfer the strings after
    /// validating each intact result, without a second allocation per trace.
    pub fn absorb_owned(&mut self, result: CoreExecutionResult) -> Result<(), &'static str> {
        if self.absorb_metadata(&result, true)? {
            if !result.postprocess_score_bands().is_empty() {
                let bands = result.into_postprocess_score_bands();
                if self.session.distributed_score_bands.is_empty() {
                    self.session.distributed_score_bands = bands;
                } else {
                    self.session.distributed_score_bands.extend(bands);
                }
                return Ok(());
            }
            let cells = result.into_postprocess_score_cells();
            if self.score_cells.is_empty() {
                self.score_cells = cells;
            } else {
                self.score_cells.extend(cells);
            }
        }
        Ok(())
    }

    fn absorb_metadata(
        &mut self,
        result: &CoreExecutionResult,
        owned: bool,
    ) -> Result<bool, &'static str> {
        let accepts_summary = self.session.accepts_score_worker_summary();
        // A zero-solution partition has neither representation. Non-empty
        // workers sharing one request must agree on which format they emit.
        if (!result.postprocess_score_bands().is_empty()
            && (!accepts_summary
                || !self.score_cells.is_empty()
                || self.failed_queue_owner.is_some()))
            || (!result.postprocess_score_cells().is_empty()
                && !self.session.distributed_score_bands.is_empty())
        {
            return Err("wasm_distributed_score_representation_mismatch");
        }
        if self.failed_queue_owner.is_some() {
            self.absorb_failed_queue_worker(result)?;
            return Ok(false);
        }
        let profile = result.postprocess_score_profile_id();
        let candidates = if accepts_summary {
            let count = self
                .session
                .validate_score_worker(result)
                .map_err(map_error)?;
            Some(
                self.score_worker_candidates
                    .unwrap_or(0)
                    .checked_add(count)
                    .ok_or("wasm_score_worker_count_overflow")?,
            )
        } else {
            None
        };
        if let Some(profile_id) = profile {
            if self
                .score_profile_id
                .as_deref()
                .is_some_and(|current| current != profile_id)
            {
                return Err("wasm_distributed_score_profile_mismatch");
            }
        }
        if !result.postprocess_score_bands().is_empty() {
            self.session
                .reserve_worker_score_bands(result, owned)
                .map_err(map_error)?;
        }
        self.session
            .absorb_distributed_result(result)
            .map_err(map_error)?;
        self.score_worker_candidates = candidates;
        if let Some(profile_id) = profile {
            self.score_profile_id
                .get_or_insert_with(|| profile_id.to_owned());
            self.score_cells_complete &= result.postprocess_score_cells_complete();
        }
        Ok(profile.is_some())
    }

    fn absorb_failed_queue_worker(
        &mut self,
        result: &CoreExecutionResult,
    ) -> Result<(), &'static str> {
        let owner = self
            .failed_queue_owner
            .as_mut()
            .ok_or("wasm_distributed_pc_failed_queue_owner_missing")?;
        if !std::mem::replace(&mut owner.allow_completion, false) {
            return Err("wasm_distributed_pc_failed_queue_poisoned");
        }
        let count = parse_canonical_unsigned::<usize>(result, "packing_candidate_count")
            .ok_or("wasm_distributed_pc_failed_queue_candidate_count_invalid")?;
        let commitment =
            parse_canonical_unsigned::<u64>(result, "compact_failed_queue_worker_commitment")
                .ok_or("wasm_distributed_pc_failed_queue_commitment_invalid")?;
        if (count == 0 && commitment != 0)
            || result.postprocess_score_profile_id().is_some()
            || result.pc_chance_coverage_evidence().is_some()
        {
            return Err("wasm_distributed_pc_failed_queue_worker_unqualified");
        }
        let next_count = owner
            .admitted_candidate_count
            .checked_add(count)
            .ok_or("wasm_distributed_pc_failed_queue_candidate_count_overflow")?;
        self.session
            .absorb_distributed_result(result)
            .map_err(map_error)?;
        owner.admitted_candidate_count = next_count;
        owner.admitted_candidate_commitment =
            owner.admitted_candidate_commitment.wrapping_add(commitment);
        owner.allow_completion = true;
        Ok(())
    }

    pub(super) fn normalize_pc_root_representative_rank(
        &mut self,
        root_candidate_counts: &[usize],
    ) -> Result<(), &'static str> {
        self.session
            .normalize_distributed_root_representative_rank(root_candidate_counts)
            .map_err(map_error)
    }

    /// Validates borrowed wire/result owners against the merger's live search
    /// session. The caller supplies every external owner that coexists with
    /// decode or absorb plus any not-yet-allocated checked future bytes.
    pub fn validate_external_result_memory(
        &self,
        external_retained_bytes: u128,
        checked_future_bytes: u128,
    ) -> Result<(), &'static str> {
        self.session
            .validate_external_result_memory_with_future(
                external_retained_bytes,
                checked_future_bytes,
            )
            .map_err(map_error)
    }

    /// Validates a terminal public result while this merger still owns the
    /// request-scoped child execution lease. Typed App post-processing uses
    /// this guard for every intermediate/future allocation, then destroys the
    /// merger before constructing the rich host response.
    pub fn validate_public_result_memory_with_future(
        &self,
        result: &CoreExecutionResult,
        checked_future_bytes: u128,
    ) -> Result<(), &'static str> {
        self.session
            .validate_public_result_memory_with_future(result, checked_future_bytes)
            .map_err(map_error)
    }

    pub fn finish(
        &mut self,
        summary: &WasmDistributedGeometrySummary,
        workers_used: usize,
    ) -> Result<CoreExecutionResult, &'static str> {
        if self.failed_queue_owner.is_some() {
            return Err("wasm_distributed_pc_failed_queue_owned_terminal_required");
        }
        self.finish_ordinary(summary, workers_used)
    }

    pub fn finish_failed_queue(
        &mut self,
        summary: &WasmDistributedGeometrySummary,
        workers_used: usize,
        control: &ExecutionControl,
    ) -> Result<(CoreExecutionResult, PcFailedQueueEvidence), WasmCpuSearchError> {
        let invalid = |reason| WasmCpuSearchError::InvalidProblem { reason };
        if control.is_cancelled() {
            return Err(WasmCpuSearchError::Cancelled);
        }
        let owner = self
            .failed_queue_owner
            .as_mut()
            .ok_or_else(|| invalid("wasm_distributed_pc_failed_queue_owner_missing"))?;
        if !std::mem::replace(&mut owner.allow_completion, false)
            || summary.truncated_reason.is_some()
            || owner.dispatch_commitment
                != Some((summary.candidate_count, summary.candidate_digest))
            || owner.admitted_candidate_count != summary.candidate_count
            || owner.admitted_candidate_commitment != summary.candidate_digest
            || !self
                .session
                .compact_failed_queue_rows_fit_candidate_count(summary.candidate_count)
            || !matches!(
                summary.backend_execution,
                WasmDistributedBackendExecution::Cpu
            )
        {
            return Err(invalid(
                "wasm_distributed_pc_failed_queue_transcript_mismatch",
            ));
        }
        let authority = PcFailedQueueExecutionAuthority::new(Arc::clone(&owner.problem));
        let example_limit = owner.example_limit;
        let result = self
            .finish_ordinary(summary, workers_used)
            .map_err(invalid)?;
        let finished =
            compact_pc_failed_queue::finish(&self.session, authority, example_limit, result)?;
        if control.is_cancelled() {
            return Err(WasmCpuSearchError::Cancelled);
        }
        Ok(finished)
    }

    fn finish_ordinary(
        &mut self,
        summary: &WasmDistributedGeometrySummary,
        workers_used: usize,
    ) -> Result<CoreExecutionResult, &'static str> {
        let mut summary = summary.clone();
        if self.tiling_candidate_count != 0 || self.tiling_expanded_nodes != 0 {
            summary.candidate_count = self.tiling_candidate_count;
            summary.candidate_family_count = self.tiling_candidate_family_count;
            summary.expanded_nodes = self.tiling_expanded_nodes;
            summary.peak_frontier = self.tiling_peak_frontier;
            summary.domain_pruned_states = self.tiling_domain_pruned_states;
            summary.hall_pruned_states = self.tiling_hall_pruned_states;
            summary.column_pruned_states = self.tiling_column_pruned_states;
            summary.component_compositions = self.tiling_component_compositions;
        }
        let source = match self.score_worker_candidates {
            Some(count)
                if count == summary.candidate_count
                    && summary.truncated_reason.is_none()
                    && self.score_profile_id.is_some()
                    && self.score_cells_complete =>
            {
                ScoringSource::VerifiedWorkers
            }
            Some(_) => return Err("wasm_score_worker_transcript_incomplete"),
            None if summary.candidate_count != 0 && self.session.accepts_score_worker_summary() => {
                return Err("wasm_score_worker_transcript_missing");
            }
            None => ScoringSource::Local,
        };
        self.session.canonicalize_score_bands().map_err(map_error)?;
        let result = match self
            .session
            .complete_distributed_geometry(&summary, workers_used, source)
            .map_err(map_error)?
        {
            ExactSearchAdvance::Completed(result) => result,
            ExactSearchAdvance::Cancelled => return Err("wasm_cpu_search_cancelled"),
            ExactSearchAdvance::Pending => return Err("wasm_distributed_merge_finish_pending"),
        };
        self.score_cells.sort_unstable();
        self.score_cells.dedup();
        Ok(match self.score_profile_id.take() {
            Some(profile_id) if source == ScoringSource::VerifiedWorkers => result
                .with_verified_distributed_summary(
                    core::mem::take(&mut self.score_cells),
                    core::mem::take(&mut self.session.distributed_score_bands),
                    profile_id,
                ),
            Some(profile_id) => result.with_verified_distributed_postprocess_score_cells(
                core::mem::take(&mut self.score_cells),
                self.score_cells_complete,
                profile_id,
            ),
            None => result,
        })
    }
}

fn parse_canonical_unsigned<T>(result: &CoreExecutionResult, key: &str) -> Option<T>
where
    T: std::str::FromStr + ToString,
{
    let encoded = result.unique_field(key)?;
    let value = encoded.parse::<T>().ok()?;
    (value.to_string() == encoded).then_some(value)
}

pub(super) fn map_error(error: WasmExactSearchError) -> &'static str {
    error.reason()
}

fn map_typed_error(error: WasmExactSearchError) -> WasmCpuSearchError {
    match error {
        WasmExactSearchError::InvalidProblem(reason) => {
            WasmCpuSearchError::InvalidProblem { reason }
        }
        WasmExactSearchError::ResourceAdmission(resource_report) => {
            WasmCpuSearchError::resource_admission(*resource_report)
        }
        WasmExactSearchError::Cancelled => WasmCpuSearchError::Cancelled,
    }
}
