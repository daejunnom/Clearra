use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        Arc,
    },
};

// SRP rationale: this exact queue-observation policy engine has one change reason:
// preserving observation-equivalent actions across its trie, hold transitions,
// weighted policy evaluation, and coverage materialization.

use clearra_core_domain::execution_cancellation::ExecutionControl;
use clearra_coverage::pattern::pattern_bitset::PatternBitSet;
use clearra_problem::SetupTerminalSupplyTarget;
use clearra_supply::{
    execution_automaton::{
        SupplyBranchKind, SupplyExecutionAutomaton, SupplyExecutionState,
        SupplyObservationIdentity, SupplyProvenanceId,
    },
    hold::hold_policy::HoldPolicy,
    pattern_universe::{MaterializedPatternUniverse, PatternPiecePositionIndex},
    piece_source::{PieceSourceId, PieceSourceKind},
    QueueObservationPolicy,
};

use super::{
    exact_collections::{ExactHashMap, ExactHashSet},
    piece_order_language::PieceOrderLanguageCache,
    WasmExactSearchError,
};

const NO_NODE: u32 = u32::MAX;
const NO_TERMINAL: u32 = u32::MAX;
const CANCELLATION_POLL_MASK: u32 = 0xff;
const MAX_REVEAL_BRANCHES: usize = 49;
const TERMINAL_USED_HELD_CODE: u8 = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ObservationLanguageNode {
    pub accepting: bool,
    pub depth: u8,
}

pub(super) trait ObservationPieceLanguage {
    fn root(&self) -> u32;
    fn node(&self, node: u32) -> Option<ObservationLanguageNode>;
    /// Visit each legal successor for the requested piece codes, in raw
    /// edge order. Non-deterministic languages can have multiple successors
    /// per code. A choice of piece never commits to a particular hold action.
    /// The visitor returns true only when the current value is conclusive.
    fn visit_choices(
        &self,
        node: u32,
        choices: u8,
        control: &ExecutionControl,
        visit: impl FnMut(u8, u32) -> Result<bool, WasmExactSearchError>,
    ) -> Result<(), WasmExactSearchError>;

    /// Set only when every accepting path has this same depth. A setup
    /// path can stop at different depths and must replay the chosen actions.
    fn fixed_accepting_depth(&self) -> Option<u8> {
        None
    }

    #[cfg(test)]
    fn edge_count(&self, node: u32) -> Option<usize> {
        let mut count = 0;
        self.visit_choices(node, u8::MAX, &ExecutionControl::default(), |_, _| {
            count += 1;
            Ok(false)
        })
        .ok()?;
        Some(count)
    }

    #[cfg(test)]
    fn edge(&self, node: u32, index: usize) -> Option<(u8, u32)> {
        let mut ordinal = 0;
        let mut hit = None;
        self.visit_choices(
            node,
            u8::MAX,
            &ExecutionControl::default(),
            |piece, child| {
                if ordinal == index {
                    hit = Some((piece, child));
                }
                ordinal += 1;
                Ok(hit.is_some())
            },
        )
        .ok()?;
        hit
    }

    fn memo_class(&self, node: u32) -> Option<u32> {
        self.node(node).map(|_| node)
    }

    /// True only when this node's memo class has the same language semantics
    /// in later evaluations performed by the same evaluator.
    fn memo_reusable(&self, _node: u32) -> bool {
        false
    }

    fn reusable_memo_domain(&self) -> Option<u64> {
        None
    }
}

#[derive(Clone, Copy, Debug)]
struct UnionLanguageNode {
    children: [u32; 7],
    accepting: bool,
    depth: u8,
}

pub(super) struct RootedPieceLanguageUnion {
    nodes: Vec<UnionLanguageNode>,
    root: u32,
    total_depth: u8,
}

impl RootedPieceLanguageUnion {
    pub fn new(
        language: &PieceOrderLanguageCache,
        roots: &[u32],
    ) -> Result<Self, WasmExactSearchError> {
        let total_depth = roots
            .first()
            .and_then(|root| language.node(*root))
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_observation_language_root_out_of_range",
            ))?
            .remaining_depth;
        let mut root_set = Vec::new();
        root_set.try_reserve_exact(roots.len()).map_err(|_| {
            WasmExactSearchError::InvalidProblem(
                "wasm_observation_language_union_storage_unavailable",
            )
        })?;
        root_set.extend_from_slice(roots);
        let mut builder = PieceLanguageUnionBuilder {
            source: language,
            nodes: Vec::new(),
            interned: HashMap::new(),
            total_depth,
        };
        let root = builder.intern_set(root_set)?;
        Ok(Self {
            nodes: builder.nodes,
            root,
            total_depth,
        })
    }

    pub fn retained_bytes(&self) -> usize {
        self.nodes.capacity() * core::mem::size_of::<UnionLanguageNode>()
    }
}

struct PieceLanguageUnionBuilder<'a> {
    source: &'a PieceOrderLanguageCache,
    nodes: Vec<UnionLanguageNode>,
    interned: HashMap<Vec<u32>, u32>,
    total_depth: u8,
}

impl PieceLanguageUnionBuilder<'_> {
    fn intern_set(&mut self, mut source_nodes: Vec<u32>) -> Result<u32, WasmExactSearchError> {
        source_nodes.sort_unstable();
        source_nodes.dedup();
        if let Some(reference) = self.interned.get(source_nodes.as_slice()).copied() {
            return Ok(reference);
        }
        let first = source_nodes
            .first()
            .and_then(|node| self.source.node(*node))
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_observation_language_root_out_of_range",
            ))?;
        let remaining_depth = first.remaining_depth;
        let mut accepting = false;
        let mut child_sets: [Vec<u32>; 7] = std::array::from_fn(|_| Vec::new());
        for source_node in source_nodes.iter().copied() {
            let node =
                self.source
                    .node(source_node)
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_language_node_out_of_range",
                    ))?;
            if node.remaining_depth != remaining_depth {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_language_union_depth_mismatch",
                ));
            }
            accepting |= node.accepting;
            for (piece_index, child_set) in child_sets.iter_mut().enumerate() {
                let edges = self
                    .source
                    .edges_for_piece(source_node, piece_index as u8 + 1)
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_language_edge_out_of_range",
                    ))?;
                child_set.try_reserve(edges.len()).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_observation_language_union_storage_unavailable",
                    )
                })?;
                child_set.extend(edges.iter().map(|edge| edge.child()));
            }
        }

        let mut children = [NO_NODE; 7];
        for (piece_index, child_set) in child_sets.into_iter().enumerate() {
            if child_set.is_empty() {
                continue;
            }
            // intern_set sorts and deduplicates its input before lookup.
            children[piece_index] = self.intern_set(child_set)?;
        }
        let reference = u32::try_from(self.nodes.len()).map_err(|_| {
            WasmExactSearchError::InvalidProblem(
                "wasm_observation_language_union_node_index_overflow",
            )
        })?;
        self.nodes.try_reserve(1).map_err(|_| {
            WasmExactSearchError::InvalidProblem(
                "wasm_observation_language_union_storage_unavailable",
            )
        })?;
        self.interned.try_reserve(1).map_err(|_| {
            WasmExactSearchError::InvalidProblem(
                "wasm_observation_language_union_storage_unavailable",
            )
        })?;
        self.nodes.push(UnionLanguageNode {
            children,
            accepting,
            depth: self.total_depth.checked_sub(remaining_depth).ok_or(
                WasmExactSearchError::InvalidProblem(
                    "wasm_observation_language_union_depth_mismatch",
                ),
            )?,
        });
        self.interned.insert(source_nodes, reference);
        Ok(reference)
    }
}

impl ObservationPieceLanguage for RootedPieceLanguageUnion {
    fn root(&self) -> u32 {
        self.root
    }

    fn fixed_accepting_depth(&self) -> Option<u8> {
        // PieceOrderLanguageCache rejects accepting nodes with edges,
        // unequal child depths and unions of unequal remaining depth.
        Some(self.total_depth)
    }

    fn visit_choices(
        &self,
        node: u32,
        mut choices: u8,
        _control: &ExecutionControl,
        mut visit: impl FnMut(u8, u32) -> Result<bool, WasmExactSearchError>,
    ) -> Result<(), WasmExactSearchError> {
        let branches = &self
            .nodes
            .get(node as usize)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_observation_language_node_out_of_range",
            ))?
            .children;
        // Bit zero is reserved for the empty hold, never a piece.
        choices &= !1;
        while choices != 0 {
            let piece = choices.trailing_zeros() as u8;
            choices &= choices - 1;
            let child = branches[usize::from(piece - 1)];
            if child != NO_NODE && visit(piece, child)? {
                break;
            }
        }
        Ok(())
    }

    fn node(&self, node: u32) -> Option<ObservationLanguageNode> {
        self.nodes
            .get(node as usize)
            .map(|node| ObservationLanguageNode {
                accepting: node.accepting,
                depth: node.depth,
            })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct QueueObservationMetrics {
    pub policy_states: usize,
    pub action_checks: usize,
    pub observation_nodes: usize,
    pub retained_bytes: usize,
    // Detailed memo diagnostics are consumed only by the native opt-in
    // `CLEARRA_SETUP_POLICY_DIAGNOSTICS` reporter.
    #[cfg(not(target_arch = "wasm32"))]
    pub local_values: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pub local_zero_scores: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pub shared_values: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pub shared_zero_scores: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pub local_value_capacity: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pub local_zero_score_capacity: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pub shared_value_capacity: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pub shared_zero_score_capacity: usize,
    #[cfg(not(target_arch = "wasm32"))]
    pub shared_hits: usize,
}

pub(super) struct QueueObservationCoverage {
    pub covered_patterns: PatternBitSet,
    pub covered_pattern_count: usize,
    // The policy always optimizes weight. Only diagnostics and tests need
    // the final sum across initial observations alongside the ordinal mask.
    #[cfg(any(test, not(target_arch = "wasm32")))]
    pub covered_weight: f64,
    pub min_accepted_depth: Option<u8>,
    pub max_accepted_depth: Option<u8>,
    pub metrics: QueueObservationMetrics,
}

#[derive(Clone, Copy, Debug)]
struct ObservationTrieNode {
    children: [u32; 7],
    parent: u32,
    first_terminal: u32,
    subtree_weight: f64,
    subtree_count: u32,
    depth: u16,
    // The latest seven draws, oldest first in the low three bits.
    // A shorter prefix is right-aligned at the newest draw (bits 18..20).
    visible_tail: u32,
}

impl ObservationTrieNode {
    fn root() -> Self {
        Self {
            children: [NO_NODE; 7],
            parent: NO_NODE,
            first_terminal: NO_TERMINAL,
            subtree_weight: 0.0,
            subtree_count: 0,
            depth: 0,
            visible_tail: 0,
        }
    }

    fn child(parent: u32, depth: u16, parent_tail: u32, piece_code: u8) -> Self {
        Self {
            children: [NO_NODE; 7],
            parent,
            first_terminal: NO_TERMINAL,
            subtree_weight: 0.0,
            subtree_count: 0,
            depth,
            visible_tail: (parent_tail >> 3) | (u32::from(piece_code) << 18),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct TerminalPattern {
    pattern_id: u32,
    weight: f64,
    next: u32,
}

struct ObservationTrie {
    nodes: Vec<ObservationTrieNode>,
    terminals: Vec<TerminalPattern>,
    initial_observations: Vec<u32>,
    future_classes: Vec<u32>,
    sequence_len: usize,
    materialized_sequence_len: usize,
    global_pattern_count: usize,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct ObservationFutureSignature {
    children: [u32; 7],
    subtree_weight_bits: u64,
    subtree_count: u32,
}

impl ObservationTrie {
    #[allow(clippy::too_many_arguments)]
    fn compile(
        universe: &MaterializedPatternUniverse,
        pattern_index: &PatternPiecePositionIndex,
        initial_cursor: usize,
        visible_piece_count: usize,
        projects_standard_bag_lookahead: bool,
    ) -> Result<Self, WasmExactSearchError> {
        let mut trie = Self {
            nodes: vec![ObservationTrieNode::root()],
            terminals: Vec::new(),
            initial_observations: Vec::new(),
            future_classes: Vec::new(),
            sequence_len: 0,
            materialized_sequence_len: pattern_index.sequence_len(),
            global_pattern_count: pattern_index.global_pattern_count(),
        };
        let mut sequence = Vec::new();
        let mut expected_len = None;
        for local_pattern_index in 0..pattern_index.local_pattern_count() {
            let global_pattern_index = pattern_index
                .global_pattern_index(local_pattern_index)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_pattern_index_missing",
                ))?;
            universe.write_sequence_at(global_pattern_index, &mut sequence);
            if projects_standard_bag_lookahead {
                append_projected_standard_bag_piece(&mut sequence)?;
            }
            match expected_len {
                Some(len) if len != sequence.len() => {
                    return Err(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_requires_uniform_sequence_length",
                    ));
                }
                None => expected_len = Some(sequence.len()),
                _ => {}
            }
            let weight = universe.weight_at(global_pattern_index).get();
            trie.insert(
                &sequence,
                u32::try_from(global_pattern_index).map_err(|_| {
                    WasmExactSearchError::InvalidProblem("wasm_observation_pattern_index_overflow")
                })?,
                weight,
            )?;
        }
        trie.sequence_len = expected_len.unwrap_or(0);
        if initial_cursor > trie.sequence_len {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_observation_initial_cursor_out_of_range",
            ));
        }
        let initial_depth = initial_cursor
            .saturating_add(visible_piece_count)
            .min(trie.sequence_len);
        let mut initial_observations = Vec::new();
        trie.collect_descendants_vec(0, initial_depth, &mut initial_observations)?;
        trie.initial_observations = initial_observations;
        Ok(trie)
    }

    fn compile_future_classes(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        if self.future_classes.len() == self.nodes.len() {
            return Ok(());
        }
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let mut classes = Vec::new();
        classes.try_reserve_exact(self.nodes.len()).map_err(|_| {
            WasmExactSearchError::InvalidProblem(
                "wasm_observation_future_class_storage_unavailable",
            )
        })?;
        classes.resize(self.nodes.len(), NO_NODE);
        let mut interned = ExactHashMap::<ObservationFutureSignature, u32>::default();
        let mut work = 0_u32;
        for node_index in (0..self.nodes.len()).rev() {
            work = work.wrapping_add(1);
            if work & CANCELLATION_POLL_MASK == 0 && control.is_cancelled() {
                return Err(WasmExactSearchError::Cancelled);
            }
            let node = self.nodes[node_index];
            let mut children = [NO_NODE; 7];
            for (piece_index, child) in node.children.iter().copied().enumerate() {
                if child == NO_NODE {
                    continue;
                }
                children[piece_index] =
                    *classes
                        .get(child as usize)
                        .ok_or(WasmExactSearchError::InvalidProblem(
                            "wasm_observation_future_class_child_out_of_range",
                        ))?;
                if children[piece_index] == NO_NODE {
                    return Err(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_future_class_not_topological",
                    ));
                }
            }
            let signature = ObservationFutureSignature {
                children,
                subtree_weight_bits: node.subtree_weight.to_bits(),
                subtree_count: node.subtree_count,
            };
            let class = if let Some(class) = interned.get(&signature).copied() {
                class
            } else {
                let class = u32::try_from(interned.len()).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_observation_future_class_index_overflow",
                    )
                })?;
                interned.try_reserve(1).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_observation_future_class_storage_unavailable",
                    )
                })?;
                interned.insert(signature, class);
                class
            };
            classes[node_index] = class;
        }
        self.future_classes = classes;
        Ok(())
    }

    fn insert(
        &mut self,
        sequence: &[clearra_core_domain::piece::piece_kind::PieceKind],
        pattern_id: u32,
        weight: f64,
    ) -> Result<(), WasmExactSearchError> {
        let mut node_index = 0_u32;
        self.include_pattern(node_index, weight)?;
        for (depth, piece) in sequence.iter().copied().enumerate() {
            let piece_code = piece_code(piece);
            let piece_index = usize::from(piece_code - 1);
            let existing = self.nodes[node_index as usize].children[piece_index];
            let child = if existing != NO_NODE {
                existing
            } else {
                let child = u32::try_from(self.nodes.len()).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_observation_trie_node_index_overflow",
                    )
                })?;
                self.nodes.try_reserve(1).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_observation_trie_storage_unavailable",
                    )
                })?;
                self.nodes.push(ObservationTrieNode::child(
                    node_index,
                    u16::try_from(depth + 1).map_err(|_| {
                        WasmExactSearchError::InvalidProblem("wasm_observation_sequence_too_long")
                    })?,
                    self.nodes[node_index as usize].visible_tail,
                    piece_code,
                ));
                self.nodes[node_index as usize].children[piece_index] = child;
                child
            };
            node_index = child;
            self.include_pattern(node_index, weight)?;
        }
        let terminal_index = u32::try_from(self.terminals.len()).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_observation_terminal_index_overflow")
        })?;
        self.terminals.try_reserve(1).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_observation_terminal_storage_unavailable")
        })?;
        self.terminals.push(TerminalPattern {
            pattern_id,
            weight,
            next: self.nodes[node_index as usize].first_terminal,
        });
        self.nodes[node_index as usize].first_terminal = terminal_index;
        Ok(())
    }

    fn include_pattern(
        &mut self,
        node_index: u32,
        weight: f64,
    ) -> Result<(), WasmExactSearchError> {
        let node = &mut self.nodes[node_index as usize];
        node.subtree_count =
            node.subtree_count
                .checked_add(1)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_pattern_count_overflow",
                ))?;
        node.subtree_weight += weight;
        Ok(())
    }

    fn piece_at(&self, mut node: u32, position: usize) -> Option<u8> {
        // Hold and policy lookups always fall within the packed tail.
        // A terminal bag constraint can also need earlier history.
        loop {
            let current = self.nodes.get(node as usize)?;
            let distance = usize::from(current.depth).checked_sub(position.checked_add(1)?)?;
            if distance < 7 {
                return Some(((current.visible_tail >> (3 * (6 - distance))) & 7) as u8);
            }
            node = current.parent;
        }
    }

    fn collect_descendants_vec(
        &self,
        node: u32,
        target_depth: usize,
        output: &mut Vec<u32>,
    ) -> Result<(), WasmExactSearchError> {
        let depth = usize::from(
            self.nodes
                .get(node as usize)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_trie_node_out_of_range",
                ))?
                .depth,
        );
        if depth == target_depth {
            output.try_reserve(1).map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "wasm_observation_frontier_storage_unavailable",
                )
            })?;
            output.push(node);
            return Ok(());
        }
        if depth > target_depth {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_observation_depth_regressed",
            ));
        }
        for child in self.nodes[node as usize].children {
            if child != NO_NODE {
                self.collect_descendants_vec(child, target_depth, output)?;
            }
        }
        Ok(())
    }

    fn collect_revealed_descendants(
        &self,
        node: u32,
        target_depth: usize,
        output: &mut [u32; MAX_REVEAL_BRANCHES],
        len: &mut usize,
    ) -> Result<(), WasmExactSearchError> {
        let depth = usize::from(
            self.nodes
                .get(node as usize)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_trie_node_out_of_range",
                ))?
                .depth,
        );
        if depth == target_depth {
            let slot = output
                .get_mut(*len)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_reveal_branch_capacity_exceeded",
                ))?;
            *slot = node;
            *len += 1;
            return Ok(());
        }
        if depth > target_depth {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_observation_depth_regressed",
            ));
        }
        for child in self.nodes[node as usize].children {
            if child != NO_NODE {
                self.collect_revealed_descendants(child, target_depth, output, len)?;
            }
        }
        Ok(())
    }

    fn collect_patterns(
        &self,
        root: u32,
        output: &mut Vec<u32>,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        let mut stack = Vec::new();
        let mut next = Some(root);
        let mut work = 0_u32;
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        while let Some(node_index) = next {
            work = work.wrapping_add(1);
            if work & CANCELLATION_POLL_MASK == 0 && control.is_cancelled() {
                return Err(WasmExactSearchError::Cancelled);
            }
            let node =
                self.nodes
                    .get(node_index as usize)
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_trie_node_out_of_range",
                    ))?;
            let mut terminal = node.first_terminal;
            while terminal != NO_TERMINAL {
                let entry = self.terminals.get(terminal as usize).ok_or(
                    WasmExactSearchError::InvalidProblem("wasm_observation_terminal_out_of_range"),
                )?;
                output.try_reserve(1).map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_observation_coverage_storage_unavailable",
                    )
                })?;
                output.push(entry.pattern_id);
                terminal = entry.next;
            }
            for child in node.children {
                if child != NO_NODE {
                    stack.push(child);
                }
            }
            next = stack.pop();
        }
        Ok(())
    }

    fn acceptance_value(
        &self,
        root: u32,
        source_cursor: u16,
        hold_code: u8,
        target: Option<SetupTerminalSupplyTarget>,
        control: &ExecutionControl,
    ) -> Result<(f64, u32), WasmExactSearchError> {
        let Some(target) = target else {
            if control.is_cancelled() {
                return Err(WasmExactSearchError::Cancelled);
            }
            let node =
                self.nodes
                    .get(root as usize)
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_trie_node_out_of_range",
                    ))?;
            return Ok((node.subtree_weight, node.subtree_count));
        };
        let mut weight = 0.0;
        let mut pattern_count = 0_u32;
        self.visit_terminals(
            root,
            |leaf, terminal| {
                if self.terminal_supply_target_accepts(leaf, source_cursor, hold_code, target) {
                    weight += terminal.weight;
                    pattern_count = pattern_count.saturating_add(1);
                }
            },
            control,
        )?;
        Ok((weight, pattern_count))
    }

    fn collect_accepted_patterns(
        &self,
        root: u32,
        source_cursor: u16,
        hold_code: u8,
        target: Option<SetupTerminalSupplyTarget>,
        output: &mut Vec<u32>,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        let Some(target) = target else {
            return self.collect_patterns(root, output, control);
        };
        self.visit_terminals(
            root,
            |leaf, terminal| {
                if self.terminal_supply_target_accepts(leaf, source_cursor, hold_code, target) {
                    output.push(terminal.pattern_id);
                }
            },
            control,
        )
    }

    fn visit_terminals(
        &self,
        root: u32,
        mut visit: impl FnMut(u32, &TerminalPattern),
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        let mut stack = vec![root];
        let mut work = 0_u32;
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        while let Some(node_index) = stack.pop() {
            work = work.wrapping_add(1);
            if work & CANCELLATION_POLL_MASK == 0 && control.is_cancelled() {
                return Err(WasmExactSearchError::Cancelled);
            }
            let node =
                self.nodes
                    .get(node_index as usize)
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_trie_node_out_of_range",
                    ))?;
            let mut terminal = node.first_terminal;
            while terminal != NO_TERMINAL {
                let entry = self.terminals.get(terminal as usize).ok_or(
                    WasmExactSearchError::InvalidProblem("wasm_observation_terminal_out_of_range"),
                )?;
                visit(node_index, entry);
                terminal = entry.next;
            }
            for child in node.children {
                if child != NO_NODE {
                    stack.push(child);
                }
            }
        }
        Ok(())
    }

    fn terminal_supply_target_accepts(
        &self,
        leaf: u32,
        source_cursor: u16,
        hold_code: u8,
        target: SetupTerminalSupplyTarget,
    ) -> bool {
        let queue_position = usize::from(source_cursor);
        let logical_hold = if hold_code == TERMINAL_USED_HELD_CODE {
            0
        } else {
            hold_code
        };
        let mut suffix_counts = target.counts();
        if logical_hold != 0 {
            let Some(count) = suffix_counts.get_mut(usize::from(logical_hold - 1)) else {
                return false;
            };
            if *count == 0 {
                return false;
            }
            *count -= 1;
        }
        let first_boundary = usize::from(target.first_bag_boundary());
        if queue_position < first_boundary {
            return self.sequence_range_counts(leaf, queue_position, first_boundary)
                == Some(suffix_counts);
        }
        let consumed_in_bag = (queue_position - first_boundary) % 7;
        if consumed_in_bag == 0 {
            let expected = if logical_hold == 0 { 1 } else { 0 };
            return suffix_counts.iter().all(|count| *count == expected);
        }
        if suffix_counts.iter().any(|count| *count > 1)
            || suffix_counts
                .iter()
                .map(|count| usize::from(*count))
                .sum::<usize>()
                != 7 - consumed_in_bag
        {
            return false;
        }
        let bag_start = queue_position - consumed_in_bag;
        let Some(consumed_counts) = self.sequence_range_counts(leaf, bag_start, queue_position)
        else {
            return false;
        };
        consumed_counts
            .iter()
            .zip(suffix_counts)
            .all(|(consumed, remaining)| consumed.saturating_add(remaining) == 1)
    }

    fn sequence_range_counts(&self, leaf: u32, start: usize, end: usize) -> Option<[u8; 7]> {
        let mut counts = [0_u8; 7];
        for position in start..end {
            let code = self.piece_at(leaf, position)?;
            let count = counts.get_mut(usize::from(code.checked_sub(1)?))?;
            *count = count.checked_add(1)?;
        }
        Some(counts)
    }

    fn retained_bytes(&self) -> usize {
        self.nodes.capacity() * core::mem::size_of::<ObservationTrieNode>()
            + self.terminals.capacity() * core::mem::size_of::<TerminalPattern>()
            + self.initial_observations.capacity() * core::mem::size_of::<u32>()
            + self.future_classes.capacity() * core::mem::size_of::<u32>()
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PolicyState {
    language_node: u32,
    observation_node: u32,
    source_cursor: u16,
    hold_code: u8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(transparent)]
struct PolicyMemoState(u128);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum SupplyAction {
    UseCurrent,
    SwapHeld,
    StoreCurrentUseNext,
    ReleaseHeldAtTerminal,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct PolicyTransition {
    child: u32,
    source_cursor: u16,
    hold_code: u8,
    action: SupplyAction,
}

#[derive(Clone, Copy, Debug)]
struct PolicyValue {
    weight: f64,
    pattern_count: u32,
}

impl PolicyValue {
    const REJECT: Self = Self {
        weight: 0.0,
        pattern_count: 0,
    };
}

// Fully revealed queues without terminal filters yield all or none of
// a leaf's ordinals. Cache feasibility, never a weight or a winning action.
// Eviction affects work only. Every hit compares the full key.
#[derive(Default)]
struct KnownSuffixes {
    slots: Vec<u64>,
    used: usize,
}
impl KnownSuffixes {
    const VALID: u64 = 1 << 63;
    const ACCEPT: u64 = 1 << 62;
    const COLLISION_GROWTH_LIMIT: usize = 1 << 12;
    const LIMIT: usize = 1 << 20; // 8 MiB per scope, allocated on demand.
    fn clear(&mut self) {
        if self.used != 0 {
            self.slots.fill(0);
            self.used = 0;
        }
    }
    #[inline]
    fn index(key: u64, len: usize) -> usize {
        (key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - len.trailing_zeros())) as usize
    }
    #[inline]
    fn get(&self, key: u64) -> Option<bool> {
        if self.slots.is_empty() {
            return None;
        }
        let entry = self.slots[Self::index(key, self.slots.len())];
        ((entry & !Self::ACCEPT) == (key | Self::VALID)).then_some(entry & Self::ACCEPT != 0)
    }
    #[cold]
    fn grow(&mut self) {
        let old = self.slots.len();
        let len = (old * 2).max(64);
        if self.slots.try_reserve_exact(len - old).is_err() {
            return;
        }
        self.slots.resize(len, 0);
        // Each old bucket i splits into 2i and 2i+1. Backwards growth
        // never overwrites an unread key, even for bucket zero.
        for i in (0..old).rev() {
            let entry = std::mem::take(&mut self.slots[i]);
            if entry != 0 {
                let key = entry & !(Self::ACCEPT | Self::VALID);
                let j = Self::index(key, len);
                debug_assert_eq!(j / 2, i);
                self.slots[j] = entry;
            }
        }
    }
    #[inline]
    fn insert(&mut self, key: u64, accepted: bool) {
        let len = self.slots.len();
        if len < Self::LIMIT && self.used * 2 >= len {
            self.grow();
        }
        if self.slots.is_empty() {
            return;
        }
        let mut i = Self::index(key, self.slots.len());
        // Keep small reusable domains hot even when the first few keys
        // collide. Beyond 32 KiB, grow by load factor only.
        while self.slots.len() < Self::COLLISION_GROWTH_LIMIT
            && self.slots[i] != 0
            && self.slots[i] & !Self::ACCEPT != (key | Self::VALID)
        {
            let old = self.slots.len();
            self.grow();
            if self.slots.len() == old {
                break;
            }
            i = Self::index(key, self.slots.len());
        }
        self.used += usize::from(self.slots[i] == 0);
        self.slots[i] = key | Self::VALID | if accepted { Self::ACCEPT } else { 0 };
    }
}

pub(super) struct QueueObservationPolicyEvaluator {
    known: KnownSuffixes,
    shared_known: KnownSuffixes,
    trie: Arc<ObservationTrie>,
    policy: QueueObservationPolicy,
    initial_cursor: usize,
    initial_hold_code: u8,
    hold_enabled: bool,
    projects_unplaced_lookahead: bool,
    supply_identity: SupplyExecutionState,
    terminal_supply_target: Option<SetupTerminalSupplyTarget>,
    memo: ExactHashMap<PolicyMemoState, PolicyValue>,
    zero_scores: ExactHashSet<PolicyMemoState>,
    shared_memo: ExactHashMap<PolicyMemoState, PolicyValue>,
    shared_zero_scores: ExactHashSet<PolicyMemoState>,
    shared_terminal_supply_target: Option<SetupTerminalSupplyTarget>,
    shared_memo_domain: Option<u64>,
    next_shared_memo_domain: u64,
    selected_patterns: Vec<u32>,
    selected_min_depth: u8,
    selected_max_depth: u8,
    cancellation_poll_counter: u32,
    action_checks: usize,
    shared_hits: usize,
    peer_abort: Option<Arc<AtomicBool>>,
    #[cfg(test)]
    raw_memo_keys: bool,
}

impl QueueObservationPolicyEvaluator {
    /// Conservative pre-allocation credit for a non-reusable policy solve.
    /// The trie has at most one node per input prefix; a policy state is fixed
    /// by one language node, trie node, cursor and one of the nine hold codes
    /// (empty, seven pieces, terminal-held release). Hash tables compare full
    /// keys and can only quotient that Cartesian product, never enlarge it.
    /// Factors cover bucket growth with old/new tables coexisting, vector
    /// capacity growth, future-class interning and DFS/reveal scratch. This
    /// credit authorizes allocation, not a claim of observed peak usage.
    pub fn checked_evaluation_peak_upper_bound(
        pattern_count: usize,
        sequence_len: usize,
        language_node_count: u128,
    ) -> Option<u128> {
        let patterns = pattern_count as u128;
        let cursors = (sequence_len as u128).checked_add(1)?;
        let trie_nodes = patterns.checked_mul(sequence_len as u128)?.checked_add(1)?;
        let states = language_node_count
            .checked_mul(trie_nodes)?
            .checked_mul(cursors)?
            .checked_mul(9)?;
        let memo_entry = (core::mem::size_of::<PolicyMemoState>()
            + core::mem::size_of::<PolicyValue>()
            + 32) as u128;
        let memo_bytes = states.checked_mul(memo_entry)?.checked_mul(16)?;
        let trie_entry = (core::mem::size_of::<ObservationTrieNode>()
            + core::mem::size_of::<ObservationFutureSignature>()
            + core::mem::size_of::<u32>() * 4
            + 32) as u128;
        let trie_bytes = trie_nodes.checked_mul(trie_entry)?.checked_mul(8)?;
        let terminal_bytes = patterns
            .checked_mul((core::mem::size_of::<TerminalPattern>() + 32) as u128)?
            .checked_mul(8)?;
        let recursion_bytes = cursors
            .checked_mul((MAX_REVEAL_BRANCHES * core::mem::size_of::<u32>() + 256) as u128)?
            .checked_mul(4)?;
        memo_bytes
            .checked_add(trie_bytes)?
            .checked_add(terminal_bytes)?
            .checked_add(recursion_bytes)?
            // Collision-driven growth is independent of live state count.
            // Credit both scopes and their old buffers during resize.
            .checked_add(
                (3 * KnownSuffixes::COLLISION_GROWTH_LIMIT * core::mem::size_of::<u64>()) as u128,
            )?
            .checked_add(32 * 1024)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        universe: &MaterializedPatternUniverse,
        pattern_index: &PatternPiecePositionIndex,
        policy: QueueObservationPolicy,
        initial_cursor: u16,
        initial_hold: Option<clearra_core_domain::piece::piece_kind::PieceKind>,
        hold_enabled: bool,
        projects_unplaced_lookahead: bool,
        projects_standard_bag_lookahead: bool,
        terminal_supply_target: Option<SetupTerminalSupplyTarget>,
    ) -> Result<Self, WasmExactSearchError> {
        let visible_piece_count = usize::from(policy.visible_piece_count().ok_or(
            WasmExactSearchError::InvalidProblem(
                "wasm_observation_evaluator_requires_visible_window",
            ),
        )?);
        let initial_cursor = usize::from(initial_cursor);
        let trie = ObservationTrie::compile(
            universe,
            pattern_index,
            initial_cursor,
            visible_piece_count,
            projects_standard_bag_lookahead,
        )?;
        let supply_identity = universe.pattern_universe_id().get();
        Ok(Self {
            trie: Arc::new(trie),
            policy,
            initial_cursor,
            initial_hold_code: initial_hold.map_or(0, piece_code),
            hold_enabled,
            projects_unplaced_lookahead,
            supply_identity: SupplyExecutionState::with_contract(
                PieceSourceId::new(supply_identity),
                PieceSourceKind::ObservedWindow,
                u16::try_from(initial_cursor).map_err(|_| {
                    WasmExactSearchError::InvalidProblem("wasm_observation_initial_cursor_overflow")
                })?,
                initial_hold,
                if hold_enabled {
                    HoldPolicy::Allowed
                } else {
                    HoldPolicy::Forbidden
                },
                0,
                0,
                SupplyObservationIdentity::new(policy, supply_identity),
                SupplyProvenanceId(supply_identity),
            ),
            terminal_supply_target,
            known: KnownSuffixes::default(),
            shared_known: KnownSuffixes::default(),
            memo: ExactHashMap::default(),
            zero_scores: ExactHashSet::default(),
            shared_memo: ExactHashMap::default(),
            shared_zero_scores: ExactHashSet::default(),
            shared_terminal_supply_target: terminal_supply_target,
            shared_memo_domain: None,
            next_shared_memo_domain: 0,
            selected_patterns: Vec::new(),
            selected_min_depth: u8::MAX,
            selected_max_depth: 0,
            cancellation_poll_counter: 0,
            action_checks: 0,
            shared_hits: 0,
            peer_abort: None,
            #[cfg(test)]
            raw_memo_keys: false,
        })
    }

    pub fn evaluate<G: ObservationPieceLanguage>(
        &mut self,
        language: &G,
        control: &ExecutionControl,
    ) -> Result<QueueObservationCoverage, WasmExactSearchError> {
        self.ensure_active(control)?;
        self.prepare_trie(control)?;
        if let Some(domain) = language.reusable_memo_domain() {
            if self.shared_memo_domain != Some(domain)
                || self.shared_terminal_supply_target != self.terminal_supply_target
            {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_shared_memo_domain_mismatch",
                ));
            }
        }
        self.known.clear();
        self.memo.clear();
        self.zero_scores.clear();
        self.selected_patterns.clear();
        self.selected_min_depth = u8::MAX;
        self.selected_max_depth = 0;
        self.cancellation_poll_counter = 0;
        self.action_checks = 0;
        self.shared_hits = 0;
        let root = language.root();
        // Initial observations are disjoint. Replay each optimum while
        // its subtree is still hot and before advancing to the next root.
        #[cfg(any(test, not(target_arch = "wasm32")))]
        let mut total_weight = 0.0;
        let mut total_count = 0usize;
        let source_cursor = u16::try_from(self.initial_cursor).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_observation_initial_cursor_overflow")
        })?;
        for i in 0..self.trie.initial_observations.len() {
            let state = PolicyState {
                language_node: root,
                observation_node: self.trie.initial_observations[i],
                source_cursor,
                hold_code: self.initial_hold_code,
            };
            let value = self.solve(language, state, control)?;
            #[cfg(any(test, not(target_arch = "wasm32")))]
            {
                total_weight += value.weight;
            }
            total_count = total_count.saturating_add(value.pattern_count as usize);
            if value.pattern_count != 0 {
                self.collect_selected(language, state, control)?;
            }
        }
        let covered_patterns = PatternBitSet::from_pattern_indices(
            self.trie.global_pattern_count,
            self.selected_patterns.clone(),
        )
        .map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_observation_coverage_materialization_failed")
        })?;
        self.ensure_active(control)?;
        Ok(QueueObservationCoverage {
            covered_patterns,
            covered_pattern_count: total_count,
            #[cfg(any(test, not(target_arch = "wasm32")))]
            covered_weight: total_weight,
            min_accepted_depth: (self.selected_min_depth != u8::MAX)
                .then_some(self.selected_min_depth),
            max_accepted_depth: (self.selected_min_depth != u8::MAX)
                .then_some(self.selected_max_depth),
            metrics: QueueObservationMetrics {
                policy_states: self
                    .memo
                    .len()
                    .saturating_add(self.zero_scores.len())
                    .saturating_add(self.shared_memo.len())
                    .saturating_add(self.shared_zero_scores.len())
                    .saturating_add(self.known.used)
                    .saturating_add(self.shared_known.used),
                action_checks: self.action_checks,
                observation_nodes: self.trie.nodes.len(),
                retained_bytes: self.retained_bytes(),
                #[cfg(not(target_arch = "wasm32"))]
                local_values: self.memo.len(),
                #[cfg(not(target_arch = "wasm32"))]
                local_zero_scores: self.zero_scores.len(),
                #[cfg(not(target_arch = "wasm32"))]
                shared_values: self.shared_memo.len(),
                #[cfg(not(target_arch = "wasm32"))]
                shared_zero_scores: self.shared_zero_scores.len(),
                #[cfg(not(target_arch = "wasm32"))]
                local_value_capacity: self.memo.capacity(),
                #[cfg(not(target_arch = "wasm32"))]
                local_zero_score_capacity: self.zero_scores.capacity(),
                #[cfg(not(target_arch = "wasm32"))]
                shared_value_capacity: self.shared_memo.capacity(),
                #[cfg(not(target_arch = "wasm32"))]
                shared_zero_score_capacity: self.shared_zero_scores.capacity(),
                #[cfg(not(target_arch = "wasm32"))]
                shared_hits: self.shared_hits,
            },
        })
    }

    /// Build accepts before the terminal inventory is known. This language
    /// never uses shared classes. Only its private memo is reset, preserving
    /// the terminal-aware joint suffixes for the next target.
    pub(super) fn evaluate_setup_build(
        &mut self,
        language: &super::setup_observation_language::SetupTargetBuildLanguage<'_>,
        control: &ExecutionControl,
    ) -> Result<QueueObservationCoverage, WasmExactSearchError> {
        let terminal = self.terminal_supply_target.take();
        let result = self.evaluate(language, control);
        self.terminal_supply_target = terminal;
        result
    }

    pub fn set_terminal_supply_target(&mut self, target: Option<SetupTerminalSupplyTarget>) {
        if self.terminal_supply_target != target && self.shared_memo_domain.is_some() {
            self.shared_known.clear();
            self.shared_memo.clear();
            self.shared_zero_scores.clear();
            self.shared_memo_domain = None;
            self.shared_terminal_supply_target = target;
        }
        self.terminal_supply_target = target;
    }

    // Only native setup workers fork the evaluator for parallel target scans.
    #[cfg(not(target_family = "wasm"))]
    pub fn fork_empty(&self) -> Result<Self, WasmExactSearchError> {
        if self.trie.future_classes.len() != self.trie.nodes.len() {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_observation_trie_fork_before_prepare",
            ));
        }
        Ok(Self {
            trie: Arc::clone(&self.trie),
            policy: self.policy,
            initial_cursor: self.initial_cursor,
            initial_hold_code: self.initial_hold_code,
            hold_enabled: self.hold_enabled,
            projects_unplaced_lookahead: self.projects_unplaced_lookahead,
            supply_identity: self.supply_identity,
            terminal_supply_target: self.terminal_supply_target,
            known: KnownSuffixes::default(),
            shared_known: KnownSuffixes::default(),
            memo: ExactHashMap::default(),
            zero_scores: ExactHashSet::default(),
            shared_memo: ExactHashMap::default(),
            shared_zero_scores: ExactHashSet::default(),
            shared_terminal_supply_target: self.terminal_supply_target,
            shared_memo_domain: None,
            next_shared_memo_domain: 0,
            selected_patterns: Vec::new(),
            selected_min_depth: u8::MAX,
            selected_max_depth: 0,
            cancellation_poll_counter: 0,
            action_checks: 0,
            shared_hits: 0,
            peer_abort: None,
            #[cfg(test)]
            raw_memo_keys: self.raw_memo_keys,
        })
    }

    pub(super) fn prepare_trie(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        if self.trie.future_classes.len() == self.trie.nodes.len() {
            return Ok(());
        }
        Arc::get_mut(&mut self.trie)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_observation_shared_trie_not_prepared",
            ))?
            .compile_future_classes(control)
    }

    pub fn begin_reusable_memo_domain(&mut self) -> u64 {
        self.shared_known.clear();
        self.shared_memo.clear();
        self.shared_zero_scores.clear();
        let domain = self.next_shared_memo_domain;
        self.next_shared_memo_domain = self.next_shared_memo_domain.wrapping_add(1);
        self.shared_memo_domain = Some(domain);
        self.shared_terminal_supply_target = self.terminal_supply_target;
        domain
    }

    // Browser workers are isolated and coordinate cancellation outside this
    // evaluator; the shared abort flag belongs to native worker threads.
    #[cfg(not(target_family = "wasm"))]
    pub fn set_peer_abort(&mut self, abort: Arc<AtomicBool>) {
        self.peer_abort = Some(abort);
    }

    pub fn retained_bytes(&self) -> usize {
        self.trie.retained_bytes()
            + (self.known.slots.capacity() + self.shared_known.slots.capacity())
                * core::mem::size_of::<u64>()
            + self.memo.capacity()
                * (core::mem::size_of::<PolicyMemoState>() + core::mem::size_of::<PolicyValue>())
            + self.zero_scores.capacity() * core::mem::size_of::<PolicyMemoState>()
            + self.shared_memo.capacity()
                * (core::mem::size_of::<PolicyMemoState>() + core::mem::size_of::<PolicyValue>())
            + self.shared_zero_scores.capacity() * core::mem::size_of::<PolicyMemoState>()
            + self.selected_patterns.capacity() * core::mem::size_of::<u32>()
    }

    #[inline]
    fn known_suffix_key<G: ObservationPieceLanguage>(
        &self,
        language: &G,
        state: PolicyState,
        observation: &ObservationTrieNode,
    ) -> Result<u64, WasmExactSearchError> {
        let class = language.memo_class(state.language_node).ok_or(
            WasmExactSearchError::InvalidProblem("wasm_observation_language_memo_class_missing"),
        )?;
        let len = observation.depth.checked_sub(state.source_cursor).ok_or(
            WasmExactSearchError::InvalidProblem("wasm_observation_cursor_beyond_observation"),
        )?;
        if len > 7 || state.hold_code >= 16 {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_observation_memo_state_out_of_range",
            ));
        }
        // Nonzero three-bit piece codes determine the remaining length
        // and hence the cursor, since the trie has uniform leaf depth.
        let mut queue = observation.visible_tail >> (3 * (7 - len));
        let mut held = u32::from(state.hold_code);
        let current = queue & 7;
        // With a populated Hold, current and held form an unordered pair:
        // using either advances once, retaining the other. This is value
        // equivalence only. Never canonicalize raw actions during replay.
        if self.hold_enabled
            && (1..=7).contains(&held)
            && current != 0
            && held < current
            && usize::from(state.source_cursor) < self.trie.materialized_sequence_len
        {
            queue = (queue & !7) | held;
            held = current;
        }
        Ok((u64::from(class) << 25) | (u64::from(queue) << 4) | u64::from(held))
    }

    fn solve<G: ObservationPieceLanguage>(
        &mut self,
        language: &G,
        state: PolicyState,
        control: &ExecutionControl,
    ) -> Result<PolicyValue, WasmExactSearchError> {
        self.poll_cancellation(control)?;
        let reusable = language.memo_reusable(state.language_node);
        let observation = self.trie.nodes.get(state.observation_node as usize).ok_or(
            WasmExactSearchError::InvalidProblem("wasm_observation_trie_node_out_of_range"),
        )?;
        let fully_visible = self.terminal_supply_target.is_none()
            && usize::from(observation.depth) == self.trie.sequence_len;
        #[cfg(test)]
        let fully_visible = fully_visible && !self.raw_memo_keys;
        if fully_visible {
            let key = self.known_suffix_key(language, state, observation)?;
            let all = PolicyValue {
                weight: observation.subtree_weight,
                pattern_count: observation.subtree_count,
            };
            let cache = if reusable {
                &self.shared_known
            } else {
                &self.known
            };
            if let Some(accepted) = cache.get(key) {
                if reusable {
                    self.shared_hits = self.shared_hits.saturating_add(1);
                }
                return Ok(if accepted { all } else { PolicyValue::REJECT });
            }
            let node =
                language
                    .node(state.language_node)
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_language_node_out_of_range",
                    ))?;
            let accepted = node.accepting
                || self
                    .best_transition(language, state, control, true)?
                    .0
                    .pattern_count
                    != 0;
            let cache = if reusable {
                &mut self.shared_known
            } else {
                &mut self.known
            };
            cache.insert(key, accepted);
            return Ok(if accepted { all } else { PolicyValue::REJECT });
        }
        let memo_state = self.memo_state(language, state)?;
        if reusable {
            if let Some(value) = self.shared_memo.get(&memo_state).copied() {
                self.shared_hits = self.shared_hits.saturating_add(1);
                return Ok(value);
            }
            if self.shared_zero_scores.contains(&memo_state) {
                self.shared_hits = self.shared_hits.saturating_add(1);
                return Ok(PolicyValue::REJECT);
            }
        } else {
            if let Some(value) = self.memo.get(&memo_state).copied() {
                return Ok(value);
            }
            if self.zero_scores.contains(&memo_state) {
                return Ok(PolicyValue::REJECT);
            }
        }
        let node =
            language
                .node(state.language_node)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_language_node_out_of_range",
                ))?;
        if node.accepting {
            let (weight, pattern_count) = self.trie.acceptance_value(
                state.observation_node,
                state.source_cursor,
                state.hold_code,
                self.terminal_supply_target,
                control,
            )?;
            let value = PolicyValue {
                weight,
                pattern_count,
            };
            self.insert_memo(memo_state, value, reusable)?;
            return Ok(value);
        }
        let (best, _) = self.best_transition(language, state, control, true)?;
        self.insert_memo(memo_state, best, reusable)?;
        Ok(best)
    }

    fn best_transition<G: ObservationPieceLanguage>(
        &mut self,
        language: &G,
        state: PolicyState,
        control: &ExecutionControl,
        record_action_checks: bool,
    ) -> Result<(PolicyValue, Option<PolicyTransition>), WasmExactSearchError> {
        let cursor = usize::from(state.source_cursor);
        let current_piece = self.trie.piece_at(state.observation_node, cursor);
        let next_position = cursor
            .checked_add(1)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_observation_queue_position_overflow",
            ))?;
        let next_piece = self.trie.piece_at(state.observation_node, next_position);
        // An action can use only the current piece, the held piece, or
        // (when hold is empty) the next visible piece. Group equal piece
        // codes for lookup only: all matching actions are still compared.
        let mut desired = current_piece.map_or(0, |code| 1_u8 << code);
        if self.hold_enabled {
            match state.hold_code {
                0 => desired |= next_piece.map_or(0, |code| 1 << code),
                1..=7 => desired |= 1 << state.hold_code,
                _ => {}
            }
        }
        let mut best = PolicyValue::REJECT;
        let mut best_transition = None;
        // With nothing hidden and no terminal supply filter, success covers
        // the whole leaf, including every duplicate and zero-weight ordinal.
        // Only the value may stop here. Replay still compares all raw ties.
        let stop_on_success = record_action_checks
            && self.terminal_supply_target.is_none()
            && usize::from(self.trie.nodes[state.observation_node as usize].depth)
                == self.trie.sequence_len;
        #[cfg(test)]
        let stop_on_success = stop_on_success && !self.raw_memo_keys;
        language.visit_choices(
            state.language_node,
            desired,
            control,
            |desired_piece, child| {
                if current_piece == Some(desired_piece) {
                    let transition = self.supply_transition(
                        state,
                        child,
                        SupplyBranchKind::Current,
                        desired_piece,
                        None,
                    )?;
                    self.consider(
                        language,
                        state,
                        transition,
                        &mut best,
                        &mut best_transition,
                        control,
                        record_action_checks,
                    )?;
                }
                if self.hold_enabled && state.hold_code != 0 && state.hold_code == desired_piece {
                    if let Some(current_piece) = current_piece {
                        let transition = self.supply_transition(
                            state,
                            child,
                            SupplyBranchKind::SwapHeld,
                            current_piece,
                            None,
                        )?;
                        self.consider(
                            language,
                            state,
                            transition,
                            &mut best,
                            &mut best_transition,
                            control,
                            record_action_checks,
                        )?;
                    }
                } else if self.hold_enabled
                    && state.hold_code == 0
                    && next_piece == Some(desired_piece)
                {
                    if let Some(current_piece) = current_piece {
                        let transition = self.supply_transition(
                            state,
                            child,
                            SupplyBranchKind::StoreCurrent,
                            current_piece,
                            Some(desired_piece),
                        )?;
                        self.consider(
                            language,
                            state,
                            transition,
                            &mut best,
                            &mut best_transition,
                            control,
                            record_action_checks,
                        )?;
                    }
                }
                if self.projects_unplaced_lookahead
                    && self.hold_enabled
                    && state.hold_code == desired_piece
                    && cursor == self.trie.materialized_sequence_len
                    && language.node(child).is_some_and(|child| child.accepting)
                {
                    let transition = PolicyTransition {
                        child,
                        source_cursor: state.source_cursor,
                        hold_code: TERMINAL_USED_HELD_CODE,
                        action: SupplyAction::ReleaseHeldAtTerminal,
                    };
                    self.consider(
                        language,
                        state,
                        transition,
                        &mut best,
                        &mut best_transition,
                        control,
                        record_action_checks,
                    )?;
                }
                Ok(stop_on_success && best.pattern_count != 0)
            },
        )?;
        Ok((best, best_transition))
    }

    fn supply_transition(
        &self,
        state: PolicyState,
        child: u32,
        branch_kind: SupplyBranchKind,
        current_piece: u8,
        next_piece: Option<u8>,
    ) -> Result<PolicyTransition, WasmExactSearchError> {
        let hold_piece = match state.hold_code {
            0 => None,
            1..=7 => Some(piece_from_code(state.hold_code)),
            _ => {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_hold_state_invalid",
                ))
            }
        };
        let mut supply_state = SupplyExecutionState {
            cursor: state.source_cursor,
            hold_piece,
            hold_empty: hold_piece.is_none(),
            ..self.supply_identity
        };
        supply_state.observation.observation_id =
            self.supply_identity.observation.observation_id ^ u64::from(state.observation_node);
        let step = SupplyExecutionAutomaton::sequence()
            .transition(
                supply_state,
                branch_kind,
                piece_from_code(current_piece),
                next_piece.map(piece_from_code),
            )
            .map_err(|error| match error {
                clearra_supply::SupplyExecutionError::CursorExhausted => {
                    WasmExactSearchError::InvalidProblem("wasm_observation_queue_position_overflow")
                }
                _ => WasmExactSearchError::InvalidProblem(
                    "wasm_observation_supply_transition_invalid",
                ),
            })?;
        Ok(PolicyTransition {
            child,
            source_cursor: step.next_state.cursor,
            hold_code: step.next_state.hold_piece.map_or(0, piece_code),
            action: match step.evidence.branch_kind {
                SupplyBranchKind::Current => SupplyAction::UseCurrent,
                SupplyBranchKind::SwapHeld => SupplyAction::SwapHeld,
                SupplyBranchKind::StoreCurrent => SupplyAction::StoreCurrentUseNext,
            },
        })
    }

    fn memo_state<G: ObservationPieceLanguage>(
        &self,
        language: &G,
        state: PolicyState,
    ) -> Result<PolicyMemoState, WasmExactSearchError> {
        #[cfg(test)]
        if self.raw_memo_keys {
            let packed = u128::from(state.language_node)
                | (u128::from(state.observation_node) << 32)
                | (u128::from(state.source_cursor) << 64)
                | (u128::from(state.hold_code) << 80);
            return Ok(PolicyMemoState(packed));
        }
        let observation = self.trie.nodes.get(state.observation_node as usize).ok_or(
            WasmExactSearchError::InvalidProblem("wasm_observation_trie_node_out_of_range"),
        )?;
        let source_cursor = usize::from(state.source_cursor);
        let observed_depth = usize::from(observation.depth);
        if source_cursor > observed_depth {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_observation_cursor_beyond_observation",
            ));
        }
        let visible_len = observed_depth - source_cursor;
        if visible_len > 7 {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_observation_visible_window_too_long",
            ));
        }
        let visible_window = observation.visible_tail >> (3 * (7 - visible_len));

        let mut consumed_bag_counts = 0_u32;
        if let Some(target) = self.terminal_supply_target {
            let first_boundary = usize::from(target.first_bag_boundary());
            if source_cursor >= first_boundary {
                let consumed_in_bag = (source_cursor - first_boundary) % 7;
                let bag_start = source_cursor - consumed_in_bag;
                let counts = self
                    .trie
                    .sequence_range_counts(state.observation_node, bag_start, source_cursor)
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_consumed_bag_history_missing",
                    ))?;
                for (piece_index, count) in counts.into_iter().enumerate() {
                    consumed_bag_counts |= u32::from(count) << (piece_index * 3);
                }
            }
        }

        let future_class = *self
            .trie
            .future_classes
            .get(state.observation_node as usize)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_observation_future_class_missing",
            ))?;
        let language_class = language.memo_class(state.language_node).ok_or(
            WasmExactSearchError::InvalidProblem("wasm_observation_language_memo_class_missing"),
        )?;
        if visible_window >= (1 << 21)
            || consumed_bag_counts >= (1 << 21)
            || state.hold_code >= (1 << 4)
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_observation_memo_state_out_of_range",
            ));
        }
        let packed = u128::from(language_class)
            | (u128::from(future_class) << 32)
            | (u128::from(visible_window) << 64)
            | (u128::from(consumed_bag_counts) << 85)
            | (u128::from(state.source_cursor) << 106)
            | (u128::from(state.hold_code) << 122);
        Ok(PolicyMemoState(packed))
    }

    fn insert_memo(
        &mut self,
        state: PolicyMemoState,
        value: PolicyValue,
        reusable: bool,
    ) -> Result<(), WasmExactSearchError> {
        if value.weight == 0.0 && value.pattern_count == 0 {
            let zero_scores = if reusable {
                &mut self.shared_zero_scores
            } else {
                &mut self.zero_scores
            };
            zero_scores.try_reserve(1).map_err(|_| {
                WasmExactSearchError::InvalidProblem("wasm_observation_policy_storage_unavailable")
            })?;
            zero_scores.insert(state);
            return Ok(());
        }
        let memo = if reusable {
            &mut self.shared_memo
        } else {
            &mut self.memo
        };
        memo.try_reserve(1).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_observation_policy_storage_unavailable")
        })?;
        memo.insert(state, value);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn consider<G: ObservationPieceLanguage>(
        &mut self,
        language: &G,
        state: PolicyState,
        transition: PolicyTransition,
        best: &mut PolicyValue,
        best_transition: &mut Option<PolicyTransition>,
        control: &ExecutionControl,
        record_action_check: bool,
    ) -> Result<(), WasmExactSearchError> {
        if record_action_check {
            self.action_checks = self.action_checks.saturating_add(1);
        }
        let value = self.transition_value(language, state, transition, control)?;
        let better = value.weight.total_cmp(&best.weight).is_gt()
            || (value.weight.total_cmp(&best.weight).is_eq()
                && (value.pattern_count > best.pattern_count
                    || (value.pattern_count == best.pattern_count
                        && best_transition.is_none_or(|current| transition < current))));
        if better {
            *best = value;
            *best_transition = Some(transition);
        }
        Ok(())
    }

    fn transition_value<G: ObservationPieceLanguage>(
        &mut self,
        language: &G,
        state: PolicyState,
        transition: PolicyTransition,
        control: &ExecutionControl,
    ) -> Result<PolicyValue, WasmExactSearchError> {
        let _child =
            language
                .node(transition.child)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_language_node_out_of_range",
                ))?;
        if transition.action == SupplyAction::ReleaseHeldAtTerminal {
            return self.solve(
                language,
                PolicyState {
                    language_node: transition.child,
                    observation_node: state.observation_node,
                    source_cursor: transition.source_cursor,
                    hold_code: transition.hold_code,
                },
                control,
            );
        }
        let target_depth = usize::from(transition.source_cursor)
            .saturating_add(usize::from(
                self.policy
                    .visible_piece_count()
                    .expect("evaluator requires a visible window"),
            ))
            .min(self.trie.sequence_len);
        // Once the entire input is visible, advancing never branches
        // the observation again. No reveal buffer or descendant walk.
        if usize::from(self.trie.nodes[state.observation_node as usize].depth) == target_depth {
            return self.solve(
                language,
                PolicyState {
                    language_node: transition.child,
                    observation_node: state.observation_node,
                    source_cursor: transition.source_cursor,
                    hold_code: transition.hold_code,
                },
                control,
            );
        }
        let mut observations = [NO_NODE; MAX_REVEAL_BRANCHES];
        let mut observation_count = 0usize;
        self.trie.collect_revealed_descendants(
            state.observation_node,
            target_depth,
            &mut observations,
            &mut observation_count,
        )?;
        let mut weight = 0.0;
        let mut pattern_count = 0_u32;
        for observation_node in observations[..observation_count].iter().copied() {
            let value = self.solve(
                language,
                PolicyState {
                    language_node: transition.child,
                    observation_node,
                    source_cursor: transition.source_cursor,
                    hold_code: transition.hold_code,
                },
                control,
            )?;
            weight += value.weight;
            pattern_count = pattern_count.saturating_add(value.pattern_count);
        }
        Ok(PolicyValue {
            weight,
            pattern_count,
        })
    }

    fn collect_selected<G: ObservationPieceLanguage>(
        &mut self,
        language: &G,
        state: PolicyState,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        // Compact feasibility entries can be evicted. Recompute a miss
        // using the same policy, never treat a missing entry as rejection.
        let value = self.solve(language, state, control)?;
        if value.pattern_count == 0 {
            return Ok(());
        }
        // The optimal policy has already counted original ordinals in
        // disjoint reveal branches. At a fixed accepting depth, an empty
        // or full class determines the exact answer without another walk
        // through the hold automaton. This includes a forced hidden suffix
        // and duplicate input sequences, even with zero-weight ordinals.
        // A partial class must still follow the raw tie-selected actions.
        if let Some(depth) = language.fixed_accepting_depth() {
            if value.pattern_count == self.trie.nodes[state.observation_node as usize].subtree_count
            {
                self.selected_min_depth = self.selected_min_depth.min(depth);
                self.selected_max_depth = self.selected_max_depth.max(depth);
                return self.trie.collect_patterns(
                    state.observation_node,
                    &mut self.selected_patterns,
                    control,
                );
            }
        }
        let node =
            language
                .node(state.language_node)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_language_node_out_of_range",
                ))?;
        if node.accepting {
            if value.pattern_count != 0 {
                self.selected_min_depth = self.selected_min_depth.min(node.depth);
                self.selected_max_depth = self.selected_max_depth.max(node.depth);
            }
            return self.trie.collect_accepted_patterns(
                state.observation_node,
                state.source_cursor,
                state.hold_code,
                self.terminal_supply_target,
                &mut self.selected_patterns,
                control,
            );
        }
        let (_, Some(transition)) = self.best_transition(language, state, control, false)? else {
            return Ok(());
        };
        let _child =
            language
                .node(transition.child)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_observation_language_node_out_of_range",
                ))?;
        if transition.action == SupplyAction::ReleaseHeldAtTerminal {
            return self.collect_selected(
                language,
                PolicyState {
                    language_node: transition.child,
                    observation_node: state.observation_node,
                    source_cursor: transition.source_cursor,
                    hold_code: transition.hold_code,
                },
                control,
            );
        }
        let target_depth = usize::from(transition.source_cursor)
            .saturating_add(usize::from(
                self.policy
                    .visible_piece_count()
                    .expect("evaluator requires a visible window"),
            ))
            .min(self.trie.sequence_len);
        let mut observations = [NO_NODE; MAX_REVEAL_BRANCHES];
        let mut observation_count = 0usize;
        self.trie.collect_revealed_descendants(
            state.observation_node,
            target_depth,
            &mut observations,
            &mut observation_count,
        )?;
        for observation_node in observations[..observation_count].iter().copied() {
            self.collect_selected(
                language,
                PolicyState {
                    language_node: transition.child,
                    observation_node,
                    source_cursor: transition.source_cursor,
                    hold_code: transition.hold_code,
                },
                control,
            )?;
        }
        Ok(())
    }

    fn poll_cancellation(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        self.cancellation_poll_counter = self.cancellation_poll_counter.wrapping_add(1);
        if self.cancellation_poll_counter & CANCELLATION_POLL_MASK == 0 {
            self.ensure_active(control)?;
        }
        Ok(())
    }

    fn ensure_active(&self, control: &ExecutionControl) -> Result<(), WasmExactSearchError> {
        if control.is_cancelled()
            || self
                .peer_abort
                .as_ref()
                .is_some_and(|abort| abort.load(AtomicOrdering::Acquire))
        {
            return Err(WasmExactSearchError::Cancelled);
        }
        Ok(())
    }
}

fn append_projected_standard_bag_piece(
    sequence: &mut Vec<clearra_core_domain::piece::piece_kind::PieceKind>,
) -> Result<(), WasmExactSearchError> {
    if sequence.len() % 7 != 6 {
        return Ok(());
    }
    let start = sequence.len() - 6;
    let mut mask = 0_u8;
    for piece in &sequence[start..] {
        mask |= 1_u8 << (piece_code(*piece) - 1);
    }
    let missing = (!mask) & 0x7f;
    if missing.count_ones() != 1 {
        return Err(WasmExactSearchError::InvalidProblem(
            "wasm_observation_projected_bag_piece_invalid",
        ));
    }
    sequence.push(piece_from_code(missing.trailing_zeros() as u8 + 1));
    Ok(())
}

const fn piece_code(piece: clearra_core_domain::piece::piece_kind::PieceKind) -> u8 {
    use clearra_core_domain::piece::piece_kind::PieceKind;

    match piece {
        PieceKind::I => 1,
        PieceKind::O => 2,
        PieceKind::T => 3,
        PieceKind::S => 4,
        PieceKind::Z => 5,
        PieceKind::J => 6,
        PieceKind::L => 7,
    }
}

const fn piece_from_code(code: u8) -> clearra_core_domain::piece::piece_kind::PieceKind {
    use clearra_core_domain::piece::piece_kind::PieceKind;

    match code {
        1 => PieceKind::I,
        2 => PieceKind::O,
        3 => PieceKind::T,
        4 => PieceKind::S,
        5 => PieceKind::Z,
        6 => PieceKind::J,
        7 => PieceKind::L,
        _ => unreachable!(),
    }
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
    use clearra_problem::{compile_setup_search_conditions, SetupSearchQuery};
    use clearra_supply::{
        pattern_universe::{MaterializedPatternUniverse, PatternPiecePositionIndex},
        QueueObservationPolicy,
    };

    use super::{
        piece_code, ObservationLanguageNode, ObservationPieceLanguage,
        QueueObservationPolicyEvaluator, WasmExactSearchError,
    };

    #[derive(Default)]
    struct TestLanguageNode {
        accepting: bool,
        depth: u8,
        edges: Vec<(u8, u32)>,
    }

    struct TestLanguage {
        nodes: Vec<TestLanguageNode>,
    }

    impl TestLanguage {
        fn from_sequences(sequences: &[Vec<PieceKind>]) -> Self {
            let mut language = Self {
                nodes: vec![TestLanguageNode::default()],
            };
            for sequence in sequences {
                let mut node = 0_u32;
                for piece in sequence {
                    let code = piece_code(*piece);
                    let existing = language.nodes[node as usize]
                        .edges
                        .iter()
                        .find_map(|(edge, child)| (*edge == code).then_some(*child));
                    node = existing.unwrap_or_else(|| {
                        let child = u32::try_from(language.nodes.len()).expect("test node");
                        let depth = language.nodes[node as usize].depth + 1;
                        language.nodes.push(TestLanguageNode {
                            accepting: false,
                            depth,
                            edges: Vec::new(),
                        });
                        language.nodes[node as usize].edges.push((code, child));
                        child
                    });
                }
                language.nodes[node as usize].accepting = true;
            }
            language
        }
    }

    impl ObservationPieceLanguage for TestLanguage {
        fn root(&self) -> u32 {
            0
        }

        fn node(&self, node: u32) -> Option<ObservationLanguageNode> {
            self.nodes
                .get(node as usize)
                .map(|node| ObservationLanguageNode {
                    accepting: node.accepting,
                    depth: node.depth,
                })
        }

        fn visit_choices(
            &self,
            node: u32,
            _choices: u8,
            _control: &ExecutionControl,
            mut visit: impl FnMut(u8, u32) -> Result<bool, WasmExactSearchError>,
        ) -> Result<(), WasmExactSearchError> {
            // The reference enumerates every edge without consulting the action mask.
            let node =
                self.nodes
                    .get(node as usize)
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_language_node_out_of_range",
                    ))?;
            for &(piece, child) in &node.edges {
                if visit(piece, child)? {
                    break;
                }
            }
            Ok(())
        }
    }

    struct AliasedTieLanguage {
        nodes: Vec<TestLanguageNode>,
        memo_classes: Vec<u32>,
    }

    impl AliasedTieLanguage {
        fn new() -> Self {
            use PieceKind::{I, J, L, O, S, T, Z};

            let mut language = Self {
                nodes: (0..7).map(|_| TestLanguageNode::default()).collect(),
                memo_classes: vec![0, 1, 1, 10, 20, 20, 10],
            };
            language.nodes[0].edges = vec![(piece_code(I), 1), (piece_code(O), 2)];
            language.nodes[1].depth = 1;
            language.nodes[1].edges = vec![(piece_code(T), 3), (piece_code(T), 4)];
            language.nodes[2].depth = 1;
            language.nodes[2].edges = vec![(piece_code(T), 5), (piece_code(T), 6)];
            for node in &mut language.nodes[3..7] {
                node.depth = 2;
            }
            language.append_path(3, &[S, Z, J, L, O, S, I], 100);
            language.append_path(6, &[S, Z, J, L, O, S, I], 100);
            language.append_path(4, &[S, Z, J, L, O, S, O], 200);
            language.append_path(5, &[S, Z, J, L, O, S, O], 200);
            language
        }

        fn append_path(&mut self, start: u32, pieces: &[PieceKind], class_base: u32) {
            let mut node = start;
            for (offset, piece) in pieces.iter().copied().enumerate() {
                let child = self.nodes.len() as u32;
                let depth = self.nodes[node as usize].depth + 1;
                self.nodes.push(TestLanguageNode {
                    accepting: false,
                    depth,
                    edges: Vec::new(),
                });
                self.memo_classes.push(class_base + offset as u32 + 1);
                self.nodes[node as usize]
                    .edges
                    .push((piece_code(piece), child));
                node = child;
            }
            self.nodes[node as usize].accepting = true;
        }
    }

    impl ObservationPieceLanguage for AliasedTieLanguage {
        fn root(&self) -> u32 {
            0
        }

        fn node(&self, node: u32) -> Option<ObservationLanguageNode> {
            self.nodes
                .get(node as usize)
                .map(|node| ObservationLanguageNode {
                    accepting: node.accepting,
                    depth: node.depth,
                })
        }

        fn visit_choices(
            &self,
            node: u32,
            _choices: u8,
            _control: &ExecutionControl,
            mut visit: impl FnMut(u8, u32) -> Result<bool, WasmExactSearchError>,
        ) -> Result<(), WasmExactSearchError> {
            // The reference enumerates every edge without consulting the action mask.
            let node =
                self.nodes
                    .get(node as usize)
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "wasm_observation_language_node_out_of_range",
                    ))?;
            for &(piece, child) in &node.edges {
                if visit(piece, child)? {
                    break;
                }
            }
            Ok(())
        }

        fn memo_class(&self, node: u32) -> Option<u32> {
            self.memo_classes.get(node as usize).copied()
        }
    }

    struct ReusableLanguage<'a> {
        inner: &'a AliasedTieLanguage,
        domain: u64,
    }

    impl ObservationPieceLanguage for ReusableLanguage<'_> {
        fn root(&self) -> u32 {
            self.inner.root()
        }

        fn node(&self, node: u32) -> Option<ObservationLanguageNode> {
            self.inner.node(node)
        }

        fn visit_choices(
            &self,
            node: u32,
            choices: u8,
            control: &ExecutionControl,
            visit: impl FnMut(u8, u32) -> Result<bool, WasmExactSearchError>,
        ) -> Result<(), WasmExactSearchError> {
            self.inner.visit_choices(node, choices, control, visit)
        }

        fn memo_class(&self, node: u32) -> Option<u32> {
            self.inner.memo_class(node)
        }

        fn memo_reusable(&self, node: u32) -> bool {
            self.inner.node(node).is_some()
        }

        fn reusable_memo_domain(&self) -> Option<u64> {
            Some(self.domain)
        }
    }

    fn two_hidden_suffix_universe() -> (MaterializedPatternUniverse, PatternPiecePositionIndex) {
        use PieceKind::{I, J, L, O, S, T, Z};

        let universe = MaterializedPatternUniverse::from_sequences(
            PatternUniverseId::new(1),
            PatternWeightModelId::new(1),
            vec![vec![I, O, T, S, Z, J, L, I], vec![I, O, T, S, Z, J, L, O]],
            vec![
                ProbabilityValue::new(0.5).expect("weight"),
                ProbabilityValue::new(0.5).expect("weight"),
            ],
            2,
            true,
            None,
        )
        .expect("pattern universe");
        let index = PatternPiecePositionIndex::compile(&universe).expect("pattern index");
        (universe, index)
    }

    fn evaluator(
        universe: &MaterializedPatternUniverse,
        index: &PatternPiecePositionIndex,
    ) -> QueueObservationPolicyEvaluator {
        QueueObservationPolicyEvaluator::new(
            universe,
            index,
            QueueObservationPolicy::VisibleSeven,
            0,
            None,
            true,
            true,
            false,
            None,
        )
        .expect("visible-seven evaluator")
    }

    fn aliased_tie_universe() -> (MaterializedPatternUniverse, PatternPiecePositionIndex) {
        use PieceKind::{I, J, L, O, S, T, Z};

        let i_hidden_i = vec![I, T, S, Z, J, L, O, S, I];
        let i_hidden_o = vec![I, T, S, Z, J, L, O, S, O];
        let o_hidden_i = vec![O, T, S, Z, J, L, O, S, I];
        let o_hidden_o = vec![O, T, S, Z, J, L, O, S, O];
        let universe = MaterializedPatternUniverse::from_sequences(
            PatternUniverseId::new(2),
            PatternWeightModelId::new(2),
            vec![
                i_hidden_i.clone(),
                i_hidden_i,
                i_hidden_o.clone(),
                i_hidden_o,
                o_hidden_i.clone(),
                o_hidden_i,
                o_hidden_o.clone(),
                o_hidden_o,
            ],
            vec![
                ProbabilityValue::new(0.05).expect("weight"),
                ProbabilityValue::new(0.2).expect("weight"),
                ProbabilityValue::new(0.05).expect("weight"),
                ProbabilityValue::new(0.2).expect("weight"),
                ProbabilityValue::new(0.05).expect("weight"),
                ProbabilityValue::new(0.2).expect("weight"),
                ProbabilityValue::new(0.05).expect("weight"),
                ProbabilityValue::new(0.2).expect("weight"),
            ],
            8,
            true,
            None,
        )
        .expect("aliased universe");
        let index = PatternPiecePositionIndex::compile(&universe).expect("pattern index");
        (universe, index)
    }

    #[test]
    fn packed_history_retains_every_visible_and_consumed_draw() {
        use PieceKind::{I, J, L, O, S, T, Z};

        let sequence = vec![L, T, O, I, L, J, S, Z, S, T, Z, L, I, O, J];
        let universe = MaterializedPatternUniverse::from_sequences(
            PatternUniverseId::new(3),
            PatternWeightModelId::new(3),
            vec![sequence.clone()],
            vec![ProbabilityValue::new(1.0).unwrap()],
            1,
            true,
            None,
        )
        .unwrap();
        let index = PatternPiecePositionIndex::compile(&universe).unwrap();
        let owner = evaluator(&universe, &index);
        for (id, node) in owner.trie.nodes.iter().enumerate() {
            let end = usize::from(node.depth);
            for (pos, piece) in sequence.iter().enumerate() {
                assert_eq!(
                    owner.trie.piece_at(id as u32, pos),
                    (pos < end).then(|| piece_code(*piece)),
                );
            }
            for len in 0..=7.min(end) {
                let scalar = sequence[end - len..end]
                    .iter()
                    .rev()
                    .fold(0_u32, |bits, &piece| {
                        (bits << 3) | u32::from(piece_code(piece))
                    });
                assert_eq!(node.visible_tail >> (3 * (7 - len)), scalar);
            }
        }
    }

    #[test]
    fn indexed_policy_and_complete_class_shortcut_preserve_ordinal_replay() {
        use super::{RootedPieceLanguageUnion, UnionLanguageNode, NO_NODE};
        use PieceKind::{I, L, O};

        // Every seven-piece prefix, either fully visible, with a forced
        // eighth draw, or with two hidden alternatives. Duplicate ordinals
        // test that full-class materialization does not collapse sources.
        let control = ExecutionControl::default();
        for suffixes in [vec![vec![]], vec![vec![L]], vec![vec![L], vec![O]]] {
            let mut words = Vec::new();
            let mut accepted = Vec::new();
            for mask in 0_u32..128 {
                for suffix in &suffixes {
                    let mut word: Vec<_> = (0..7)
                        .map(|bit| if mask & (1 << bit) == 0 { I } else { O })
                        .collect();
                    word.extend_from_slice(suffix);
                    if mask.count_ones() % 3 == 0 && (word.last() != Some(&O) || mask & 1 == 0) {
                        accepted.push(word.clone());
                    }
                    words.push(word.clone());
                    words.push(word);
                }
            }
            let count = words.len();
            let universe = MaterializedPatternUniverse::from_sequences(
                PatternUniverseId::new(4),
                PatternWeightModelId::new(4),
                words,
                vec![ProbabilityValue::new(1.0 / count as f64).unwrap(); count],
                count as u128,
                true,
                None,
            )
            .unwrap();
            let index = PatternPiecePositionIndex::compile(&universe).unwrap();
            let mut reference = TestLanguage::from_sequences(&accepted);
            for node in &mut reference.nodes {
                node.edges.sort_unstable();
            }
            let indexed = RootedPieceLanguageUnion {
                root: 0,
                total_depth: accepted[0].len() as u8,
                nodes: reference
                    .nodes
                    .iter()
                    .map(|node| {
                        let mut children = [NO_NODE; 7];
                        for &(code, child) in &node.edges {
                            children[usize::from(code - 1)] = child;
                        }
                        UnionLanguageNode {
                            children,
                            accepting: node.accepting,
                            depth: node.depth,
                        }
                    })
                    .collect(),
            };
            for (hold, initial) in [(false, None), (true, None), (true, Some(I))] {
                let new = || {
                    QueueObservationPolicyEvaluator::new(
                        &universe,
                        &index,
                        QueueObservationPolicy::VisibleSeven,
                        0,
                        initial,
                        hold,
                        true,
                        false,
                        None,
                    )
                    .unwrap()
                };
                let expected = new().evaluate(&reference, &control).unwrap();
                let actual = new().evaluate(&indexed, &control).unwrap();
                assert_eq!(actual.covered_patterns, expected.covered_patterns);
                assert_eq!(actual.covered_pattern_count, expected.covered_pattern_count);
                assert_eq!(actual.covered_weight, expected.covered_weight);
                assert_eq!(actual.min_accepted_depth, expected.min_accepted_depth);
                assert_eq!(actual.max_accepted_depth, expected.max_accepted_depth);
                // The fixed-depth implementation can now skip replay of
                // complete classes. Keep the original unpruned comparison.
                let mut raw = new();
                raw.raw_memo_keys = true;
                let baseline = raw.evaluate(&reference, &control).unwrap();
                assert_eq!(actual.covered_patterns, baseline.covered_patterns);
                assert_eq!(
                    actual.covered_weight.to_bits(),
                    baseline.covered_weight.to_bits()
                );
                assert_eq!(actual.min_accepted_depth, baseline.min_accepted_depth);
                assert_eq!(actual.max_accepted_depth, baseline.max_accepted_depth);
                assert!(actual.metrics.policy_states <= baseline.metrics.policy_states);
                assert!(actual.metrics.action_checks <= baseline.metrics.action_checks);
            }
        }
    }

    #[test]
    fn hidden_eighth_piece_cannot_select_a_different_first_action() {
        use PieceKind::{I, J, L, O, S, T, Z};

        let (universe, index) = two_hidden_suffix_universe();
        let language = TestLanguage::from_sequences(&[
            vec![I, O, T, S, Z, J, L, I],
            vec![O, I, T, S, Z, J, L, O],
        ]);
        let coverage = evaluator(&universe, &index)
            .evaluate(&language, &ExecutionControl::default())
            .expect("policy coverage");

        assert_eq!(coverage.covered_pattern_count, 1);
        assert_eq!(coverage.covered_weight, 0.5);
        assert_eq!(coverage.min_accepted_depth, Some(8));
        assert_eq!(coverage.max_accepted_depth, Some(8));
    }

    #[test]
    fn policy_can_branch_after_the_eighth_piece_is_revealed() {
        use PieceKind::{I, J, L, O, S, T, Z};

        let (universe, index) = two_hidden_suffix_universe();
        let language = TestLanguage::from_sequences(&[
            vec![I, O, T, S, Z, J, L, I],
            vec![I, O, T, S, Z, J, L, O],
        ]);
        let coverage = evaluator(&universe, &index)
            .evaluate(&language, &ExecutionControl::default())
            .expect("policy coverage");

        assert_eq!(coverage.covered_pattern_count, 2);
        assert_eq!(coverage.covered_weight, 1.0);
        assert_eq!(coverage.min_accepted_depth, Some(8));
        assert_eq!(coverage.max_accepted_depth, Some(8));
    }

    #[test]
    fn cancelled_policy_materialization_fails_closed() {
        let (universe, index) = two_hidden_suffix_universe();
        let language = TestLanguage::from_sequences(&[Vec::new()]);
        let control = ExecutionControl::default();
        control.cancellation.handle().cancel();

        let result = evaluator(&universe, &index).evaluate(&language, &control);

        assert!(matches!(result, Err(WasmExactSearchError::Cancelled)));
    }

    #[test]
    fn cancellation_on_reused_trie_precedes_a_short_rejection() {
        let (universe, index) = two_hidden_suffix_universe();
        let language = TestLanguage::from_sequences(&[]);
        let mut evaluator = evaluator(&universe, &index);
        let control = ExecutionControl::default();
        let first = evaluator.evaluate(&language, &control).unwrap();
        assert_eq!(first.covered_pattern_count, 0);
        control.cancellation.handle().cancel();
        assert!(matches!(
            evaluator.evaluate(&language, &control),
            Err(WasmExactSearchError::Cancelled)
        ));
    }

    #[test]
    fn known_suffixes_preserve_mixed_depth_and_nonuniform_duplicate_mass() {
        use PieceKind::{I, J, L, O, S, T, Z};
        let mut words = vec![
            vec![I, O, T, S, Z, J, L, I],
            vec![O, I, T, S, Z, J, L, O],
            vec![I, O, T, S, Z, J, L, O],
            vec![O, I, T, S, Z, J, L, I],
        ];
        words.push(words[0].clone());
        words.push(words[2].clone());
        let universe = MaterializedPatternUniverse::from_sequences(
            PatternUniverseId::new(5),
            PatternWeightModelId::new(5),
            words,
            [0.0, 0.125, 0.25, 0.0, 0.5, 0.125]
                .into_iter()
                .map(|p| ProbabilityValue::new(p).unwrap())
                .collect(),
            6,
            true,
            None,
        )
        .unwrap();
        let index = PatternPiecePositionIndex::compile(&universe).unwrap();
        let languages = [
            vec![vec![I, O, T, S, Z, J, L, I], vec![O, I, T, S, Z, J]],
            vec![vec![O, T, S, Z, J, L, O], vec![I, T, S, Z, J, L, I, O]],
            vec![vec![T, I, O], vec![I, O, T, S, Z, J, L, I]],
        ];
        for (enabled, initial) in [(false, None), (true, None), (true, Some(T))] {
            let make = || {
                QueueObservationPolicyEvaluator::new(
                    &universe,
                    &index,
                    QueueObservationPolicy::VisibleSeven,
                    0,
                    initial,
                    enabled,
                    true,
                    false,
                    None,
                )
                .unwrap()
            };
            let mut fast = make();
            let mut reference = make();
            reference.raw_memo_keys = true;
            for accepted in &languages {
                let language = TestLanguage::from_sequences(accepted);
                let control = ExecutionControl::default();
                let actual = fast.evaluate(&language, &control).unwrap();
                let expected = reference.evaluate(&language, &control).unwrap();
                assert_eq!(
                    actual.covered_weight.to_bits(),
                    expected.covered_weight.to_bits()
                );
                assert_eq!(actual.covered_pattern_count, expected.covered_pattern_count);
                assert_eq!(actual.covered_patterns, expected.covered_patterns);
                assert_eq!(
                    (actual.min_accepted_depth, actual.max_accepted_depth),
                    (expected.min_accepted_depth, expected.max_accepted_depth)
                );
            }
        }
    }

    #[test]
    fn known_suffix_cache_never_substitutes_a_colliding_key() {
        let mut cache = super::KnownSuffixes::default();
        let key = |i: u64| ((i * 97) << 25) | ((i * 31) & 0x01ff_ffff);
        for i in 0..16384 {
            cache.insert(key(i), i % 3 == 0);
            assert_eq!(cache.get(key(i)), Some(i % 3 == 0));
        }
        let mut hits = 0;
        for i in 0..32768 {
            if let Some(value) = cache.get(key(i)) {
                assert!(i < 16384);
                assert_eq!(value, i % 3 == 0);
                hits += 1;
            }
        }
        assert_eq!(hits, cache.used);
        assert!(hits > 0);
        cache.clear();
        assert_eq!(cache.used, 0);
        assert!((0..16384).all(|i| cache.get(key(i)).is_none()));
    }

    #[test]
    fn memo_quotient_preserves_raw_tie_selected_patterns_exactly() {
        let (universe, index) = aliased_tie_universe();
        let language = AliasedTieLanguage::new();
        let control = ExecutionControl::default();
        let mut optimized = evaluator(&universe, &index);
        let mut identity = evaluator(&universe, &index);
        identity.raw_memo_keys = true;

        let optimized_coverage = optimized
            .evaluate(&language, &control)
            .expect("quotient coverage");
        let identity_coverage = identity
            .evaluate(&language, &control)
            .expect("identity coverage");

        assert_eq!(language.memo_class(1), language.memo_class(2));
        assert_ne!(language.edge(1, 0), language.edge(2, 0));
        assert_eq!(
            optimized_coverage.covered_patterns.covered_patterns(),
            identity_coverage.covered_patterns.covered_patterns()
        );
        assert_eq!(
            optimized_coverage.covered_pattern_count,
            identity_coverage.covered_pattern_count
        );
        assert_eq!(
            optimized_coverage.covered_weight,
            identity_coverage.covered_weight
        );
        assert_eq!(
            optimized_coverage.min_accepted_depth,
            identity_coverage.min_accepted_depth
        );
        assert_eq!(
            optimized_coverage.max_accepted_depth,
            identity_coverage.max_accepted_depth
        );
        assert_eq!(optimized_coverage.covered_pattern_count, 4);
        assert_eq!(optimized_coverage.covered_weight, 0.5);
        assert!(optimized_coverage.metrics.policy_states < identity_coverage.metrics.policy_states);
    }

    #[test]
    fn reusable_score_memo_preserves_raw_replay_on_later_evaluations() {
        let (universe, index) = aliased_tie_universe();
        let language = AliasedTieLanguage::new();
        let control = ExecutionControl::default();
        let mut evaluator = evaluator(&universe, &index);
        let language = ReusableLanguage {
            inner: &language,
            domain: evaluator.begin_reusable_memo_domain(),
        };

        let first = evaluator
            .evaluate(&language, &control)
            .expect("first coverage");
        let second = evaluator
            .evaluate(&language, &control)
            .expect("reused coverage");

        assert_eq!(
            first.covered_patterns.covered_patterns(),
            second.covered_patterns.covered_patterns()
        );
        assert_eq!(first.covered_pattern_count, second.covered_pattern_count);
        assert_eq!(first.covered_weight, second.covered_weight);
        assert_eq!(first.min_accepted_depth, second.min_accepted_depth);
        assert_eq!(first.max_accepted_depth, second.max_accepted_depth);
        assert!(first.metrics.action_checks > 0);
        assert_eq!(second.metrics.action_checks, 0);
    }

    #[test]
    fn terminal_target_change_invalidates_the_reusable_memo_domain() {
        use PieceKind::{I, O, S, T, Z};

        let (universe, index) = aliased_tie_universe();
        let inner = AliasedTieLanguage::new();
        let control = ExecutionControl::default();
        let mut evaluator = evaluator(&universe, &index);
        let old_domain = evaluator.begin_reusable_memo_domain();
        let old_language = ReusableLanguage {
            inner: &inner,
            domain: old_domain,
        };
        evaluator
            .evaluate(&old_language, &control)
            .expect("initial reusable coverage");

        let target = compile_setup_search_conditions(
            &SetupSearchQuery::default()
                .with_remaining_pieces(vec![I, O, T, S])
                .with_next_cycle_remaining_pieces(vec![Z]),
        )
        .expect("terminal condition")
        .remove(0)
        .terminal_supply_target()
        .expect("terminal target");
        evaluator.set_terminal_supply_target(Some(target));
        assert!(matches!(
            evaluator.evaluate(&old_language, &control),
            Err(WasmExactSearchError::InvalidProblem(
                "wasm_observation_shared_memo_domain_mismatch"
            ))
        ));

        let new_language = ReusableLanguage {
            inner: &inner,
            domain: evaluator.begin_reusable_memo_domain(),
        };
        evaluator
            .evaluate(&new_language, &control)
            .expect("new terminal memo domain");
    }

    #[test]
    fn zero_valued_legal_transition_is_memoized_and_replayed() {
        let (universe, index) = two_hidden_suffix_universe();
        let language = TestLanguage {
            nodes: vec![
                TestLanguageNode {
                    accepting: false,
                    depth: 0,
                    edges: vec![(piece_code(PieceKind::I), 1)],
                },
                TestLanguageNode {
                    accepting: false,
                    depth: 1,
                    edges: Vec::new(),
                },
            ],
        };
        let mut evaluator = evaluator(&universe, &index);
        let coverage = evaluator
            .evaluate(&language, &ExecutionControl::default())
            .expect("zero transition coverage");

        assert_eq!(coverage.covered_pattern_count, 0);
        assert_eq!(coverage.covered_weight, 0.0);
        assert!(!evaluator.zero_scores.is_empty());
        assert!(evaluator.known.used > 0);
    }

    #[test]
    fn zero_valued_accept_is_not_collapsed_into_rejection() {
        use PieceKind::{I, O, S, T, Z};

        let (universe, index) = two_hidden_suffix_universe();
        let target = compile_setup_search_conditions(
            &SetupSearchQuery::default()
                .with_remaining_pieces(vec![I, O, T, S])
                .with_next_cycle_remaining_pieces(vec![Z]),
        )
        .expect("terminal condition")
        .remove(0)
        .terminal_supply_target()
        .expect("terminal target");
        let language = TestLanguage::from_sequences(&[Vec::new()]);
        let mut evaluator = evaluator(&universe, &index);
        evaluator.set_terminal_supply_target(Some(target));
        let coverage = evaluator
            .evaluate(&language, &ExecutionControl::default())
            .expect("zero accept coverage");

        assert_eq!(coverage.covered_pattern_count, 0);
        assert_eq!(coverage.covered_weight, 0.0);
        assert!(!evaluator.zero_scores.is_empty());
    }

    #[test]
    fn memo_quotient_matches_raw_after_bag_boundary_and_terminal_hold_release() {
        use PieceKind::{I, J, L, O, S, T, Z};

        let queue = vec![I, O, T, S, Z, J, L, I, O];
        let universe = MaterializedPatternUniverse::from_sequences(
            PatternUniverseId::new(93),
            PatternWeightModelId::new(94),
            vec![queue.clone()],
            vec![ProbabilityValue::new(1.0).expect("weight")],
            1,
            true,
            None,
        )
        .expect("terminal hold universe");
        let index = PatternPiecePositionIndex::compile(&universe).expect("pattern index");
        let target = compile_setup_search_conditions(
            &SetupSearchQuery::default()
                .with_remaining_pieces(vec![I, O, T, S])
                .with_next_cycle_remaining_pieces(vec![Z]),
        )
        .expect("terminal condition")
        .remove(0)
        .terminal_supply_target()
        .expect("terminal target");
        let mut accepted = queue;
        accepted.push(T);
        let language = TestLanguage::from_sequences(&[accepted]);
        let mut optimized = QueueObservationPolicyEvaluator::new(
            &universe,
            &index,
            QueueObservationPolicy::VisibleSeven,
            0,
            Some(T),
            true,
            true,
            false,
            Some(target),
        )
        .expect("optimized evaluator");
        let mut raw = QueueObservationPolicyEvaluator::new(
            &universe,
            &index,
            QueueObservationPolicy::VisibleSeven,
            0,
            Some(T),
            true,
            true,
            false,
            Some(target),
        )
        .expect("raw evaluator");
        raw.raw_memo_keys = true;
        let control = ExecutionControl::default();
        let quotient = optimized
            .evaluate(&language, &control)
            .expect("quotient coverage");
        let identity = raw.evaluate(&language, &control).expect("raw coverage");

        assert_eq!(
            quotient.covered_patterns.covered_patterns(),
            identity.covered_patterns.covered_patterns()
        );
        assert_eq!(
            quotient.covered_pattern_count,
            identity.covered_pattern_count
        );
        assert_eq!(quotient.covered_weight, identity.covered_weight);
        assert_eq!(quotient.min_accepted_depth, identity.min_accepted_depth);
        assert_eq!(quotient.max_accepted_depth, identity.max_accepted_depth);
        assert!(optimized
            .memo
            .keys()
            .chain(optimized.zero_scores.iter())
            .any(|state| {
                let hold_code = ((state.0 >> 122) & 0xf) as u8;
                let consumed_bag_counts = ((state.0 >> 85) & ((1_u128 << 21) - 1)) as u32;
                hold_code == super::TERMINAL_USED_HELD_CODE && consumed_bag_counts != 0
            }));
    }
}
