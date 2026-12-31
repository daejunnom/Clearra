//! Exact candidate relation with one bit per (operation, rotation).
//!
//! The subset fixes the board, deleted original rows and each operation's
//! physical footprint. Disjoint ownership makes the surviving-row projection
//! injective. A rotated tetromino has a unique translation onto that footprint.
//! This makes four bits per operation sufficient even for spin-sensitive
//! consumers. Movement remains a separate proof for every non-drop pose.
//!
//! BFS IDs are assigned before suffix closure, in ascending operation order.
//! Keep both sets of bits: some consumers need stable pre-filter ordinals,
//! others need only edges lying on paths to the requested terminal.

use super::{
    placement_is_grounded, BackToBackEdgePolicy, BeforeSpinEvidenceDecision, BuildCompletion,
    BuildEdge, BuildReachabilityMode, BuildUpWorkspace, CandidateProjection, ExecutionControl,
    GeometryCandidate, GeometryCatalog, LocalRelationRowFrame, RealizationFeasibility,
    RotationState, SearchProblem, WasmExactSearchError, LEGAL_BOARD_PENDING_NODE,
};
use crate::backend::wasm_cpu::{
    grounded_cut::permitted_by_supply, piece_index, reachability::harddrop_path_mask,
    MAX_BOARD64_PIECES,
};

const _: () = assert!(4 * MAX_BOARD64_PIECES <= u64::BITS as usize);
const ROTATIONS: u64 = 0xf;

/// One contact and vertical entry check covers every rotation occupying
/// exactly these cells. A blocked drop still permits a proved kick or slide.
#[derive(Clone, Copy)]
pub(super) enum Entry {
    Impossible,
    Direct,
    Search,
}

pub(super) fn entry(width: u8, board: u64, cells: u64, mode: BuildReachabilityMode) -> Entry {
    if board & cells != 0
        || (mode != BuildReachabilityMode::GeometryOnly
            && !placement_is_grounded(width, board, cells))
    {
        Entry::Impossible
    } else if mode == BuildReachabilityMode::Existing
        && board & harddrop_path_mask(cells, width) != 0
    {
        Entry::Search
    } else {
        Entry::Direct
    }
}

/// At lock d, at most d actual draws plus the one Hold spare can
/// have been consumed. Subset membership fixes the counts, independent
/// of the way the subset was reached. These are necessary conditions
/// only. The product still counts every legal Hold and rotation history.
pub(super) struct ScoreSupply {
    operations: [u16; 7],
    limits: [[u8; 7]; MAX_BOARD64_PIECES],
}

impl ScoreSupply {
    pub(super) fn for_verification(
        problem: &SearchProblem,
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
    ) -> Option<Self> {
        let initial = problem.initial_hold();
        let supply = problem.supply();
        if !problem.objective().score().requested()
            || problem
                .queue_observation_policy()
                .requires_observation_policy()
            || initial.cursor() != 0
            || !initial.hold_empty()
            || initial.hold_piece().is_some()
            // A finite queue's terminal Hold release supplies no new kind.
            // An inferred standard-bag lookahead can, so keep it unrestricted.
            || supply.projects_standard_bag_lookahead()
        {
            return None;
        }
        let locks = candidate.row_ids().len();
        let spare = usize::from(supply.hold_enabled());
        let mut limits = [[0; 7]; MAX_BOARD64_PIECES];
        if let Some(queue) = problem.piece_source().fixed_sequence() {
            let mut counts = [0; 7];
            let mut draws = queue.pieces().iter().copied();
            if spare != 0 {
                counts[piece_index(draws.next()?)] += 1;
            }
            for limit in &mut limits[..locks] {
                if let Some(piece) = draws.next() {
                    counts[piece_index(piece)] += 1;
                }
                *limit = counts;
            }
        } else {
            let universe = problem.piece_source().materialized_universe()?;
            use clearra_supply::pattern_universe::materialized_pattern_universe::UniformCompactPatternSource;
            if let Some(UniformCompactPatternSource::FactorizedExpression(shape)) =
                universe.uniform_compact_source()
            {
                // Each ranked atom is a permutation without replacement.
                // As soon as any draw of an atom is visible, each choice
                // can occur at most once from that atom. Independent atoms
                // contribute additively, including fixed singleton draws.
                let mut atoms = shape.atoms();
                let mut counts = [0; 7];
                let mut available = 0;
                for (depth, limit) in limits[..locks].iter_mut().enumerate() {
                    let draws = (depth + 1 + spare).min(shape.visible_sequence_len());
                    while available < draws {
                        let atom = atoms.next()?;
                        for &piece in atom.choices() {
                            counts[piece_index(piece)] += 1;
                        }
                        available += atom.draw_count();
                    }
                    *limit = counts;
                }
            } else {
                let (length, boundaries) = universe.canonical_bag_permutations()?;
                for (depth, limit) in limits[..locks].iter_mut().enumerate() {
                    let draws = (depth + 1 + spare).min(length);
                    if draws == 0 {
                        return None;
                    }
                    // A partial permutation also contains each kind at most
                    // once. The boundary at the last draw starts no new bag.
                    let bags = if boundaries == 0 {
                        draws.div_ceil(7)
                    } else {
                        1 + (boundaries & ((1 << (draws - 1)) - 1)).count_ones() as usize
                    };
                    *limit = [bags as u8; 7];
                }
            }
        }
        let mut operations = [0; 7];
        for (index, &row) in candidate.row_ids().iter().enumerate() {
            operations[piece_index(catalog.skeleton(row).piece)] |= 1 << index;
        }
        Some(Self { operations, limits })
    }

    #[inline]
    pub(super) fn permitted(&self, placed: u16, pending: u16) -> u16 {
        let limits = &self.limits[placed.count_ones() as usize];
        permitted_by_supply(&self.operations, limits, placed, pending)
    }
}

#[derive(Clone, Copy, Default)]
struct PoseMasks {
    allowed: u64,
    live: u64,
}

/// The matching BFS queue and subset-to-node map are owned by the candidate's
/// workspace. Consumers finish using this relation before its next generation.
pub(in crate::backend::wasm_cpu) struct PoseDependencies {
    masks: Vec<PoseMasks>,
    accepting: Option<usize>,
}

impl PoseDependencies {
    pub(super) const fn peak_bytes_per_subset() -> usize {
        2 * core::mem::size_of::<PoseMasks>()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn compile(
        problem: &SearchProblem,
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
        projection: &mut CandidateProjection,
        workspace: &mut BuildUpWorkspace,
        completion: BuildCompletion,
        mode: BuildReachabilityMode,
        feasibility: Option<RealizationFeasibility>,
        policy: Option<BackToBackEdgePolicy>,
        control: &ExecutionControl,
    ) -> Result<Self, WasmExactSearchError> {
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let generation = workspace.begin_graph_generation(projection.state_count())?;
        // The legal-board table is certified for a built-in ordered profile.
        // An imported table may use the same profile ID but different kicks.
        let legal_board = !workspace.has_local_import()
            && catalog.width() == 10
            && catalog.height() == 4
            && catalog.initial_board() == 0
            && completion == BuildCompletion::ClearToEmpty
            && (workspace.legal_board.is_some() || cfg!(feature = "local-search-ab"))
            && crate::search_prune_policy::legal_board_enabled();
        let partial_graph = feasibility.is_some_and(|proof| {
            workspace
                .realization_feasibility
                .has_current_partial_dependency_graph(proof)
        });
        // Only the coverage product owns this restriction. The exported
        // physical graph (feasibility = None) must work for other queues.
        let supply =
            if !partial_graph && feasibility.is_some() && mode == BuildReachabilityMode::Existing {
                ScoreSupply::for_verification(problem, catalog, candidate)
            } else {
                None
            };
        let grounded = mode != BuildReachabilityMode::GeometryOnly;
        workspace.graph_subset_queue.clear();
        workspace
            .graph_subset_queue
            .try_reserve_exact(projection.state_count())
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem("wasm_build_order_queue_storage_unavailable")
            })?;
        workspace.graph_subset_queue.push(0);
        workspace.graph_reachable_generations[0] = generation;
        workspace.graph_subset_node_ids[0] = 0;
        let mut result = Self {
            masks: Vec::new(),
            accepting: None,
        };
        while let Some(&subset) = workspace.graph_subset_queue.get(result.masks.len()) {
            if control.is_cancelled() {
                return Err(WasmExactSearchError::Cancelled);
            }
            // A sparse 15-lock dependency chain can have only 16 reachable
            // subsets. Reserve according to the BFS frontier, never 2^15
            // pose records merely because the candidate has 15 pieces.
            result.masks.try_reserve(1).map_err(|_| {
                WasmExactSearchError::InvalidProblem("wasm_pose_dependency_storage_unavailable")
            })?;
            let (board, deleted) = projection.state(usize::from(subset));
            if usize::from(subset) == projection.all_placed {
                if board == completion.final_board() {
                    result.accepting = Some(result.masks.len());
                }
                result.masks.push(PoseMasks::default());
                continue;
            }
            let mut pending = projection.all_placed as u16 & !subset;
            if let Some(supply) = &supply {
                pending = supply.permitted(subset, pending);
            }
            if let Some(proof) = feasibility {
                pending &= workspace
                    .realization_feasibility
                    .permitted_operation_mask(proof, usize::from(subset));
            }
            if let Some(inventory) = projection.inventory.as_ref() {
                pending = inventory.permitted(subset, pending);
            }
            let mut pending =
                projection
                    .dependencies
                    .permitted(u64::from(subset), u64::from(pending), grounded);
            let frame = LocalRelationRowFrame::new(catalog.height(), deleted);
            let mut allowed = 0;
            while pending != 0 {
                let operation = pending.trailing_zeros() as usize;
                pending &= pending - 1;
                let child = usize::from(subset) | (1 << operation);
                if !partial_graph
                    && feasibility.is_some_and(|proof| {
                        workspace
                            .realization_feasibility
                            .proves_subset_infeasible(proof, child)
                    })
                {
                    continue;
                }
                if legal_board && workspace.legal_board_child_is_rejected(child, generation) {
                    continue;
                }
                let row = candidate.row_ids()[operation];
                let piece = catalog.skeleton(row).piece;
                if let Some(policy) = policy.filter(|p| {
                    p.before_spin_evidence(piece, 1, false) == BeforeSpinEvidenceDecision::Rejects
                }) {
                    let (after, cleared) = projection.state(child);
                    let lines = (cleared & !deleted).count_ones() as u8;
                    if policy.before_spin_evidence(piece, lines, lines != 0 && after == 0)
                        == BeforeSpinEvidenceDecision::Rejects
                    {
                        continue;
                    }
                }
                let mut poses = catalog.instantiations(row, deleted);
                let Some(first) = poses.next() else { continue };
                let cells = first.lock_mask;
                let prove_motion = match entry(catalog.width(), board, cells, mode) {
                    Entry::Impossible => continue,
                    Entry::Direct => false,
                    Entry::Search => true,
                };
                if legal_board
                    && !workspace.legal_board_child_allows(
                        catalog,
                        problem.kick_profile().profile_id(),
                        projection,
                        child,
                        generation,
                    )
                {
                    continue;
                }
                // For a valid disjoint candidate, covering a row is exactly
                // the conjunction of its contributors. Projection therefore
                // supplies the next board and clear mask once per child,
                // regardless of the incoming order, rotation or kick.
                #[cfg(debug_assertions)]
                {
                    let (after, cleared, _) =
                        super::place_and_clear(catalog.width(), catalog.height(), board | cells);
                    let merged = super::merge_deleted_rows(catalog.height(), deleted, cleared);
                    let expected = projection.state(child);
                    debug_assert_eq!((after, merged), (expected.0, Some(expected.1)));
                }

                let mut rotations = 0_u64;
                for pose in std::iter::once(first).chain(poses) {
                    debug_assert_eq!(
                        (pose.lock_mask, pose.x, pose.lock_y),
                        (cells, first.x, first.lock_y)
                    );
                    let bit = 1 << pose.rotation.quarter_turns();
                    if rotations & bit == 0
                        && (!prove_motion
                            || workspace
                                .reachability
                                .lock_after_shared_drop_miss(catalog, board, piece, pose, frame))
                    {
                        rotations |= bit;
                    }
                }
                if rotations == 0 {
                    continue;
                }
                if workspace.graph_reachable_generations[child] != generation
                    || workspace.graph_subset_node_ids[child] == LEGAL_BOARD_PENDING_NODE
                {
                    workspace.graph_reachable_generations[child] = generation;
                    workspace.graph_subset_node_ids[child] =
                        workspace.graph_subset_queue.len() as u32;
                    workspace.graph_subset_queue.push(child as u16);
                }
                allowed |= rotations << (4 * operation);
            }
            result.masks.push(PoseMasks { allowed, live: 0 });
        }
        result.refresh_liveness(
            &workspace.graph_subset_queue,
            &workspace.graph_subset_node_ids,
        );
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        Ok(result)
    }

    pub(in crate::backend::wasm_cpu) fn len(&self) -> usize {
        self.masks.len()
    }

    #[cfg(test)]
    pub(super) fn retained_bytes(&self) -> usize {
        self.masks.capacity() * core::mem::size_of::<PoseMasks>()
    }

    pub(in crate::backend::wasm_cpu) fn accepting(&self, node: usize) -> bool {
        self.accepting == Some(node)
    }

    pub(in crate::backend::wasm_cpu) fn live(&self, node: usize) -> bool {
        self.live_poses(node) != 0 || self.accepting(node)
    }

    pub(in crate::backend::wasm_cpu) fn poses(&self, node: usize) -> u64 {
        self.masks[node].allowed
    }

    pub(in crate::backend::wasm_cpu) fn live_poses(&self, node: usize) -> u64 {
        self.masks[node].live
    }

    /// Pose-local policy restrictions can only remove edges. Apply all
    /// restrictions, then recompute the suffix closure before consumption.
    pub(super) fn restrict(&mut self, node: usize, poses: u64) {
        self.masks[node].allowed &= poses;
    }

    pub(super) fn refresh_liveness(&mut self, queue: &[u16], ids: &[u32]) {
        debug_assert_eq!(self.len(), queue.len());
        for (node, &subset) in queue.iter().enumerate().rev() {
            let mut pending = self.poses(node);
            let mut live = 0;
            while pending != 0 {
                let operation = pending.trailing_zeros() / 4;
                let mask = ROTATIONS << (4 * operation);
                let child = ids[usize::from(subset) | (1 << operation)] as usize;
                debug_assert!(child > node);
                if self.live(child) {
                    live |= pending & mask;
                }
                pending &= !mask;
            }
            self.masks[node].live = live;
        }
    }

    /// Rehydrate only requested edges. No lookup or movement test is repeated
    /// per rotation. Parent and child row masks were populated by compilation.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn edges<'a>(
        &self,
        node: usize,
        catalog: &'a GeometryCatalog,
        candidate: &'a GeometryCandidate,
        projection: &CandidateProjection,
        queue: &[u16],
        ids: &'a [u32],
        live_only: bool,
    ) -> impl Iterator<Item = BuildEdge> + 'a {
        let subset = usize::from(queue[node]);
        let deleted = projection.deleted_rows[subset];
        let mut pending = if live_only {
            self.live_poses(node)
        } else {
            self.poses(node)
        };
        let mut counts = 0_u64;
        let mut remaining = pending;
        while remaining != 0 {
            let operation = remaining.trailing_zeros() / 4;
            let child = subset | (1 << operation);
            let lines = (projection.deleted_rows[child] & !deleted).count_ones();
            counts |= u64::from(lines) << (4 * operation);
            remaining &= !(ROTATIONS << (4 * operation));
        }
        std::iter::from_fn(move || {
            if pending == 0 {
                return None;
            }
            let operation = pending.trailing_zeros() / 4;
            let rotations = (pending >> (4 * operation)) & ROTATIONS;
            pending &= !(ROTATIONS << (4 * operation));
            let row = candidate.row_ids()[operation as usize];
            let piece = catalog.skeleton(row).piece;
            let pose = catalog
                .instantiations(row, deleted)
                .next()
                .expect("a retained pose has a projection");
            let to = ids[subset | (1 << operation)];
            let lines = ((counts >> (4 * operation)) & ROTATIONS) as u8;
            Some((operation, rotations, piece, pose, to, lines))
        })
        .flat_map(
            |(operation, mut rotations, piece, pose, to, cleared_lines)| {
                std::iter::from_fn(move || {
                    if rotations == 0 {
                        return None;
                    }
                    let rotation = RotationState::ALL[rotations.trailing_zeros() as usize];
                    rotations &= rotations - 1;
                    Some(BuildEdge {
                        rotation_mask: 1 << rotation.quarter_turns(),
                        to,
                        operation_index: operation as u8,
                        piece,
                        rotation,
                        x: pose.x,
                        y: pose.lock_y,
                        cleared_lines,
                    })
                })
            },
        )
    }
}

#[cfg(test)]
#[path = "pose_dependencies_tests.rs"]
mod tests;
