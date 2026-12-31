// SRP rationale: this module has one behavior-level change reason: coordinating bounded,
// deterministic Geometry-root and Build-probability work over the shared WASM tiling-worker
// protocol while preserving its canonical merge and progress evidence.
use std::{collections::VecDeque, sync::Arc};

use clearra_core_domain::execution_cancellation::ExecutionControl;
use clearra_coverage::pattern::weighted_pattern_set::WeightedPatternSet;
use clearra_problem::{BuildProbabilityField, SearchProblem};
use clearra_supply::pattern_universe::{
    MaterializedPatternUniverseStructure, PackingMultisetFamily,
};

use crate::tiling_solution_store::{pack_canonical_tiling_row_ids, PackedTilingRows};

use super::{
    build_probability::merge_symmetry_results,
    catalog::GeometryCatalog,
    distributed::{
        WasmCandidatePacket, WasmCandidateProducerAdvance, WasmDistributedBackendExecution,
        WasmDistributedGeometrySummary, WasmDistributedProgress, WasmDistributedResultMerger,
        WasmDistributedVerifier,
    },
    geometry::{GeometryAdvance, GeometryCandidatePartition, GeometrySearch, PhysicalPrefixMode},
    mix_order_independent_candidate_digest,
    result::{canonical_tiling_rank_by_source, physical_pc_prefix_mode, WasmExactSearchSession},
    uses_order_independent_pc_candidate_digest,
};

const ROOT_ADVANCE_WORK_BUDGET: usize = 32 * 1024;
const PC_ROOT_VERIFY_CANDIDATE_BUDGET: usize = 64;
const PC_ROOT_LOCAL_ORDINAL_BITS: u32 = 32;
const NO_TILING_ROOT: u32 = u32::MAX;
const ROOT_PARTITION_PACKET_V1: u32 = 0x4352_5031;

fn root_partition_count(roots: usize, workers: usize) -> Result<u32, &'static str> {
    if roots == 0 {
        return Err("wasm_tiling_root_set_empty");
    }
    u32::try_from(workers.max(1).div_ceil(roots))
        .map_err(|_| "wasm_tiling_root_partition_count_overflow")
}

fn partitioned_root_count(roots: usize, partitions: u32) -> Result<usize, &'static str> {
    roots
        .checked_mul(partitions as usize)
        .filter(|count| *count <= NO_TILING_ROOT as usize)
        .ok_or("wasm_tiling_root_count_overflow")
}

fn root_packet(
    ordinal: usize,
    pass_index: u8,
    family_index: u32,
    partition_count: u32,
) -> WasmCandidatePacket {
    let descriptor = if partition_count == 1 {
        Vec::new()
    } else {
        vec![
            ROOT_PARTITION_PACKET_V1,
            (ordinal % partition_count as usize) as u32,
            partition_count,
        ]
    };
    WasmCandidatePacket::for_pass(ordinal as u64, pass_index, family_index, descriptor)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WasmPackedTilingIdentity {
    bucket_hash: u64,
    packed_rows: PackedTilingRows,
}

impl WasmPackedTilingIdentity {
    pub const fn new(bucket_hash: u64, packed_rows: PackedTilingRows) -> Self {
        Self {
            bucket_hash,
            packed_rows,
        }
    }

    pub const fn bucket_hash(self) -> u64 {
        self.bucket_hash
    }

    pub const fn packed_rows(self) -> PackedTilingRows {
        self.packed_rows
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WasmTilingRootChunk {
    pass_index: u8,
    root_ordinal: u32,
    chunk_sequence: u32,
    root_complete: bool,
    identities: Vec<WasmPackedTilingIdentity>,
    pc_candidate_summary: Option<(usize, u64)>,
    completed_roots: usize,
    candidate_family_count: Option<u128>,
    expanded_nodes: usize,
    peak_frontier: usize,
    domain_pruned_states: usize,
    hall_pruned_states: usize,
    column_pruned_states: usize,
    component_compositions: usize,
}

impl Default for WasmTilingRootChunk {
    fn default() -> Self {
        Self {
            pass_index: 0,
            root_ordinal: NO_TILING_ROOT,
            chunk_sequence: 0,
            root_complete: false,
            identities: Vec::new(),
            pc_candidate_summary: None,
            completed_roots: 0,
            candidate_family_count: None,
            expanded_nodes: 0,
            peak_frontier: 0,
            domain_pruned_states: 0,
            hall_pruned_states: 0,
            column_pruned_states: 0,
            component_compositions: 0,
        }
    }
}

impl WasmTilingRootChunk {
    #[allow(clippy::too_many_arguments)]
    pub fn from_wire_parts(
        pass_index: u8,
        root_ordinal: u32,
        chunk_sequence: u32,
        root_complete: bool,
        identities: Vec<WasmPackedTilingIdentity>,
        completed_roots: usize,
        candidate_family_count: Option<u128>,
        expanded_nodes: usize,
        peak_frontier: usize,
        domain_pruned_states: usize,
        hall_pruned_states: usize,
        column_pruned_states: usize,
        component_compositions: usize,
    ) -> Self {
        Self {
            pass_index,
            root_ordinal,
            chunk_sequence,
            root_complete,
            identities,
            pc_candidate_summary: None,
            completed_roots,
            candidate_family_count,
            expanded_nodes,
            peak_frontier,
            domain_pruned_states,
            hall_pruned_states,
            column_pruned_states,
            component_compositions,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_pc_root_summary_parts(
        pass_index: u8,
        root_ordinal: u32,
        candidate_count: usize,
        candidate_digest: u64,
        candidate_family_count: Option<u128>,
        expanded_nodes: usize,
        peak_frontier: usize,
        domain_pruned_states: usize,
        hall_pruned_states: usize,
        column_pruned_states: usize,
        component_compositions: usize,
    ) -> Self {
        Self {
            pass_index,
            root_ordinal,
            chunk_sequence: 0,
            root_complete: true,
            identities: Vec::new(),
            pc_candidate_summary: Some((candidate_count, candidate_digest)),
            completed_roots: 1,
            candidate_family_count,
            expanded_nodes,
            peak_frontier,
            domain_pruned_states,
            hall_pruned_states,
            column_pruned_states,
            component_compositions,
        }
    }

    pub const fn pass_index(&self) -> u8 {
        self.pass_index
    }

    pub const fn root_ordinal(&self) -> Option<u32> {
        if self.root_ordinal == NO_TILING_ROOT {
            None
        } else {
            Some(self.root_ordinal)
        }
    }

    pub const fn chunk_sequence(&self) -> u32 {
        self.chunk_sequence
    }

    pub const fn root_complete(&self) -> bool {
        self.root_complete
    }

    pub fn identities(&self) -> &[WasmPackedTilingIdentity] {
        &self.identities
    }

    pub fn into_identities(self) -> Vec<WasmPackedTilingIdentity> {
        self.identities
    }

    pub const fn pc_candidate_summary(&self) -> Option<(usize, u64)> {
        self.pc_candidate_summary
    }

    pub const fn completed_roots(&self) -> usize {
        self.completed_roots
    }

    pub const fn candidate_family_count(&self) -> Option<u128> {
        self.candidate_family_count
    }

    pub const fn expanded_nodes(&self) -> usize {
        self.expanded_nodes
    }

    pub const fn peak_frontier(&self) -> usize {
        self.peak_frontier
    }

    pub const fn domain_pruned_states(&self) -> usize {
        self.domain_pruned_states
    }

    pub const fn hall_pruned_states(&self) -> usize {
        self.hall_pruned_states
    }

    pub const fn column_pruned_states(&self) -> usize {
        self.column_pruned_states
    }

    pub const fn component_compositions(&self) -> usize {
        self.component_compositions
    }

    pub fn is_empty(&self) -> bool {
        self.identities.is_empty()
            && self.pc_candidate_summary.is_none()
            && !self.root_complete
            && self.completed_roots == 0
    }
}

pub enum WasmTilingRootAdvance {
    Pending(WasmTilingRootChunk),
    Completed(WasmTilingRootChunk),
    Cancelled,
}

pub struct WasmTilingRootProducer {
    passes: Vec<TilingRootProducerPass>,
    next_pass: usize,
    build_probability: Option<TilingBuildProbabilityMerge>,
    task_count: usize,
    finished: bool,
    shared_external_retained_upper_bound_bytes: Option<u128>,
}

struct TilingRootProducerPass {
    merger: WasmDistributedResultMerger,
    root_order: Vec<u32>,
    next_root: usize,
    partition_count: u32,
}

struct TilingBuildProbabilityMerge {
    mirror_included: bool,
    mirror_distinct: bool,
    pattern_weights: WeightedPatternSet,
}

pub struct WasmTilingRootResultMerger {
    passes: Vec<WasmDistributedResultMerger>,
    build_probability: Option<TilingBuildProbabilityMerge>,
}

impl WasmTilingRootProducer {
    /// Allocation-free conservative projection for the producer-owned surface
    /// retained outside the shared exact-search session. The typed App
    /// authority includes this value in its fixed external envelope before the
    /// child session is admitted.
    pub fn checked_shared_external_retained_upper_bound(problem: &SearchProblem) -> Option<u128> {
        let universe = problem.piece_source().materialized_universe()?;
        let root_count = universe
            .checked_packing_multiset_family_build_projection(
                problem.exact_pieces()?,
                problem.initial_hold(),
                problem.supply().hold_enabled(),
                super::packing_hold_projection(problem),
                1,
            )?
            .max_group_count;
        (core::mem::size_of::<Self>() as u128)
            .checked_add(core::mem::size_of::<WasmTilingRootResultMerger>() as u128)?
            .checked_add(core::mem::size_of::<TilingRootProducerPass>() as u128)?
            .checked_add(core::mem::size_of::<WasmDistributedResultMerger>() as u128)?
            .checked_add(root_count.checked_mul(core::mem::size_of::<u32>() as u128)?)
    }

    pub fn build_probability_root_count(
        problem: &SearchProblem,
        field: BuildProbabilityField,
    ) -> Result<usize, &'static str> {
        let universe = problem
            .piece_source()
            .materialized_universe()
            .ok_or("wasm_piece_source_not_materialized")?;
        let family_count = universe
            .packing_multiset_family_for_execution(
                field.target_piece_count(),
                problem.initial_hold(),
                problem.supply().hold_enabled(),
                super::packing_hold_projection(problem),
            )
            .len();
        let pass_count = if field.includes_applicable_horizontal_mirror()
            && field.original_only().mirrored_horizontally() != field.original_only()
        {
            2
        } else {
            1
        };
        family_count
            .checked_mul(pass_count)
            .ok_or("wasm_tiling_root_count_overflow")
    }

    pub fn new(problem: &SearchProblem) -> Result<Self, &'static str> {
        Self::new_with_workers(problem, problem.backend_policy().workers())
    }

    pub fn new_with_workers(problem: &SearchProblem, workers: usize) -> Result<Self, &'static str> {
        let session = WasmExactSearchSession::new_external_geometry(problem)
            .map_err(super::distributed::map_error)?;
        Self::from_sessions(vec![session], None, None, workers)
    }

    pub fn new_shared_under_authority(
        problem: std::sync::Arc<SearchProblem>,
        checked_external_retained_upper_bound_bytes: u128,
        authority: &crate::WasmCpuTerminalResourceAuthority,
    ) -> Result<Self, &'static str> {
        let workers = problem.backend_policy().workers();
        Self::new_shared_under_authority_with_workers(
            problem,
            checked_external_retained_upper_bound_bytes,
            authority,
            workers,
        )
    }

    pub fn new_shared_under_authority_with_workers(
        problem: std::sync::Arc<SearchProblem>,
        checked_external_retained_upper_bound_bytes: u128,
        authority: &crate::WasmCpuTerminalResourceAuthority,
        workers: usize,
    ) -> Result<Self, &'static str> {
        let shared_external_retained_upper_bound_bytes =
            Self::checked_shared_external_retained_upper_bound(problem.as_ref())
                .ok_or("wasm_tiling_root_external_retained_projection_unavailable")?;
        let session = WasmExactSearchSession::new_shared_external_geometry_under_authority(
            problem,
            checked_external_retained_upper_bound_bytes,
            authority,
        )
        .map_err(super::distributed::map_error)?;
        Self::from_sessions(
            vec![session],
            None,
            Some(shared_external_retained_upper_bound_bytes),
            workers,
        )
    }

    pub fn new_for_build_probability(
        problem: &SearchProblem,
        field: BuildProbabilityField,
    ) -> Result<Self, &'static str> {
        let mirror_included = field.includes_applicable_horizontal_mirror();
        let original = field.original_only();
        let mirrored = mirror_included.then(|| original.mirrored_horizontally());
        let mirror_distinct = mirrored.is_some_and(|candidate| candidate != original);
        let mut sessions = Vec::with_capacity(usize::from(mirror_distinct) + 1);
        sessions.push(Self::session_for_build_probability_field(
            problem, original,
        )?);
        if let Some(mirrored) = mirrored.filter(|candidate| *candidate != original) {
            sessions.push(Self::session_for_build_probability_field(
                problem, mirrored,
            )?);
        }
        let pattern_weights = problem
            .piece_source()
            .materialized_pattern_weights()
            .ok_or("wasm_piece_source_not_materialized")?
            .clone();
        Self::from_sessions(
            sessions,
            Some(TilingBuildProbabilityMerge {
                mirror_included,
                mirror_distinct,
                pattern_weights,
            }),
            None,
            problem.backend_policy().workers(),
        )
    }

    fn session_for_build_probability_field(
        problem: &SearchProblem,
        field: BuildProbabilityField,
    ) -> Result<WasmExactSearchSession, &'static str> {
        let initial_board = field
            .compact_base_mask()
            .ok_or("wasm_tiling_root_compact_base_missing")?;
        let required_cells = field
            .compact_target_mask()
            .ok_or("wasm_tiling_root_compact_target_missing")?;
        WasmExactSearchSession::new_external_geometry_for_build_probability_on_board(
            problem,
            initial_board,
            required_cells,
        )
        .map_err(super::distributed::map_error)
    }

    fn from_sessions(
        sessions: Vec<WasmExactSearchSession>,
        build_probability: Option<TilingBuildProbabilityMerge>,
        shared_external_retained_upper_bound_bytes: Option<u128>,
        workers: usize,
    ) -> Result<Self, &'static str> {
        let mut passes = Vec::new();
        passes
            .try_reserve_exact(sessions.len())
            .map_err(|_| "wasm_tiling_root_pass_storage_unavailable")?;
        let mut task_count_total = 0_usize;
        for mut session in sessions {
            let root_order = session
                .distributed_tiling_root_order()
                .map_err(super::distributed::map_error)?;
            if root_order.is_empty() {
                return Err("wasm_tiling_root_set_empty");
            }
            // Preserve the existing natural-root fast path once it supplies
            // the pool. A small root set hands out bounded consecutive leaf
            // windows; no Geometry work runs on this management producer.
            let partition_count = root_partition_count(root_order.len(), workers)?;
            let task_count = partitioned_root_count(root_order.len(), partition_count)?;
            task_count_total = task_count_total
                .checked_add(task_count)
                .ok_or("wasm_tiling_root_count_overflow")?;
            session
                .prepare_distributed_tiling_root_runs(task_count)
                .map_err(super::distributed::map_error)?;
            passes.push(TilingRootProducerPass {
                merger: WasmDistributedResultMerger::from_session(
                    session
                        .into_distributed_finalizer()
                        .map_err(super::distributed::map_error)?,
                ),
                root_order,
                next_root: 0,
                partition_count,
            });
        }
        let producer = Self {
            passes,
            next_pass: 0,
            build_probability,
            task_count: task_count_total,
            finished: false,
            shared_external_retained_upper_bound_bytes,
        };
        producer.validate_shared_external_retained_bytes(0)?;
        Ok(producer)
    }

    fn checked_shared_external_retained_bytes(
        &self,
        future_merger_capacity: usize,
    ) -> Option<u128> {
        let mut bytes = (core::mem::size_of::<Self>() as u128)
            .checked_add(core::mem::size_of::<WasmTilingRootResultMerger>() as u128)?
            .checked_add(
                (self.passes.capacity() as u128)
                    .checked_mul(core::mem::size_of::<TilingRootProducerPass>() as u128)?,
            )?
            .checked_add(
                (future_merger_capacity as u128)
                    .checked_mul(core::mem::size_of::<WasmDistributedResultMerger>() as u128)?,
            )?;
        for pass in &self.passes {
            bytes = bytes.checked_add(
                (pass.root_order.capacity() as u128)
                    .checked_mul(core::mem::size_of::<u32>() as u128)?,
            )?;
        }
        Some(bytes)
    }

    fn validate_shared_external_retained_bytes(
        &self,
        future_merger_capacity: usize,
    ) -> Result<(), &'static str> {
        let Some(limit) = self.shared_external_retained_upper_bound_bytes else {
            return Ok(());
        };
        let retained = self
            .checked_shared_external_retained_bytes(future_merger_capacity)
            .ok_or("wasm_tiling_root_external_retained_projection_overflow")?;
        if retained > limit {
            return Err("wasm_tiling_root_external_retained_envelope_exceeded");
        }
        Ok(())
    }

    pub fn advance(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<WasmCandidateProducerAdvance, &'static str> {
        if self.finished {
            return Err("wasm_tiling_root_producer_already_finished");
        }
        if control.is_cancelled() {
            return Ok(WasmCandidateProducerAdvance::Cancelled);
        }
        let pass_count = self.passes.len();
        for offset in 0..pass_count {
            let pass_index = (self.next_pass + offset) % pass_count;
            let pass = &mut self.passes[pass_index];
            if pass.next_root >= pass.root_order.len() * pass.partition_count as usize {
                continue;
            }
            let root_ordinal = pass.next_root;
            let family_index = pass.root_order[root_ordinal / pass.partition_count as usize];
            pass.next_root += 1;
            self.next_pass = (pass_index + 1) % pass_count;
            return Ok(WasmCandidateProducerAdvance::Candidate(root_packet(
                root_ordinal,
                u8::try_from(pass_index).map_err(|_| "wasm_tiling_pass_index_overflow")?,
                family_index,
                pass.partition_count,
            )));
        }
        self.finished = true;
        Ok(WasmCandidateProducerAdvance::Completed(
            WasmDistributedGeometrySummary {
                candidate_count: 0,
                candidate_digest: 0,
                candidate_family_count: Some(0),
                expanded_nodes: 0,
                peak_frontier: 0,
                domain_pruned_states: 0,
                hall_pruned_states: 0,
                column_pruned_states: 0,
                component_compositions: 0,
                truncated_reason: None,
                backend_execution: WasmDistributedBackendExecution::Cpu,
            },
        ))
    }

    pub fn into_merger(self) -> Result<WasmTilingRootResultMerger, &'static str> {
        if !self.finished {
            return Err("wasm_tiling_root_producer_not_finished");
        }
        let mut mergers = Vec::new();
        mergers
            .try_reserve_exact(self.passes.len())
            .map_err(|_| "wasm_tiling_root_merger_storage_unavailable")?;
        self.validate_shared_external_retained_bytes(mergers.capacity())?;
        let Self {
            passes,
            build_probability,
            ..
        } = self;
        for pass in passes {
            mergers.push(pass.merger);
        }
        Ok(WasmTilingRootResultMerger {
            passes: mergers,
            build_probability,
        })
    }

    pub fn absorb(&mut self, chunk: &WasmTilingRootChunk) -> Result<(), &'static str> {
        self.passes
            .get_mut(usize::from(chunk.pass_index()))
            .ok_or("wasm_tiling_root_pass_invalid")?
            .merger
            .absorb_tiling_chunk(chunk)
    }

    pub fn progress(&self) -> WasmDistributedProgress {
        WasmDistributedProgress {
            candidates: self
                .passes
                .iter()
                .map(|pass| pass.merger.tiling_candidate_count())
                .fold(0_usize, usize::saturating_add),
            candidate_family_count: Some(self.task_count as u128),
            coverage_checks: self
                .passes
                .iter()
                .map(|pass| pass.next_root)
                .fold(0_usize, usize::saturating_add),
            pass_count: self.passes.len(),
            ..WasmDistributedProgress::default()
        }
    }

    /// Natural piece-multiset roots, independent of their scheduling windows.
    pub fn root_count(&self) -> usize {
        self.passes.iter().map(|pass| pass.root_order.len()).sum()
    }

    pub const fn task_count(&self) -> usize {
        self.task_count
    }
}

impl WasmTilingRootResultMerger {
    pub fn absorb(&mut self, chunk: &WasmTilingRootChunk) -> Result<(), &'static str> {
        self.passes
            .get_mut(usize::from(chunk.pass_index()))
            .ok_or("wasm_tiling_root_pass_invalid")?
            .absorb_tiling_chunk(chunk)
    }

    pub fn progress(&self) -> Option<WasmDistributedProgress> {
        let mut progress = WasmDistributedProgress {
            pass_count: self.passes.len(),
            ..WasmDistributedProgress::default()
        };
        let mut any = false;
        for pass in &self.passes {
            if let Some(pass_progress) = pass.tiling_progress() {
                progress.merge(pass_progress);
                any = true;
            }
        }
        any.then_some(progress)
    }

    pub fn finish(
        &mut self,
        summary: &WasmDistributedGeometrySummary,
        workers_used: usize,
    ) -> Result<crate::CoreExecutionResult, &'static str> {
        let mut results = Vec::new();
        results
            .try_reserve_exact(self.passes.len())
            .map_err(|_| "wasm_tiling_pass_result_storage_unavailable")?;
        for pass in &mut self.passes {
            results.push(pass.finish(summary, workers_used)?);
        }
        let Some(build_probability) = &self.build_probability else {
            return match results.len() {
                1 => Ok(results.pop().expect("one tiling pass result")),
                _ => Err("wasm_tiling_result_pass_mismatch"),
            };
        };
        if !build_probability.mirror_distinct {
            return match results.len() {
                1 => Ok(results.pop().expect("one build tiling pass result")),
                _ => Err("wasm_tiling_result_pass_mismatch"),
            };
        }
        for result in &mut results {
            let owned = core::mem::replace(
                result,
                crate::CoreExecutionResult::new(Vec::new(), Vec::new()),
            );
            *result = owned.with_replaced_fields(vec![(
                "build_probability_aggregation".to_owned(),
                "tiling".to_owned(),
            )]);
        }
        merge_symmetry_results(
            results,
            build_probability.mirror_included,
            build_probability.mirror_distinct,
            &build_probability.pattern_weights,
            false,
        )
        .map_err(super::distributed::map_error)
    }
}

/// Root-task producer for the common all-solutions PC path. Unlike the legacy
/// candidate producer, this coordinator sends one canonical multiset root to a
/// browser worker. The worker owns both geometry enumeration and verification,
/// so coordinator-side candidate serialization cannot starve the worker pool.
pub struct WasmPcRootProducer {
    merger: WasmDistributedResultMerger,
    root_order: Vec<u32>,
    next_root: usize,
    partition_count: u32,
    task_count: usize,
    digest: PcRootDigestAccumulator,
    check_worker_digest: bool,
    finished: bool,
}

/// PC result merger paired with compact per-root geometry summaries. Worker
/// result packets carry buildability evidence; each root summary carries the
/// exact candidate count, optional multiset digest, and geometry metrics without moving
/// the complete candidate stream through the coordinator.
pub struct WasmPcRootResultMerger {
    merger: WasmDistributedResultMerger,
    digest: PcRootDigestAccumulator,
    worker_candidate_count: usize,
    worker_candidate_digest: u64,
    check_worker_digest: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PcRootChunkCommit {
    candidate_count: usize,
    candidate_digest: u64,
    candidate_family_count: Option<u128>,
    expanded_nodes: usize,
    peak_frontier: usize,
    domain_pruned_states: usize,
    hall_pruned_states: usize,
    column_pruned_states: usize,
    component_compositions: usize,
}

impl PcRootChunkCommit {
    fn from_chunk(chunk: &WasmTilingRootChunk) -> Result<Self, &'static str> {
        if chunk.chunk_sequence() != 0
            || !chunk.root_complete()
            || chunk.completed_roots() != 1
            || !chunk.identities().is_empty()
        {
            return Err("wasm_pc_root_summary_shape_invalid");
        }
        let (candidate_count, candidate_digest) = chunk
            .pc_candidate_summary()
            .ok_or("wasm_pc_root_candidate_summary_missing")?;
        Ok(Self {
            candidate_count,
            candidate_digest,
            candidate_family_count: chunk.candidate_family_count(),
            expanded_nodes: chunk.expanded_nodes(),
            peak_frontier: chunk.peak_frontier(),
            domain_pruned_states: chunk.domain_pruned_states(),
            hall_pruned_states: chunk.hall_pruned_states(),
            column_pruned_states: chunk.column_pruned_states(),
            component_compositions: chunk.component_compositions(),
        })
    }
}

#[derive(Debug, Default)]
struct PcRootDigestRun {
    commit: Option<PcRootChunkCommit>,
}

impl PcRootDigestRun {
    fn absorb(
        &mut self,
        chunk: &WasmTilingRootChunk,
    ) -> Result<Option<PcRootChunkCommit>, &'static str> {
        let candidate = PcRootChunkCommit::from_chunk(chunk)?;
        if let Some(committed) = self.commit {
            return (committed == candidate)
                .then_some(None)
                .ok_or("wasm_pc_root_summary_replay_mismatch");
        }
        self.commit = Some(candidate);
        Ok(Some(candidate))
    }

    fn terminal_commit(&self) -> Result<PcRootChunkCommit, &'static str> {
        self.commit.ok_or("wasm_pc_root_terminal_chunk_missing")
    }
}

struct PcRootDigestAccumulator {
    roots: Vec<PcRootDigestRun>,
    committed_candidate_count: usize,
    completed_roots: usize,
}

impl PcRootDigestAccumulator {
    fn new(root_count: usize) -> Result<Self, &'static str> {
        let mut roots = Vec::new();
        roots
            .try_reserve_exact(root_count)
            .map_err(|_| "wasm_pc_root_run_storage_unavailable")?;
        roots.resize_with(root_count, PcRootDigestRun::default);
        Ok(Self {
            roots,
            committed_candidate_count: 0,
            completed_roots: 0,
        })
    }

    fn absorb(&mut self, chunk: &WasmTilingRootChunk) -> Result<(), &'static str> {
        if chunk.pass_index() != 0 {
            return Err("wasm_pc_root_pass_invalid");
        }
        let root = chunk
            .root_ordinal()
            .and_then(|ordinal| self.roots.get_mut(ordinal as usize))
            .ok_or("wasm_pc_root_ordinal_invalid")?;
        if let Some(commit) = root.absorb(chunk)? {
            self.committed_candidate_count = self
                .committed_candidate_count
                .checked_add(commit.candidate_count)
                .ok_or("wasm_pc_root_candidate_count_overflow")?;
            self.completed_roots = self
                .completed_roots
                .checked_add(1)
                .ok_or("wasm_pc_root_completed_count_overflow")?;
        }
        Ok(())
    }

    fn progress(&self) -> WasmDistributedProgress {
        WasmDistributedProgress {
            candidates: self.committed_candidate_count,
            candidate_family_count: Some(self.roots.len() as u128),
            coverage_checks: self.completed_roots,
            pass_count: 1,
            ..WasmDistributedProgress::default()
        }
    }

    fn root_candidate_counts(&self) -> Result<Vec<usize>, &'static str> {
        let mut counts = Vec::new();
        counts
            .try_reserve_exact(self.roots.len())
            .map_err(|_| "wasm_pc_root_count_storage_unavailable")?;
        for root in &self.roots {
            counts.push(root.terminal_commit()?.candidate_count);
        }
        Ok(counts)
    }

    fn summary(
        &self,
        base: &WasmDistributedGeometrySummary,
    ) -> Result<WasmDistributedGeometrySummary, &'static str> {
        let mut candidate_count = 0_usize;
        let mut candidate_digest = 0_u64;
        let mut candidate_family_count = Some(0_u128);
        let mut expanded_nodes = 0_usize;
        let mut peak_frontier = 0_usize;
        let mut domain_pruned_states = 0_usize;
        let mut hall_pruned_states = 0_usize;
        let mut column_pruned_states = 0_usize;
        let mut component_compositions = 0_usize;
        for root in &self.roots {
            let terminal = root.terminal_commit()?;
            candidate_count = candidate_count
                .checked_add(terminal.candidate_count)
                .ok_or("wasm_pc_root_candidate_count_overflow")?;
            candidate_digest = candidate_digest.wrapping_add(terminal.candidate_digest);
            candidate_family_count = match (candidate_family_count, terminal.candidate_family_count)
            {
                (Some(total), Some(value)) => total.checked_add(value),
                _ => None,
            };
            expanded_nodes = expanded_nodes.saturating_add(terminal.expanded_nodes);
            peak_frontier = peak_frontier.max(terminal.peak_frontier);
            domain_pruned_states =
                domain_pruned_states.saturating_add(terminal.domain_pruned_states);
            hall_pruned_states = hall_pruned_states.saturating_add(terminal.hall_pruned_states);
            column_pruned_states =
                column_pruned_states.saturating_add(terminal.column_pruned_states);
            component_compositions =
                component_compositions.saturating_add(terminal.component_compositions);
        }
        if candidate_count != self.committed_candidate_count
            || self.completed_roots != self.roots.len()
        {
            return Err("wasm_pc_root_transcript_incomplete");
        }
        Ok(WasmDistributedGeometrySummary {
            candidate_count,
            candidate_digest,
            candidate_family_count,
            expanded_nodes,
            peak_frontier,
            domain_pruned_states,
            hall_pruned_states,
            column_pruned_states,
            component_compositions,
            truncated_reason: base.truncated_reason,
            backend_execution: base.backend_execution.clone(),
        })
    }
}

/// If an empty Hold must place all original draws, each complete bag
/// contributes exactly one of every kind. A partial last bag contributes
/// at most one more. A six-draw remainder is deliberately excluded: the
/// inferred seventh piece can enter play in place of a retained piece.
pub(super) fn terminal_bag_inventory(problem: &SearchProblem) -> Option<(u8, u8)> {
    let initial = problem.initial_hold();
    if !problem.supply().projects_unplaced_lookahead()
        || initial.cursor() != 0
        || !initial.hold_empty()
        || initial.hold_piece().is_some()
    {
        return None;
    }
    let universe = problem.piece_source().materialized_universe()?;
    let (draws, ends) = universe.canonical_bag_permutations()?;
    if problem.exact_pieces() != Some(draws)
        || draws == 0
        || draws > 64
        || draws % 7 == 6
        || !super::standard_bag_coverage::StandardBagCoverage::supports(universe, initial)
        || (ends != 0
            && (1..=draws).any(|n| (ends & (1 << (n - 1)) != 0) != (n == draws || n % 7 == 0)))
    {
        return None;
    }
    Some(((draws / 7) as u8, draws.div_ceil(7) as u8))
}

pub(super) fn outside_inventory((min, max): (u8, u8), counts: [u8; 7]) -> bool {
    counts.into_iter().any(|count| count < min || count > max)
}

/// Prefer broad inventories that cover the fewest previously visited
/// one-draw supersets. This only permutes independent tasks.
#[cfg(feature = "placement-dependency-pc")]
pub(super) fn prioritize_pc_roots(
    roots: &mut [u32],
    draws: usize,
    counts: impl Fn(u32) -> [u8; 7],
) {
    let rem = draws % 7;
    if rem == 0 {
        return;
    }
    let q = (draws / 7) as u8;
    let broad = |root| {
        let mut mask = 0usize;
        for (i, n) in counts(root).into_iter().enumerate() {
            if n == q + 1 {
                mask |= 1 << i;
            } else if n != q {
                return None;
            }
        }
        (mask.count_ones() as usize + 1 == rem).then_some(mask)
    };
    let supersets = |mask: usize| {
        (0..7)
            .map(move |i| mask | (1 << i))
            .filter(move |&m| m != mask)
    };
    let mut visits = [0usize; 128];
    for head in 0..roots.len() {
        let Some((offset, mask)) = roots[head..]
            .iter()
            .enumerate()
            .filter_map(|(i, &r)| Some((i, broad(r)?)))
            .min_by_key(|&(_, mask)| {
                supersets(mask).fold((0usize, 0usize), |(n, t), m| {
                    (n + usize::from(visits[m] != 0), t + visits[m])
                })
            })
        else {
            break;
        };
        roots[head..=head + offset].rotate_right(1);
        for m in supersets(mask) {
            visits[m] += 1;
        }
    }
}

impl WasmPcRootProducer {
    pub fn supports(problem: &SearchProblem) -> bool {
        // A root worker owns only one natural multiset search, so it cannot
        // enforce a request-wide limit without a coordinator round trip for
        // every search step. Keep explicitly bounded requests on the existing
        // global producer path instead of silently turning a global cap into
        // one cap per root (or ignoring it altogether).
        (uses_order_independent_pc_candidate_digest(problem)
            || super::supports_digest_free_pc_roots(problem))
            && problem.budget().max_nodes() == 0
            && problem.backend_request().max_candidates() == 0
            && problem.backend_request().max_frontier_states() == 0
            && problem.backend_request().max_memory_mib().is_none()
            && !consumes_complete_standard_bag_source(problem)
    }

    pub fn new(problem: &SearchProblem) -> Result<Self, &'static str> {
        Self::new_with_workers(problem, problem.backend_policy().workers())
    }

    pub fn new_with_workers(problem: &SearchProblem, workers: usize) -> Result<Self, &'static str> {
        if !Self::supports(problem) {
            return Err("wasm_pc_root_problem_unsupported");
        }
        let session = WasmExactSearchSession::new_external_geometry(problem)
            .map_err(super::distributed::map_error)?;
        let root_order = session
            .distributed_pc_root_order()
            .map_err(super::distributed::map_error)?;
        if root_order.is_empty() {
            return Err("wasm_pc_root_set_empty");
        }
        let partition_count = root_partition_count(root_order.len(), workers)?;
        let task_count = partitioned_root_count(root_order.len(), partition_count)?;
        let digest = PcRootDigestAccumulator::new(task_count)?;
        let check_worker_digest = problem.retains_candidate_digest();
        let merger = WasmDistributedResultMerger::from_session(
            session
                .into_distributed_finalizer()
                .map_err(super::distributed::map_error)?,
        );
        Ok(Self {
            merger,
            root_order,
            next_root: 0,
            partition_count,
            task_count,
            digest,
            check_worker_digest,
            finished: false,
        })
    }

    pub fn advance(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<WasmCandidateProducerAdvance, &'static str> {
        if self.finished {
            return Err("wasm_pc_root_producer_already_finished");
        }
        if control.is_cancelled() {
            return Ok(WasmCandidateProducerAdvance::Cancelled);
        }
        if let Some(family_index) = self
            .root_order
            .get(self.next_root / self.partition_count as usize)
            .copied()
        {
            // Scheduling never renumbers roots, receipts or witnesses.
            let stride = self.partition_count as usize;
            let ordinal = family_index as usize * stride + self.next_root % stride;
            self.next_root += 1;
            return Ok(WasmCandidateProducerAdvance::Candidate(root_packet(
                ordinal,
                0,
                family_index,
                self.partition_count,
            )));
        }
        self.finished = true;
        Ok(WasmCandidateProducerAdvance::Completed(
            WasmDistributedGeometrySummary {
                candidate_count: 0,
                candidate_digest: 0,
                candidate_family_count: Some(0),
                expanded_nodes: 0,
                peak_frontier: 0,
                domain_pruned_states: 0,
                hall_pruned_states: 0,
                column_pruned_states: 0,
                component_compositions: 0,
                truncated_reason: None,
                backend_execution: WasmDistributedBackendExecution::Cpu,
            },
        ))
    }

    pub fn absorb(&mut self, chunk: &WasmTilingRootChunk) -> Result<(), &'static str> {
        self.digest.absorb(chunk)
    }

    pub fn into_merger(self) -> Result<WasmPcRootResultMerger, &'static str> {
        if !self.finished {
            return Err("wasm_pc_root_producer_not_finished");
        }
        Ok(WasmPcRootResultMerger {
            merger: self.merger,
            digest: self.digest,
            worker_candidate_count: 0,
            worker_candidate_digest: 0,
            check_worker_digest: self.check_worker_digest,
        })
    }

    pub fn progress(&self) -> WasmDistributedProgress {
        let mut progress = self.digest.progress();
        progress.geometry_nodes = self.next_root;
        progress
    }

    pub fn root_count(&self) -> usize {
        self.root_order.len()
    }

    pub const fn task_count(&self) -> usize {
        self.task_count
    }
}

// Complete standard bags with an initially empty hold have exactly one piece
// multiset when every supplied piece is placed. They may still have many exact
// candidates. Keep them on the streaming CPU producer so its verifier pool can
// process those candidates in parallel. This predicate must be shared by the
// producer and separately initialized Web verifiers: their packet kinds cannot
// be selected independently. No catalog or family allocation is needed here.
fn consumes_complete_standard_bag_source(problem: &SearchProblem) -> bool {
    let Some(universe) = problem.piece_source().materialized_universe() else {
        return false;
    };
    let MaterializedPatternUniverseStructure::Standard7BagLexicographic { sequence_len } =
        universe.structure()
    else {
        return false;
    };
    let target_cells = usize::from(problem.initial_board().width())
        .saturating_mul(usize::from(problem.visible_height()))
        .saturating_sub(problem.initial_board().occupied_mask().count_ones() as usize);
    sequence_len > 0
        && sequence_len.is_multiple_of(7)
        && problem.initial_hold().hold_empty()
        && target_cells == usize::from(sequence_len) * 4
}

impl WasmPcRootResultMerger {
    pub fn absorb_root_chunk(&mut self, chunk: &WasmTilingRootChunk) -> Result<(), &'static str> {
        self.digest.absorb(chunk)
    }

    pub fn absorb(&mut self, result: &crate::CoreExecutionResult) -> Result<(), &'static str> {
        let count_value = result
            .unique_field("packing_candidate_count")
            .ok_or("wasm_pc_root_worker_candidate_count_invalid")?;
        let count = count_value
            .parse::<usize>()
            .ok()
            .filter(|count| count.to_string() == count_value)
            .ok_or("wasm_pc_root_worker_candidate_count_invalid")?;
        let digest = if self.check_worker_digest {
            if result.unique_field("packing_candidate_set_digest_calculated") != Some("true") {
                return Err("wasm_pc_root_worker_candidate_digest_missing");
            }
            let value = result
                .unique_field("packing_candidate_set_digest")
                .filter(|value| value.len() == 16)
                .ok_or("wasm_pc_root_worker_candidate_digest_invalid")?;
            let parsed = u64::from_str_radix(value, 16)
                .ok()
                .filter(|parsed| format!("{parsed:016x}") == value)
                .ok_or("wasm_pc_root_worker_candidate_digest_invalid")?;
            Some(parsed)
        } else {
            None
        };
        // The underlying merger validates the complete worker scalar and
        // identity evidence before this compact cross-transcript total is
        // committed.
        let deferred = result
            .unique_field("pc_deferred_memberships")
            .and_then(|v| {
                v.parse::<usize>()
                    .ok()
                    .filter(|n| *n <= count && n.to_string() == v)
            })
            .ok_or("wasm_pc_root_deferred_count_invalid")?;
        self.merger.absorb(result)?;
        self.merger.record_pc_root_deferred(deferred)?;
        self.worker_candidate_count = self
            .worker_candidate_count
            .checked_add(count)
            .ok_or("wasm_pc_root_worker_candidate_count_overflow")?;
        if let Some(digest) = digest {
            self.worker_candidate_digest = self.worker_candidate_digest.wrapping_add(digest);
        }
        Ok(())
    }

    pub fn validate_external_result_memory(
        &self,
        external_retained_bytes: u128,
        checked_future_bytes: u128,
    ) -> Result<(), &'static str> {
        self.merger
            .validate_external_result_memory(external_retained_bytes, checked_future_bytes)
    }

    pub fn validate_public_result_memory_with_future(
        &self,
        result: &crate::CoreExecutionResult,
        checked_future_bytes: u128,
    ) -> Result<(), &'static str> {
        self.merger
            .validate_public_result_memory_with_future(result, checked_future_bytes)
    }

    pub fn progress(&self) -> Option<WasmDistributedProgress> {
        Some(self.digest.progress())
    }

    pub fn finish(
        &mut self,
        base: &WasmDistributedGeometrySummary,
        workers_used: usize,
    ) -> Result<crate::CoreExecutionResult, &'static str> {
        let root_candidate_counts = self.digest.root_candidate_counts()?;
        let summary = self.digest.summary(base)?;
        if self.worker_candidate_count != summary.candidate_count
            || (self.check_worker_digest
                && self.worker_candidate_digest != summary.candidate_digest)
        {
            return Err("wasm_pc_root_worker_candidate_summary_mismatch");
        }
        self.merger
            .normalize_pc_root_representative_rank(&root_candidate_counts)?;
        self.merger.finish(&summary, workers_used)
    }
}

#[derive(Clone, Copy)]
struct TilingRootTask {
    pass_index: u8,
    ordinal: u32,
    family_index: u32,
    partition_index: u32,
    partition_count: u32,
}

struct ActiveTilingRoot {
    task: TilingRootTask,
    search: GeometrySearch,
    partition: Option<GeometryCandidatePartition>,
    identities: Vec<WasmPackedTilingIdentity>,
    pc_candidate_count: usize,
    pc_candidate_digest: u64,
}

struct CompletedTilingRoot {
    task: TilingRootTask,
    identities: Vec<WasmPackedTilingIdentity>,
    pc_candidate_summary: Option<(usize, u64)>,
    next_offset: usize,
    chunk_sequence: u32,
    candidate_family_count: Option<u128>,
    expanded_nodes: usize,
    peak_frontier: usize,
    domain_pruned_states: usize,
    hall_pruned_states: usize,
    column_pruned_states: usize,
    component_compositions: usize,
}

pub struct WasmTilingRootWorker {
    problem: SearchProblem,
    passes: Vec<TilingRootWorkerPass>,
    pc_verifier: Option<WasmDistributedVerifier>,
    pending_roots: VecDeque<TilingRootTask>,
    active_root: Option<ActiveTilingRoot>,
    completed_root: Option<CompletedTilingRoot>,
    candidate_count: usize,
    completed_roots: usize,
    expanded_nodes: usize,
    peak_frontier: usize,
}

enum WorkerRootFamily {
    Pc(super::geometry::SharedTargetGroups),
    Tiling(PackingMultisetFamily),
}

impl WorkerRootFamily {
    fn len(&self) -> usize {
        match self {
            Self::Pc(groups) => groups.targets().len(),
            Self::Tiling(family) => family.len(),
        }
    }
}

struct TilingRootWorkerPass {
    catalog: Arc<GeometryCatalog>,
    canonical_rank_by_source: Vec<u32>,
    family: WorkerRootFamily,
    pc_prefix_mode: PhysicalPrefixMode,
}

impl WasmTilingRootWorker {
    pub fn coverage_snapshot(&mut self) -> Result<Option<Vec<u8>>, &'static str> {
        match self.pc_verifier.as_mut() {
            Some(v) => v.pc_coverage_snapshot(),
            None => Ok(None),
        }
    }
    pub fn coverage_hint(&mut self) {
        if let Some(v) = self.pc_verifier.as_mut() {
            v.pc_coverage_hint();
        }
    }

    pub fn new(problem: &SearchProblem) -> Result<Self, &'static str> {
        if problem.objective().kind()
            != clearra_core_domain::objective::objective_kind::ObjectiveKind::Tiling
        {
            return Err("wasm_tiling_root_worker_requires_tiling_objective");
        }
        super::ensure_connected_kick_profile(problem).map_err(super::distributed::map_error)?;
        let catalog = GeometryCatalog::compile(problem).map_err(super::distributed::map_error)?;
        Self::with_catalogs(problem, vec![Arc::new(catalog)], None)
    }

    pub fn new_for_pc_unique(problem: &SearchProblem) -> Result<Self, &'static str> {
        if !WasmPcRootProducer::supports(problem) {
            return Err("wasm_pc_root_worker_problem_unsupported");
        }
        super::ensure_connected_kick_profile(problem).map_err(super::distributed::map_error)?;
        let verifier = WasmDistributedVerifier::new(problem)?;
        let catalog = Arc::clone(verifier.pc_root_catalog());
        Self::with_catalogs(problem, vec![catalog], Some(verifier))
    }

    pub fn new_for_build_probability(
        problem: &SearchProblem,
        field: BuildProbabilityField,
    ) -> Result<Self, &'static str> {
        if problem.objective().kind()
            != clearra_core_domain::objective::objective_kind::ObjectiveKind::Tiling
        {
            return Err("wasm_tiling_root_worker_requires_tiling_objective");
        }
        super::ensure_connected_kick_profile(problem).map_err(super::distributed::map_error)?;
        let mirror_included = field.includes_applicable_horizontal_mirror();
        let original = field.original_only();
        let mut fields = vec![original];
        if let Some(mirrored) = mirror_included
            .then(|| original.mirrored_horizontally())
            .filter(|candidate| *candidate != original)
        {
            fields.push(mirrored);
        }
        let mut catalogs = Vec::new();
        catalogs
            .try_reserve_exact(fields.len())
            .map_err(|_| "wasm_tiling_root_pass_storage_unavailable")?;
        for field in fields {
            let initial_board = field
                .compact_base_mask()
                .ok_or("wasm_tiling_root_compact_base_missing")?;
            let required_cells = field
                .compact_target_mask()
                .ok_or("wasm_tiling_root_compact_target_missing")?;
            catalogs.push(Arc::new(
                GeometryCatalog::compile_for_build_probability_on_board(
                    problem,
                    initial_board,
                    required_cells,
                )
                .map_err(super::distributed::map_error)?,
            ));
        }
        Self::with_catalogs(problem, catalogs, None)
    }

    fn with_catalogs(
        problem: &SearchProblem,
        catalogs: Vec<Arc<GeometryCatalog>>,
        pc_verifier: Option<WasmDistributedVerifier>,
    ) -> Result<Self, &'static str> {
        let universe = problem
            .piece_source()
            .materialized_universe()
            .ok_or("wasm_piece_source_not_materialized")?;
        let mut passes = Vec::new();
        passes
            .try_reserve_exact(catalogs.len())
            .map_err(|_| "wasm_tiling_root_pass_storage_unavailable")?;
        for catalog in catalogs {
            let canonical_rank_by_source = if pc_verifier.is_some() {
                Vec::new()
            } else {
                canonical_tiling_rank_by_source(&catalog).map_err(super::distributed::map_error)?
            };
            let pc_prefix_mode = if pc_verifier.is_some() {
                physical_pc_prefix_mode(problem, &catalog)
            } else {
                PhysicalPrefixMode::Disabled
            };
            let family = if let Some(groups) = pc_verifier
                .as_ref()
                .and_then(WasmDistributedVerifier::pc_root_targets)
            {
                WorkerRootFamily::Pc(groups)
            } else {
                let target_piece_count = catalog.required_cells().count_ones() as usize / 4;
                WorkerRootFamily::Tiling(universe.packing_multiset_family_for_execution(
                    target_piece_count,
                    problem.initial_hold(),
                    problem.supply().hold_enabled(),
                    super::packing_hold_projection(problem),
                ))
            };
            if family.len() == 0 {
                return Err("wasm_supply_has_no_reachable_piece_multiset");
            }
            passes.push(TilingRootWorkerPass {
                catalog,
                canonical_rank_by_source,
                family,
                pc_prefix_mode,
            });
        }
        Ok(Self {
            problem: problem.clone(),
            passes,
            pc_verifier,
            pending_roots: VecDeque::new(),
            active_root: None,
            completed_root: None,
            candidate_count: 0,
            completed_roots: 0,
            expanded_nodes: 0,
            peak_frontier: 0,
        })
    }

    pub fn enqueue(&mut self, roots: &[(u8, u32, u32)]) -> Result<(), &'static str> {
        self.pending_roots
            .try_reserve(roots.len())
            .map_err(|_| "wasm_tiling_root_queue_storage_unavailable")?;
        for (pass_index, ordinal, family_index) in roots.iter().copied() {
            let pass = self
                .passes
                .get(usize::from(pass_index))
                .ok_or("wasm_tiling_root_pass_invalid")?;
            if family_index as usize >= pass.family.len() {
                return Err("wasm_tiling_root_index_invalid");
            }
            self.pending_roots.push_back(TilingRootTask {
                pass_index,
                ordinal,
                family_index,
                partition_index: 0,
                partition_count: 1,
            });
        }
        Ok(())
    }

    pub fn enqueue_packets(&mut self, packets: &[WasmCandidatePacket]) -> Result<(), &'static str> {
        self.pending_roots
            .try_reserve(packets.len())
            .map_err(|_| "wasm_tiling_root_queue_storage_unavailable")?;
        for packet in packets {
            let pass = self
                .passes
                .get(usize::from(packet.pass_index()))
                .ok_or("wasm_tiling_root_pass_invalid")?;
            if packet.target_index() as usize >= pass.family.len() {
                return Err("wasm_tiling_root_index_invalid");
            }
            let ordinal = u32::try_from(packet.ordinal())
                .ok()
                .filter(|ordinal| *ordinal != NO_TILING_ROOT)
                .ok_or("wasm_tiling_root_ordinal_overflow")?;
            let (partition_index, partition_count) = match packet.row_ids() {
                [] => (0, 1),
                [ROOT_PARTITION_PACKET_V1, index, count]
                    if *count >= 2 && *index < *count && ordinal % *count == *index =>
                {
                    (*index, *count)
                }
                _ => return Err("wasm_tiling_root_partition_descriptor_invalid"),
            };
            self.pending_roots.push_back(TilingRootTask {
                pass_index: packet.pass_index(),
                ordinal,
                family_index: packet.target_index(),
                partition_index,
                partition_count,
            });
        }
        Ok(())
    }

    pub fn advance(
        &mut self,
        identity_capacity: usize,
        control: &ExecutionControl,
    ) -> Result<WasmTilingRootAdvance, &'static str> {
        if control.is_cancelled() {
            return Ok(WasmTilingRootAdvance::Cancelled);
        }
        if self.completed_root.is_some() {
            return self.emit_completed_root(identity_capacity);
        }
        if let Some(verifier) = self.pc_verifier.as_mut() {
            if verifier.preparation_pending() {
                verifier.advance_preparation(control)?;
                return Ok(WasmTilingRootAdvance::Pending(
                    WasmTilingRootChunk::default(),
                ));
            }
        }

        let mut verified_candidates = 0_usize;
        for work in 0..ROOT_ADVANCE_WORK_BUDGET {
            if work & 1023 == 0 && control.is_cancelled() {
                return Ok(WasmTilingRootAdvance::Cancelled);
            }
            if self.active_root.is_none() {
                let Some(task) = self.pending_roots.pop_front() else {
                    return Ok(WasmTilingRootAdvance::Completed(
                        WasmTilingRootChunk::default(),
                    ));
                };
                let pass = self
                    .passes
                    .get(usize::from(task.pass_index))
                    .ok_or("wasm_tiling_root_pass_invalid")?;
                let mut search = match &pass.family {
                    WorkerRootFamily::Pc(groups) => GeometrySearch::new_shared(
                        pass.catalog.required_cells(),
                        &groups.single_root(task.family_index as usize)?,
                    ),
                    WorkerRootFamily::Tiling(family) => {
                        let group = family
                            .single_group(task.family_index as usize)
                            .ok_or("wasm_tiling_root_index_invalid")?;
                        let universe = self
                            .problem
                            .piece_source()
                            .materialized_universe()
                            .ok_or("wasm_piece_source_not_materialized")?;
                        GeometrySearch::new(universe, &group, pass.catalog.required_cells(), false)
                            .map_err(super::distributed::map_error)?
                    }
                };
                let partition = if task.partition_count == 1 {
                    // Whole roots can account for skipped leaves exactly. A
                    // window still uses its own raw skip/take cursor.
                    search.enable_physical_prefix_pruning(pass.pc_prefix_mode);
                    None
                } else {
                    Some(GeometryCandidatePartition::new(
                        task.partition_index,
                        task.partition_count,
                    )?)
                };
                self.active_root = Some(ActiveTilingRoot {
                    task,
                    search,
                    partition,
                    identities: Vec::new(),
                    pc_candidate_count: 0,
                    pc_candidate_digest: 0,
                });
            }

            let pc_root = self.pc_verifier.is_some();
            let active = self
                .active_root
                .as_mut()
                .ok_or("wasm_tiling_root_search_missing")?;
            let pass = self
                .passes
                .get(usize::from(active.task.pass_index))
                .ok_or("wasm_tiling_root_pass_invalid")?;
            let advance = match active.partition.as_mut() {
                Some(partition) => active.search.advance_partitioned(&pass.catalog, partition),
                None => active.search.advance(&pass.catalog),
            };
            match advance {
                GeometryAdvance::Pending => {
                    if active.partition.is_none()
                        && active.search.candidate_family_count().is_some()
                        && active.search.physical_prefix_mode() == PhysicalPrefixMode::SkipSubtrees
                        && active.search.raw_candidate_progress() == Some(0)
                        && terminal_bag_inventory(&self.problem).is_some_and(|limits| {
                            active.search.target(0).is_some_and(|target| {
                                outside_inventory(limits, target.key.counts())
                            })
                        })
                    {
                        active.search.skip_unsupplied_root();
                    }
                }
                GeometryAdvance::ResourceIncomplete(reason) => return Err(reason),
                GeometryAdvance::Candidate(candidate) => {
                    if let Some(verifier) = self.pc_verifier.as_mut() {
                        // Match the serial allow-list boundary before committing
                        // any rank, candidate count or digest to the receipt.
                        if !self.problem.allows_solution_identity(&candidate.identity) {
                            continue;
                        }
                        let rank = active
                            .search
                            .candidate_ordinal(active.pc_candidate_count)
                            .map_err(super::distributed::map_error)?;
                        let local_ordinal = u32::try_from(rank)
                            .map_err(|_| "wasm_pc_root_local_ordinal_overflow")?;
                        active.pc_candidate_count = active
                            .pc_candidate_count
                            .checked_add(1)
                            .ok_or("wasm_pc_root_candidate_count_overflow")?;
                        if self.problem.retains_candidate_digest() {
                            active.pc_candidate_digest = mix_order_independent_candidate_digest(
                                active.pc_candidate_digest,
                                candidate.identity.bucket_hash(),
                            );
                        }
                        let ordinal = (u64::from(active.task.ordinal)
                            << PC_ROOT_LOCAL_ORDINAL_BITS)
                            | u64::from(local_ordinal);
                        verifier.consume_local_pc_root(
                            &pass.catalog,
                            candidate,
                            active.task.family_index,
                            ordinal,
                            control,
                        )?;
                        verified_candidates = verified_candidates.saturating_add(1);
                    } else {
                        let packed_rows = pack_canonical_tiling_row_ids(
                            candidate.row_ids(),
                            &pass.canonical_rank_by_source,
                        )
                        .ok_or("wasm_tiling_root_identity_invalid")?;
                        if active.identities.len() == active.identities.capacity() {
                            active
                                .identities
                                .try_reserve(identity_capacity.max(1))
                                .map_err(|_| "wasm_tiling_root_identity_storage_unavailable")?;
                        }
                        // The wire format keeps a fixed-width hash slot;
                        // exact identity and replay checks use packed rows.
                        let hash = if self.problem.retains_candidate_digest() {
                            candidate.identity.bucket_hash()
                        } else {
                            0
                        };
                        active
                            .identities
                            .push(WasmPackedTilingIdentity::new(hash, packed_rows));
                    }
                    self.candidate_count = self.candidate_count.saturating_add(1);
                    if pc_root && verified_candidates >= PC_ROOT_VERIFY_CANDIDATE_BUDGET {
                        return Ok(WasmTilingRootAdvance::Pending(
                            WasmTilingRootChunk::default(),
                        ));
                    }
                }
                GeometryAdvance::Complete => {
                    let mut active = self
                        .active_root
                        .take()
                        .ok_or("wasm_tiling_root_search_missing")?;
                    if active.search.physical_prefix_mode() == PhysicalPrefixMode::SkipSubtrees {
                        let stats = active.search.physical_prefix_stats();
                        let raw = active
                            .pc_candidate_count
                            .checked_add(stats.skipped_candidates)
                            .ok_or("wasm_pc_root_candidate_count_overflow")?;
                        if active.search.raw_candidate_progress() != Some(raw)
                            || active.search.candidate_family_count() != Some(raw as u128)
                        {
                            return Err("wasm_pc_root_candidate_count_mismatch");
                        }
                        self.pc_verifier
                            .as_mut()
                            .ok_or("wasm_pc_root_verifier_missing")?
                            .account_pc_root_skips(stats)?;
                        self.candidate_count = self
                            .candidate_count
                            .saturating_add(stats.skipped_candidates);
                        active.pc_candidate_count = raw;
                    } else if !pc_root {
                        active
                            .identities
                            .sort_unstable_by_key(|identity| identity.packed_rows());
                        active
                            .identities
                            .dedup_by_key(|identity| identity.packed_rows());
                    }
                    let completed = active.search;
                    self.completed_roots = self.completed_roots.saturating_add(1);
                    self.expanded_nodes = self
                        .expanded_nodes
                        .saturating_add(completed.expanded_nodes());
                    self.peak_frontier = self.peak_frontier.max(completed.peak_frontier());
                    self.completed_root = Some(CompletedTilingRoot {
                        task: active.task,
                        identities: active.identities,
                        pc_candidate_summary: pc_root
                            .then_some((active.pc_candidate_count, active.pc_candidate_digest)),
                        next_offset: 0,
                        chunk_sequence: 0,
                        candidate_family_count: completed.candidate_family_count(),
                        expanded_nodes: completed.expanded_nodes(),
                        peak_frontier: completed.peak_frontier(),
                        domain_pruned_states: completed.domain_pruned_states(),
                        hall_pruned_states: completed.hall_pruned_states(),
                        column_pruned_states: completed.column_pruned_states(),
                        component_compositions: completed.component_compositions(),
                    });
                    return self.emit_completed_root(identity_capacity);
                }
            }
        }
        Ok(WasmTilingRootAdvance::Pending(
            WasmTilingRootChunk::default(),
        ))
    }

    fn emit_completed_root(
        &mut self,
        identity_capacity: usize,
    ) -> Result<WasmTilingRootAdvance, &'static str> {
        let completed = self
            .completed_root
            .as_mut()
            .ok_or("wasm_tiling_completed_root_missing")?;
        if let Some((candidate_count, candidate_digest)) = completed.pc_candidate_summary {
            if !completed.identities.is_empty()
                || completed.next_offset != 0
                || completed.chunk_sequence != 0
            {
                return Err("wasm_pc_root_summary_state_invalid");
            }
            let chunk = WasmTilingRootChunk::from_pc_root_summary_parts(
                completed.task.pass_index,
                completed.task.ordinal,
                candidate_count,
                candidate_digest,
                completed.candidate_family_count,
                completed.expanded_nodes,
                completed.peak_frontier,
                completed.domain_pruned_states,
                completed.hall_pruned_states,
                completed.column_pruned_states,
                completed.component_compositions,
            );
            self.completed_root = None;
            return if self.has_pending_work() {
                Ok(WasmTilingRootAdvance::Pending(chunk))
            } else {
                Ok(WasmTilingRootAdvance::Completed(chunk))
            };
        }
        let begin = completed.next_offset;
        let end = begin
            .saturating_add(identity_capacity.max(1))
            .min(completed.identities.len());
        let root_complete = end == completed.identities.len();
        let mut identities = Vec::new();
        identities
            .try_reserve_exact(end - begin)
            .map_err(|_| "wasm_tiling_root_chunk_storage_unavailable")?;
        identities.extend_from_slice(&completed.identities[begin..end]);
        let chunk = WasmTilingRootChunk {
            pass_index: completed.task.pass_index,
            root_ordinal: completed.task.ordinal,
            chunk_sequence: completed.chunk_sequence,
            root_complete,
            identities,
            pc_candidate_summary: None,
            completed_roots: usize::from(root_complete),
            candidate_family_count: if root_complete {
                completed.candidate_family_count
            } else {
                Some(0)
            },
            expanded_nodes: usize::from(root_complete) * completed.expanded_nodes,
            peak_frontier: usize::from(root_complete) * completed.peak_frontier,
            domain_pruned_states: usize::from(root_complete) * completed.domain_pruned_states,
            hall_pruned_states: usize::from(root_complete) * completed.hall_pruned_states,
            column_pruned_states: usize::from(root_complete) * completed.column_pruned_states,
            component_compositions: usize::from(root_complete) * completed.component_compositions,
        };
        completed.next_offset = end;
        completed.chunk_sequence = completed
            .chunk_sequence
            .checked_add(1)
            .ok_or("wasm_tiling_root_chunk_sequence_overflow")?;
        if root_complete {
            self.completed_root = None;
        }
        if self.has_pending_work() {
            Ok(WasmTilingRootAdvance::Pending(chunk))
        } else {
            Ok(WasmTilingRootAdvance::Completed(chunk))
        }
    }

    pub fn has_pending_work(&self) -> bool {
        self.active_root.is_some()
            || self.completed_root.is_some()
            || !self.pending_roots.is_empty()
    }

    pub fn progress(&self) -> WasmDistributedProgress {
        let verifier_progress = self.pc_verifier.as_ref().map_or_else(
            WasmDistributedProgress::default,
            WasmDistributedVerifier::progress,
        );
        WasmDistributedProgress {
            geometry_nodes: self.expanded_nodes.saturating_add(
                self.active_root
                    .as_ref()
                    .map_or(0, |active| active.search.expanded_nodes()),
            ),
            candidates: self.candidate_count,
            candidate_family_count: self.passes.iter().try_fold(0_u128, |total, pass| {
                total.checked_add(pass.family.len() as u128)
            }),
            build_nodes: verifier_progress.build_nodes,
            coverage_checks: self.completed_roots,
            pass_count: self.passes.len(),
            ..WasmDistributedProgress::default()
        }
    }

    pub fn finish_pc(&mut self) -> Result<crate::CoreExecutionResult, &'static str> {
        if self.has_pending_work() {
            return Err("wasm_pc_root_worker_finish_pending");
        }
        self.pc_verifier
            .as_mut()
            .ok_or("wasm_pc_root_verifier_missing")?
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WasmCpuSearchBackend;
    use clearra_core_domain::execution_cancellation::ExecutionControl;
    use clearra_core_domain::piece::piece_kind::PieceKind;
    use clearra_objectives::policy::objective_policy::ObjectivePolicy;
    use clearra_pc_graph::request::{
        PcCountPolicy, PcExecutionPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery,
        PieceWindow,
    };
    use clearra_problem::{ProblemCompiler, SearchProblem};
    use clearra_supply::queue::fixed_sequence::FixedSequence;
    use std::collections::BTreeSet;

    fn o_query(height: u16, occupied: u64, pieces: usize) -> PcScenarioQuery {
        PcScenarioQuery::new(
            PcScenarioBoard::standard_10(height, occupied),
            PcQueueInput::fixed_sequence(FixedSequence::new(vec![PieceKind::O; pieces])),
            PieceWindow::new(pieces),
        )
        .with_allow_hold(false)
        .with_exact_pieces(Some(pieces))
        .with_min_remaining_queue(0)
        .with_count_policy(PcCountPolicy::CountUnique)
        .with_retained_trace_limit(1)
        .with_execution_policy(
            PcExecutionPolicy::mvp_default()
                .with_workers(1)
                .with_worker_hardware_limit(1),
        )
    }

    fn drain_worker(worker: &mut WasmTilingRootWorker) -> Vec<WasmTilingRootChunk> {
        let mut chunks = Vec::new();
        let control = ExecutionControl::default();
        for _ in 0..1_000 {
            let chunk = match worker.advance(17, &control).expect("bounded root advance") {
                WasmTilingRootAdvance::Pending(chunk) | WasmTilingRootAdvance::Completed(chunk) => {
                    chunk
                }
                WasmTilingRootAdvance::Cancelled => panic!("unexpected cancellation"),
            };
            if !chunk.is_empty() {
                chunks.push(chunk);
            }
            if !worker.has_pending_work() {
                return chunks;
            }
        }
        panic!("small root-window fixture exceeded its finite advance bound");
    }

    fn o_tiling_problem(height: u16, occupied: u64, pieces: usize) -> SearchProblem {
        ProblemCompiler::compile_scenario_pc_tiling(
            &o_query(height, occupied, pieces).with_objective(ObjectivePolicy::tiling()),
        )
        .expect("small typed tiling fixture")
    }

    fn tiling_with_partitions(
        problem: &SearchProblem,
        workers: usize,
        expected_count: usize,
    ) -> crate::CoreExecutionResult {
        // This tests real task production/worker/merge code sequentially, so
        // the CI host does not need eight physical or admitted compute slots.
        let control = ExecutionControl::default();
        let mut producer = WasmTilingRootProducer::new_with_workers(problem, workers).unwrap();
        assert_eq!(producer.root_count(), 1);
        assert_eq!(producer.task_count(), workers);
        let mut packets = Vec::new();
        let summary = loop {
            match producer.advance(&control).unwrap() {
                WasmCandidateProducerAdvance::Candidate(packet) => packets.push(packet),
                WasmCandidateProducerAdvance::Completed(summary) => break summary,
                _ => panic!("management-only root source must not search"),
            }
        };
        assert_eq!(packets.len(), workers);
        assert_eq!(producer.progress().geometry_nodes, 0);
        let mut identities = BTreeSet::new();
        let mut nonempty = 0;
        let mut family_count = 0_u128;
        let mut completed = 0;
        // Reverse task completion preserves per-task chunk order and exercises
        // the existing canonical run merger independently of arrival order.
        for packet in packets.into_iter().rev() {
            let mut worker = WasmTilingRootWorker::new(problem).unwrap();
            worker.enqueue_packets(&[packet]).unwrap();
            let chunks = drain_worker(&mut worker);
            let emitted = chunks
                .iter()
                .map(|chunk| chunk.identities().len())
                .sum::<usize>();
            nonempty += usize::from(emitted != 0);
            for chunk in chunks {
                completed += chunk.completed_roots();
                family_count += chunk.candidate_family_count().unwrap();
                for identity in chunk.identities() {
                    assert_eq!(identity.bucket_hash(), 0, "TilingOnly omits the digest");
                    assert!(identities.insert(identity.packed_rows()), "windows overlap");
                }
                producer.absorb(&chunk).unwrap();
                let before_replay = producer.progress().candidates;
                producer
                    .absorb(&chunk)
                    .expect("identical receipt replay is idempotent");
                assert_eq!(producer.progress().candidates, before_replay);
                let mut changed = chunk.clone();
                changed.expanded_nodes = changed.expanded_nodes.saturating_add(1);
                assert!(
                    producer.absorb(&changed).is_err(),
                    "changed receipt must fail closed"
                );
            }
        }
        assert_eq!(
            completed, workers,
            "empty windows also commit terminal receipts"
        );
        assert_eq!(identities.len(), expected_count);
        assert_eq!(family_count, expected_count as u128);
        assert_eq!(nonempty, workers.min(expected_count));
        let mut merger = producer.into_merger().unwrap();
        merger.finish(&summary, workers).unwrap()
    }

    #[test]
    fn tiling_root_windows_match_small_canonical_family_and_empty_ranges() {
        for (height, pieces, count, expected_hash) in [
            (2, 5, 1, "cts1:21fffe814548e2c1"),
            (4, 10, 243, "cts1:6e75b2a9f36fe5a2"),
        ] {
            let problem = o_tiling_problem(height, 0, pieces);
            let mut serial_keys = None;
            for workers in [1, 2, 8] {
                let result = tiling_with_partitions(&problem, workers, count);
                let store = result
                    .tiling_solution_page_store()
                    .expect("canonical page store");
                assert_eq!(store.len(), count);
                assert_eq!(store.normalized_hash(), expected_hash);
                let keys = store.page_keys(0, count).unwrap();
                assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
                if let Some(reference) = &serial_keys {
                    assert_eq!(
                        &keys, reference,
                        "ordered canonical family at {workers} tasks"
                    );
                } else {
                    serial_keys = Some(keys);
                }
            }
        }
    }

    #[test]
    fn terminal_inventory_preserves_spare_and_inferred_draws() {
        use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
        let compile = |expression, count, pieces, board| {
            let query = PcScenarioQuery::new(
                PcScenarioBoard::standard_10(4, board),
                PcQueueInput::pattern_expression(
                    QueuePatternExpression::parse(expression, count).unwrap(),
                ),
                PieceWindow::new(pieces),
            )
            .with_allow_hold(true)
            .with_exact_pieces(Some(pieces))
            .with_count_policy(PcCountPolicy::CountUnique);
            ProblemCompiler::compile_scenario_pc(&query)
                .unwrap()
                .without_candidate_digest()
        };
        let exact = compile("P7P3", 1_058_400, 10, 0);
        let limits = terminal_bag_inventory(&exact).expect("exact original draw inventory");
        #[cfg(feature = "placement-dependency-pc")]
        {
            use super::super::symbolic_prefix_orders::SourcePrefixConstraint;
            assert_eq!(
                SourcePrefixConstraint::terminal_block_size(&exact),
                Some(30_240)
            );
            for other in [
                compile("P7P4", 4_233_600, 10, 0),
                compile("P6", 5_040, 6, 0xffff),
            ] {
                assert_eq!(SourcePrefixConstraint::terminal_block_size(&other), None);
            }
        }
        assert!(!outside_inventory(limits, [1, 1, 1, 1, 2, 2, 2]));
        assert!(outside_inventory(limits, [0, 1, 1, 2, 2, 2, 2]));
        assert!(terminal_bag_inventory(&compile("P7P4", 4_233_600, 10, 0)).is_none());
        assert!(terminal_bag_inventory(&compile("P6", 5_040, 6, 0xffff)).is_none());
    }

    #[test]
    fn pc_root_expression_respects_ordered_digest_and_full_bag_boundaries() {
        use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
        let policy = PcExecutionPolicy::mvp_default()
            .with_workers(1)
            .with_worker_hardware_limit(1)
            .with_precompute_build_dependencies(false);
        let query = PcScenarioQuery::new(
            PcScenarioBoard::standard_10(4, 0),
            PcQueueInput::pattern_expression(
                QueuePatternExpression::parse("P7P4", 4_233_600).unwrap(),
            ),
            PieceWindow::new(10),
        )
        .with_allow_hold(true)
        .with_exact_pieces(Some(10))
        .with_count_policy(PcCountPolicy::CountUnique)
        .with_execution_policy(policy);
        let ordered = ProblemCompiler::compile_scenario_pc(&query).unwrap();
        assert!(!WasmPcRootProducer::supports(&ordered));
        let product = ordered.without_candidate_digest();
        assert!(WasmPcRootProducer::supports(&product));
        assert!(!uses_order_independent_pc_candidate_digest(&product));
        let producer = WasmPcRootProducer::new_with_workers(&product, 7).unwrap();
        assert!(producer.root_count() >= 7);
        assert_eq!(producer.root_count(), producer.task_count());
        // Browser realms do not contend for a single process-local lease.
        drop(producer);
        let verifier = WasmTilingRootWorker::new_for_pc_unique(&product).unwrap();
        assert_eq!(
            verifier.passes[0].pc_prefix_mode,
            PhysicalPrefixMode::SkipSubtrees
        );
    }

    #[test]
    fn pc_root_local_certificate_matches_revalidated_external_packet() {
        let problem = pc_root_problem(
            PcExecutionPolicy::mvp_default()
                .with_workers(1)
                .with_worker_hardware_limit(1)
                .with_precompute_build_dependencies(false),
            false,
        )
        .with_output_policy(clearra_problem::SearchOutputPolicy::Trace);
        let control = ExecutionControl::default();
        let mut worker = WasmTilingRootWorker::new_for_pc_unique(&problem).unwrap();
        let pass = &worker.passes[0];
        assert_eq!(pass.pc_prefix_mode, PhysicalPrefixMode::MarkCandidates);
        assert!(Arc::ptr_eq(
            &pass.catalog,
            worker.pc_verifier.as_ref().unwrap().pc_root_catalog()
        ));

        // Find the one O cavity in the full family, independently of the
        // single-group enumerator's remapping of its local target zero.
        let WorkerRootFamily::Pc(groups) = &pass.family else {
            panic!("expected shared PC targets")
        };
        let mut geometry = GeometrySearch::new_shared(pass.catalog.required_cells(), groups);
        geometry.enable_physical_prefix_pruning(PhysicalPrefixMode::MarkCandidates);
        let mut leaf = loop {
            match geometry.advance(&pass.catalog) {
                GeometryAdvance::Pending => {}
                GeometryAdvance::Candidate(leaf) => break leaf,
                _ => panic!("expected the O cavity"),
            }
        };
        assert!(leaf.ilc_dependency_checked());
        let family = leaf.target_index;
        leaf.target_index = 0;
        let ordinal = 3_u64 << PC_ROOT_LOCAL_ORDINAL_BITS;
        let mut external = WasmDistributedVerifier::new(&problem).unwrap();
        assert_eq!(
            external.consume_local_pc_root(&pass.catalog, leaf, family, ordinal, &control),
            Err("wasm_pc_root_candidate_origin_invalid")
        );
        assert_eq!(
            external.consume(
                &WasmCandidatePacket::new(ordinal, family, vec![u32::MAX]),
                &control
            ),
            Err("wasm_distributed_geometry_candidate_invalid")
        );
        assert_eq!(external.progress().candidates, 0);
        external
            .consume(
                &WasmCandidatePacket::new(ordinal, family, leaf.row_ids().to_vec()),
                &control,
            )
            .unwrap();
        let reference = external.finish().unwrap();
        worker.enqueue(&[(0, 3, family)]).unwrap();
        let chunks = drain_worker(&mut worker);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].pc_candidate_summary().unwrap().0, 1);
        let local = worker.finish_pc().unwrap();
        for field in [
            "packing_candidate_count",
            "packing_candidate_set_digest",
            "unique_solution_count",
            "representative_candidate_ordinal",
        ] {
            assert_eq!(local.field(field), reference.field(field), "{field}");
        }
        assert_eq!(
            local.coverage_pattern_words(),
            reference.coverage_pattern_words()
        );
        assert_eq!(
            local.normalized_solution_identities(),
            reference.normalized_solution_identities()
        );
        assert_eq!(local.path_steps(), reference.path_steps());
        #[cfg(feature = "placement-dependency-pc")]
        {
            assert_eq!(reference.usize_field("candidate_ilc_checks"), Some(1));
            assert_eq!(
                reference.usize_field("candidate_ilc_reused_prefix_certificates"),
                Some(0)
            );
            assert_eq!(local.usize_field("candidate_ilc_checks"), Some(0));
            assert_eq!(
                local.usize_field("candidate_ilc_reused_prefix_certificates"),
                Some(1)
            );
        }
    }

    #[test]
    fn pc_root_incomplete_union_cannot_publish_a_deferred_result() {
        let problem = pc_root_problem(
            PcExecutionPolicy::mvp_default()
                .with_workers(1)
                .with_worker_hardware_limit(1),
            false,
        )
        .without_candidate_digest();
        let control = ExecutionControl::default();
        let mut producer = WasmPcRootProducer::new_with_workers(&problem, 1).unwrap();
        let mut worker = WasmTilingRootWorker::new_for_pc_unique(&problem).unwrap();
        let summary = loop {
            match producer.advance(&control).unwrap() {
                WasmCandidateProducerAdvance::Candidate(packet) => {
                    worker.enqueue_packets(&[packet]).unwrap()
                }
                WasmCandidateProducerAdvance::Completed(summary) => break summary,
                _ => panic!("root production is control-only"),
            }
        };
        for chunk in drain_worker(&mut worker) {
            producer.absorb(&chunk).unwrap();
        }
        let result = worker
            .finish_pc()
            .unwrap()
            .with_replaced_fields(vec![("pc_deferred_memberships".into(), "1".into())]);
        let mut merger = producer.into_merger().unwrap();
        merger.absorb(&result).unwrap();
        assert!(matches!(
            merger.finish(&summary, 1),
            Err("wasm_pc_root_incomplete_union")
        ));
    }

    #[cfg(feature = "placement-dependency-pc")]
    #[test]
    fn pc_root_priority_permutations_do_not_drop_an_inventory() {
        let counts = [
            [0, 2, 2, 2, 2, 1, 1],
            [2, 2, 2, 1, 1, 1, 1],
            [2, 2, 1, 2, 1, 1, 1],
            [1, 1, 1, 2, 2, 2, 1],
        ];
        let mut roots = [0, 1, 2, 3];
        prioritize_pc_roots(&mut roots, 11, |i| counts[i as usize]);
        assert_eq!(roots, [1, 3, 2, 0]);
        roots.sort_unstable();
        assert_eq!(roots, [0, 1, 2, 3]);
    }

    #[test]
    fn pc_root_windows_preserve_filtered_ordinal_and_physical_results() {
        for (filtered_empty, omit_digest) in [(false, false), (true, false), (false, true)] {
            // The PC root path requires Standard7Bag coverage. This existing
            // one-lock fixture has seven natural roots and only the O cavity
            // is buildable; N=8 splits each root into two ordinal windows.
            let problem = pc_root_problem(
                PcExecutionPolicy::mvp_default()
                    .with_workers(1)
                    .with_worker_hardware_limit(1),
                filtered_empty,
            );
            assert!(WasmPcRootProducer::supports(&problem));
            let control = ExecutionControl::default();
            let reference = WasmCpuSearchBackend::execute_with_control(&problem, &control).unwrap();
            let problem = if omit_digest {
                problem.without_candidate_digest()
            } else {
                problem
            };
            let expected_count = if filtered_empty { "0" } else { "1" };
            assert_eq!(
                reference.field("packing_candidate_count"),
                Some(expected_count)
            );
            assert_eq!(
                reference.field("unique_solution_count"),
                Some(expected_count)
            );
            for (workers, expected_tasks) in [(1, 7), (2, 7), (8, 14)] {
                let mut producer = WasmPcRootProducer::new_with_workers(&problem, workers).unwrap();
                assert_eq!(producer.root_count(), 7);
                assert_eq!(producer.task_count(), expected_tasks);
                let mut packets = Vec::new();
                let summary = loop {
                    match producer.advance(&control).unwrap() {
                        WasmCandidateProducerAdvance::Candidate(packet) => packets.push(packet),
                        WasmCandidateProducerAdvance::Completed(summary) => break summary,
                        _ => panic!("root production is control-only"),
                    }
                };
                assert_eq!(packets.len(), expected_tasks);
                let mut results = Vec::new();
                for packet in packets.into_iter().rev() {
                    let mut worker = WasmTilingRootWorker::new_for_pc_unique(&problem).unwrap();
                    worker.enqueue_packets(&[packet]).unwrap();
                    for chunk in drain_worker(&mut worker) {
                        if omit_digest {
                            assert_eq!(chunk.pc_candidate_summary().unwrap().1, 0);
                        }
                        producer.absorb(&chunk).unwrap();
                        producer
                            .absorb(&chunk)
                            .expect("same PC summary replay is idempotent");
                    }
                    results.push(worker.finish_pc().unwrap());
                }
                let mut merger = producer.into_merger().unwrap();
                for result in results {
                    merger.absorb(&result).unwrap();
                }
                let result = merger.finish(&summary, workers).unwrap();
                let expected_digest = if omit_digest {
                    Some("not-calculated")
                } else {
                    reference.field("packing_candidate_set_digest")
                };
                assert_eq!(
                    result.field("packing_candidate_set_digest"),
                    expected_digest
                );
                for field in [
                    "packing_candidate_count",
                    "unique_solution_count",
                    "normalized_solution_set_hash",
                ] {
                    assert_eq!(
                        result.field(field),
                        reference.field(field),
                        "{field}, workers={workers}"
                    );
                }
                assert_eq!(
                    result.normalized_solution_keys(),
                    reference.normalized_solution_keys()
                );
                assert_eq!(result.path_steps(), reference.path_steps());
            }
        }
    }

    #[test]
    fn root_partition_descriptors_fail_closed_and_keep_multiroot_fast_path() {
        assert_eq!(root_partition_count(9, 8), Ok(1));
        assert_eq!(root_partition_count(1, 8), Ok(8));
        assert!(root_partition_count(0, 8).is_err());
        assert!(partitioned_root_count(usize::MAX, 2).is_err());
        let problem = o_tiling_problem(2, 0, 5);
        let mut worker = WasmTilingRootWorker::new(&problem).unwrap();
        for payload in [
            vec![ROOT_PARTITION_PACKET_V1, 0, 0],
            vec![ROOT_PARTITION_PACKET_V1, 2, 2],
            vec![ROOT_PARTITION_PACKET_V1, 1, 2],
            vec![ROOT_PARTITION_PACKET_V1 + 1, 0, 2],
        ] {
            assert!(worker
                .enqueue_packets(&[WasmCandidatePacket::new(0, 0, payload)])
                .is_err());
            assert!(!worker.has_pending_work());
        }
        let mut producer = WasmTilingRootProducer::new_with_workers(&problem, 8).unwrap();
        let WasmCandidateProducerAdvance::Candidate(packet) =
            producer.advance(&ExecutionControl::default()).unwrap()
        else {
            panic!("first bounded window");
        };
        worker.enqueue_packets(&[packet]).unwrap();
        let cancelled = ExecutionControl::default();
        cancelled.cancellation.handle().cancel();
        assert!(matches!(
            worker.advance(17, &cancelled).unwrap(),
            WasmTilingRootAdvance::Cancelled
        ));
        assert_eq!(worker.progress().geometry_nodes, 0);
        assert_eq!(worker.progress().candidates, 0);
    }

    fn pc_root_problem(policy: PcExecutionPolicy, filtered_empty: bool) -> SearchProblem {
        let mut query = PcScenarioQuery::new(
            PcScenarioBoard::standard_10(2, 0xf3fcf),
            PcQueueInput::standard_7_bag(),
            PieceWindow::new(1),
        )
        .with_exact_pieces(Some(1))
        .with_count_policy(PcCountPolicy::CountUnique)
        .with_execution_policy(policy);
        if filtered_empty {
            query = query.with_allowed_colored_solution_identities(std::iter::empty());
        }
        ProblemCompiler::compile_scenario_pc(&query).expect("two-line root PC problem")
    }

    #[test]
    fn pc_root_distribution_refuses_request_wide_resource_caps() {
        assert!(WasmPcRootProducer::supports(&pc_root_problem(
            PcExecutionPolicy::mvp_default(),
            false,
        )));
        for policy in [
            PcExecutionPolicy::mvp_default().with_max_nodes(1),
            PcExecutionPolicy::mvp_default().with_max_candidates(1),
            PcExecutionPolicy::mvp_default().with_max_frontier_states(1),
            PcExecutionPolicy::mvp_default().with_max_memory_mib(Some(1)),
        ] {
            assert!(!WasmPcRootProducer::supports(&pc_root_problem(
                policy, false,
            )));
        }
    }

    #[test]
    fn pc_root_distribution_filters_before_count_digest_and_rank() {
        let problem = pc_root_problem(
            PcExecutionPolicy::mvp_default()
                .with_workers(1)
                .with_worker_hardware_limit(1),
            true,
        );
        let control = ExecutionControl::default();
        let serial = WasmCpuSearchBackend::execute_with_control(&problem, &control)
            .expect("serial filtered PC result");
        let mut producer = WasmPcRootProducer::new(&problem).expect("PC root producer");
        assert_eq!(producer.progress().geometry_nodes, 0);
        assert_eq!(producer.progress().coverage_checks, 0);
        let mut roots = Vec::new();
        let base = loop {
            match producer.advance(&control).expect("root production") {
                super::super::distributed::WasmCandidateProducerAdvance::Candidate(packet) => {
                    roots.push((
                        packet.pass_index(),
                        u32::try_from(packet.ordinal()).expect("root ordinal"),
                        packet.target_index(),
                    ));
                    assert_eq!(producer.progress().geometry_nodes, roots.len());
                    assert_eq!(producer.progress().coverage_checks, 0);
                }
                super::super::distributed::WasmCandidateProducerAdvance::Completed(summary) => {
                    break summary;
                }
                super::super::distributed::WasmCandidateProducerAdvance::Pending => {}
                super::super::distributed::WasmCandidateProducerAdvance::Cancelled => {
                    panic!("root production cancelled")
                }
            }
        };
        let mut worker =
            WasmTilingRootWorker::new_for_pc_unique(&problem).expect("filtered PC root worker");
        worker.enqueue(&roots).expect("root task batch");
        while worker.has_pending_work() {
            let chunk = match worker.advance(64, &control).expect("root worker advance") {
                WasmTilingRootAdvance::Pending(chunk) | WasmTilingRootAdvance::Completed(chunk) => {
                    chunk
                }
                WasmTilingRootAdvance::Cancelled => panic!("root worker cancelled"),
            };
            if !chunk.is_empty() {
                producer.absorb(&chunk).expect("root transcript");
            }
        }
        assert_eq!(producer.progress().geometry_nodes, roots.len());
        assert_eq!(producer.progress().coverage_checks, roots.len());
        let worker_result = worker.finish_pc().expect("root worker result");
        let mut merger = producer.into_merger().expect("PC root merger");
        merger.absorb(&worker_result).expect("worker result merge");
        let distributed = merger.finish(&base, 1).expect("root result finish");

        for key in [
            "packing_candidate_count",
            "packing_candidate_set_digest",
            "unique_solution_count",
            "normalized_solution_set_hash",
        ] {
            assert_eq!(distributed.field(key), serial.field(key), "field {key}");
        }
        assert_eq!(distributed.field("packing_candidate_count"), Some("0"));
    }
}
