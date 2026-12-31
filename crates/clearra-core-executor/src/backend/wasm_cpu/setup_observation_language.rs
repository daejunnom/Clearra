//! SRP rationale: this module has one behavior-level change reason: projecting a setup coverage
//! graph into exact target-specific queue-observation languages with liveness and reusable memo
//! equivalence.

use clearra_core_domain::execution_cancellation::ExecutionControl;

use super::{
    queue_observation_policy::{ObservationLanguageNode, ObservationPieceLanguage},
    setup_coverage_graph::{
        SetupCoverageEdge, SetupCoverageGraph, SetupCoverageInterner, SetupCoverageNode,
        EMPTY_COVERAGE_REFERENCE,
    },
    WasmExactSearchError,
};

const SETUP_JOINT_SHARED_MEMO_MIN_DEPTH: u8 = 7;

/// All targets and all three language passes use the same graph. Rank its
/// nodes once with a stable counting sort: children first and original ID
/// order within a depth. Only the traversal changes, never raw edge indices,
/// classes or the ordering of equal-policy witnesses. Cancelled attempts do
/// not publish a partial order.
fn observation_depths<'a>(
    graph: &'a SetupCoverageGraph,
    control: &ExecutionControl,
) -> Result<impl Iterator<Item = (u8, &'a [u32])> + 'a, WasmExactSearchError> {
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    let order = if let Some(order) = graph.observation_order.get() {
        order
    } else {
        let mut work = 0;
        let mut offsets = [0usize; 256];
        for node in &graph.nodes {
            poll_target_reachability_cancellation(control, &mut work)?;
            offsets[node.depth as usize] += 1;
        }
        let mut cursor = 0;
        for count in offsets.iter_mut().rev() {
            let start = cursor;
            cursor += *count;
            *count = start;
        }
        let mut order = target_language_class_storage(graph.nodes.len())?;
        for (id, node) in graph.nodes.iter().enumerate() {
            poll_target_reachability_cancellation(control, &mut work)?;
            let offset = &mut offsets[node.depth as usize];
            order[*offset] = u32::try_from(id).map_err(|_| {
                WasmExactSearchError::InvalidProblem("setup_observation_graph_index_overflow")
            })?;
            *offset += 1;
        }
        graph.observation_order.get_or_init(|| order)
    };
    let depth = move |id: u32| graph.nodes[id as usize].depth;
    Ok(order
        .chunk_by(move |a, b| depth(*a) == depth(*b))
        .map(move |nodes| (depth(nodes[0]), nodes)))
}

// A complete observed class can be materialized without replay only
// when its reported depth is unambiguous. Compute this from the actual
// graph, independently for target hits and for PC acceptance.
#[derive(Default)]
struct AcceptingDepth {
    first: Option<u8>,
    mixed: bool,
}
impl AcceptingDepth {
    fn include(&mut self, depth: u8) {
        self.mixed |= *self.first.get_or_insert(depth) != depth;
    }
    fn unique(self) -> Option<u8> {
        self.first.filter(|_| !self.mixed)
    }
}

pub(super) struct SetupTargetBuildLanguage<'a> {
    graph: &'a SetupCoverageGraph,
    target_shape: u32,
    reachability: &'a SetupTargetLanguageReachability,
    memo_classes: Vec<u32>,
    fixed_depth: Option<u8>,
}

impl<'a> SetupTargetBuildLanguage<'a> {
    pub fn compile(
        graph: &'a SetupCoverageGraph,
        target_shape: u32,
        reachability: &'a SetupTargetLanguageReachability,
        control: &ExecutionControl,
    ) -> Result<Self, WasmExactSearchError> {
        let mut interner = SetupCoverageInterner::new();
        let mut classes = target_language_class_storage(graph.nodes.len())?;
        let mut depths = AcceptingDepth::default();
        let mut edge_scratch = Vec::new();
        let mut work = 0_usize;
        for (depth, nodes) in observation_depths(graph, control)? {
            let mut dead_class = None;
            for &id in nodes {
                let node_index = id as usize;
                let node = graph.nodes[node_index];
                poll_target_reachability_cancellation(control, &mut work)?;
                edge_scratch.clear();
                // The reverse pass proved that no edge can lead to the
                // target here. All such nodes at a depth project to the
                // same rejecting, childless language (including the root).
                if !reachability.can_build_from(node_index) {
                    classes[node_index] = rejecting_class(&mut interner, depth, &mut dead_class)?;
                    continue;
                }
                let is_target = node.shape_index() == Some(target_shape);
                if is_target {
                    depths.include(node.depth);
                } else {
                    for edge in graph.edges_for_node(node).iter().copied() {
                        poll_target_reachability_cancellation(control, &mut work)?;
                        let child = edge.child() as usize;
                        if !reachability.can_build_from(child) {
                            continue;
                        }
                        edge_scratch
                            .push(edge.with_child(target_language_child_class(&classes, child)?)?);
                    }
                }
                classes[node_index] =
                    interner.intern_language_node(node.depth, is_target, &mut edge_scratch)?;
            }
        }
        drop(interner);
        Ok(Self {
            graph,
            target_shape,
            reachability,
            memo_classes: classes,
            fixed_depth: depths.unique(),
        })
    }

    fn is_target(&self, node: SetupCoverageNode) -> bool {
        node.shape_index() == Some(self.target_shape)
    }
}

impl ObservationPieceLanguage for SetupTargetBuildLanguage<'_> {
    fn fixed_accepting_depth(&self) -> Option<u8> {
        self.fixed_depth
    }

    fn root(&self) -> u32 {
        self.graph.root
    }

    fn node(&self, node: u32) -> Option<ObservationLanguageNode> {
        self.graph
            .nodes
            .get(node as usize)
            .copied()
            .map(|node| ObservationLanguageNode {
                accepting: self.is_target(node),
                depth: node.depth,
            })
    }

    fn visit_choices(
        &self,
        node: u32,
        choices: u8,
        control: &ExecutionControl,
        mut visit: impl FnMut(u8, u32) -> Result<bool, WasmExactSearchError>,
    ) -> Result<(), WasmExactSearchError> {
        let node = self.graph.nodes.get(node as usize).copied().ok_or(
            WasmExactSearchError::InvalidProblem("wasm_observation_language_node_out_of_range"),
        )?;
        if self.is_target(node) {
            return Ok(());
        }
        visit_setup_choices(
            self.graph.edges_for_node(node),
            choices,
            control,
            |piece, child| {
                if self.reachability.can_build_from(child as usize) {
                    visit(piece, child)
                } else {
                    Ok(false)
                }
            },
        )
    }

    fn memo_class(&self, node: u32) -> Option<u32> {
        self.memo_classes.get(node as usize).copied()
    }
}

const CAN_BUILD_FROM: u8 = 1 << 0;
const CAN_ACCEPT_FROM: u8 = 1 << 1;
const CAN_JOINT_FROM: u8 = 1 << 2;
const TARGET_REACHABILITY_CANCEL_MASK: usize = 0xfff;

/// A setup node may have many children for the same piece. Never collapse
/// those edges or replace a child with its memo class during policy replay.
/// Scan the original slice once, before doing target-specific lookups.
#[inline]
fn visit_setup_choices(
    edges: &[SetupCoverageEdge],
    choices: u8,
    control: &ExecutionControl,
    mut visit: impl FnMut(u8, u32) -> Result<bool, WasmExactSearchError>,
) -> Result<(), WasmExactSearchError> {
    for (i, edge) in edges.iter().copied().enumerate() {
        if i & TARGET_REACHABILITY_CANCEL_MASK == TARGET_REACHABILITY_CANCEL_MASK
            && control.is_cancelled()
        {
            return Err(WasmExactSearchError::Cancelled);
        }
        let piece = edge.piece_code();
        if choices & (1 << piece) != 0 && visit(piece, edge.child())? {
            break;
        }
    }
    Ok(())
}

/// Exact target-specific liveness for the two observation languages.
///
/// The coverage graph is a depth-increasing DAG. A branch which cannot reach
/// the relevant accepting condition has zero value for every possible queue,
/// so hiding that branch preserves the policy oracle while avoiding its
/// product with the observation trie.
pub(super) struct SetupTargetLanguageReachability {
    flags: Vec<u8>,
}

impl SetupTargetLanguageReachability {
    pub fn compile(
        graph: &SetupCoverageGraph,
        target_shape: u32,
        control: &ExecutionControl,
    ) -> Result<Self, WasmExactSearchError> {
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let mut flags = Vec::new();
        flags.try_reserve_exact(graph.nodes.len()).map_err(|_| {
            WasmExactSearchError::InvalidProblem("setup_target_reachability_storage_unavailable")
        })?;
        flags.resize(graph.nodes.len(), 0);
        let mut work = 0_usize;

        // Node references are interned and need not be ordered by index. Depth
        // is the stable topological rank, so descendants are complete before
        // their parents regardless of compilation or wire origin.
        for (_, nodes) in observation_depths(graph, control)? {
            for &id in nodes {
                let node_index = id as usize;
                let node = graph.nodes[node_index];
                poll_target_reachability_cancellation(control, &mut work)?;
                let mut descendant_flags = 0_u8;
                for edge in graph.edges_for_node(node) {
                    poll_target_reachability_cancellation(control, &mut work)?;
                    let child_index = edge.child() as usize;
                    let child = graph.nodes.get(child_index).ok_or(
                        WasmExactSearchError::InvalidProblem(
                            "setup_target_reachability_child_out_of_range",
                        ),
                    )?;
                    if child.depth <= node.depth {
                        return Err(WasmExactSearchError::InvalidProblem(
                            "setup_target_reachability_graph_not_depth_increasing",
                        ));
                    }
                    descendant_flags |= flags[child_index];
                }

                let is_target = node.shape_index() == Some(target_shape);
                let mut node_flags = descendant_flags;
                if is_target {
                    node_flags |= CAN_BUILD_FROM;
                }
                if node.accepting() {
                    node_flags |= CAN_ACCEPT_FROM;
                }
                if is_target && node_flags & CAN_ACCEPT_FROM != 0 {
                    node_flags |= CAN_JOINT_FROM;
                }
                flags[node_index] = node_flags;
            }
        }
        Ok(Self { flags })
    }

    fn has(&self, node: usize, flag: u8) -> bool {
        self.flags
            .get(node)
            .is_some_and(|node_flags| node_flags & flag != 0)
    }

    fn can_build_from(&self, node: usize) -> bool {
        self.has(node, CAN_BUILD_FROM)
    }

    fn can_joint_from(&self, node: usize) -> bool {
        self.has(node, CAN_JOINT_FROM)
    }
}

fn poll_target_reachability_cancellation(
    control: &ExecutionControl,
    work: &mut usize,
) -> Result<(), WasmExactSearchError> {
    *work = work.wrapping_add(1);
    if *work & TARGET_REACHABILITY_CANCEL_MASK == 0 && control.is_cancelled() {
        Err(WasmExactSearchError::Cancelled)
    } else {
        Ok(())
    }
}

/// Target-independent suffix of every setup joint language after the target
/// shape has been observed. Its classes are compiled once so observation
/// policy scores for accepting continuations can be reused across targets.
pub(super) struct SetupJointSeenLanguageClasses {
    can_accept_from: Vec<bool>,
    memo_classes: Vec<u32>,
    fixed_depth: Option<u8>,
    class_count: u32,
}

impl SetupJointSeenLanguageClasses {
    pub fn compile(
        graph: &SetupCoverageGraph,
        control: &ExecutionControl,
    ) -> Result<Self, WasmExactSearchError> {
        let mut interner = SetupCoverageInterner::new();
        let mut classes = target_language_class_storage(graph.nodes.len())?;
        let mut depths = AcceptingDepth::default();
        let mut can_accept_from = Vec::new();
        can_accept_from
            .try_reserve_exact(graph.nodes.len())
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "setup_joint_seen_reachability_storage_unavailable",
                )
            })?;
        can_accept_from.resize(graph.nodes.len(), false);
        let mut edge_scratch = Vec::new();
        let mut work = 0_usize;
        for (_, nodes) in observation_depths(graph, control)? {
            for &id in nodes {
                let node_index = id as usize;
                let node = graph.nodes[node_index];
                poll_target_reachability_cancellation(control, &mut work)?;
                edge_scratch.clear();
                let mut can_accept = node.accepting();
                if can_accept {
                    depths.include(node.depth);
                }
                for edge in graph.edges_for_node(node).iter().copied() {
                    poll_target_reachability_cancellation(control, &mut work)?;
                    let child = edge.child() as usize;
                    let child_node =
                        graph
                            .nodes
                            .get(child)
                            .ok_or(WasmExactSearchError::InvalidProblem(
                                "setup_joint_seen_child_out_of_range",
                            ))?;
                    if child_node.depth <= node.depth {
                        return Err(WasmExactSearchError::InvalidProblem(
                            "setup_joint_seen_graph_not_depth_increasing",
                        ));
                    }
                    if !can_accept_from[child] {
                        continue;
                    }
                    can_accept = true;
                    edge_scratch
                        .push(edge.with_child(target_language_child_class(&classes, child)?)?);
                }
                can_accept_from[node_index] = can_accept;
                classes[node_index] = interner.intern_language_node(
                    node.depth,
                    node.accepting(),
                    &mut edge_scratch,
                )?;
            }
        }
        let class_count = u32::try_from(interner.class_count()).map_err(|_| {
            WasmExactSearchError::InvalidProblem("setup_joint_seen_class_count_overflow")
        })?;
        if class_count > SetupCoverageEdge::max_child_reference() {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_joint_seen_class_count_overflow",
            ));
        }
        Ok(Self {
            can_accept_from,
            memo_classes: classes,
            fixed_depth: depths.unique(),
            class_count,
        })
    }

    fn can_accept_from(&self, node: usize) -> bool {
        self.can_accept_from.get(node).copied().unwrap_or(false)
    }

    fn memo_class(&self, node: usize) -> Option<u32> {
        self.memo_classes.get(node).copied()
    }

    fn unseen_class(&self, local_class: u32) -> Result<u32, WasmExactSearchError> {
        self.class_count
            .checked_add(local_class)
            .filter(|class| *class <= SetupCoverageEdge::max_child_reference())
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_joint_unseen_class_count_overflow",
            ))
    }
}

pub(super) struct SetupTargetJointLanguage<'a> {
    graph: &'a SetupCoverageGraph,
    target_shape: u32,
    reachability: &'a SetupTargetLanguageReachability,
    seen: &'a SetupJointSeenLanguageClasses,
    unseen_memo_classes: Vec<u32>,
    memo_domain: u64,
}

impl<'a> SetupTargetJointLanguage<'a> {
    pub fn compile(
        graph: &'a SetupCoverageGraph,
        target_shape: u32,
        reachability: &'a SetupTargetLanguageReachability,
        seen: &'a SetupJointSeenLanguageClasses,
        memo_domain: u64,
        control: &ExecutionControl,
    ) -> Result<Self, WasmExactSearchError> {
        let mut interner = SetupCoverageInterner::new();
        let mut unseen_classes = target_language_class_storage(graph.nodes.len())?;
        let mut edge_scratch = Vec::new();
        let mut work = 0_usize;
        for (depth, nodes) in observation_depths(graph, control)? {
            let mut dead_class = None;
            for &id in nodes {
                let node_index = id as usize;
                let node = graph.nodes[node_index];
                poll_target_reachability_cancellation(control, &mut work)?;

                edge_scratch.clear();
                if !reachability.can_joint_from(node_index) {
                    let local = rejecting_class(&mut interner, depth, &mut dead_class)?;
                    unseen_classes[node_index] = seen.unseen_class(local)?;
                    continue;
                }
                for edge in graph.edges_for_node(node).iter().copied() {
                    poll_target_reachability_cancellation(control, &mut work)?;
                    let child = edge.child() as usize;
                    if !reachability.can_joint_from(child) {
                        continue;
                    }
                    let child_class = if graph.nodes[child].shape_index() == Some(target_shape) {
                        seen.memo_class(child)
                            .ok_or(WasmExactSearchError::InvalidProblem(
                                "setup_joint_seen_class_missing",
                            ))?
                    } else {
                        target_language_child_class(&unseen_classes, child)?
                    };
                    edge_scratch.push(edge.with_child(child_class)?);
                }
                let local_class =
                    interner.intern_language_node(node.depth, false, &mut edge_scratch)?;
                unseen_classes[node_index] = seen.unseen_class(local_class)?;
            }
        }
        drop(interner);
        Ok(Self {
            graph,
            target_shape,
            reachability,
            seen,
            unseen_memo_classes: unseen_classes,
            memo_domain,
        })
    }

    fn encode(&self, node: u32, seen_target: bool) -> Option<u32> {
        node.checked_mul(2)?.checked_add(u32::from(seen_target))
    }

    fn decode(&self, state: u32) -> Option<(u32, bool)> {
        let node = state / 2;
        ((node as usize) < self.graph.nodes.len()).then_some((node, state & 1 != 0))
    }

    fn keeps_child(&self, child: u32, seen_target: bool) -> bool {
        if seen_target {
            self.seen.can_accept_from(child as usize)
        } else {
            self.reachability.can_joint_from(child as usize)
        }
    }
}

impl ObservationPieceLanguage for SetupTargetJointLanguage<'_> {
    fn fixed_accepting_depth(&self) -> Option<u8> {
        self.seen.fixed_depth
    }

    fn root(&self) -> u32 {
        let root = self.graph.root;
        let seen = self.graph.nodes[root as usize].shape_index() == Some(self.target_shape);
        self.encode(root, seen)
            .expect("setup coverage graph identity fits u32")
    }

    fn node(&self, state: u32) -> Option<ObservationLanguageNode> {
        let (node_index, seen_target) = self.decode(state)?;
        let node = self.graph.nodes[node_index as usize];
        Some(ObservationLanguageNode {
            accepting: node.accepting() && seen_target,
            depth: node.depth,
        })
    }

    fn visit_choices(
        &self,
        state: u32,
        choices: u8,
        control: &ExecutionControl,
        mut visit: impl FnMut(u8, u32) -> Result<bool, WasmExactSearchError>,
    ) -> Result<(), WasmExactSearchError> {
        let (node_index, seen_target) =
            self.decode(state)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_language_node_out_of_range",
                ))?;
        let node = self.graph.nodes[node_index as usize];
        visit_setup_choices(
            self.graph.edges_for_node(node),
            choices,
            control,
            |piece, child| {
                if !self.keeps_child(child, seen_target) {
                    return Ok(false);
                }
                let child_seen = seen_target
                    || self.graph.nodes[child as usize].shape_index() == Some(self.target_shape);
                let encoded =
                    self.encode(child, child_seen)
                        .ok_or(WasmExactSearchError::InvalidProblem(
                            "wasm_observation_language_edge_out_of_range",
                        ))?;
                visit(piece, encoded)
            },
        )
    }

    fn memo_class(&self, state: u32) -> Option<u32> {
        let (node, seen_target) = self.decode(state)?;
        if seen_target {
            self.seen.memo_class(node as usize)
        } else {
            self.unseen_memo_classes.get(node as usize).copied()
        }
    }

    fn memo_reusable(&self, state: u32) -> bool {
        self.decode(state).is_some_and(|(node, seen_target)| {
            seen_target
                && self.graph.nodes[node as usize].depth >= SETUP_JOINT_SHARED_MEMO_MIN_DEPTH
        })
    }

    fn reusable_memo_domain(&self) -> Option<u64> {
        Some(self.memo_domain)
    }
}

fn rejecting_class(
    interner: &mut SetupCoverageInterner,
    depth: u8,
    cached: &mut Option<u32>,
) -> Result<u32, WasmExactSearchError> {
    if let Some(class) = *cached {
        return Ok(class);
    }
    let class = interner.intern_language_node(depth, false, &mut Vec::new())?;
    *cached = Some(class);
    Ok(class)
}

fn target_language_class_storage(node_count: usize) -> Result<Vec<u32>, WasmExactSearchError> {
    let mut classes = Vec::new();
    classes.try_reserve_exact(node_count).map_err(|_| {
        WasmExactSearchError::InvalidProblem("setup_target_language_class_storage_unavailable")
    })?;
    classes.resize(node_count, EMPTY_COVERAGE_REFERENCE);
    Ok(classes)
}

fn target_language_child_class(classes: &[u32], child: usize) -> Result<u32, WasmExactSearchError> {
    classes
        .get(child)
        .copied()
        .filter(|class| *class != EMPTY_COVERAGE_REFERENCE)
        .ok_or(WasmExactSearchError::InvalidProblem(
            "setup_target_language_class_not_topological",
        ))
}

#[cfg(test)]
mod tests {
    use clearra_core_domain::{
        execution_cancellation::ExecutionControl, piece::piece_kind::PieceKind,
        probability::probability_value::ProbabilityValue,
    };
    use clearra_coverage::universe::{
        pattern_universe_id::PatternUniverseId, pattern_weight_model_id::PatternWeightModelId,
    };
    use clearra_supply::{
        pattern_universe::{MaterializedPatternUniverse, PatternPiecePositionIndex},
        QueueObservationPolicy,
    };

    use crate::backend::wasm_cpu::queue_observation_policy::QueueObservationPolicyEvaluator;

    use super::*;

    const NO_SHAPE_INDEX: u32 = u32::MAX;
    const NODE_ACCEPTING: u8 = 1;

    fn target_pruning_graph() -> SetupCoverageGraph {
        let edges = vec![
            SetupCoverageEdge::new(1, PieceKind::I).expect("root target edge"),
            SetupCoverageEdge::new(2, PieceKind::O).expect("root unrelated edge"),
            SetupCoverageEdge::new(4, PieceKind::L).expect("root dead-target edge"),
            SetupCoverageEdge::new(3, PieceKind::T).expect("target accepting edge"),
            SetupCoverageEdge::new(4, PieceKind::S).expect("target dead edge"),
            SetupCoverageEdge::new(3, PieceKind::Z).expect("unrelated accepting edge"),
        ];
        let nodes = vec![
            SetupCoverageNode::from_wire(0, 3, NO_SHAPE_INDEX, 0, 0).expect("root"),
            SetupCoverageNode::from_wire(3, 2, 7, 1, 0).expect("target"),
            SetupCoverageNode::from_wire(5, 1, NO_SHAPE_INDEX, 1, 0).expect("unrelated"),
            SetupCoverageNode::from_wire(6, 0, 9, 2, NODE_ACCEPTING).expect("accepting target"),
            SetupCoverageNode::from_wire(6, 0, 8, 2, 0).expect("dead target"),
        ];
        SetupCoverageGraph::from_wire_parts(nodes, edges, 0).expect("coverage graph")
    }

    #[test]
    fn observation_ranks_are_stable_shared_and_ignore_gaps() {
        let nodes = [3, 8, 1, 3, 8]
            .into_iter()
            .map(|depth| SetupCoverageNode::from_wire(0, 0, u32::MAX, depth, 0).unwrap())
            .collect();
        let graph = SetupCoverageGraph::from_wire_parts(nodes, vec![], 0).unwrap();
        assert!(graph.observation_order.get().is_none());
        let control = ExecutionControl::default();
        for _ in 0..2 {
            let groups: Vec<_> = super::observation_depths(&graph, &control)
                .unwrap()
                .collect();
            assert_eq!(groups, [(8, &[1, 4][..]), (3, &[0, 3][..]), (1, &[2][..])]);
            assert!(graph.observation_order.get().is_some());
        }
    }

    #[test]
    fn action_masks_keep_all_live_children_and_replay_the_raw_tie() {
        // Two I branches accept the same fully visible word. The higher
        // raw node comes first but the lower one wins replay at depth two.
        let graph = SetupCoverageGraph::from_wire_parts(
            vec![
                SetupCoverageNode::from_wire(0, 5, NO_SHAPE_INDEX, 0, 0).unwrap(),
                SetupCoverageNode::from_wire(5, 1, 7, 1, 0).unwrap(),
                SetupCoverageNode::from_wire(6, 0, 7, 1, NODE_ACCEPTING).unwrap(),
                SetupCoverageNode::from_wire(6, 0, 8, 1, 0).unwrap(),
                SetupCoverageNode::from_wire(6, 0, 7, 1, 0).unwrap(),
                SetupCoverageNode::from_wire(6, 0, 7, 1, NODE_ACCEPTING).unwrap(),
                SetupCoverageNode::from_wire(6, 0, 9, 2, NODE_ACCEPTING).unwrap(),
            ],
            vec![
                SetupCoverageEdge::new(2, PieceKind::I).unwrap(),
                SetupCoverageEdge::new(4, PieceKind::T).unwrap(),
                SetupCoverageEdge::new(3, PieceKind::I).unwrap(),
                SetupCoverageEdge::new(5, PieceKind::O).unwrap(),
                SetupCoverageEdge::new(1, PieceKind::I).unwrap(),
                SetupCoverageEdge::new(6, PieceKind::O).unwrap(),
            ],
            0,
        )
        .unwrap();
        let control = ExecutionControl::default();
        let reach = SetupTargetLanguageReachability::compile(&graph, 7, &control).unwrap();
        let seen = SetupJointSeenLanguageClasses::compile(&graph, &control).unwrap();
        let build = SetupTargetBuildLanguage::compile(&graph, 7, &reach, &control).unwrap();
        let universe = MaterializedPatternUniverse::from_sequences(
            PatternUniverseId::new(91),
            PatternWeightModelId::new(92),
            vec![vec![PieceKind::I, PieceKind::O]; 2],
            vec![
                ProbabilityValue::new(1.0).unwrap(),
                ProbabilityValue::new(0.0).unwrap(),
            ],
            2,
            true,
            None,
        )
        .unwrap();
        let index = PatternPiecePositionIndex::compile(&universe).unwrap();
        let mut evaluator = QueueObservationPolicyEvaluator::new(
            &universe,
            &index,
            QueueObservationPolicy::VisibleSeven,
            0,
            None,
            false,
            false,
            false,
            None,
        )
        .unwrap();
        let domain = evaluator.begin_reusable_memo_domain();
        let joint =
            SetupTargetJointLanguage::compile(&graph, 7, &reach, &seen, domain, &control).unwrap();
        for mask in (0..=254_u8).step_by(2) {
            let mut actual = Vec::new();
            build
                .visit_choices(build.root(), mask, &control, |p, child| {
                    actual.push((p, child));
                    Ok(false)
                })
                .unwrap();
            let mut expected = vec![(1, 2), (3, 4), (2, 5), (1, 1)];
            expected.retain(|&(p, _)| mask & (1 << p) != 0);
            assert_eq!(actual, expected);
            actual.clear();
            joint
                .visit_choices(joint.root(), mask, &control, |p, child| {
                    let (raw, hit) = joint.decode(child).unwrap();
                    assert!(hit);
                    actual.push((p, raw));
                    Ok(false)
                })
                .unwrap();
            expected.retain(|&(_, child)| child != 4);
            assert_eq!(actual, expected);
        }
        let coverage = evaluator.evaluate(&joint, &control).unwrap();
        assert_eq!(coverage.covered_pattern_count, 2);
        assert_eq!(coverage.covered_weight, 1.0);
        assert_eq!(coverage.min_accepted_depth, Some(2));
        assert_eq!(coverage.max_accepted_depth, Some(2));
    }

    #[test]
    fn an_unavailable_piece_still_polls_cancellation_in_wide_setup_nodes() {
        let edges = vec![
            SetupCoverageEdge::new(1, PieceKind::I).unwrap();
            TARGET_REACHABILITY_CANCEL_MASK + 1
        ];
        let control = ExecutionControl::default();
        control.cancellation.handle().cancel();
        assert!(matches!(
            visit_setup_choices(&edges, 1 << 2, &control, |_, _| unreachable!()),
            Err(WasmExactSearchError::Cancelled)
        ));
    }

    #[test]
    fn target_languages_hide_only_branches_with_no_accepting_completion() {
        let graph = target_pruning_graph();
        let control = ExecutionControl::default();
        let reachability =
            SetupTargetLanguageReachability::compile(&graph, 7, &control).expect("reachability");
        let build = SetupTargetBuildLanguage::compile(&graph, 7, &reachability, &control)
            .expect("build language");
        let seen = SetupJointSeenLanguageClasses::compile(&graph, &control).expect("seen classes");
        let joint = SetupTargetJointLanguage::compile(&graph, 7, &reachability, &seen, 0, &control)
            .expect("joint language");

        assert_eq!(build.edge_count(build.root()), Some(1));
        assert_eq!(build.edge(build.root(), 0), Some((1, 1)));
        assert!(build.node(1).is_some_and(|node| node.accepting));
        assert_eq!(build.edge_count(1), Some(0));

        let joint_root = joint.root();
        assert_eq!(joint.edge_count(joint_root), Some(1));
        let (piece, seen_target_state) = joint.edge(joint_root, 0).expect("target edge");
        assert_eq!(piece, 1);
        assert_eq!(joint.decode(seen_target_state), Some((1, true)));
        assert_eq!(joint.edge_count(seen_target_state), Some(1));
        let (piece, accepting_state) = joint.edge(seen_target_state, 0).expect("accept edge");
        assert_eq!(piece, 3);
        assert!(joint
            .node(accepting_state)
            .is_some_and(|node| node.accepting));
    }

    #[test]
    fn build_keeps_a_dead_target_but_joint_rejects_it() {
        let graph = target_pruning_graph();
        let control = ExecutionControl::default();
        let reachability =
            SetupTargetLanguageReachability::compile(&graph, 8, &control).expect("reachability");
        let build = SetupTargetBuildLanguage::compile(&graph, 8, &reachability, &control)
            .expect("build language");
        let seen = SetupJointSeenLanguageClasses::compile(&graph, &control).expect("seen classes");
        let joint = SetupTargetJointLanguage::compile(&graph, 8, &reachability, &seen, 0, &control)
            .expect("joint language");

        assert_eq!(build.edge_count(build.root()), Some(2));
        assert_eq!(build.edge(build.root(), 0), Some((1, 1)));
        assert_eq!(build.edge(build.root(), 1), Some((7, 4)));
        assert_eq!(joint.edge_count(joint.root()), Some(0));
        assert_eq!(joint.edge(joint.root(), 0), None);
    }

    #[test]
    fn joint_seen_classes_collapse_aliases_without_renumbering_raw_edges() {
        let graph = SetupCoverageGraph::from_wire_parts(
            vec![
                SetupCoverageNode::from_wire(0, 2, NO_SHAPE_INDEX, 6, 0).expect("root"),
                SetupCoverageNode::from_wire(2, 1, 7, 7, 0).expect("first target"),
                SetupCoverageNode::from_wire(3, 1, 8, 7, 0).expect("second target"),
                SetupCoverageNode::from_wire(4, 0, 9, 8, NODE_ACCEPTING).expect("first accepting"),
                SetupCoverageNode::from_wire(4, 0, 10, 8, NODE_ACCEPTING)
                    .expect("second accepting"),
            ],
            vec![
                SetupCoverageEdge::new(1, PieceKind::I).expect("first target edge"),
                SetupCoverageEdge::new(2, PieceKind::O).expect("second target edge"),
                SetupCoverageEdge::new(3, PieceKind::T).expect("first accepting edge"),
                SetupCoverageEdge::new(4, PieceKind::T).expect("second accepting edge"),
            ],
            0,
        )
        .expect("coverage graph");
        let control = ExecutionControl::default();
        let seen = SetupJointSeenLanguageClasses::compile(&graph, &control).expect("seen classes");
        let first_reachability = SetupTargetLanguageReachability::compile(&graph, 7, &control)
            .expect("first reachability");
        let second_reachability = SetupTargetLanguageReachability::compile(&graph, 8, &control)
            .expect("second reachability");
        let first =
            SetupTargetJointLanguage::compile(&graph, 7, &first_reachability, &seen, 0, &control)
                .expect("first language");
        let second =
            SetupTargetJointLanguage::compile(&graph, 8, &second_reachability, &seen, 0, &control)
                .expect("second language");

        let (_, first_target) = first.edge(first.root(), 0).expect("first raw edge");
        let (_, second_target) = second.edge(second.root(), 0).expect("second raw edge");
        assert_eq!(first.decode(first_target), Some((1, true)));
        assert_eq!(second.decode(second_target), Some((2, true)));
        assert_ne!(first_target, second_target);
        assert_eq!(
            first.memo_class(first_target),
            second.memo_class(second_target)
        );
        assert!(first.memo_class(first_target).unwrap() < seen.class_count);
        assert!(second.memo_class(second_target).unwrap() < seen.class_count);
        assert!(first.memo_class(first.root()).unwrap() >= seen.class_count);
        assert!(second.memo_class(second.root()).unwrap() >= seen.class_count);

        let (_, first_accepting) = first.edge(first_target, 0).expect("first suffix edge");
        let (_, second_accepting) = second.edge(second_target, 0).expect("second suffix edge");
        assert_eq!(first.decode(first_accepting), Some((3, true)));
        assert_eq!(second.decode(second_accepting), Some((4, true)));
        assert_ne!(first_accepting, second_accepting);
        assert_eq!(
            first.memo_class(first_accepting),
            second.memo_class(second_accepting)
        );
    }

    #[test]
    fn joint_seen_cache_reuse_matches_a_fresh_second_target_exactly() {
        let graph = SetupCoverageGraph::from_wire_parts(
            vec![
                SetupCoverageNode::from_wire(0, 2, NO_SHAPE_INDEX, 6, 0).expect("root"),
                SetupCoverageNode::from_wire(2, 1, 7, 7, 0).expect("first target"),
                SetupCoverageNode::from_wire(3, 1, 8, 7, 0).expect("second target"),
                SetupCoverageNode::from_wire(4, 0, 9, 8, NODE_ACCEPTING).expect("first accepting"),
                SetupCoverageNode::from_wire(4, 0, 10, 8, NODE_ACCEPTING)
                    .expect("second accepting"),
            ],
            vec![
                SetupCoverageEdge::new(1, PieceKind::I).expect("first target edge"),
                SetupCoverageEdge::new(2, PieceKind::O).expect("second target edge"),
                SetupCoverageEdge::new(3, PieceKind::T).expect("first accepting edge"),
                SetupCoverageEdge::new(4, PieceKind::T).expect("second accepting edge"),
            ],
            0,
        )
        .expect("coverage graph");
        let universe = MaterializedPatternUniverse::from_sequences(
            PatternUniverseId::new(91),
            PatternWeightModelId::new(92),
            vec![
                vec![PieceKind::I, PieceKind::T],
                vec![PieceKind::O, PieceKind::T],
            ],
            vec![
                ProbabilityValue::new(0.5).expect("weight"),
                ProbabilityValue::new(0.5).expect("weight"),
            ],
            2,
            true,
            None,
        )
        .expect("universe");
        let index = PatternPiecePositionIndex::compile(&universe).expect("pattern index");
        let control = ExecutionControl::default();
        let seen = SetupJointSeenLanguageClasses::compile(&graph, &control).expect("seen classes");
        let first_reachability = SetupTargetLanguageReachability::compile(&graph, 7, &control)
            .expect("first reachability");
        let second_reachability = SetupTargetLanguageReachability::compile(&graph, 8, &control)
            .expect("second reachability");
        let mut shared = QueueObservationPolicyEvaluator::new(
            &universe,
            &index,
            QueueObservationPolicy::VisibleSeven,
            0,
            None,
            false,
            false,
            false,
            None,
        )
        .expect("shared evaluator");
        let domain = shared.begin_reusable_memo_domain();
        let first = SetupTargetJointLanguage::compile(
            &graph,
            7,
            &first_reachability,
            &seen,
            domain,
            &control,
        )
        .expect("first language");
        let second = SetupTargetJointLanguage::compile(
            &graph,
            8,
            &second_reachability,
            &seen,
            domain,
            &control,
        )
        .expect("second language");
        shared.evaluate(&first, &control).expect("first coverage");
        let build = SetupTargetBuildLanguage::compile(&graph, 8, &second_reachability, &control)
            .expect("interleaved build language");
        let unconditional = shared.evaluate_setup_build(&build, &control).unwrap();
        assert!(unconditional.covered_pattern_count > 0);
        let reused = shared.evaluate(&second, &control).expect("reused coverage");

        let mut fresh = QueueObservationPolicyEvaluator::new(
            &universe,
            &index,
            QueueObservationPolicy::VisibleSeven,
            0,
            None,
            false,
            false,
            false,
            None,
        )
        .expect("fresh evaluator");
        let fresh_domain = fresh.begin_reusable_memo_domain();
        let fresh_second = SetupTargetJointLanguage::compile(
            &graph,
            8,
            &second_reachability,
            &seen,
            fresh_domain,
            &control,
        )
        .expect("fresh second language");
        let expected = fresh
            .evaluate(&fresh_second, &control)
            .expect("fresh second coverage");

        assert_eq!(
            reused.covered_patterns.covered_patterns(),
            expected.covered_patterns.covered_patterns()
        );
        assert_eq!(reused.covered_pattern_count, expected.covered_pattern_count);
        assert_eq!(reused.covered_weight, expected.covered_weight);
        assert_eq!(reused.min_accepted_depth, expected.min_accepted_depth);
        assert_eq!(reused.max_accepted_depth, expected.max_accepted_depth);
        assert!(reused.metrics.action_checks < expected.metrics.action_checks);

        use clearra_problem::{compile_setup_search_conditions, SetupSearchQuery};
        use PieceKind::{I, O, S, T, Z};
        let terminal = compile_setup_search_conditions(
            &SetupSearchQuery::default()
                .with_remaining_pieces(vec![I, O, T, S])
                .with_next_cycle_remaining_pieces(vec![Z]),
        )
        .unwrap()
        .remove(0)
        .terminal_supply_target()
        .unwrap();
        shared.set_terminal_supply_target(Some(terminal));
        let restricted = SetupTargetJointLanguage::compile(
            &graph,
            8,
            &second_reachability,
            &seen,
            shared.begin_reusable_memo_domain(),
            &control,
        )
        .unwrap();
        let before = shared.evaluate(&restricted, &control).unwrap();
        let interleaved = shared.evaluate_setup_build(&build, &control).unwrap();
        let after = shared.evaluate(&restricted, &control).unwrap();
        assert_eq!(before.covered_pattern_count, 0);
        assert_eq!(after.covered_pattern_count, before.covered_pattern_count);
        assert_eq!(
            interleaved.covered_patterns.covered_patterns(),
            unconditional.covered_patterns.covered_patterns()
        );
    }

    #[test]
    fn target_reachability_honors_cancellation_and_rejects_cycles() {
        let graph = target_pruning_graph();
        let control = ExecutionControl::default();
        control.cancellation.handle().cancel();
        assert!(matches!(
            SetupTargetLanguageReachability::compile(&graph, 7, &control),
            Err(WasmExactSearchError::Cancelled)
        ));

        let cyclic = SetupCoverageGraph::from_wire_parts(
            vec![
                SetupCoverageNode::from_wire(0, 1, NO_SHAPE_INDEX, 0, 0).expect("root"),
                SetupCoverageNode::from_wire(1, 1, 7, 1, 0).expect("target"),
            ],
            vec![
                SetupCoverageEdge::new(1, PieceKind::I).expect("forward edge"),
                SetupCoverageEdge::new(1, PieceKind::O).expect("self edge"),
            ],
            0,
        )
        .expect("wire graph");
        assert!(matches!(
            SetupTargetLanguageReachability::compile(&cyclic, 7, &ExecutionControl::default()),
            Err(WasmExactSearchError::InvalidProblem(
                "setup_target_reachability_graph_not_depth_increasing"
            ))
        ));
    }
}
