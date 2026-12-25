//! Explicit compact order graphs for differential tests and local A/B experiments.
//! Production compact searches consume subset/pose dependencies directly.
//! The extended board uses its own multiword carrier in extended_buildup.

use super::*;
use crate::backend::wasm_cpu as cpu;

#[derive(Clone, Copy)]
pub(super) enum BuildPassRepresentation {
    Graph,
    #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
    OperationMasks,
}

pub(super) enum BuildPassOutput {
    Graph(BuildOrderGraph),
    #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
    OperationMasks {
        language_root: Option<u32>,
        visited_subsets: usize,
        reachability_states: usize,
    },
}

enum BuildPassAttempt {
    Complete(BuildPassOutput),
    #[cfg(any(test, feature = "local-search-ab"))]
    Conflict(BuildProofConflict),
}

/// Borrows the existing compact graph arenas and generation-stamped caches.
/// The shared relation traversal owns expansion order and physical transition
/// checks; this adapter only retains representation-specific storage and
/// candidate-bound feasibility/LegalBoard decisions.
pub(in crate::backend::wasm_cpu) struct CompactRelationAdapter<'a> {
    problem: &'a SearchProblem,
    catalog: &'a GeometryCatalog,
    rows: &'a [u32],
    projection: &'a mut CandidateProjection,
    workspace: &'a mut BuildUpWorkspace,
    nodes: &'a mut Vec<BuildNode>,
    edges: &'a mut Vec<BuildEdge>,
    piece_edges: &'a mut Vec<BuildEdge>,
    subset_queue: &'a mut Vec<u16>,
    edge_scratch: &'a mut Vec<BuildEdge>,
    graph_generation: u32,
    all_placed: usize,
    all_operations: u16,
    completion: BuildCompletion,
    feasibility: Option<RealizationFeasibility>,
    partial_dependency_graph_active: bool,
    legal_board_eligible: bool,
    legal_admission_checked: bool,
    share_piece_edges: bool,
    single_pose_per_operation: bool,
    grounded: bool,
    b2b_policy: Option<BackToBackEdgePolicy>,
    #[cfg(any(test, feature = "local-search-ab"))]
    accepting_reached: &'a mut bool,
}

impl CompactRelationAdapter<'_> {
    pub(in crate::backend::wasm_cpu) fn begin_subset(
        &mut self,
        cursor: usize,
    ) -> Result<cpu::candidate_relation::RelationSubsetStart, WasmExactSearchError> {
        use cpu::candidate_relation::{RelationSubset, RelationSubsetStart};
        let Some(&subset) = self.subset_queue.get(cursor) else {
            return Ok(RelationSubsetStart::Exhausted);
        };
        let subset = usize::from(subset);
        let node_index = self.workspace.graph_subset_node_ids[subset];
        let node = &mut self.nodes[node_index as usize];
        node.edge_start = self.edges.len() as u32;
        node.piece_edge_start = if self.share_piece_edges {
            self.edges.len() as u32
        } else {
            self.piece_edges.len() as u32
        };
        if subset == self.all_placed {
            let accepting = self.completion.accepts(self.projection, subset);
            node.accepting = accepting;
            node.live = accepting;
            #[cfg(any(test, feature = "local-search-ab"))]
            {
                *self.accepting_reached |= accepting;
            }
            return Ok(RelationSubsetStart::Terminal);
        }
        self.edge_scratch.clear();
        let (board, deleted_rows) = self.projection.state(subset);
        let permitted_operations =
            self.feasibility
                .map_or(self.all_operations & !(subset as u16), |proof| {
                    self.workspace
                        .realization_feasibility
                        .permitted_operation_mask(proof, subset)
                });
        let permitted_operations = match self.projection.inventory.as_ref() {
            Some(inventory) => inventory.permitted(subset as u16, permitted_operations),
            None => permitted_operations,
        };
        Ok(RelationSubsetStart::Expand(RelationSubset {
            subset: subset as u64,
            node_index,
            board: ExtendedBoard::from_words([board, 0, 0, 0]),
            deleted_rows: u32::from(deleted_rows),
            permitted_operations: self.projection.dependencies.permitted(
                subset as u64,
                u64::from(permitted_operations),
                self.grounded,
            ),
        }))
    }

    pub(in crate::backend::wasm_cpu) fn begin_operation(
        &mut self,
        state: cpu::candidate_relation::RelationSubset,
        operation: usize,
        child: u64,
    ) -> Result<bool, WasmExactSearchError> {
        let child = child as usize;
        if !self.partial_dependency_graph_active
            && self.feasibility.is_some_and(|proof| {
                self.workspace
                    .realization_feasibility
                    .proves_subset_infeasible(proof, child)
            })
        {
            return Ok(false);
        }
        if self.legal_board_eligible
            && self
                .workspace
                .legal_board_child_is_rejected(child, self.graph_generation)
        {
            return Ok(false);
        }
        self.legal_admission_checked = !self.legal_board_eligible
            || self.workspace.graph_reachable_generations[child] == self.graph_generation;
        // The compact scorer already distinguishes coarse necessary pruning
        // from the later evidence-bearing constraint. Keep that exact scope.
        let piece = self.catalog.skeleton(self.rows[operation]).piece;
        if let Some(policy) = self.b2b_policy.filter(|policy| {
            policy.before_spin_evidence(piece, 1, false) == BeforeSpinEvidenceDecision::Rejects
        }) {
            let (board, deleted) = self.projection.state(child);
            let cleared = (u32::from(deleted) & !state.deleted_rows).count_ones() as u8;
            if policy.before_spin_evidence(piece, cleared, cleared > 0 && board == 0)
                == BeforeSpinEvidenceDecision::Rejects
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(in crate::backend::wasm_cpu) fn projected_state(
        &mut self,
        child: u64,
    ) -> (ExtendedBoard, u32) {
        let (board, deleted) = self.projection.state(child as usize);
        (
            ExtendedBoard::from_words([board, 0, 0, 0]),
            u32::from(deleted),
        )
    }

    pub(in crate::backend::wasm_cpu) fn confirm_transition(
        &mut self,
        child: u64,
        board: ExtendedBoard,
        deleted: u32,
    ) -> bool {
        let words = board.words();
        if words[1..].iter().any(|&word| word != 0) || deleted > u16::MAX as u32 {
            return false;
        }
        self.projection
            .confirm_transition(child as usize, words[0], deleted as u16)
    }

    pub(in crate::backend::wasm_cpu) fn admit_child(&mut self, child: u64) -> bool {
        if self.legal_admission_checked {
            return true;
        }
        let allowed = self.workspace.legal_board_child_allows(
            self.catalog,
            self.problem.kick_profile().profile_id(),
            self.projection,
            child as usize,
            self.graph_generation,
        );
        self.legal_admission_checked = true;
        allowed
    }

    pub(in crate::backend::wasm_cpu) fn prepare_realizations(
        &mut self,
        _state: cpu::candidate_relation::RelationSubset,
        _piece: PieceKind,
    ) {
    }

    pub(in crate::backend::wasm_cpu) fn known_reachable(
        &mut self,
        _state: cpu::candidate_relation::RelationSubset,
        _piece: PieceKind,
        _realization: cpu::candidate_relation::RelationInstantiation,
    ) -> Option<bool> {
        None
    }

    pub(in crate::backend::wasm_cpu) fn movement(
        &mut self,
        state: cpu::candidate_relation::RelationSubset,
        piece: PieceKind,
        realization: cpu::candidate_relation::RelationInstantiation,
        capture_scoring: bool,
    ) -> cpu::candidate_relation::RelationMovement {
        let board = state.board.words()[0];
        let reachable = self
            .workspace
            .reachability
            .lock_reachable_instantiated_in_frame(
                self.catalog,
                board,
                piece,
                cpu::catalog::InstantiatedRealization {
                    lock_mask: realization.lock_mask.words()[0],
                    rotation: realization.rotation,
                    x: realization.x,
                    lock_y: realization.lock_y,
                },
                LocalRelationRowFrame::new(self.catalog.height(), state.deleted_rows as u16),
            );
        let evidence = (reachable && capture_scoring).then(|| {
            self.workspace.reachability.scoring_lock_evidence(
                self.catalog,
                board,
                piece,
                realization.rotation,
                realization.x,
                realization.lock_y,
            )
        });
        cpu::candidate_relation::RelationMovement {
            reachable,
            evidence,
        }
    }

    pub(in crate::backend::wasm_cpu) fn child_node_index(
        &mut self,
        child: u64,
    ) -> Result<u32, WasmExactSearchError> {
        // Preserve the old canonical subset sort before assigning BFS node
        // IDs. The final sink remaps these temporary destinations together.
        u32::try_from(child).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_build_order_node_index_overflow")
        })
    }

    pub(in crate::backend::wasm_cpu) fn emit_edge(
        &mut self,
        _child: u64,
        edge: BuildEdge,
        _scoring: Option<ScoringExecutionEdge>,
        retain_build_edge: bool,
    ) -> Result<(), WasmExactSearchError> {
        if retain_build_edge {
            try_push_build_edge(self.edge_scratch, edge)?;
        }
        Ok(())
    }

    pub(in crate::backend::wasm_cpu) fn finish_subset(
        &mut self,
        state: cpu::candidate_relation::RelationSubset,
    ) -> Result<(), WasmExactSearchError> {
        if self.single_pose_per_operation {
            // Ascending operation bits already give strictly increasing
            // child subsets. Preserve the old Boolean no-sort fast case.
            debug_assert!(self
                .edge_scratch
                .windows(2)
                .all(|pair| pair[0].to < pair[1].to));
        } else {
            self.edge_scratch.sort_unstable_by_key(|edge| {
                (
                    edge.to,
                    edge.operation_index,
                    edge.piece,
                    edge.rotation,
                    edge.x,
                    edge.y,
                    edge.cleared_lines,
                )
            });
            self.edge_scratch.dedup();
        }
        for edge in self.edge_scratch.iter_mut() {
            let child = edge.to as usize;
            if self.workspace.graph_reachable_generations[child] != self.graph_generation
                || self.workspace.graph_subset_node_ids[child] == LEGAL_BOARD_PENDING_NODE
            {
                let child_node = u32::try_from(self.subset_queue.len()).map_err(|_| {
                    WasmExactSearchError::InvalidProblem("wasm_build_order_node_index_overflow")
                })?;
                self.subset_queue.try_reserve(1).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_build_order_queue_storage_unavailable",
                    )
                })?;
                self.nodes.try_reserve(1).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_build_order_node_storage_unavailable",
                    )
                })?;
                self.workspace.graph_reachable_generations[child] = self.graph_generation;
                self.workspace.graph_subset_node_ids[child] = child_node;
                debug_assert_eq!(self.nodes.len(), self.subset_queue.len());
                self.nodes.push(BuildNode {
                    edge_start: 0,
                    edge_count: 0,
                    piece_edge_start: 0,
                    piece_edge_count: 0,
                    depth: child.count_ones() as u8,
                    live: false,
                    accepting: false,
                });
                self.subset_queue.push(child as u16);
            }
            edge.to = self.workspace.graph_subset_node_ids[child];
        }
        if !self.share_piece_edges {
            let mut previous = None;
            for edge in self.edge_scratch.iter() {
                let key = (edge.to, edge.piece);
                if previous != Some(key) {
                    self.piece_edges.try_reserve(1).map_err(|_| {
                        WasmExactSearchError::InvalidProblem(
                            "wasm_build_order_piece_edge_storage_unavailable",
                        )
                    })?;
                    self.piece_edges.push(*edge);
                    previous = Some(key);
                }
            }
        }
        self.edges
            .try_reserve(self.edge_scratch.len())
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem("wasm_build_order_edge_storage_unavailable")
            })?;
        self.edges.extend_from_slice(self.edge_scratch);
        let node = &mut self.nodes[state.node_index as usize];
        node.edge_count = self.edge_scratch.len() as u32;
        node.piece_edge_count = if self.share_piece_edges {
            node.edge_count
        } else {
            self.piece_edges.len() as u32 - node.piece_edge_start
        };
        Ok(())
    }
}

#[cfg(any(test, feature = "local-search-ab"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BuildProofConflict {
    RetainedInterval,
    OrderedKickGuard,
}

impl BuildPassOutput {
    fn into_graph(self) -> BuildOrderGraph {
        match self {
            Self::Graph(graph) => graph,
            #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
            Self::OperationMasks { .. } => unreachable!("concrete graph requested"),
        }
    }

    #[cfg(any(test, feature = "local-search-ab"))]
    fn set_reachability_states(&mut self, count: usize) {
        match self {
            Self::Graph(graph) => graph.reachability_states = count,
            #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
            Self::OperationMasks {
                reachability_states,
                ..
            } => *reachability_states = count,
        }
    }
}

impl BuildOrderGraph {
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build(
        problem: &SearchProblem,
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
        projection: &mut CandidateProjection,
        workspace: &mut BuildUpWorkspace,
        piece_language_projection_only: bool,
        completion: BuildCompletion,
        feasibility: Option<RealizationFeasibility>,
        reachability_mode: BuildReachabilityMode,
        movement_proofs: &CandidateMovementProofs,
    ) -> Result<Self, WasmExactSearchError> {
        Self::build_with_edge_policy(
            problem,
            catalog,
            candidate,
            projection,
            workspace,
            piece_language_projection_only,
            completion,
            feasibility,
            reachability_mode,
            movement_proofs,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_with_edge_policy(
        problem: &SearchProblem,
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
        projection: &mut CandidateProjection,
        workspace: &mut BuildUpWorkspace,
        piece_language_projection_only: bool,
        completion: BuildCompletion,
        feasibility: Option<RealizationFeasibility>,
        reachability_mode: BuildReachabilityMode,
        movement_proofs: &CandidateMovementProofs,
        b2b_policy: Option<BackToBackEdgePolicy>,
    ) -> Result<Self, WasmExactSearchError> {
        Self::build_representation(
            problem,
            catalog,
            candidate,
            projection,
            workspace,
            piece_language_projection_only,
            completion,
            feasibility,
            reachability_mode,
            movement_proofs,
            BuildPassRepresentation::Graph,
            b2b_policy,
        )
        .map(BuildPassOutput::into_graph)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_representation(
        problem: &SearchProblem,
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
        projection: &mut CandidateProjection,
        workspace: &mut BuildUpWorkspace,
        piece_language_projection_only: bool,
        completion: BuildCompletion,
        feasibility: Option<RealizationFeasibility>,
        reachability_mode: BuildReachabilityMode,
        movement_proofs: &CandidateMovementProofs,
        representation: BuildPassRepresentation,
        b2b_policy: Option<BackToBackEdgePolicy>,
    ) -> Result<BuildPassOutput, WasmExactSearchError> {
        let legal_board_eligible = catalog.width() == 10
            && catalog.height() == 4
            && catalog.initial_board() == 0
            && matches!(completion, BuildCompletion::ClearToEmpty)
            && (workspace.legal_board.is_some() || cfg!(feature = "local-search-ab"))
            && crate::search_prune_policy::legal_board_enabled();
        // Count actual concrete builds, including failed attempts. The
        // sampled candidate span also includes work outside this producer.
        let span = SearchStageSpan::begin(ExecutorSearchStage::WasmLegacyConcreteBuild);
        let result = Self::build_pass_with_retry(
            problem,
            catalog,
            candidate,
            projection,
            workspace,
            piece_language_projection_only,
            completion,
            feasibility,
            reachability_mode,
            legal_board_eligible,
            movement_proofs,
            representation,
            b2b_policy,
        );
        span.finish(1);
        result
    }

    // The normal entry point owns eligibility. Bounded tests can exercise the
    // admission control flow without a global registry or a qualified asset.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_with_legal_board_admission(
        problem: &SearchProblem,
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
        projection: &mut CandidateProjection,
        workspace: &mut BuildUpWorkspace,
        piece_language_projection_only: bool,
        completion: BuildCompletion,
        feasibility: Option<RealizationFeasibility>,
        reachability_mode: BuildReachabilityMode,
        legal_board_eligible: bool,
        movement_proofs: &CandidateMovementProofs,
    ) -> Result<Self, WasmExactSearchError> {
        Self::build_pass_with_retry(
            problem,
            catalog,
            candidate,
            projection,
            workspace,
            piece_language_projection_only,
            completion,
            feasibility,
            reachability_mode,
            legal_board_eligible,
            movement_proofs,
            BuildPassRepresentation::Graph,
            None,
        )
        .map(BuildPassOutput::into_graph)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_pass_with_retry(
        problem: &SearchProblem,
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
        projection: &mut CandidateProjection,
        workspace: &mut BuildUpWorkspace,
        piece_language_projection_only: bool,
        completion: BuildCompletion,
        feasibility: Option<RealizationFeasibility>,
        reachability_mode: BuildReachabilityMode,
        legal_board_eligible: bool,
        movement_proofs: &CandidateMovementProofs,
        representation: BuildPassRepresentation,
        b2b_policy: Option<BackToBackEdgePolicy>,
    ) -> Result<BuildPassOutput, WasmExactSearchError> {
        #[cfg(any(test, feature = "local-search-ab"))]
        let states_before = (movement_proofs.kick_guard_reuse_enabled || movement_proofs.len != 0)
            .then(|| workspace.reachability.generated_state_count());
        let pass = Self::build_pass(
            problem,
            catalog,
            candidate,
            projection,
            workspace,
            piece_language_projection_only,
            completion,
            feasibility,
            reachability_mode,
            legal_board_eligible,
            movement_proofs,
            representation,
            b2b_policy,
        )?;
        #[cfg(not(any(test, feature = "local-search-ab")))]
        {
            let BuildPassAttempt::Complete(pass) = pass;
            Ok(pass)
        }
        #[cfg(any(test, feature = "local-search-ab"))]
        {
            let conflict = match pass {
                BuildPassAttempt::Complete(pass) => return Ok(pass),
                BuildPassAttempt::Conflict(conflict) => conflict,
            };
            let states_before = states_before.ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_exact_build_pass_witness_conflict",
            ))?;
            // A conflict may invalidate an earlier edge. Start one fresh
            // graph generation without any candidate proof shortcut.
            if conflict == BuildProofConflict::OrderedKickGuard {
                cpu::structural_order::record_ordered_kick_guard_reuse(
                    cpu::structural_order::KickGuardReuseMetrics {
                        exact_retries: 1,
                        ..cpu::structural_order::KickGuardReuseMetrics::default()
                    },
                );
            }
            let BuildPassAttempt::Complete(mut pass) = Self::build_pass(
                problem,
                catalog,
                candidate,
                projection,
                workspace,
                piece_language_projection_only,
                completion,
                feasibility,
                reachability_mode,
                legal_board_eligible,
                &CandidateMovementProofs::default(),
                representation,
                b2b_policy,
            )?
            else {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_exact_build_pass_witness_conflict",
                ));
            };
            pass.set_reachability_states(
                workspace
                    .reachability
                    .generated_state_count()
                    .saturating_sub(states_before),
            );
            Ok(pass)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_pass(
        problem: &SearchProblem,
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
        projection: &mut CandidateProjection,
        workspace: &mut BuildUpWorkspace,
        piece_language_projection_only: bool,
        completion: BuildCompletion,
        feasibility: Option<RealizationFeasibility>,
        reachability_mode: BuildReachabilityMode,
        legal_board_eligible: bool,
        _movement_proofs: &CandidateMovementProofs,
        representation: BuildPassRepresentation,
        b2b_policy: Option<BackToBackEdgePolicy>,
    ) -> Result<BuildPassAttempt, WasmExactSearchError> {
        if candidate.row_ids().len() > 15 {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_buildup_operation_count_exceeds_bitset",
            ));
        }
        // In target-frame semantics, the placed-operation subset uniquely
        // determines both deleted logical rows and the compacted physical board.
        // This is an exact quotient, not a hash: every contributor of a logical
        // row must have been placed before that row can clear.
        let operation_count = projection.operation_count();
        let state_count = projection.state_count();
        let all_placed = projection.all_placed;
        let chance_b2b_policy = b2b_policy
            .filter(|_| cpu::pc_chance_constraints::filters_pc_chance_constraints(problem));
        // Early Chance filtering is the product's constraint authority, not
        // an optional graph simplification controlled by the test oracle.
        let b2b_policy = b2b_policy
            .filter(|_| semantic_pruning_enabled())
            .or(chance_b2b_policy);
        // A Boolean operation edge can choose its first reachable pose only
        // when no execution predicate depends on that pose's rotation proof.
        debug_assert!(chance_b2b_policy.is_none() || !piece_language_projection_only);
        let share_piece_edges =
            piece_language_projection_only && matches!(completion, BuildCompletion::ClearToEmpty);
        let materialize_graph = matches!(representation, BuildPassRepresentation::Graph);
        #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
        debug_assert!(
            materialize_graph
                || (share_piece_edges
                    && reachability_mode == BuildReachabilityMode::Existing
                    && state_count <= OPERATION_MASK_MAX_SUBSETS
                    && operation_count != 0)
        );
        let graph_generation = workspace.begin_graph_generation(state_count)?;
        workspace.graph_reachable_generations[0] = graph_generation;
        workspace.graph_subset_node_ids[0] = 0;
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let mut piece_edges = Vec::new();
        if materialize_graph {
            nodes = core::mem::take(&mut workspace.graph_nodes);
            nodes.clear();
            nodes.try_reserve(1).map_err(|_| {
                WasmExactSearchError::InvalidProblem("wasm_build_order_node_storage_unavailable")
            })?;
            nodes.push(BuildNode {
                edge_start: 0,
                edge_count: 0,
                piece_edge_start: 0,
                piece_edge_count: 0,
                depth: 0,
                live: false,
                accepting: false,
            });
            edges = core::mem::take(&mut workspace.graph_edges);
            edges.clear();
            piece_edges = core::mem::take(&mut workspace.graph_piece_edges);
            piece_edges.clear();
        }
        #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
        let mut allowed_operations = if materialize_graph {
            Vec::new()
        } else {
            let mut masks = core::mem::take(&mut workspace.graph_allowed_operations);
            masks.clear();
            masks.try_reserve_exact(state_count).map_err(|_| {
                WasmExactSearchError::InvalidProblem("wasm_operation_mask_storage_unavailable")
            })?;
            masks
        };
        let mut subset_queue = core::mem::take(&mut workspace.graph_subset_queue);
        subset_queue.clear();
        subset_queue.try_reserve(1).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_build_order_queue_storage_unavailable")
        })?;
        subset_queue.push(0);
        let mut edge_scratch = core::mem::take(&mut workspace.graph_edge_scratch);
        edge_scratch.clear();
        let reachability_states_before = workspace.reachability.generated_state_count();
        let all_operations = (1_u16 << operation_count) - 1;
        let partial_dependency_graph_active = feasibility.is_some_and(|proof| {
            workspace
                .realization_feasibility
                .has_current_partial_dependency_graph(proof)
        });
        #[cfg(any(test, feature = "local-search-ab"))]
        let mut accepting_reached = false;
        #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
        let mut selected_mask_edges = 0usize;
        #[cfg(any(test, feature = "local-search-ab"))]
        let mut movement_metrics = cpu::structural_order::MovementClearMetrics::default();
        #[cfg(any(test, feature = "local-search-ab"))]
        let mut first_kick_metrics = cpu::structural_order::KickIntervalMetrics::default();
        #[cfg(any(test, feature = "local-search-ab"))]
        let mut ordered_kick_metrics = cpu::structural_order::KickIntervalMetrics::default();
        #[cfg(any(test, feature = "local-search-ab"))]
        let mut conditional_metrics = cpu::structural_order::ConditionalOrderMetrics::default();
        #[cfg(any(test, feature = "local-search-ab"))]
        let mut kick_guards = CandidateKickGuardLedger::default();
        #[cfg(any(test, feature = "local-search-ab"))]
        let mut proof_conflict = None;
        #[cfg(any(test, feature = "local-search-ab"))]
        let mut kick_guard_metrics = cpu::structural_order::KickGuardReuseMetrics::default();
        #[cfg(any(test, feature = "local-search-ab"))]
        let reuse_geometric_edges = geometric_edge_reuse::enabled();
        #[cfg(any(test, feature = "local-search-ab"))]
        let mut geometric_reuse_metrics = GeometricEdgeReuseMetrics::default();
        let single_pose_per_operation =
            piece_language_projection_only && reachability_mode == BuildReachabilityMode::Existing;
        let shared_relation = true;
        #[cfg(any(test, feature = "local-search-ab"))]
        let shared_relation = shared_relation
            && materialize_graph
            && !reuse_geometric_edges
            && !_movement_proofs.enabled
            && !_movement_proofs.first_kick_enabled
            && !_movement_proofs.ordered_kick_enabled
            && !_movement_proofs.kick_guard_reuse_enabled
            && _movement_proofs.len == 0;
        #[cfg(test)]
        let shared_relation = shared_relation && _movement_proofs.conditional_fallback.is_none();
        if shared_relation {
            use cpu::candidate_relation::{
                traverse_candidate_relation, CandidateRelationCatalog, CandidateRelationMode,
                CandidateRelationOwner, RelationTraversalOutcome,
            };
            debug_assert!(materialize_graph);
            let mut owner = CompactRelationAdapter {
                problem,
                catalog,
                rows: candidate.row_ids(),
                projection,
                workspace,
                nodes: &mut nodes,
                edges: &mut edges,
                piece_edges: &mut piece_edges,
                subset_queue: &mut subset_queue,
                edge_scratch: &mut edge_scratch,
                graph_generation,
                all_placed,
                all_operations,
                completion,
                feasibility,
                partial_dependency_graph_active,
                legal_board_eligible,
                legal_admission_checked: false,
                share_piece_edges,
                single_pose_per_operation,
                grounded: reachability_mode != BuildReachabilityMode::GeometryOnly,
                b2b_policy,
                #[cfg(any(test, feature = "local-search-ab"))]
                accepting_reached: &mut accepting_reached,
            };
            let outcome = traverse_candidate_relation(
                &mut CandidateRelationOwner::Compact(&mut owner),
                CandidateRelationCatalog::Compact(catalog),
                candidate.row_ids(),
                CandidateRelationMode {
                    geometric_only: reachability_mode != BuildReachabilityMode::Existing,
                    grounded: reachability_mode != BuildReachabilityMode::GeometryOnly,
                    // A fixed original footprint and deletion frame uniquely
                    // fix both the physical lock mask and lock_y. Therefore
                    // harddrop status is identical for every catalog pose:
                    // first reachable preserves the old harddrop-first edge.
                    visit_all_poses: !single_pose_per_operation,
                    retain_all_build_poses: !single_pose_per_operation,
                    capture_scoring: false,
                    early_b2b: false,
                    b2b_policy: chance_b2b_policy
                        .filter(|_| reachability_mode == BuildReachabilityMode::Existing),
                },
            )?;
            if outcome != RelationTraversalOutcome::Complete {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_compact_relation_incomplete_without_budget",
                ));
            }
        } else {
            // The old traversal remains only as the local certificate and
            // operation-mask experiment oracle, never in a product engine.
            #[cfg(any(test, feature = "local-search-ab"))]
            {
                let mut subset_cursor = 0usize;
                #[allow(unused_labels)]
                'build_subsets: while subset_cursor < subset_queue.len() {
                    let subset = usize::from(subset_queue[subset_cursor]);
                    subset_cursor += 1;
                    let node_index = workspace.graph_subset_node_ids[subset] as usize;
                    if materialize_graph {
                        nodes[node_index].edge_start = edges.len() as u32;
                        nodes[node_index].piece_edge_start = if share_piece_edges {
                            edges.len() as u32
                        } else {
                            piece_edges.len() as u32
                        };
                    }
                    if subset == all_placed {
                        let accepting = completion.accepts(projection, subset);
                        if materialize_graph {
                            nodes[node_index].accepting = accepting;
                            nodes[node_index].live = accepting;
                        }
                        #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
                        if !materialize_graph {
                            debug_assert_eq!(allowed_operations.len(), node_index);
                            allowed_operations.push(0);
                        }
                        #[cfg(any(test, feature = "local-search-ab"))]
                        {
                            accepting_reached |= accepting;
                        }
                        continue;
                    }
                    edge_scratch.clear();
                    let (board, deleted_rows) = projection.state(subset);
                    let mut permitted_operations =
                        feasibility.map_or(all_operations & !(subset as u16), |proof| {
                            workspace
                                .realization_feasibility
                                .permitted_operation_mask(proof, subset)
                        });
                    while permitted_operations != 0 {
                        let operation_index = permitted_operations.trailing_zeros() as usize;
                        permitted_operations &= permitted_operations - 1;
                        let operation_bit = 1_usize << operation_index;
                        let child = subset | operation_bit;
                        if !partial_dependency_graph_active
                            && feasibility.is_some_and(|proof| {
                                workspace
                                    .realization_feasibility
                                    .proves_subset_infeasible(proof, child)
                            })
                        {
                            continue;
                        }
                        if legal_board_eligible
                            && workspace.legal_board_child_is_rejected(child, graph_generation)
                        {
                            continue;
                        }
                        // Reuse the stamped decision across all realizations and
                        // predecessors. Unseen children stay unseen when no concrete
                        // placement survives cheap physical/projection checks.
                        let mut legal_admission_checked = !legal_board_eligible
                            || workspace.graph_reachable_generations[child] == graph_generation;
                        let row_id = candidate.row_ids()[operation_index];
                        let row = catalog.skeleton(row_id);
                        if let Some(policy) = b2b_policy.filter(|policy| {
                            // Profiles admitting this piece's spins have no coarse
                            // piece-only negative. Avoid eagerly materializing their
                            // child projection just for a check that cannot reject it.
                            policy.before_spin_evidence(row.piece, 1, false)
                                == BeforeSpinEvidenceDecision::Rejects
                        }) {
                            // Projection owns the exact board and deleted-original-row
                            // frame for this subset. Every valid realization of this
                            // operation must produce that same child. A rejected clear
                            // therefore rejects all its poses, before reachability or
                            // edge allocation. Never store this request predicate in
                            // the shared physical reachability/feasibility caches.
                            let (child_board, child_deleted_rows) = projection.state(child);
                            let cleared_lines =
                                (child_deleted_rows & !deleted_rows).count_ones() as u8;
                            if policy.before_spin_evidence(
                                row.piece,
                                cleared_lines,
                                cleared_lines > 0 && child_board == 0,
                            ) == BeforeSpinEvidenceDecision::Rejects
                            {
                                continue;
                            }
                        }
                        // This memo owns only this candidate, subset, operation and
                        // original deleted-row frame. It never stores an edge pose or
                        // substitutes one realization for another.
                        #[cfg(any(test, feature = "local-search-ab"))]
                        let mut prepared_footprint = None;
                        #[allow(unused_mut)]
                        let mut prepare_edge =
                            |projection: &mut CandidateProjection,
                             realization: cpu::catalog::InstantiatedRealization,
                             needs_grounding: bool| {
                                #[cfg(any(test, feature = "local-search-ab"))]
                                if reuse_geometric_edges {
                                    return geometric_build_edge_with_reuse(
                                        catalog,
                                        projection,
                                        child,
                                        operation_index,
                                        row.piece,
                                        board,
                                        deleted_rows,
                                        realization,
                                        needs_grounding,
                                        &mut prepared_footprint,
                                        &mut geometric_reuse_metrics,
                                    );
                                }
                                if needs_grounding
                                    && !placement_is_grounded(
                                        catalog.width(),
                                        board,
                                        realization.lock_mask,
                                    )
                                {
                                    return None;
                                }
                                geometric_build_edge(
                                    catalog,
                                    projection,
                                    child,
                                    operation_index,
                                    row.piece,
                                    board,
                                    deleted_rows,
                                    realization,
                                )
                            };
                        if reachability_mode != BuildReachabilityMode::Existing {
                            // Existing local experiment oracle only. Product rich
                            // traversal is shared with full-height candidates above.
                            #[cfg(any(test, feature = "local-search-ab"))]
                            {
                                // The product finesse preparation may keep floating
                                // poses until movement annotation. The exact snapshot
                                // contract, like the C geometry-only export, only
                                // exposes grounded lock poses.
                                let grounded = reachability_mode
                                    == BuildReachabilityMode::GroundedGeometryOnly;
                                for realization in catalog.instantiations(row_id, deleted_rows) {
                                    if let Some(edge) =
                                        prepare_edge(projection, realization, grounded)
                                    {
                                        if !legal_admission_checked {
                                            if !workspace.legal_board_child_allows(
                                                catalog,
                                                problem.kick_profile().profile_id(),
                                                projection,
                                                child,
                                                graph_generation,
                                            ) {
                                                break;
                                            }
                                            legal_admission_checked = true;
                                        }
                                        try_push_build_edge(&mut edge_scratch, edge)?;
                                    }
                                }
                            }
                        } else if piece_language_projection_only {
                            let scratch_start = edge_scratch.len();
                            let mut harddrop_edge = None;
                            #[cfg(any(test, feature = "local-search-ab"))]
                            // Retain the source until all hard-drop alternatives have
                            // been considered, so the experiments count actual use.
                            let mut certified_edge = None;
                            for realization in catalog.instantiations(row_id, deleted_rows) {
                                // A normal lock must touch the floor or an occupied
                                // cell directly below it. This is the same necessary
                                // physical predicate used by exact reachability; it
                                // does not apply to GeometryOnly/finesse candidates.
                                let Some(edge) = prepare_edge(projection, realization, true) else {
                                    continue;
                                };
                                if !legal_admission_checked {
                                    if !workspace.legal_board_child_allows(
                                        catalog,
                                        problem.kick_profile().profile_id(),
                                        projection,
                                        child,
                                        graph_generation,
                                    ) {
                                        break;
                                    }
                                    legal_admission_checked = true;
                                }
                                try_push_build_edge(&mut edge_scratch, edge)?;
                                if workspace.reachability.lock_harddrop_reachable_instantiated(
                                    catalog.width(),
                                    board,
                                    realization,
                                ) {
                                    harddrop_edge = Some(edge);
                                    break;
                                }
                                #[cfg(any(test, feature = "local-search-ab"))]
                                let proof_answer = _movement_proofs.answer(
                                    row.piece,
                                    realization,
                                    deleted_rows,
                                    board,
                                );
                                #[cfg(any(test, feature = "local-search-ab"))]
                                if proof_answer == MovementProofAnswer::Conflict {
                                    proof_conflict = Some(BuildProofConflict::RetainedInterval);
                                    break 'build_subsets;
                                }
                                #[cfg(test)]
                                if let Some(exclude) = _movement_proofs.fallback_pose(
                                    row_id,
                                    problem.kick_profile().profile_id(),
                                    catalog.height(),
                                    deleted_rows,
                                    realization,
                                    board,
                                    proof_answer,
                                ) {
                                    if exclude {
                                        let _ = edge_scratch.pop();
                                        cpu::structural_order::record_conditional_fallback(
                                            |work| {
                                                work.filtered_poses += 1;
                                                work.root_filtered_poses +=
                                                    usize::from(subset == 0);
                                            },
                                        );
                                    } else {
                                        cpu::structural_order::record_conditional_fallback(
                                            |work| work.conflicting_poses += 1,
                                        );
                                    }
                                    continue;
                                }
                                #[cfg(any(test, feature = "local-search-ab"))]
                                if (_movement_proofs.enabled
                                    || _movement_proofs.first_kick_enabled
                                    || _movement_proofs.ordered_kick_enabled
                                    || _movement_proofs.len != 0)
                                    && certified_edge.is_none()
                                {
                                    match proof_answer {
                                        MovementProofAnswer::Exact(true, source) => {
                                            match source {
                                                MovementProofSource::Poset => {
                                                    movement_metrics.reused_positive_locks += 1;
                                                }
                                                MovementProofSource::ConditionalOrder => {
                                                    conditional_metrics.reused_pose_proofs += 1;
                                                }
                                            }
                                            certified_edge =
                                                Some((edge, PositiveEdgeProof::Reused));
                                        }
                                        MovementProofAnswer::Exact(false, source) => {
                                            match source {
                                                MovementProofSource::Poset => {
                                                    movement_metrics.reused_closed_locks += 1;
                                                }
                                                MovementProofSource::ConditionalOrder => {
                                                    conditional_metrics.reused_pose_proofs += 1;
                                                }
                                            }
                                            let _ = edge_scratch.pop();
                                        }
                                        MovementProofAnswer::Conflict => {
                                            unreachable!("handled above")
                                        }
                                        MovementProofAnswer::Miss => {
                                            let frame = LocalRelationRowFrame::new(
                                                catalog.height(),
                                                deleted_rows,
                                            );
                                            let profile = problem.kick_profile().profile_id();
                                            if let Some(frame) = frame {
                                                use cpu::reachability::KickWitnessOrder;
                                                for (enabled, order, metrics) in [
                                                    (
                                                        _movement_proofs.first_kick_enabled,
                                                        KickWitnessOrder::RawFirst,
                                                        &mut first_kick_metrics,
                                                    ),
                                                    (
                                                        _movement_proofs.ordered_kick_enabled,
                                                        KickWitnessOrder::LaterOnly,
                                                        &mut ordered_kick_metrics,
                                                    ),
                                                ] {
                                                    if !enabled {
                                                        continue;
                                                    }
                                                    let proof = try_kick_interval_edge(
                                                        &mut workspace.reachability,
                                                        catalog,
                                                        board,
                                                        row.piece,
                                                        profile,
                                                        realization,
                                                        frame,
                                                        order,
                                                        _movement_proofs,
                                                        &mut kick_guards,
                                                        metrics,
                                                        &mut kick_guard_metrics,
                                                    );
                                                    if kick_guards.conflicted {
                                                        proof_conflict = Some(
                                                            BuildProofConflict::OrderedKickGuard,
                                                        );
                                                        break 'build_subsets;
                                                    }
                                                    if let Some(proof) = proof {
                                                        certified_edge = Some((edge, proof));
                                                        break;
                                                    }
                                                }
                                            }
                                            if certified_edge.is_some() {
                                                continue;
                                            }
                                            if _movement_proofs.enabled && deleted_rows != 0 {
                                                movement_metrics.point_pose_attempts += 1;
                                                if workspace
                                                    .reachability
                                                    .try_prove_lock_pose_unreachable_at_minimum(
                                                        catalog,
                                                        board,
                                                        row.piece,
                                                        profile,
                                                        realization,
                                                        frame,
                                                    )
                                                {
                                                    movement_metrics.point_pose_proofs += 1;
                                                    let _ = edge_scratch.pop();
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            // Keep a valid hard-drop edge preferred. Otherwise a
                            // positive proof can supply this Boolean operation edge.
                            #[cfg(any(test, feature = "local-search-ab"))]
                            let harddrop_edge = harddrop_edge.or_else(|| {
                                certified_edge.map(|(edge, proof)| {
                                    match proof {
                                        PositiveEdgeProof::Reused => {}
                                        PositiveEdgeProof::FirstKick => {
                                            first_kick_metrics.selected_locks += 1;
                                        }
                                        PositiveEdgeProof::OrderedKick => {
                                            ordered_kick_metrics.selected_locks += 1;
                                        }
                                        PositiveEdgeProof::ReusedKickGuard => {
                                            kick_guard_metrics.reused_selected += 1;
                                        }
                                    }
                                    edge
                                })
                            });
                            let selected = if let Some(edge) = harddrop_edge {
                                Some(edge)
                            } else if edge_scratch.len() == scratch_start {
                                // No grounded concrete edge (or verified negative):
                                // do not initialize a template merely to visit none.
                                None
                            } else {
                                workspace.reachability.prepare_template(catalog, row.piece);
                                let mut reachable = None;
                                for edge in edge_scratch[scratch_start..].iter().copied() {
                                    if workspace
                                        .reachability
                                        .lock_reachable_after_harddrop_miss_in_frame(
                                            catalog,
                                            board,
                                            row.piece,
                                            edge.rotation,
                                            edge.x,
                                            edge.y,
                                            LocalRelationRowFrame::new(
                                                catalog.height(),
                                                deleted_rows,
                                            ),
                                        )
                                    {
                                        reachable = Some(edge);
                                        break;
                                    }
                                }
                                reachable
                            };
                            edge_scratch.truncate(scratch_start);
                            if let Some(edge) = selected {
                                try_push_build_edge(&mut edge_scratch, edge)?;
                            }
                        } else {
                            #[cfg(any(test, feature = "local-search-ab"))]
                            {
                                for realization in catalog.instantiations(row_id, deleted_rows) {
                                    let Some(edge) = prepare_edge(projection, realization, true)
                                    else {
                                        continue;
                                    };
                                    if !legal_admission_checked {
                                        if !workspace.legal_board_child_allows(
                                            catalog,
                                            problem.kick_profile().profile_id(),
                                            projection,
                                            child,
                                            graph_generation,
                                        ) {
                                            break;
                                        }
                                        legal_admission_checked = true;
                                    }
                                    if workspace.reachability.lock_reachable_instantiated_in_frame(
                                        catalog,
                                        board,
                                        row.piece,
                                        realization,
                                        LocalRelationRowFrame::new(catalog.height(), deleted_rows),
                                    ) {
                                        if let Some(policy) = chance_b2b_policy {
                                            let perfect_clear = edge.cleared_lines > 0
                                                && projection.state(child).0 == 0;
                                            if !b2b_build_edge_allows(
                                                catalog,
                                                &mut workspace.reachability,
                                                board,
                                                edge,
                                                perfect_clear,
                                                policy,
                                            ) {
                                                continue;
                                            }
                                        }
                                        try_push_build_edge(&mut edge_scratch, edge)?;
                                    }
                                }
                            }
                        }
                    }
                    if piece_language_projection_only
                        && reachability_mode == BuildReachabilityMode::Existing
                    {
                        // The exact one-edge-per-operation branch above emits in
                        // increasing operation-bit order. Before the BFS remap, each
                        // destination is subset | bit, with bit absent from subset:
                        // destinations are strictly increasing, so the sort's first
                        // key already fixes the order and no duplicate can exist.
                        debug_assert!(edge_scratch.windows(2).all(|pair| pair[0].to < pair[1].to));
                    } else {
                        // CountAll and geometry-only/finesse can retain several
                        // candidate realizations for the same operation.
                        edge_scratch.sort_unstable_by_key(|edge| {
                            (
                                edge.to,
                                edge.operation_index,
                                edge.piece,
                                edge.rotation,
                                edge.x,
                                edge.y,
                                edge.cleared_lines,
                            )
                        });
                        edge_scratch.dedup();
                    }
                    #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
                    let mut selected_operation_mask = 0_u16;
                    for edge in &mut edge_scratch {
                        let child_subset = edge.to as usize;
                        if workspace.graph_reachable_generations[child_subset] != graph_generation
                            || workspace.graph_subset_node_ids[child_subset]
                                == LEGAL_BOARD_PENDING_NODE
                        {
                            workspace.graph_reachable_generations[child_subset] = graph_generation;
                            let child_node = u32::try_from(subset_queue.len()).map_err(|_| {
                                WasmExactSearchError::InvalidProblem(
                                    "wasm_build_order_node_index_overflow",
                                )
                            })?;
                            workspace.graph_subset_node_ids[child_subset] = child_node;
                            subset_queue.try_reserve(1).map_err(|_| {
                                WasmExactSearchError::InvalidProblem(
                                    "wasm_build_order_queue_storage_unavailable",
                                )
                            })?;
                            if materialize_graph {
                                debug_assert_eq!(nodes.len(), subset_queue.len());
                                nodes.try_reserve(1).map_err(|_| {
                                    WasmExactSearchError::InvalidProblem(
                                        "wasm_build_order_node_storage_unavailable",
                                    )
                                })?;
                                nodes.push(BuildNode {
                                    edge_start: 0,
                                    edge_count: 0,
                                    piece_edge_start: 0,
                                    piece_edge_count: 0,
                                    depth: child_subset.count_ones() as u8,
                                    live: false,
                                    accepting: false,
                                });
                            }
                            subset_queue.push(child_subset as u16);
                        }
                        if materialize_graph {
                            edge.to = workspace.graph_subset_node_ids[child_subset];
                        }
                        #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
                        if !materialize_graph {
                            selected_operation_mask |= 1_u16 << edge.operation_index;
                        }
                    }
                    #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
                    if !materialize_graph {
                        debug_assert_eq!(allowed_operations.len(), node_index);
                        allowed_operations.push(selected_operation_mask);
                        selected_mask_edges += edge_scratch.len();
                        continue;
                    }
                    if !share_piece_edges {
                        let mut previous_piece_transition = None;
                        for edge in &edge_scratch {
                            let key = (edge.to, edge.piece);
                            if previous_piece_transition != Some(key) {
                                piece_edges.try_reserve(1).map_err(|_| {
                                    WasmExactSearchError::InvalidProblem(
                                        "wasm_build_order_piece_edge_storage_unavailable",
                                    )
                                })?;
                                piece_edges.push(*edge);
                                previous_piece_transition = Some(key);
                            }
                        }
                    }
                    edges.try_reserve(edge_scratch.len()).map_err(|_| {
                        WasmExactSearchError::InvalidProblem(
                            "wasm_build_order_edge_storage_unavailable",
                        )
                    })?;
                    edges.extend_from_slice(&edge_scratch);
                    nodes[node_index].edge_count = edge_scratch.len() as u32;
                    nodes[node_index].piece_edge_count = if share_piece_edges {
                        nodes[node_index].edge_count
                    } else {
                        piece_edges.len() as u32 - nodes[node_index].piece_edge_start
                    };
                }
            }
        }
        #[cfg(any(test, feature = "local-search-ab"))]
        cpu::structural_order::record_movement_clear(movement_metrics);
        #[cfg(any(test, feature = "local-search-ab"))]
        cpu::structural_order::record_first_kick_interval(first_kick_metrics);
        #[cfg(any(test, feature = "local-search-ab"))]
        cpu::structural_order::record_ordered_kick_interval(ordered_kick_metrics);
        #[cfg(any(test, feature = "local-search-ab"))]
        cpu::structural_order::record_conditional_order(conditional_metrics);
        #[cfg(any(test, feature = "local-search-ab"))]
        geometric_edge_reuse::record(geometric_reuse_metrics);
        #[cfg(any(test, feature = "local-search-ab"))]
        {
            if let Some(conflict) = proof_conflict {
                // Recycle un-published graph scratch, but keep only exact
                // template/reachability caches and exact physical projection.
                if materialize_graph {
                    workspace.graph_nodes = nodes;
                    workspace.graph_edges = edges;
                    workspace.graph_piece_edges = piece_edges;
                }
                #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
                if !materialize_graph {
                    allowed_operations.clear();
                    workspace.graph_allowed_operations = allowed_operations;
                }
                workspace.graph_subset_queue = subset_queue;
                workspace.graph_edge_scratch = edge_scratch;
                if conflict == BuildProofConflict::OrderedKickGuard {
                    kick_guard_metrics.conflicts += 1;
                }
                // Reuses in an aborted pass are not selected output edges.
                kick_guard_metrics.reused_selected = 0;
                cpu::structural_order::record_ordered_kick_guard_reuse(kick_guard_metrics);
                return Ok(BuildPassAttempt::Conflict(conflict));
            }
            cpu::structural_order::record_ordered_kick_guard_reuse(kick_guard_metrics);
        }
        #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
        if !materialize_graph {
            let visited_subsets = subset_queue.len();
            let reachability_states = workspace
                .reachability
                .generated_state_count()
                .saturating_sub(reachability_states_before);
            let mut pieces = [PieceKind::I; 15];
            for (index, &row_id) in candidate.row_ids().iter().enumerate() {
                pieces[index] = catalog.skeleton(row_id).piece;
            }
            let language_root = workspace
                .piece_order_languages
                .compile_traversed_subset_masks(
                    &pieces[..operation_count],
                    &subset_queue,
                    &allowed_operations,
                    &workspace.graph_subset_node_ids[..state_count],
                    accepting_reached,
                );
            workspace.record_operation_mask_pass(|metrics| {
                metrics.mask_passes += 1;
                metrics.mask_live_passes += usize::from(accepting_reached);
                metrics.visited_subsets += visited_subsets;
                metrics.selected_edges += selected_mask_edges;
                #[cfg(test)]
                {
                    metrics.mask_dead_passes += usize::from(!accepting_reached);
                    metrics.max_mask_capacity =
                        metrics.max_mask_capacity.max(allowed_operations.capacity());
                    metrics.max_mask_owner_node_capacity =
                        metrics.max_mask_owner_node_capacity.max(nodes.capacity());
                    metrics.max_mask_owner_edge_capacity = metrics
                        .max_mask_owner_edge_capacity
                        .max(edges.capacity() + piece_edges.capacity());
                }
            });
            allowed_operations.clear();
            workspace.graph_allowed_operations = allowed_operations;
            subset_queue.clear();
            workspace.graph_subset_queue = subset_queue;
            edge_scratch.clear();
            workspace.graph_edge_scratch = edge_scratch;
            return Ok(BuildPassAttempt::Complete(
                BuildPassOutput::OperationMasks {
                    language_root: language_root?,
                    visited_subsets,
                    reachability_states,
                },
            ));
        }
        #[cfg(any(test, all(feature = "local-search-ab", feature = "parallel")))]
        workspace.record_operation_mask_pass(|metrics| {
            metrics.graph_passes += 1;
            metrics.visited_subsets += nodes.len();
            metrics.selected_edges += edges.len();
            #[cfg(test)]
            {
                metrics.max_node_capacity = metrics.max_node_capacity.max(nodes.capacity());
                metrics.max_edge_capacity = metrics.max_edge_capacity.max(edges.capacity());
                metrics.max_piece_edge_capacity =
                    metrics.max_piece_edge_capacity.max(piece_edges.capacity());
            }
        });
        #[cfg(any(test, feature = "local-search-ab"))]
        let fuse_language = cpu::placement_dependency::enabled()
            && piece_language_projection_only
            && problem.count_policy() == PcCountPolicy::CountUnique
            && reachability_mode == BuildReachabilityMode::Existing;
        #[cfg(not(any(test, feature = "local-search-ab")))]
        let fuse_language = false;
        if !fuse_language {
            for index in (0..nodes.len()).rev() {
                if nodes[index].live {
                    continue;
                }
                let start = nodes[index].edge_start as usize;
                let end = start + nodes[index].edge_count as usize;
                nodes[index].live = edges[start..end]
                    .iter()
                    .any(|edge| nodes[edge.to as usize].live);
            }
        }
        edge_scratch.clear();
        workspace.graph_edge_scratch = edge_scratch;
        subset_queue.clear();
        workspace.graph_subset_queue = subset_queue;
        let graph = Self {
            nodes,
            edges,
            piece_edges,
            piece_edges_share_operation_edges: share_piece_edges,
            root: 0,
            reachability_states: workspace
                .reachability
                .generated_state_count()
                .saturating_sub(reachability_states_before),
            #[cfg(any(test, feature = "local-search-ab"))]
            canonical_language_root: None,
        };
        #[cfg(any(test, feature = "local-search-ab"))]
        let graph = if fuse_language && accepting_reached {
            let mut graph = graph;
            cpu::placement_dependency::record(|metrics| {
                metrics.fused_language_graphs += 1;
                metrics.fused_language_nodes += graph.nodes.len() as u64;
                metrics.fused_language_edges += if graph.piece_edges_share_operation_edges {
                    graph.edges.len()
                } else {
                    graph.piece_edges.len()
                } as u64;
            });
            graph.canonical_language_root = match workspace
                .piece_order_languages
                .canonicalize_and_mark_live(&mut graph)
            {
                Ok(root) => root,
                Err(error) => {
                    workspace.recycle_graph(graph);
                    return Err(error);
                }
            };
            graph
        } else {
            if fuse_language {
                // Every node starts nonlive, and only accepting terminals can
                // seed a live suffix. With no such terminal, the graph already
                // denotes the empty language; leave its root ID unset without
                // initializing classes or visiting edges again.
                cpu::placement_dependency::record(|metrics| {
                    metrics.skipped_dead_language_graphs += 1;
                    metrics.skipped_dead_language_nodes += graph.nodes.len() as u64;
                });
            }
            graph
        };
        Ok(BuildPassAttempt::Complete(BuildPassOutput::Graph(graph)))
    }
}

fn try_push_build_edge(
    storage: &mut Vec<BuildEdge>,
    edge: BuildEdge,
) -> Result<(), WasmExactSearchError> {
    storage.try_reserve(1).map_err(|_| {
        WasmExactSearchError::InvalidProblem("wasm_build_order_edge_scratch_storage_unavailable")
    })?;
    storage.push(edge);
    Ok(())
}

fn annotate_and_prune_finesse_graph(
    problem: &SearchProblem,
    catalog: &GeometryCatalog,
    projection: &mut CandidateProjection,
    graph: &mut BuildOrderGraph,
    reachability: &mut ReachabilityWorkspace,
    spin_coverage_requested: bool,
    control: &ExecutionControl,
) -> Result<PreparedFinesseLanguage, WasmExactSearchError> {
    annotate_and_prune_finesse_graph_with_query_count(
        problem,
        catalog,
        projection,
        graph,
        reachability,
        spin_coverage_requested,
        control,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn annotate_and_prune_finesse_graph_with_query_count(
    problem: &SearchProblem,
    catalog: &GeometryCatalog,
    projection: &mut CandidateProjection,
    graph: &mut BuildOrderGraph,
    reachability: &mut ReachabilityWorkspace,
    spin_coverage_requested: bool,
    control: &ExecutionControl,
    query_count: Option<&mut usize>,
) -> Result<PreparedFinesseLanguage, WasmExactSearchError> {
    #[cfg(any(test, feature = "local-search-ab"))]
    {
        // Finesse may replace the edge set, invalidating any earlier suffix ID.
        graph.canonical_language_root = None;
    }
    let target_grouping_span = SearchStageSpan::begin(ExecutorSearchStage::FinesseTargetGrouping);
    let mut subsets = vec![usize::MAX; graph.nodes.len()];
    subsets[graph.root as usize] = 0;
    // Child entries are populated while earlier indices are traversed, so an iterator
    // borrow would incorrectly cover the same mutable work array for the whole loop.
    #[allow(clippy::needless_range_loop)]
    for node_index in 0..graph.nodes.len() {
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let subset = subsets[node_index];
        if subset == usize::MAX {
            continue;
        }
        for edge in graph.edges(node_index) {
            let child_subset = subset | (1_usize << edge.operation_index);
            let child = &mut subsets[edge.to as usize];
            if *child == usize::MAX {
                *child = child_subset;
            } else if *child != child_subset {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_finesse_build_order_subset_mismatch",
                ));
            }
        }
    }
    let size = BoardSize::new(u16::from(catalog.width()), u16::from(catalog.height()))
        .map_err(|_| WasmExactSearchError::InvalidProblem("wasm_finesse_board_size_invalid"))?;
    let layout = Board64Layout::new(size).map_err(|_| {
        WasmExactSearchError::InvalidProblem("wasm_finesse_compact_board_layout_invalid")
    })?;
    // Admission and the owning finesse material currently use this canonical
    // table. Borrow the same owner here rather than adding an outer clone;
    // broader verified/imported tables need their matching payload accounting.
    let kick_profile =
        cpu::kick_profiles::builtin_kick_profile(problem.kick_profile().profile_id()).ok_or(
            WasmExactSearchError::InvalidProblem("wasm_finesse_kick_profile_unavailable"),
        )?;
    let mut edge_costs = vec![None; graph.edges.len()];
    let mut edge_terminal_evidence = vec![None; graph.edges.len()];
    let b2b_policy = finesse_b2b_policy(problem);
    let prune_semantics = semantic_pruning_enabled();
    let mut grouped_target_count = 0_usize;
    let mut groups = FrozenFinesseTargetGroups::new();
    for (node_index, &subset) in subsets.iter().enumerate().take(graph.nodes.len()) {
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        if subset == usize::MAX || (prune_semantics && !graph.nodes[node_index].live) {
            continue;
        }
        let board = projection.state(subset).0;
        let node = &graph.nodes[node_index];
        let edge_start = node.edge_start as usize;
        let finesse_board = FinesseBoard::new(layout, board)
            .map_err(|_| WasmExactSearchError::InvalidProblem("wasm_finesse_board_invalid"))?;
        for (local_index, edge) in graph.edges(node_index).iter().copied().enumerate() {
            let edge_index = edge_start + local_index;
            if prune_semantics && !graph.nodes[edge.to as usize].live {
                continue;
            }
            let child_subset = subset | (1_usize << edge.operation_index);
            let perfect_clear = (spin_coverage_requested || b2b_policy.is_some())
                && edge.cleared_lines > 0
                && projection.state(child_subset).0 == 0;
            if prune_semantics
                && b2b_policy.is_some_and(|policy| {
                    policy.before_spin_evidence(edge.piece, edge.cleared_lines, perfect_clear)
                        == BeforeSpinEvidenceDecision::Rejects
                })
            {
                continue;
            }
            // The clear-only predicate reads no movement fields. Keep the
            // separate terminal-label contract (including Simple T), and keep
            // all evidence when the caller requests spin coverage as well.
            let clear_facts = ScoringExecutionEdge::new(
                edge.to,
                edge.operation_index,
                edge.piece,
                edge.rotation,
                edge.x,
                edge.y,
                edge.cleared_lines,
                0,
                0,
                ScoringLockEvidence::no_rotation(edge.rotation),
            )
            .with_perfect_clear(perfect_clear);
            let needs_lock_evidence = spin_coverage_requested
                || b2b_policy.is_some_and(|policy| {
                    !prune_semantics || policy.requires_recognized_spin(clear_facts)
                });
            let (terminal_evidence, allowed) = if needs_lock_evidence {
                let lock_evidence = reachability.scoring_lock_evidence(
                    catalog,
                    board,
                    edge.piece,
                    edge.rotation,
                    edge.x,
                    edge.y,
                );
                let (blocked_t_corners, blocked_t_front_corners) = if edge.piece == PieceKind::T {
                    t_corner_evidence(
                        catalog.width(),
                        catalog.height(),
                        board,
                        edge.rotation,
                        edge.x,
                        edge.y,
                    )
                } else {
                    (0, 0)
                };
                let scoring_edge = ScoringExecutionEdge::new(
                    edge.to,
                    edge.operation_index,
                    edge.piece,
                    edge.rotation,
                    edge.x,
                    edge.y,
                    edge.cleared_lines,
                    blocked_t_corners,
                    blocked_t_front_corners,
                    lock_evidence,
                )
                .with_perfect_clear(perfect_clear);
                let (allowed, exact_evidence_required) = finesse_scoring_edge_requirement(
                    spin_coverage_requested,
                    b2b_policy,
                    scoring_edge,
                );
                (
                    (allowed && exact_evidence_required)
                        .then(|| finesse_terminal_label(lock_evidence, edge.rotation))
                        .transpose()?,
                    allowed,
                )
            } else {
                (None, true)
            };
            if prune_semantics && !allowed {
                // Costs/evidence are already None. Do not retain a target or
                // start a board/piece BFS for a policy-rejected transition.
                continue;
            }
            push_frozen_finesse_target(
                &mut groups,
                finesse_board,
                edge.piece,
                GroupedFinesseTarget::new(
                    edge_index,
                    FinesseTarget::new(edge.rotation, i16::from(edge.x), i16::from(edge.y)),
                    terminal_evidence,
                    allowed,
                ),
            );
            grouped_target_count += 1;
        }
    }
    target_grouping_span.finish(grouped_target_count as u64);

    let movement_span = SearchStageSpan::begin(ExecutorSearchStage::FinesseMovementBfs);
    let query_traversals = annotate_frozen_finesse_target_groups(
        groups,
        problem.spawn_profile(),
        kick_profile,
        &mut edge_costs,
        &mut edge_terminal_evidence,
        control,
        "wasm_finesse_movement_search_failed",
        "wasm_finesse_scoring_evidence_search_failed",
    )?;
    if let Some(query_count) = query_count {
        *query_count = query_traversals;
    }
    movement_span.finish(grouped_target_count as u64);

    let prune_span = SearchStageSpan::begin(ExecutorSearchStage::FinesseAnnotationPrune);
    let mut live = graph
        .nodes
        .iter()
        .map(BuildNode::accepting)
        .collect::<Vec<_>>();
    for node_index in (0..graph.nodes.len()).rev() {
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        if live[node_index] {
            continue;
        }
        let node = &graph.nodes[node_index];
        let start = node.edge_start as usize;
        live[node_index] = graph
            .edges(node_index)
            .iter()
            .enumerate()
            .any(|(offset, edge)| edge_costs[start + offset].is_some() && live[edge.to as usize]);
    }

    let surviving_edges = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(node_index, node)| {
            if !live[node_index] {
                return 0;
            }
            let start = node.edge_start as usize;
            graph
                .edges(node_index)
                .iter()
                .enumerate()
                .filter(|(offset, edge)| {
                    edge_costs[start + offset].is_some() && live[edge.to as usize]
                })
                .count()
        })
        .sum::<usize>();
    // Stable compaction preserves the original edge-index tie order without
    // holding old_edges + new_edges + old_piece_edges + new_piece_edges at once.
    // Reuse both BuildUp buffers; only the owned cost-language output is new.
    graph.piece_edges.clear();
    graph
        .piece_edges
        .try_reserve_exact(surviving_edges)
        .map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_finesse_piece_edge_storage_unavailable")
        })?;
    let mut write_edge = 0_usize;
    let mut prepared_nodes = Vec::with_capacity(graph.nodes.len());
    let mut prepared_edges = Vec::with_capacity(surviving_edges);
    for (node_index, node) in graph.nodes.iter_mut().enumerate() {
        let old_start = node.edge_start as usize;
        let old_end = old_start + node.edge_count as usize;
        node.live = live[node_index];
        node.edge_start = write_edge as u32;
        node.piece_edge_start = graph.piece_edges.len() as u32;
        let prepared_start = prepared_edges.len() as u32;
        if node.live {
            for original_index in old_start..old_end {
                let edge = graph.edges[original_index];
                let Some(cost) = edge_costs[original_index] else {
                    continue;
                };
                if !live[edge.to as usize] {
                    continue;
                }
                debug_assert!(write_edge <= original_index);
                graph.edges[write_edge] = edge;
                write_edge += 1;
                prepared_edges.push(PreparedFinesseEdge {
                    child: edge.to,
                    piece: edge.piece,
                    cost,
                    transition_order: u32::try_from(original_index).unwrap_or(u32::MAX),
                    action_key: GeometryActionKey::new(
                        edge.piece,
                        edge.rotation,
                        i16::from(edge.x),
                        i16::from(edge.y),
                    ),
                    terminal_evidence: edge_terminal_evidence[original_index],
                });
            }
        }
        node.edge_count = write_edge as u32 - node.edge_start;
        let mut previous = None;
        for edge in &graph.edges[node.edge_start as usize..write_edge] {
            let key = (edge.to, edge.piece);
            if previous != Some(key) {
                graph.piece_edges.push(*edge);
                previous = Some(key);
            }
        }
        node.piece_edge_count = graph.piece_edges.len() as u32 - node.piece_edge_start;
        prepared_nodes.push(PreparedFinesseNode {
            edge_start: prepared_start,
            edge_count: prepared_edges.len() as u32 - prepared_start,
            depth: node.depth,
            accepting: node.accepting,
            source_board: (node.live && subsets[node_index] != usize::MAX)
                .then(|| FinesseBoard::new(layout, projection.state(subsets[node_index]).0))
                .transpose()
                .map_err(|_| WasmExactSearchError::InvalidProblem("wasm_finesse_board_invalid"))?,
        });
    }
    graph.edges.truncate(write_edge);
    graph.piece_edges_share_operation_edges = false;
    prune_span.finish(prepared_edges.len() as u64);
    Ok(PreparedFinesseLanguage {
        nodes: prepared_nodes,
        edges: prepared_edges,
        root: graph.root,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn verify(
    problem: &SearchProblem,
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
    target: &TargetGroup,
    projection: &mut CandidateProjection,
    workspace: &mut BuildUpWorkspace,
    evaluator: &mut CoverageProductEvaluator,
    retain_trace: bool,
    profile_scale: u64,
    completion: BuildCompletion,
    finesse_requested: bool,
    finesse_spin_coverage_requested: bool,
    movement_proofs: &CandidateMovementProofs,
    feasibility: RealizationFeasibility,
    chance_b2b_policy: Option<BackToBackEdgePolicy>,
    graph_span: SearchStageSpan,
    finesse_geometry_span: Option<SearchStageSpan>,
    control: &ExecutionControl,
) -> Result<CandidateBuildResult, WasmExactSearchError> {
    let universe = problem.piece_source().materialized_universe().ok_or(
        WasmExactSearchError::InvalidProblem("wasm_piece_source_not_materialized"),
    )?;
    let feasibility_states = feasibility.explored_states();
    let mut graph = BuildOrderGraph::build_with_edge_policy(
        problem,
        catalog,
        candidate,
        projection,
        workspace,
        problem.count_policy() == PcCountPolicy::CountUnique && chance_b2b_policy.is_none(),
        completion,
        Some(feasibility),
        if finesse_requested {
            BuildReachabilityMode::GeometryOnly
        } else {
            BuildReachabilityMode::Existing
        },
        movement_proofs,
        chance_b2b_policy,
    )?;
    graph_span.finish(graph.nodes.len() as u64);
    if let Some(span) = finesse_geometry_span {
        span.finish(graph.nodes.len() as u64);
    }
    let finesse_language = if finesse_requested {
        match annotate_and_prune_finesse_graph(
            problem,
            catalog,
            projection,
            &mut graph,
            &mut workspace.reachability,
            finesse_spin_coverage_requested,
            control,
        ) {
            Ok(language) => Some(language),
            Err(error) => {
                workspace.recycle_graph(graph);
                return Err(error);
            }
        }
    } else {
        None
    };
    let coverage_span = SearchStageSpan::begin_scaled(
        ExecutorSearchStage::WasmCoverageLanguageProduct,
        profile_scale,
    );
    let coverage = cover_graph(
        problem,
        target,
        workspace,
        evaluator,
        &graph,
        finesse_language.as_ref(),
        profile_scale,
        control,
    );
    let mut result = match coverage {
        Ok(result) => result,
        Err(error) => {
            workspace.recycle_graph(graph);
            return Err(error);
        }
    };
    if retain_trace {
        if let Some(pattern) = result.witness_pattern_id {
            let pattern_id =
                clearra_coverage::pattern::pattern_id::PatternId::new(pattern as usize);
            let sequence = universe.sequence(pattern_id);
            result.representative_path = first_pattern_path(
                &graph,
                sequence.as_ref(),
                problem.supply().hold_enabled(),
                problem.supply().projects_unplaced_lookahead(),
                problem.supply().projects_standard_bag_lookahead(),
                problem.initial_hold(),
                CoverageState {
                    node: graph.root,
                    cursor: problem.initial_hold().cursor(),
                    hold: problem.initial_hold().hold_piece(),
                },
                finesse_language.as_ref().map(|language| FinessePathGuard {
                    nodes: &language.nodes,
                    spawn_profile: problem.spawn_profile(),
                }),
            );
        }
    }
    coverage_span.finish(result.coverage_product_edge_checks as u64);
    #[cfg(test)]
    if retain_trace && !result.representative_path.is_empty() {
        record_operation_mask_test_pass(|metrics| metrics.representative_graph_paths += 1);
    }
    result.graph_nodes = graph.nodes.len();
    result.reachability_states = graph.reachability_states;
    result.feasibility_states = feasibility_states;
    result.finesse_language = finesse_language;
    workspace.recycle_graph(graph);
    Ok(result)
}

/// A single physical graph owns all path counts, finesse guards and replay
/// ordinals. Only Boolean coverage may be shared by interned language ID.
#[allow(clippy::too_many_arguments)]
fn cover_graph(
    problem: &SearchProblem,
    target: &TargetGroup,
    workspace: &mut BuildUpWorkspace,
    evaluator: &mut CoverageProductEvaluator,
    graph: &BuildOrderGraph,
    finesse: Option<&PreparedFinesseLanguage>,
    _profile_scale: u64,
    control: &ExecutionControl,
) -> Result<CandidateBuildResult, WasmExactSearchError> {
    if !graph.is_live() {
        return Ok(certified_language_result(None));
    }
    let count_paths = problem.count_policy() == PcCountPolicy::CountAll;
    let supply = problem.supply();
    if let Some(prepared) = finesse {
        let index = target
            .pattern_index
            .as_deref()
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_finesse_concrete_pattern_index_not_compiled",
            ))?;
        return evaluator
            .evaluate_with_finesse(
                graph,
                index,
                problem.initial_hold(),
                supply.hold_enabled(),
                supply.projects_unplaced_lookahead(),
                supply.projects_standard_bag_lookahead(),
                count_paths,
                false,
                &prepared.nodes,
                problem.spawn_profile(),
                control,
            )
            .map(indexed_product_result);
    }

    let observe = problem
        .queue_observation_policy()
        .requires_observation_policy();
    // Observation and the Boolean supply product need the same canonical
    // language. CountAll without observation never needs its construction.
    let mut canonicalize = || {
        #[cfg(any(test, feature = "local-search-ab"))]
        if let Some(root) = graph.canonical_language_root {
            return Ok(root);
        }
        #[cfg(all(
            feature = "local-search-ab",
            feature = "parallel",
            not(target_family = "wasm")
        ))]
        let span = (!observe).then(|| {
            SearchStageSpan::begin_scaled(
                ExecutorSearchStage::StrictReferenceLanguage,
                _profile_scale,
            )
        });
        let root = workspace.piece_order_languages.canonicalize(graph)?;
        #[cfg(all(
            feature = "local-search-ab",
            feature = "parallel",
            not(target_family = "wasm")
        ))]
        if let Some(span) = span {
            span.finish(1);
        }
        Ok::<_, WasmExactSearchError>(root)
    };
    if count_paths {
        let observation = observe.then(canonicalize).transpose()?;
        let index = target
            .pattern_index
            .as_deref()
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_concrete_pattern_index_not_compiled",
            ))?;
        let product = evaluator.evaluate(
            graph,
            index,
            problem.initial_hold(),
            supply.hold_enabled(),
            supply.projects_unplaced_lookahead(),
            supply.projects_standard_bag_lookahead(),
            true,
            false,
            control,
        )?;
        let mut result = indexed_product_result(product);
        result.observation_language_root = observation;
        return Ok(result);
    }

    let root = canonicalize()?;
    #[cfg(all(
        feature = "local-search-ab",
        feature = "parallel",
        not(target_family = "wasm")
    ))]
    let bag_span = SearchStageSpan::begin_scaled(
        ExecutorSearchStage::StrictStandardBagProduct,
        _profile_scale,
    );
    let symbolic =
        workspace.cover_standard_bag_language(problem, root, Some(target.key.counts()), control)?;
    #[cfg(all(
        feature = "local-search-ab",
        feature = "parallel",
        not(target_family = "wasm")
    ))]
    bag_span.finish(
        symbolic
            .as_ref()
            .map_or(0, |value| value.edge_checks as u64),
    );
    let mut result = if let Some(symbolic) = symbolic {
        certified_language_result(Some(symbolic))
    } else {
        indexed_product_result(BuildUpWorkspace::cover_indexed_language(
            &mut workspace.piece_order_languages,
            problem,
            target,
            root,
            IndexedCoverageSource::Graph(graph),
            evaluator,
            control,
        )?)
    };
    result.observation_language_root = observe.then_some(root);
    Ok(result)
}

pub(super) fn scoring(
    problem: &SearchProblem,
    catalog: &GeometryCatalog,
    candidate: GeometryCandidate,
    candidate_id: u64,
    mut projection: CandidateProjection,
    workspace: &mut BuildUpWorkspace,
    completion: BuildCompletion,
) -> Result<Option<ExactScoringExecutionGraph>, WasmExactSearchError> {
    let identity = candidate.identity;
    let b2b_policy = finesse_b2b_policy(problem);
    let graph = match BuildOrderGraph::build_with_edge_policy(
        problem,
        catalog,
        &candidate,
        &mut projection,
        workspace,
        false,
        completion,
        None,
        BuildReachabilityMode::Existing,
        &CandidateMovementProofs::default(),
        b2b_policy,
    ) {
        Ok(graph) => graph,
        Err(error) => {
            workspace.recycle_projection(projection);
            return Err(error);
        }
    };
    if !graph.nodes[graph.root as usize].live {
        workspace.recycle_graph(graph);
        workspace.recycle_projection(projection);
        if b2b_policy.is_some() && semantic_pruning_enabled() {
            // A complete policy rejection is evidence, not a missing physical
            // graph. Keep the raw candidate identity and a nonaccepting root;
            // `None` would incorrectly mark the owning batch incomplete.
            let mut nodes = Vec::new();
            nodes.try_reserve_exact(1).map_err(|_| {
                WasmExactSearchError::InvalidProblem("wasm_scoring_node_storage_unavailable")
            })?;
            nodes.push(ScoringExecutionNode::new(0, 0, false));
            return Ok(Some(ExactScoringExecutionGraph::new(
                candidate_id,
                identity,
                0,
                nodes,
                Vec::new(),
            )));
        }
        return Ok(None);
    }

    let mut subsets = Vec::new();
    subsets.try_reserve_exact(graph.nodes.len()).map_err(|_| {
        WasmExactSearchError::InvalidProblem("wasm_scoring_subset_storage_unavailable")
    })?;
    subsets.resize(graph.nodes.len(), usize::MAX);
    subsets[graph.root as usize] = 0;
    for node_index in 0..graph.nodes.len() {
        let subset = subsets[node_index];
        if subset == usize::MAX {
            continue;
        }
        for edge in graph.edges(node_index) {
            let child_subset = subset | (1_usize << edge.operation_index);
            let child = &mut subsets[edge.to as usize];
            if *child == usize::MAX {
                *child = child_subset;
            } else if *child != child_subset {
                workspace.recycle_graph(graph);
                workspace.recycle_projection(projection);
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_scoring_build_order_subset_mismatch",
                ));
            }
        }
    }

    let mut scoring_nodes = Vec::new();
    scoring_nodes
        .try_reserve_exact(graph.nodes.len())
        .map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_scoring_node_storage_unavailable")
        })?;
    let mut scoring_edges = Vec::new();
    scoring_edges
        .try_reserve_exact(graph.edges.len())
        .map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_scoring_edge_storage_unavailable")
        })?;
    for (node_index, node) in graph.nodes.iter().enumerate() {
        let edge_start = scoring_edges.len() as u32;
        if node.live {
            let subset = subsets[node_index];
            let board = projection.state(subset).0;
            for edge in graph
                .edges(node_index)
                .iter()
                .filter(|edge| graph.nodes[edge.to as usize].live)
            {
                let lock_evidence = workspace.reachability.scoring_lock_evidence(
                    catalog,
                    board,
                    edge.piece,
                    edge.rotation,
                    edge.x,
                    edge.y,
                );
                let (blocked_t_corners, blocked_t_front_corners) = if edge.piece == PieceKind::T {
                    t_corner_evidence(
                        catalog.width(),
                        catalog.height(),
                        board,
                        edge.rotation,
                        edge.x,
                        edge.y,
                    )
                } else {
                    (0, 0)
                };
                let child_subset = subset | (1_usize << edge.operation_index);
                let perfect_clear = edge.cleared_lines > 0 && projection.state(child_subset).0 == 0;
                scoring_edges.push(
                    ScoringExecutionEdge::new(
                        edge.to,
                        edge.operation_index,
                        edge.piece,
                        edge.rotation,
                        edge.x,
                        edge.y,
                        edge.cleared_lines,
                        blocked_t_corners,
                        blocked_t_front_corners,
                        lock_evidence,
                    )
                    .with_perfect_clear(perfect_clear),
                );
            }
        }
        scoring_nodes.push(ScoringExecutionNode::new(
            edge_start,
            scoring_edges.len() as u32 - edge_start,
            node.accepting(),
        ));
    }
    let result = ExactScoringExecutionGraph::new(
        candidate_id,
        identity,
        graph.root,
        scoring_nodes,
        scoring_edges,
    );
    workspace.recycle_graph(graph);
    workspace.recycle_projection(projection);
    Ok(Some(result))
}
