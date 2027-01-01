//! Typed consumers of the same (subset, operation, rotation) relation.
//! A piece word suffices for coverage. Counts use rotation weights, scoring
//! retains the last legal kick, and finesse intersects with labelled movement
//! costs before taking a second backwards closure.

use super::pose_dependencies::PoseDependencies;
use super::*;

fn check(control: &ExecutionControl) -> Result<(), WasmExactSearchError> {
    if control.is_cancelled() {
        Err(WasmExactSearchError::Cancelled)
    } else {
        Ok(())
    }
}

fn bit(edge: BuildEdge) -> u64 {
    1 << (4 * edge.operation_index + edge.rotation.quarter_turns())
}

struct Frame<'a> {
    catalog: &'a GeometryCatalog,
    candidate: &'a GeometryCandidate,
    projection: &'a CandidateProjection,
    queue: &'a [u16],
    ids: &'a [u32],
}

impl Frame<'_> {
    fn board(&self, node: usize) -> u64 {
        let subset = usize::from(self.queue[node]);
        debug_assert_eq!(
            self.projection.state_generations[subset],
            self.projection.generation
        );
        self.projection.physical_boards[subset]
    }

    fn perfect_clear(&self, edge: BuildEdge) -> bool {
        edge.cleared_lines != 0 && self.board(edge.to as usize) == 0
    }

    fn edges(
        &self,
        poses: &PoseDependencies,
        node: usize,
        live_only: bool,
    ) -> impl Iterator<Item = BuildEdge> + '_ {
        poses.edges(
            node,
            self.catalog,
            self.candidate,
            self.projection,
            self.queue,
            self.ids,
            live_only,
        )
    }
}

pub(super) fn scoring_edge(
    catalog: &GeometryCatalog,
    reachability: &mut ReachabilityWorkspace,
    board: u64,
    edge: BuildEdge,
    perfect_clear: bool,
) -> ScoringExecutionEdge {
    let proof = reachability.scoring_lock_evidence(
        catalog,
        board,
        edge.piece,
        edge.rotation,
        edge.x,
        edge.y,
    );
    let (corners, front) = if edge.piece == PieceKind::T {
        super::super::candidate_relation::t_corner_evidence(
            catalog.width(),
            catalog.height(),
            ExtendedBoard::from_words([board, 0, 0, 0]),
            edge.rotation,
            edge.x,
            edge.y,
        )
    } else {
        (0, 0)
    };
    ScoringExecutionEdge::new(
        edge.to,
        edge.operation_index,
        edge.piece,
        edge.rotation,
        edge.x,
        edge.y,
        edge.cleared_lines,
        corners,
        front,
        proof,
    )
    .with_perfect_clear(perfect_clear)
}

/// The retained execution graph is a public postprocessing contract. Emit it
/// directly, including the original BFS slots for dead prefixes. Score chains,
/// hold history and combo state remain separate in the execution product.
#[allow(clippy::too_many_arguments)]
pub(super) fn scoring(
    problem: &SearchProblem,
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
    candidate_id: u64,
    projection: &mut CandidateProjection,
    workspace: &mut BuildUpWorkspace,
    completion: BuildCompletion,
    control: &ExecutionControl,
) -> Result<Option<ExactScoringExecutionGraph>, WasmExactSearchError> {
    let policy = finesse_b2b_policy(problem).filter(|_| semantic_pruning_enabled());
    let poses = PoseDependencies::compile(
        problem,
        catalog,
        candidate,
        projection,
        workspace,
        completion,
        BuildReachabilityMode::Existing,
        None,
        policy,
        control,
    )?;
    let frame = Frame {
        catalog,
        candidate,
        projection,
        queue: &workspace.graph_subset_queue,
        ids: &workspace.graph_subset_node_ids,
    };
    if !poses.live(0) && policy.is_none() {
        return Ok(None);
    }
    let n = if poses.live(0) { poses.len() } else { 1 };
    let mut nodes = Vec::new();
    nodes.try_reserve_exact(n).map_err(|_| {
        WasmExactSearchError::InvalidProblem("wasm_scoring_node_storage_unavailable")
    })?;
    let edge_count = (0..n)
        .map(|i| poses.live_poses(i).count_ones() as usize)
        .sum();
    let mut edges = Vec::new();
    edges.try_reserve_exact(edge_count).map_err(|_| {
        WasmExactSearchError::InvalidProblem("wasm_scoring_edge_storage_unavailable")
    })?;
    for i in 0..n {
        check(control)?;
        let first = edges.len() as u32;
        for edge in frame.edges(&poses, i, true) {
            edges.push(scoring_edge(
                catalog,
                &mut workspace.reachability,
                frame.board(i),
                edge,
                frame.perfect_clear(edge),
            ));
        }
        nodes.push(ScoringExecutionNode::new(
            first,
            edges.len() as u32 - first,
            poses.accepting(i),
        ));
    }
    Ok(Some(ExactScoringExecutionGraph::new(
        candidate_id,
        candidate.identity,
        0,
        nodes,
        edges,
    )))
}

struct PosePaths<'a> {
    frame: Frame<'a>,
    poses: &'a PoseDependencies,
}

impl OrderedPaths for PosePaths<'_> {
    fn accepting(&self, node: usize) -> bool {
        self.poses.accepting(node)
    }
    fn live_edges(&self, node: usize) -> impl Iterator<Item = BuildEdge> + '_ {
        self.frame.edges(self.poses, node, true)
    }
}

fn filter_chance(
    frame: &Frame<'_>,
    poses: &mut PoseDependencies,
    policy: BackToBackEdgePolicy,
    reachability: &mut ReachabilityWorkspace,
    control: &ExecutionControl,
) -> Result<(), WasmExactSearchError> {
    for i in 0..poses.len() {
        check(control)?;
        let mut allowed = 0;
        for edge in frame.edges(poses, i, true) {
            if b2b_build_edge_allows(
                frame.catalog,
                reachability,
                frame.board(i),
                edge,
                frame.perfect_clear(edge),
                policy,
            ) {
                allowed |= bit(edge);
            }
        }
        poses.restrict(i, allowed);
    }
    poses.refresh_liveness(frame.queue, frame.ids);
    Ok(())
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
    completion: BuildCompletion,
    feasibility: RealizationFeasibility,
    retain_trace: bool,
    finesse_requested: bool,
    spin: bool,
    policy: Option<BackToBackEdgePolicy>,
    graph_span: SearchStageSpan,
    finesse_geometry_span: Option<SearchStageSpan>,
    profile_scale: u64,
    control: &ExecutionControl,
) -> Result<CandidateBuildResult, WasmExactSearchError> {
    let before = workspace.reachability.generated_state_count();
    let mode = if finesse_requested {
        BuildReachabilityMode::GeometryOnly
    } else {
        BuildReachabilityMode::Existing
    };
    let mut poses = PoseDependencies::compile(
        problem,
        catalog,
        candidate,
        projection,
        workspace,
        completion,
        mode,
        Some(feasibility),
        policy,
        control,
    )?;
    let mut pieces = [PieceKind::I; super::super::MAX_BOARD64_PIECES];
    let pieces = &mut pieces[..candidate.row_ids().len()];
    for (piece, &row) in pieces.iter_mut().zip(candidate.row_ids()) {
        *piece = catalog.skeleton(row).piece;
    }
    // A B2B proof is an intersection of the physical edge language with
    // the permitted locks, before projection onto supply. Cutting after
    // projection would lose the distinction between two locks of one piece.
    // Snapshot the original language while all poses are still live. Only
    // membership is needed for both pre-B2B identity audits.
    let dual = workspace.b2b_inventory.is_some();
    let mut audit_work = (0, 0);
    let policy = if dual && poses.live(0) {
        let raw = if let Some(index) = target.pattern_index.as_deref() {
            indexed_product_result(evaluator.evaluate_poses(
                &poses,
                pieces,
                &workspace.graph_subset_queue,
                &workspace.graph_subset_node_ids,
                index,
                problem,
                None,
                control,
            )?)
        } else {
            let root = workspace.piece_order_languages.canonicalize_poses(
                &poses,
                pieces,
                &workspace.graph_subset_queue,
                &workspace.graph_subset_node_ids,
            )?;
            let proof = workspace
                .cover_standard_bag_language(problem, root, Some(target.key.counts()), control)?
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_pc_b2b_source_missing",
                ))?;
            certified_language_result(Some(proof))
        };
        audit_work = (
            raw.coverage_product_states,
            raw.coverage_product_edge_checks,
        );
        if raw.buildable {
            let inventory = workspace.b2b_inventory.as_mut().expect("active B2B audit");
            inventory.try_reserve(1).map_err(|_| {
                WasmExactSearchError::InvalidProblem("wasm_pc_b2b_audit_storage_unavailable")
            })?;
            inventory.push(candidate.identity);
            Some(
                finesse_b2b_policy(problem).ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_pc_b2b_policy_missing",
                ))?,
            )
        } else {
            // Restriction cannot create a witness. No unfiltered root can
            // reach the union on this path.
            poses.restrict(0, 0);
            poses.refresh_liveness(
                &workspace.graph_subset_queue,
                &workspace.graph_subset_node_ids,
            );
            None
        }
    } else {
        policy
    };
    let frame = Frame {
        catalog,
        candidate,
        projection,
        queue: &workspace.graph_subset_queue,
        ids: &workspace.graph_subset_node_ids,
    };
    if let Some(policy) = policy {
        filter_chance(
            &frame,
            &mut poses,
            policy,
            &mut workspace.reachability,
            control,
        )?;
    }
    graph_span.finish(poses.len() as u64);
    if let Some(span) = finesse_geometry_span {
        span.finish(poses.len() as u64);
    }
    let finesse = if finesse_requested {
        Some(prepare_finesse(
            problem,
            &frame,
            &mut poses,
            &mut workspace.reachability,
            spin,
            control,
        )?)
    } else {
        None
    };
    let coverage_span = SearchStageSpan::begin_scaled(
        ExecutorSearchStage::WasmCoverageLanguageProduct,
        profile_scale,
    );
    let observe = !finesse_requested
        && problem
            .queue_observation_policy()
            .requires_observation_policy();
    let mut result = if !poses.live(0) {
        certified_language_result(None)
    } else {
        let root = if observe || target.pattern_index.is_none() {
            Some(workspace.piece_order_languages.canonicalize_poses(
                &poses,
                pieces,
                frame.queue,
                frame.ids,
            )?)
        } else {
            None
        };
        // A preview already needs a canonical root for the observation policy.
        // Its exact local ordinal row can be reused for equivalent physical
        // languages. Rotation multiplicities and spawn guards cannot.
        let reusable = root.filter(|_| {
            target.pattern_index.is_some()
                && problem.count_policy() == PcCountPolicy::CountUnique
                && finesse.is_none()
                && problem.backend_policy().max_memory_mib().is_none()
        });
        let mut result = if let Some(root) = reusable {
            indexed_product_result(BuildUpWorkspace::cover_indexed_language(
                &mut workspace.piece_order_languages,
                problem,
                target,
                root,
                IndexedCoverageSource::Poses {
                    poses: &poses,
                    pieces,
                    subsets: frame.queue,
                    ids: frame.ids,
                },
                evaluator,
                control,
            )?)
        } else if let Some(index) = target.pattern_index.as_deref() {
            indexed_product_result(evaluator.evaluate_poses(
                &poses,
                pieces,
                frame.queue,
                frame.ids,
                index,
                problem,
                finesse.as_ref().map(|f| f.nodes.as_slice()),
                control,
            )?)
        } else {
            // No dense position index exists for a symbolic bag. Only a
            // Boolean consumer may project away the pose labels here.
            if finesse_requested || problem.count_policy() == PcCountPolicy::CountAll {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_concrete_pattern_index_not_compiled",
                ));
            }
            let root = root.ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_piece_language_root_not_live",
            ))?;
            let coverage = workspace
                .cover_standard_bag_language(problem, root, Some(target.key.counts()), control)?
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_concrete_pattern_index_not_compiled",
                ))?;
            certified_language_result(Some(coverage))
        };
        if observe {
            result.observation_language_root = root;
        }
        result
    };
    result.coverage_product_states = result.coverage_product_states.saturating_add(audit_work.0);
    result.coverage_product_edge_checks = result
        .coverage_product_edge_checks
        .saturating_add(audit_work.1);
    coverage_span.finish(result.coverage_product_edge_checks as u64);
    if let Some(pattern) = result.witness_pattern_id.filter(|_| retain_trace) {
        let universe = problem.piece_source().materialized_universe().ok_or(
            WasmExactSearchError::InvalidProblem("wasm_piece_source_not_materialized"),
        )?;
        let sequence = universe.sequence(clearra_coverage::pattern::pattern_id::PatternId::new(
            pattern as usize,
        ));
        let paths = PosePaths {
            frame: Frame {
                catalog,
                candidate,
                projection,
                queue: &workspace.graph_subset_queue,
                ids: &workspace.graph_subset_node_ids,
            },
            poses: &poses,
        };
        let supply = problem.supply();
        result.representative_path = first_pattern_path(
            &paths,
            sequence.as_ref(),
            supply.hold_enabled(),
            supply.projects_unplaced_lookahead(),
            supply.projects_standard_bag_lookahead(),
            problem.initial_hold(),
            CoverageState {
                node: 0,
                cursor: problem.initial_hold().cursor(),
                hold: problem.initial_hold().hold_piece(),
            },
            finesse.as_ref().map(|f| FinessePathGuard {
                nodes: &f.nodes,
                spawn_profile: problem.spawn_profile(),
            }),
        );
    }
    check(control)?;
    result.finesse_language = finesse;
    result.feasibility_states = feasibility.explored_states();
    result.reachability_states = workspace
        .reachability
        .generated_state_count()
        .saturating_sub(before);
    // This public counter tracks logical prefixes independently of storage.
    result.graph_nodes = poses.len();
    if dual && target.pattern_index.is_none() && result.symbolic_coverage_root.is_none() {
        // Failed B2B candidates never visit merge_standard_bag_coverage.
        // Their original proof may still have populated either interner.
        workspace.recycle_symbolic_caches_if_needed()?;
    }
    Ok(result)
}

/// Preserve geometry ordinals even for poses which never reach a terminal.
/// The BFS uses pure geometry here. Only the actual spawn profile and the
/// classic input search can authorize a finesse edge or a terminal label.
fn prepare_finesse(
    problem: &SearchProblem,
    frame: &Frame<'_>,
    poses: &mut PoseDependencies,
    reachability: &mut ReachabilityWorkspace,
    spin: bool,
    control: &ExecutionControl,
) -> Result<PreparedFinesseLanguage, WasmExactSearchError> {
    let grouping = SearchStageSpan::begin(ExecutorSearchStage::FinesseTargetGrouping);
    let catalog = frame.catalog;
    let size = BoardSize::new(u16::from(catalog.width()), u16::from(catalog.height()))
        .map_err(|_| WasmExactSearchError::InvalidProblem("wasm_finesse_board_size_invalid"))?;
    let layout = Board64Layout::new(size).map_err(|_| {
        WasmExactSearchError::InvalidProblem("wasm_finesse_compact_board_layout_invalid")
    })?;
    let kicks =
        super::super::kick_profiles::builtin_kick_profile(problem.kick_profile().profile_id())
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_finesse_kick_profile_unavailable",
            ))?;
    let policy = finesse_b2b_policy(problem);
    let mut groups = FrozenFinesseTargetGroups::new();
    let mut starts = Vec::with_capacity(poses.len());
    let mut count = 0usize;
    let mut submitted = 0;
    for i in 0..poses.len() {
        check(control)?;
        starts.push(count);
        let raw = poses.poses(i);
        count += raw.count_ones() as usize;
        if !poses.live(i) {
            continue;
        }
        let board = frame.board(i);
        let surface = FinesseBoard::new(layout, board)
            .map_err(|_| WasmExactSearchError::InvalidProblem("wasm_finesse_board_invalid"))?;
        for edge in frame.edges(poses, i, true) {
            let pc = frame.perfect_clear(edge);
            let decision =
                policy.map(|p| p.before_spin_evidence(edge.piece, edge.cleared_lines, pc));
            if decision == Some(BeforeSpinEvidenceDecision::Rejects) {
                continue;
            }
            let clear = ScoringExecutionEdge::new(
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
            .with_perfect_clear(pc);
            let terminal = if spin || policy.is_some_and(|p| p.requires_recognized_spin(clear)) {
                let scoring = scoring_edge(catalog, reachability, board, edge, pc);
                let (allowed, required) = finesse_scoring_edge_requirement(spin, policy, scoring);
                if !allowed {
                    continue;
                }
                required
                    .then(|| finesse_terminal_label(scoring.lock_evidence(), edge.rotation))
                    .transpose()?
            } else {
                None
            };
            let ordinal = starts[i] + (raw & (bit(edge) - 1)).count_ones() as usize;
            push_frozen_finesse_target(
                &mut groups,
                surface,
                edge.piece,
                GroupedFinesseTarget::new(
                    ordinal,
                    FinesseTarget::new(edge.rotation, i16::from(edge.x), i16::from(edge.y)),
                    terminal,
                    true,
                ),
            );
            submitted += 1;
        }
    }
    grouping.finish(submitted);
    let mut costs = vec![None; count];
    let mut labels = vec![None; count];
    let movement = SearchStageSpan::begin(ExecutorSearchStage::FinesseMovementBfs);
    annotate_frozen_finesse_target_groups(
        groups,
        problem.spawn_profile(),
        kicks,
        &mut costs,
        &mut labels,
        control,
        "wasm_finesse_movement_search_failed",
        "wasm_finesse_scoring_evidence_search_failed",
    )?;
    movement.finish(submitted);
    let prune = SearchStageSpan::begin(ExecutorSearchStage::FinesseAnnotationPrune);
    // Keep the original bits until both the cost and the original ordinal
    // have been transferred. A removed sibling must never renumber a tie.
    let mut nodes = Vec::with_capacity(poses.len());
    let mut edges = Vec::new();
    edges
        .try_reserve_exact(costs.iter().flatten().count())
        .map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_finesse_piece_edge_storage_unavailable")
        })?;
    for (i, start) in starts.into_iter().enumerate() {
        check(control)?;
        let first = edges.len();
        let mut allowed = 0;
        let raw = poses.poses(i);
        for edge in frame.edges(poses, i, true) {
            let ordinal = start + (raw & (bit(edge) - 1)).count_ones() as usize;
            let Some(cost) = costs[ordinal] else { continue };
            allowed |= bit(edge);
            edges.push(PreparedFinesseEdge {
                child: edge.to,
                piece: edge.piece,
                cost,
                transition_order: ordinal as u32,
                action_key: GeometryActionKey::new(
                    edge.piece,
                    edge.rotation,
                    i16::from(edge.x),
                    i16::from(edge.y),
                ),
                terminal_evidence: labels[ordinal],
            });
        }
        poses.restrict(i, allowed);
        nodes.push(PreparedFinesseNode {
            edge_start: first as u32,
            edge_count: (edges.len() - first) as u32,
            depth: frame.queue[i].count_ones() as u8,
            accepting: poses.accepting(i),
            source_board: None,
        });
    }
    poses.refresh_liveness(frame.queue, frame.ids);
    let mut write = 0;
    for (i, node) in nodes.iter_mut().enumerate() {
        let first = node.edge_start as usize;
        node.edge_start = write as u32;
        if poses.live(i) {
            node.source_board =
                Some(FinesseBoard::new(layout, frame.board(i)).map_err(|_| {
                    WasmExactSearchError::InvalidProblem("wasm_finesse_board_invalid")
                })?);
            for read in first..first + node.edge_count as usize {
                if poses.live(edges[read].child as usize) {
                    edges[write] = edges[read];
                    write += 1;
                }
            }
        }
        node.edge_count = write as u32 - node.edge_start;
    }
    edges.truncate(write);
    prune.finish(write as u64);
    Ok(PreparedFinesseLanguage {
        nodes,
        edges,
        root: 0,
    })
}
