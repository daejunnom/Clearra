use clearra_core_domain::{execution_cancellation::ExecutionControl, piece::piece_kind::PieceKind};
use clearra_coverage::pattern::pattern_bitset::PatternBitSet;
use clearra_rules::spawn::SpawnProfile;
use clearra_supply::{
    execution_automaton::{piece_tag as piece_code, SupplyWord},
    hold_automaton::HoldAutomatonState,
    pattern_universe::PatternPiecePositionIndex,
};

use super::{
    buildup::{pose_dependencies::PoseDependencies, BuildOrderGraph, PreparedFinesseNode},
    exact_collections::ExactHashMap,
    piece_order_language::PieceOrderLanguageCache,
    terminal_hold_projection::terminal_release_pattern_word,
    WasmExactSearchError,
};

pub(super) const HOLD_STATE_COUNT: usize = 8;

/// Current and Swap preserve the occupancy of Hold. Only the first Store
/// moves from empty to occupied and consumes one extra draw. Terminal release
/// does not have a successor decision. Thus the cursor offset follows from
/// initial/current Hold occupancy alone. A disabled Hold never changes.
pub(super) const fn supply_slots(hold_enabled: bool) -> usize {
    SupplyLayout::<HOLD_STATE_COUNT>::new(hold_enabled, 0).slots()
}

pub(super) const fn counter_stride(patterns: usize, count_paths: bool) -> usize {
    if !count_paths {
        0
    } else if patterns < PATTERNS_PER_WORD {
        patterns
    } else {
        PATTERNS_PER_WORD
    }
}

/// PC has eight live Hold codes. A consumer that retains the terminal
/// release may append one sentinel without adding a cursor dimension.
#[derive(Clone, Copy, Default)]
pub(super) struct SupplyLayout<const SLOTS: usize = HOLD_STATE_COUNT> {
    hold_enabled: bool,
    initial_hold: u8,
}

impl<const SLOTS: usize> SupplyLayout<SLOTS> {
    pub(super) const fn new(hold_enabled: bool, initial_hold: u8) -> Self {
        Self {
            hold_enabled,
            initial_hold,
        }
    }
    pub(super) const fn slots(self) -> usize {
        if self.hold_enabled {
            SLOTS
        } else {
            1
        }
    }
    pub(super) fn index(self, node: usize, held: u8) -> usize {
        if self.hold_enabled {
            debug_assert!(usize::from(held) < SLOTS);
            node * SLOTS + usize::from(held)
        } else {
            debug_assert_eq!(held, self.initial_hold);
            node
        }
    }
    pub(super) fn decode(self, index: usize) -> (usize, usize, u8) {
        if !self.hold_enabled {
            return (index, 0, self.initial_hold);
        }
        let held = (index % SLOTS) as u8;
        let extra = usize::from(self.initial_hold == 0 && held != 0);
        (index / SLOTS, extra, held)
    }
}
const PATTERNS_PER_WORD: usize = u64::BITS as usize;
const CANCELLATION_POLL_MASK: u32 = 0xff;
// The low bits identify the current word. CountAll uses the spare bit to
// certify that every active lane shares a single counter in slot zero.
const UNIFORM_COUNT: u32 = 1 << 31;
const GENERATION_MASK: u32 = !UNIFORM_COUNT;

/// A ranked frontier sees two adjacent source positions. Each word has its
/// own owner, so a slot hit requires only the absolute position and kind.
/// Code zero is reserved for the exact finite terminal-release predicate.
#[derive(Clone, Copy, Default)]
struct DrawSlot {
    position: usize,
    known: u8,
    present: u8,
    masks: [u64; 8],
}

struct DrawWords<'a> {
    index: &'a PatternPiecePositionIndex,
    word: usize,
    project: bool,
    slots: [DrawSlot; 2],
}

impl DrawWords<'_> {
    /// Store/Swap both put the current draw in Hold. Its partition is
    /// shared by every visited state at this cursor. Intersecting each
    /// piece mask with exchange below will restrict it to the active lanes.
    #[inline]
    fn present(&mut self, position: usize) -> u8 {
        let slot = &self.slots[position & 1];
        if slot.position != position || slot.known & 0xfe != 0xfe {
            for code in 1..=7 {
                self.mask(position, code);
            }
        }
        self.slots[position & 1].present
    }

    #[inline]
    fn mask(&mut self, position: usize, code: u8) -> u64 {
        let slot = &mut self.slots[position & 1];
        if slot.position != position {
            slot.position = position;
            slot.known = 0;
            slot.present = 0;
        }
        let mask = &mut slot.masks[usize::from(code)];
        if slot.known & (1 << code) == 0 {
            *mask = if code == 0 {
                terminal_release_pattern_word(
                    self.index,
                    position,
                    self.word,
                    self.index.active_word(self.word),
                    self.project,
                )
            } else {
                self.index.piece_word_with_projected_standard_bag_lookahead(
                    position,
                    code,
                    self.word,
                    self.project,
                )
            };
            slot.known |= 1 << code;
            if code != 0 && *mask != 0 {
                slot.present |= 1 << code;
            }
        }
        *mask
    }
}

#[derive(Clone, Copy)]
struct CoverageNode {
    depth: u8,
    live: bool,
    accepting: bool,
}

#[derive(Clone, Copy)]
struct CoverageEdge {
    multiplicity: u8,
    to: usize,
    piece_code: u8,
}

/// The product consumes an already exact ranked language. Physical evidence
/// and multiplicities remain owned by the graph producer; the Boolean suffix
/// adapter supplies neither. Both use the same supply/hold transition kernel.
trait CoverageLanguage {
    const DYNAMIC_SLOTS: bool;
    fn root(&self) -> usize;
    fn node_count(&self) -> usize;
    fn max_depth(&self) -> usize;
    fn node(&self, node: usize) -> Option<CoverageNode>;
    fn edge_count(&self, node: usize, count_paths: bool) -> Option<usize>;
    fn edge(
        &mut self,
        node: usize,
        edge: usize,
        count_paths: bool,
    ) -> Result<CoverageEdge, WasmExactSearchError>;
}

struct BuildGraphLanguage<'a> {
    graph: &'a BuildOrderGraph,
}

impl<'a> BuildGraphLanguage<'a> {
    fn new(graph: &'a BuildOrderGraph) -> Self {
        Self { graph }
    }
}

impl CoverageLanguage for BuildGraphLanguage<'_> {
    const DYNAMIC_SLOTS: bool = false;

    fn root(&self) -> usize {
        self.graph.root as usize
    }

    fn node_count(&self) -> usize {
        self.graph.nodes.len()
    }

    fn max_depth(&self) -> usize {
        self.graph.max_depth()
    }

    fn node(&self, node: usize) -> Option<CoverageNode> {
        self.graph.nodes.get(node).map(|node| CoverageNode {
            depth: node.depth,
            live: node.live,
            accepting: node.accepting(),
        })
    }

    fn edge_count(&self, node: usize, count_paths: bool) -> Option<usize> {
        self.graph.nodes.get(node)?;
        Some(if count_paths {
            self.graph.edges(node).len()
        } else {
            self.graph.piece_edges(node).len()
        })
    }

    fn edge(
        &mut self,
        node: usize,
        edge: usize,
        count_paths: bool,
    ) -> Result<CoverageEdge, WasmExactSearchError> {
        let edges = if count_paths {
            self.graph.edges(node)
        } else {
            self.graph.piece_edges(node)
        };
        let edge = edges.get(edge).ok_or(WasmExactSearchError::InvalidProblem(
            "wasm_coverage_product_edge_out_of_range",
        ))?;
        Ok(CoverageEdge {
            multiplicity: if count_paths {
                edge.rotation_mask.count_ones() as u8
            } else {
                1
            },
            to: edge.to as usize,
            piece_code: piece_code(edge.piece),
        })
    }
}

/// Physical poses for one candidate, already restricted by its output
/// policy. One operation has the same child and supply transitions for all
/// surviving rotations. The weight is applied to each distinct hold branch.
struct PoseLanguage<'a> {
    poses: &'a PoseDependencies,
    pieces: &'a [PieceKind],
    subsets: &'a [u16],
    ids: &'a [u32],
    remaining: u64,
}

impl CoverageLanguage for PoseLanguage<'_> {
    const DYNAMIC_SLOTS: bool = false;

    fn root(&self) -> usize {
        0
    }
    fn node_count(&self) -> usize {
        self.poses.len()
    }
    fn max_depth(&self) -> usize {
        self.pieces.len()
    }

    fn node(&self, node: usize) -> Option<CoverageNode> {
        Some(CoverageNode {
            depth: self.subsets.get(node)?.count_ones() as u8,
            live: self.poses.live(node),
            accepting: self.poses.accepting(node),
        })
    }

    fn edge_count(&self, node: usize, _: bool) -> Option<usize> {
        let bits = self.poses.live_poses(node);
        let pairs = bits | (bits >> 1);
        Some(((pairs | (pairs >> 2)) & 0x1111_1111_1111_1111).count_ones() as usize)
    }

    fn edge(
        &mut self,
        node: usize,
        index: usize,
        count_paths: bool,
    ) -> Result<CoverageEdge, WasmExactSearchError> {
        // evaluate_mode visits each node's edges sequentially from zero.
        if index == 0 {
            self.remaining = self.poses.live_poses(node);
        }
        let op = self.remaining.trailing_zeros() as usize / 4;
        let piece = *self
            .pieces
            .get(op)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_pose_dependency_edge_out_of_range",
            ))?;
        let rotations = (self.remaining >> (4 * op)) & 15;
        self.remaining &= !(15 << (4 * op));
        let child = self.subsets[node] | (1 << op);
        Ok(CoverageEdge {
            to: self.ids[child as usize] as usize,
            piece_code: piece_code(piece),
            multiplicity: if count_paths {
                rotations.count_ones() as u8
            } else {
                1
            },
        })
    }
}

/// Only nodes visited by the actual product receive a private dense slot.
/// The query-wide language arena and its edges are borrowed, never copied or
/// scanned to construct another graph. Slots are reset when the root/owner
/// changes and their allocation is reused across candidates.
#[derive(Default)]
struct LanguageNodeSlots {
    ids: Vec<u32>,
    slots: ExactHashMap<u32, usize>,
}

impl LanguageNodeSlots {
    fn reset(&mut self, root: u32) -> Result<(), WasmExactSearchError> {
        self.ids.clear();
        self.slots.clear();
        self.insert(root).map(|_| ())
    }

    fn insert(&mut self, id: u32) -> Result<usize, WasmExactSearchError> {
        if let Some(&slot) = self.slots.get(&id) {
            return Ok(slot);
        }
        let error = || {
            WasmExactSearchError::InvalidProblem("wasm_coverage_language_index_storage_unavailable")
        };
        self.ids.try_reserve(1).map_err(|_| error())?;
        self.slots.try_reserve(1).map_err(|_| error())?;
        let slot = self.ids.len();
        self.ids.push(id);
        self.slots.insert(id, slot);
        Ok(slot)
    }

    fn retained_bytes(&self) -> usize {
        // Hash-table load-factor/control storage is conservatively bounded by
        // the next bucket power of two; this is not an allocator RSS claim.
        let capacity = self.slots.capacity();
        let buckets = if capacity == 0 {
            0
        } else {
            capacity
                .checked_add(1)
                .and_then(usize::checked_next_power_of_two)
                .unwrap_or(usize::MAX)
        };
        self.ids
            .capacity()
            .saturating_mul(core::mem::size_of::<u32>())
            .saturating_add(buckets.saturating_mul(core::mem::size_of::<(u32, usize)>() + 1))
            .saturating_add(usize::from(capacity != 0) * 16)
    }
}

struct RootedPieceLanguage<'a> {
    cache: &'a PieceOrderLanguageCache,
    slots: &'a mut LanguageNodeSlots,
    root_depth: u8,
    // Most active prefixes recur across many 64-queue words. Cache the
    // checked local destination for the first few edges of early slots.
    // Zero is unpopulated. Overflow/beyond-cache edges use the exact map.
    // This bounded scratch belongs to one root, never to an arena epoch.
    hot_edges: [[u32; 4]; 128],
}

impl CoverageLanguage for RootedPieceLanguage<'_> {
    const DYNAMIC_SLOTS: bool = true;

    fn root(&self) -> usize {
        0
    }

    fn node_count(&self) -> usize {
        self.slots.ids.len()
    }

    fn max_depth(&self) -> usize {
        usize::from(self.root_depth)
    }

    fn node(&self, slot: usize) -> Option<CoverageNode> {
        let node = self.cache.node(*self.slots.ids.get(slot)?)?;
        if node.accepting && node.remaining_depth != 0 {
            return None;
        }
        Some(CoverageNode {
            depth: self.root_depth.checked_sub(node.remaining_depth)?,
            live: true,
            accepting: node.accepting,
        })
    }

    fn edge_count(&self, slot: usize, count_paths: bool) -> Option<usize> {
        if count_paths {
            return None;
        }
        self.cache.node_edge_count(*self.slots.ids.get(slot)?)
    }

    fn edge(
        &mut self,
        slot: usize,
        index: usize,
        count_paths: bool,
    ) -> Result<CoverageEdge, WasmExactSearchError> {
        let invalid =
            || WasmExactSearchError::InvalidProblem("wasm_coverage_language_not_fixed_horizon");
        if count_paths {
            return Err(invalid());
        }
        let cached = self
            .hot_edges
            .get_mut(slot)
            .and_then(|row| row.get_mut(index));
        if let Some(&packed) = cached.as_deref().filter(|&&packed| packed != 0) {
            return Ok(CoverageEdge {
                multiplicity: 1,
                to: (packed >> 3) as usize,
                piece_code: (packed & 7) as u8,
            });
        }
        let source = *self.slots.ids.get(slot).ok_or_else(invalid)?;
        let parent = self.cache.node(source).ok_or_else(invalid)?;
        let edge = self.cache.edge_at(source, index).ok_or_else(invalid)?;
        let child = self.cache.node(edge.child()).ok_or_else(invalid)?;
        if child.remaining_depth.checked_add(1) != Some(parent.remaining_depth)
            || (child.accepting && child.remaining_depth != 0)
        {
            return Err(invalid());
        }
        let to = self.slots.insert(edge.child())?;
        if let Some(entry) = cached {
            if to <= (u32::MAX >> 3) as usize {
                *entry = ((to as u32) << 3) | u32::from(edge.piece_code());
            }
        }
        Ok(CoverageEdge {
            multiplicity: 1,
            to,
            piece_code: edge.piece_code(),
        })
    }
}

#[derive(Clone, Copy)]
struct FinesseCoverageGuard<'a> {
    nodes: &'a [PreparedFinesseNode],
    spawn_profile: SpawnProfile,
}

impl FinesseCoverageGuard<'_> {
    fn current_piece_can_spawn(self, node_index: usize, piece_code: u8) -> bool {
        let Some(piece) = piece_from_code(piece_code) else {
            return false;
        };
        self.nodes
            .get(node_index)
            .and_then(|node| node.source_board)
            .is_none_or(|board| board.piece_can_spawn(piece, self.spawn_profile))
    }
}

pub(super) struct CoverageProductResult {
    pub coverage_bits: PatternBitSet,
    pub path_count: u128,
    pub count_complete: bool,
    pub processed_words: usize,
    pub active_states: usize,
    pub edge_checks: usize,
}

/// Reusable scratch for the exact BuildOrder graph x HoldAutomaton x pattern
/// product. One machine word represents 64 concrete queue patterns. Generation
/// tags avoid clearing the full state table for every word and candidate.
#[derive(Default)]
pub(super) struct CoverageProductEvaluator {
    product_masks: Vec<u64>,
    product_stamps: Vec<u32>,
    product_generation: u32,
    depth_queues: Vec<Vec<usize>>,
    coverage_words: Vec<u64>,
    // Uniform states initialize only slot zero, even when lane zero is absent.
    // Mixed states initialize every active lane. All other slots may be stale.
    path_counts: Vec<u128>,
    count_stride: usize,
    supply: SupplyLayout,
    cancellation_poll_counter: u32,
    language_slots: LanguageNodeSlots,
}

impl CoverageProductEvaluator {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn evaluate_poses(
        &mut self,
        poses: &PoseDependencies,
        pieces: &[PieceKind],
        subsets: &[u16],
        ids: &[u32],
        index: &PatternPiecePositionIndex,
        problem: &clearra_problem::SearchProblem,
        finesse: Option<&[PreparedFinesseNode]>,
        control: &ExecutionControl,
    ) -> Result<CoverageProductResult, WasmExactSearchError> {
        let supply = problem.supply();
        self.evaluate_mode(
            &mut PoseLanguage {
                poses,
                pieces,
                subsets,
                ids,
                remaining: 0,
            },
            index,
            problem.initial_hold(),
            supply.hold_enabled(),
            supply.projects_unplaced_lookahead(),
            supply.projects_standard_bag_lookahead(),
            problem.count_policy() == clearra_pc_graph::request::PcCountPolicy::CountAll,
            false,
            finesse.map(|nodes| FinesseCoverageGuard {
                nodes,
                spawn_profile: problem.spawn_profile(),
            }),
            control,
        )
    }

    // Evaluation borrows independent compiled surfaces rather than allocating a facade.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        &mut self,
        graph: &BuildOrderGraph,
        pattern_index: &PatternPiecePositionIndex,
        initial_hold: HoldAutomatonState,
        hold_enabled: bool,
        projects_unplaced_lookahead: bool,
        projects_standard_bag_lookahead: bool,
        count_paths: bool,
        stop_after_first_pattern: bool,
        control: &ExecutionControl,
    ) -> Result<CoverageProductResult, WasmExactSearchError> {
        self.evaluate_mode(
            &mut BuildGraphLanguage::new(graph),
            pattern_index,
            initial_hold,
            hold_enabled,
            projects_unplaced_lookahead,
            projects_standard_bag_lookahead,
            count_paths,
            stop_after_first_pattern,
            None,
            control,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_with_finesse(
        &mut self,
        graph: &BuildOrderGraph,
        pattern_index: &PatternPiecePositionIndex,
        initial_hold: HoldAutomatonState,
        hold_enabled: bool,
        projects_unplaced_lookahead: bool,
        projects_standard_bag_lookahead: bool,
        count_paths: bool,
        stop_after_first_pattern: bool,
        finesse_nodes: &[PreparedFinesseNode],
        spawn_profile: SpawnProfile,
        control: &ExecutionControl,
    ) -> Result<CoverageProductResult, WasmExactSearchError> {
        self.evaluate_mode(
            &mut BuildGraphLanguage::new(graph),
            pattern_index,
            initial_hold,
            hold_enabled,
            projects_unplaced_lookahead,
            projects_standard_bag_lookahead,
            count_paths,
            stop_after_first_pattern,
            Some(FinesseCoverageGuard {
                nodes: finesse_nodes,
                spawn_profile,
            }),
            control,
        )
    }

    /// Consume an exact fixed-horizon kind language for Boolean queue
    /// existence. No physical BuildUp graph or movement search is generated.
    /// This projection does not authorize CountAll, finesse, or hidden-state
    /// action choices; those consumers keep their richer existing contracts.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn evaluate_language(
        &mut self,
        cache: &PieceOrderLanguageCache,
        root: u32,
        pattern_index: &PatternPiecePositionIndex,
        initial_hold: HoldAutomatonState,
        hold_enabled: bool,
        projects_unplaced_lookahead: bool,
        projects_standard_bag_lookahead: bool,
        control: &ExecutionControl,
    ) -> Result<CoverageProductResult, WasmExactSearchError> {
        let root_depth = cache
            .node(root)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_coverage_language_root_invalid",
            ))?
            .remaining_depth;
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let mut slots = core::mem::take(&mut self.language_slots);
        let result = slots.reset(root).and_then(|()| {
            self.evaluate_mode(
                &mut RootedPieceLanguage {
                    cache,
                    slots: &mut slots,
                    root_depth,
                    hot_edges: [[0; 4]; 128],
                },
                pattern_index,
                initial_hold,
                hold_enabled,
                projects_unplaced_lookahead,
                projects_standard_bag_lookahead,
                false,
                false,
                None,
                control,
            )
        });
        self.language_slots = slots;
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_mode<G: CoverageLanguage>(
        &mut self,
        graph: &mut G,
        pattern_index: &PatternPiecePositionIndex,
        initial_hold: HoldAutomatonState,
        hold_enabled: bool,
        projects_unplaced_lookahead: bool,
        projects_standard_bag_lookahead: bool,
        count_paths: bool,
        stop_after_first_pattern: bool,
        finesse_guard: Option<FinesseCoverageGuard<'_>>,
        control: &ExecutionControl,
    ) -> Result<CoverageProductResult, WasmExactSearchError> {
        if graph.node_count() == 0 || graph.root() >= graph.node_count() {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_build_order_language_invalid",
            ));
        }
        if finesse_guard.is_some_and(|guard| guard.nodes.len() != graph.node_count()) {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_finesse_coverage_node_count_mismatch",
            ));
        }
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let initial_hold_code = match (initial_hold.hold_empty(), initial_hold.hold_piece()) {
            (true, None) => 0,
            (false, Some(piece)) => piece_code(piece),
            _ => {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_initial_hold_state_invalid",
                ));
            }
        };
        self.supply = SupplyLayout::new(hold_enabled, initial_hold_code);
        let state_capacity = graph.node_count().checked_mul(self.supply.slots()).ok_or(
            WasmExactSearchError::InvalidProblem("wasm_coverage_product_state_overflow"),
        )?;
        // Local ordinals are packed densely. Across words the largest
        // possible active bit is min(local count, 64) - 1.
        self.count_stride = counter_stride(pattern_index.local_pattern_count(), count_paths);
        self.ensure_capacity(state_capacity, graph.max_depth(), count_paths)?;
        self.coverage_words.clear();
        self.coverage_words
            .try_reserve(pattern_index.word_count())
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem("wasm_coverage_word_storage_unavailable")
            })?;
        self.cancellation_poll_counter = 0;
        let mut total_path_count = 0_u128;
        let mut count_complete = true;
        let mut active_states = 0usize;
        let mut edge_checks = 0usize;

        for word_index in 0..pattern_index.word_count() {
            self.poll_cancellation(control)?;
            for queue in &mut self.depth_queues {
                queue.clear();
            }
            self.begin_generation();
            let root_bits = pattern_index.active_word(word_index);
            if root_bits == 0 {
                self.coverage_words.push(0);
                continue;
            }
            self.activate_root(
                graph.root(),
                initial_hold_code,
                root_bits,
                graph,
                count_paths,
            )?;

            let mut draws = DrawWords {
                index: pattern_index,
                word: word_index,
                project: projects_standard_bag_lookahead,
                slots: [DrawSlot::default(); 2],
            };
            let mut covered_word = 0_u64;
            for depth in 0..self.depth_queues.len() {
                let mut cursor = 0;
                while cursor < self.depth_queues[depth].len() {
                    self.poll_cancellation(control)?;
                    let state_index = self.depth_queues[depth][cursor];
                    cursor += 1;
                    let active = self.product_masks[state_index];
                    active_states = active_states.saturating_add(1);
                    let (node_index, extra_draw, hold_code) = self.supply.decode(state_index);
                    let node =
                        graph
                            .node(node_index)
                            .ok_or(WasmExactSearchError::InvalidProblem(
                                "wasm_coverage_product_node_out_of_range",
                            ))?;
                    if node.accepting {
                        covered_word |= active;
                        if count_paths {
                            self.add_accepting_paths(
                                state_index,
                                active,
                                &mut total_path_count,
                                &mut count_complete,
                            );
                        }
                        continue;
                    }
                    if !node.live {
                        continue;
                    }
                    let queue_position = initial_hold
                        .cursor()
                        .checked_add(u16::from(node.depth))
                        .and_then(|position| position.checked_add(extra_draw as u16))
                        .map(usize::from)
                        .ok_or(WasmExactSearchError::InvalidProblem(
                            "wasm_coverage_queue_position_overflow",
                        ))?;

                    let edge_count = graph.edge_count(node_index, count_paths).ok_or(
                        WasmExactSearchError::InvalidProblem(
                            "wasm_coverage_product_node_out_of_range",
                        ),
                    )?;
                    let mut spawnable = None;
                    for edge_index in 0..edge_count {
                        let edge = graph.edge(node_index, edge_index, count_paths)?;
                        let child =
                            graph
                                .node(edge.to)
                                .ok_or(WasmExactSearchError::InvalidProblem(
                                    "wasm_coverage_product_node_out_of_range",
                                ))?;
                        if !child.live {
                            continue;
                        }
                        edge_checks = edge_checks.saturating_add(1);
                        let desired_piece = edge.piece_code;
                        if projects_unplaced_lookahead
                            && hold_enabled
                            && hold_code == desired_piece
                            && child.accepting
                        {
                            // Releasing the held piece is terminal only when
                            // there is no current piece to spawn. A six-piece
                            // standard-bag prefix has an inferred seventh
                            // piece at this position, so it must take the
                            // normal Hold swap path (and its spawn guard)
                            // instead of bypassing that current piece.
                            let terminal_patterns = active & draws.mask(queue_position, 0);
                            self.activate_transition(
                                edge.to,
                                child.depth,
                                hold_code,
                                terminal_patterns,
                                state_index,
                                graph,
                                count_paths,
                                edge.multiplicity,
                                &mut count_complete,
                            )?;
                        }
                        let supply = SupplyWord::matching(
                            active,
                            desired_piece,
                            hold_code,
                            hold_enabled,
                            draws.mask(queue_position, desired_piece),
                            || draws.mask(queue_position + 1, desired_piece),
                        );
                        self.activate_transition(
                            edge.to,
                            child.depth,
                            hold_code,
                            supply.current,
                            state_index,
                            graph,
                            count_paths,
                            edge.multiplicity,
                            &mut count_complete,
                        )?;
                        if supply.exchange == 0 {
                            continue;
                        }
                        let eligible = *spawnable.get_or_insert_with(|| {
                            if finesse_guard.is_none() {
                                return draws.present(queue_position);
                            }
                            let mut choices = 0_u8;
                            for code in 1..=7 {
                                if active & draws.mask(queue_position, code) != 0
                                    && finesse_guard.is_none_or(|guard| {
                                        guard.current_piece_can_spawn(node_index, code)
                                    })
                                {
                                    choices |= 1 << code;
                                }
                            }
                            choices
                        });
                        for (code, patterns) in
                            supply.exchanges(eligible, hold_code, count_paths, |code| {
                                draws.mask(queue_position, code)
                            })
                        {
                            self.activate_transition(
                                edge.to,
                                child.depth,
                                code,
                                patterns,
                                state_index,
                                graph,
                                count_paths,
                                edge.multiplicity,
                                &mut count_complete,
                            )?;
                        }
                    }
                }
            }
            self.coverage_words.push(covered_word);
            if stop_after_first_pattern && covered_word != 0 {
                self.coverage_words.resize(pattern_index.word_count(), 0);
                break;
            }
        }

        let coverage_bits = pattern_index
            .expand_coverage_words(&self.coverage_words)
            .map_err(|_| WasmExactSearchError::InvalidProblem("wasm_coverage_expansion_failed"))?;
        Ok(CoverageProductResult {
            coverage_bits,
            path_count: total_path_count,
            count_complete,
            processed_words: pattern_index.word_count(),
            active_states,
            edge_checks,
        })
    }

    pub fn retained_bytes(&self) -> usize {
        let bytes = self.product_masks.capacity() * core::mem::size_of::<u64>()
            + self.product_stamps.capacity() * core::mem::size_of::<u32>()
            + self
                .depth_queues
                .iter()
                .map(|queue| queue.capacity() * core::mem::size_of::<usize>())
                .sum::<usize>()
            + self.coverage_words.capacity() * core::mem::size_of::<u64>()
            + self.path_counts.capacity() * core::mem::size_of::<u128>()
            + self.depth_queues.capacity() * core::mem::size_of::<Vec<usize>>();
        bytes.saturating_add(self.language_slots.retained_bytes())
    }

    /// Allocation-time upper bound for extended request admission. In
    /// particular CountAll owns up to 64 counters per graph/hold state. Counting
    /// only the final coverage words would miss this private worker surface.
    pub(super) fn checked_evaluation_future_bytes(
        &self,
        graph: &BuildOrderGraph,
        local_patterns: usize,
        global_patterns: usize,
        hold_enabled: bool,
        count_paths: bool,
    ) -> Option<u128> {
        let local_words = local_patterns.div_ceil(PATTERNS_PER_WORD);
        let states = graph.nodes.len().checked_mul(supply_slots(hold_enabled))?;
        let depths = graph.max_depth().checked_add(1)?;
        let mut bytes = 0_u128;
        // A grow may coexist with the old allocation during relocation. The
        // old owner is already charged, so reserve the whole new buffer here.
        for (needed, capacity, item) in [
            (
                states,
                self.product_masks.capacity(),
                core::mem::size_of::<u64>(),
            ),
            (
                states,
                self.product_stamps.capacity(),
                core::mem::size_of::<u32>(),
            ),
            (
                depths,
                self.depth_queues.capacity(),
                2 * core::mem::size_of::<Vec<usize>>(),
            ),
            (
                local_words,
                self.coverage_words.capacity(),
                2 * core::mem::size_of::<u64>(),
            ),
        ] {
            if needed > capacity {
                bytes = bytes.checked_add((needed as u128).checked_mul(item as u128)?)?;
            }
        }
        // Generation tags activate each state once. Queue capacities grow
        // geometrically and tiny per-depth queues have a minimum capacity.
        bytes = bytes.checked_add(
            (states as u128)
                .checked_add((depths as u128).checked_mul(4)?)?
                .checked_mul(2 * core::mem::size_of::<usize>() as u128)?,
        )?;
        if count_paths {
            let counters = states.checked_mul(counter_stride(local_patterns, count_paths))?;
            if counters > self.path_counts.capacity() {
                bytes = bytes.checked_add(
                    (counters as u128).checked_mul(core::mem::size_of::<u128>() as u128)?,
                )?;
            }
        }
        // expand_coverage_words constructs global IDs, then a sparse or dense
        // bitset while those IDs can still be alive.
        bytes
            .checked_add(
                (local_patterns as u128).checked_mul(2 * core::mem::size_of::<u32>() as u128)?,
            )?
            .checked_add(
                (global_patterns.div_ceil(PATTERNS_PER_WORD) as u128)
                    .checked_mul(2 * core::mem::size_of::<u64>() as u128)?,
            )
    }

    pub fn local_coverage_words(&self) -> &[u64] {
        &self.coverage_words
    }

    fn ensure_capacity(
        &mut self,
        state_capacity: usize,
        max_depth: usize,
        count_paths: bool,
    ) -> Result<(), WasmExactSearchError> {
        if self.product_masks.len() < state_capacity {
            self.product_masks
                .try_reserve_exact(state_capacity - self.product_masks.len())
                .map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_coverage_product_storage_unavailable",
                    )
                })?;
            self.product_masks.resize(state_capacity, 0);
        }
        if self.product_stamps.len() < state_capacity {
            self.product_stamps
                .try_reserve_exact(state_capacity - self.product_stamps.len())
                .map_err(|_| {
                    WasmExactSearchError::InvalidProblem(
                        "wasm_coverage_product_storage_unavailable",
                    )
                })?;
            self.product_stamps.resize(state_capacity, 0);
        }
        if self.depth_queues.len() <= max_depth {
            self.depth_queues.resize_with(max_depth + 1, Vec::new);
        }
        if count_paths {
            let count_capacity = state_capacity.checked_mul(self.count_stride).ok_or(
                WasmExactSearchError::InvalidProblem("wasm_path_count_storage_overflow"),
            )?;
            if self.path_counts.len() < count_capacity {
                self.path_counts
                    .try_reserve_exact(count_capacity - self.path_counts.len())
                    .map_err(|_| {
                        WasmExactSearchError::InvalidProblem("wasm_path_count_storage_unavailable")
                    })?;
                self.path_counts.resize(count_capacity, 0);
            }
        }
        Ok(())
    }

    fn begin_generation(&mut self) {
        if self.product_generation == GENERATION_MASK {
            self.product_stamps.fill(0);
            self.product_generation = 1;
        } else {
            self.product_generation += 1;
        }
    }

    fn activate_root<G: CoverageLanguage>(
        &mut self,
        node_index: usize,
        hold_code: u8,
        bits: u64,
        graph: &G,
        count_paths: bool,
    ) -> Result<(), WasmExactSearchError> {
        let root = graph
            .node(node_index)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_coverage_product_node_out_of_range",
            ))?;
        let (state_index, _) = self.activate_state(node_index, root.depth, hold_code, bits)?;
        if count_paths {
            self.product_stamps[state_index] |= UNIFORM_COUNT;
            self.path_counts[state_index * self.count_stride] = 1;
        }
        Ok(())
    }

    fn add_accepting_paths(
        &self,
        state: usize,
        active: u64,
        total: &mut u128,
        complete: &mut bool,
    ) {
        let base = state * self.count_stride;
        if self.product_stamps[state] & UNIFORM_COUNT != 0 {
            let count = scale_paths(self.path_counts[base], active.count_ones() as u8, complete);
            *total = add_paths(*total, count, complete);
        } else {
            for bit in set_bits(active) {
                *total = add_paths(*total, self.path_counts[base + bit], complete);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn activate_transition<G: CoverageLanguage>(
        &mut self,
        node_index: usize,
        depth: u8,
        hold_code: u8,
        bits: u64,
        source_state_index: usize,
        graph: &G,
        count_paths: bool,
        multiplicity: u8,
        count_complete: &mut bool,
    ) -> Result<(), WasmExactSearchError> {
        if bits == 0 {
            return Ok(());
        }
        if G::DYNAMIC_SLOTS {
            self.ensure_node_capacity(node_index, graph.max_depth(), count_paths)?;
        }
        let (state_index, previous) = self.activate_state(node_index, depth, hold_code, bits)?;
        if !count_paths {
            return Ok(());
        }
        let destination_base = state_index * self.count_stride;
        let source_base = source_state_index * self.count_stride;
        let destination_uniform = self.product_stamps[state_index] & UNIFORM_COUNT != 0;
        let uniform_contribution = if self.product_stamps[source_state_index] & UNIFORM_COUNT != 0 {
            let value = scale_paths(self.path_counts[source_base], multiplicity, count_complete);
            if previous == 0 {
                self.product_stamps[state_index] |= UNIFORM_COUNT;
                self.path_counts[destination_base] = value;
                return Ok(());
            }
            if destination_uniform {
                let old = self.path_counts[destination_base];
                if previous == bits {
                    self.path_counts[destination_base] = add_paths(old, value, count_complete);
                    return Ok(());
                }
                if previous & bits == 0 && old == value {
                    return Ok(());
                }
            }
            Some(value)
        } else {
            None
        };

        // Materialize the old mask before a new lane zero can overwrite the
        // broadcast value. Partial overlaps can give three different counts.
        if destination_uniform {
            let old = self.path_counts[destination_base];
            for bit in set_bits(previous) {
                self.path_counts[destination_base + bit] = old;
            }
            self.product_stamps[state_index] = self.product_generation;
        }
        for bit in set_bits(bits) {
            let contribution = uniform_contribution.unwrap_or_else(|| {
                scale_paths(
                    self.path_counts[source_base + bit],
                    multiplicity,
                    count_complete,
                )
            });
            // Current and Swap can reach the same state on the same lane.
            // Only such overlaps need to read and accumulate an earlier count.
            self.path_counts[destination_base + bit] = if previous & (1_u64 << bit) == 0 {
                contribution
            } else {
                add_paths(
                    self.path_counts[destination_base + bit],
                    contribution,
                    count_complete,
                )
            };
        }
        Ok(())
    }

    fn activate_state(
        &mut self,
        node_index: usize,
        depth: u8,
        hold_code: u8,
        bits: u64,
    ) -> Result<(usize, u64), WasmExactSearchError> {
        debug_assert_ne!(bits, 0);
        if usize::from(hold_code) >= HOLD_STATE_COUNT {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_coverage_product_state_invalid",
            ));
        }
        let state_index = self.supply.index(node_index, hold_code);
        let previous =
            if self.product_stamps[state_index] & GENERATION_MASK != self.product_generation {
                self.product_stamps[state_index] = self.product_generation;
                self.depth_queues[usize::from(depth)].push(state_index);
                0
            } else {
                self.product_masks[state_index]
            };
        self.product_masks[state_index] = previous | bits;
        Ok((state_index, previous))
    }

    /// Rooted language slots appear lazily as the product visits edges. Grow
    /// dense scratch geometrically, without allocating for unrelated arena
    /// nodes or repeating a one-slot relocation for every new suffix.
    fn ensure_node_capacity(
        &mut self,
        node: usize,
        max_depth: usize,
        count_paths: bool,
    ) -> Result<(), WasmExactSearchError> {
        let required = node
            .checked_add(1)
            .and_then(|nodes| nodes.checked_mul(self.supply.slots()))
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_coverage_product_state_overflow",
            ))?;
        if required > self.product_masks.len() || required > self.product_stamps.len() {
            let capacity = required.max(self.product_masks.len().saturating_mul(2));
            self.ensure_capacity(capacity, max_depth, count_paths)?;
        }
        Ok(())
    }

    fn poll_cancellation(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        self.cancellation_poll_counter = self.cancellation_poll_counter.wrapping_add(1);
        if self.cancellation_poll_counter & CANCELLATION_POLL_MASK == 0 && control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        Ok(())
    }
}

#[inline]
fn scale_paths(value: u128, factor: u8, complete: &mut bool) -> u128 {
    if factor == 1 {
        return value;
    }
    value.checked_mul(u128::from(factor)).unwrap_or_else(|| {
        *complete = false;
        u128::MAX
    })
}

#[inline]
fn add_paths(left: u128, right: u128, complete: &mut bool) -> u128 {
    left.checked_add(right).unwrap_or_else(|| {
        *complete = false;
        u128::MAX
    })
}

fn set_bits(mut bits: u64) -> impl Iterator<Item = usize> {
    core::iter::from_fn(move || {
        if bits == 0 {
            return None;
        }
        let bit = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        Some(bit)
    })
}

const fn piece_from_code(code: u8) -> Option<PieceKind> {
    match code {
        1 => Some(PieceKind::I),
        2 => Some(PieceKind::O),
        3 => Some(PieceKind::T),
        4 => Some(PieceKind::S),
        5 => Some(PieceKind::Z),
        6 => Some(PieceKind::J),
        7 => Some(PieceKind::L),
        _ => None,
    }
}

#[cfg(test)]
#[path = "coverage_product_semiring_contract_tests.rs"]
mod semiring_contract_tests;

#[cfg(test)]
#[path = "coverage_product_language_tests.rs"]
mod language_tests;

#[cfg(test)]
mod resource_tests {
    use super::super::buildup::BuildOrderNodeSpec;
    use super::*;
    use crate::resource::ExecutionMemoryBound;
    use clearra_core_domain::piece::rotation::RotationState;

    fn graph() -> BuildOrderGraph {
        BuildOrderGraph::from_topological_parts(
            vec![
                BuildOrderNodeSpec {
                    edge_start: 0,
                    edge_count: 1,
                    depth: 0,
                    accepting: false,
                },
                BuildOrderNodeSpec {
                    edge_start: 1,
                    edge_count: 0,
                    depth: 1,
                    accepting: true,
                },
            ],
            vec![BuildOrderGraph::edge(
                1,
                0,
                PieceKind::I,
                RotationState::Zero,
                0,
                0,
                0,
            )],
            0,
            0,
            true,
        )
        .unwrap()
    }

    #[test]
    fn count_all_initializes_new_lanes_and_accumulates_only_overlaps() {
        let graph = graph();
        let language = BuildGraphLanguage::new(&graph);
        let mut evaluator = CoverageProductEvaluator {
            count_stride: 64,
            ..Default::default()
        };
        evaluator.ensure_capacity(2, 1, true).unwrap();
        evaluator.path_counts.fill(u128::MAX);
        evaluator.begin_generation();
        let high = 1_u64 << 63;
        evaluator
            .activate_root(0, 0, high | 7, &language, true)
            .unwrap();
        let mut complete = true;
        for (bits, weight) in [(high | 1, 3), (2, 5), (high | 4, 2)] {
            evaluator
                .activate_transition(1, 1, 0, bits, 0, &language, true, weight, &mut complete)
                .unwrap();
        }
        assert!(complete);
        assert_eq!(evaluator.depth_queues[1], [1]);
        assert_eq!(&evaluator.path_counts[64..68], &[3, 5, 2, u128::MAX]);
        assert_eq!(evaluator.path_counts[127], 5);

        // A partial final word starts with no valid counts from the previous word.
        for queue in &mut evaluator.depth_queues {
            queue.clear();
        }
        evaluator.begin_generation();
        evaluator.activate_root(0, 0, 1, &language, true).unwrap();
        evaluator
            .activate_transition(1, 1, 0, 1, 0, &language, true, 1, &mut complete)
            .unwrap();
        assert!(complete);
        assert_eq!(evaluator.product_masks[1], 1);
        assert_eq!(evaluator.path_counts[64], 1);
    }

    #[test]
    fn count_all_reports_both_first_product_and_overlapping_sum_overflows() {
        let graph = graph();
        let language = BuildGraphLanguage::new(&graph);
        let mut evaluator = CoverageProductEvaluator {
            count_stride: 2,
            ..Default::default()
        };
        evaluator.ensure_capacity(2, 1, true).unwrap();
        evaluator.begin_generation();
        evaluator.activate_root(0, 0, 3, &language, true).unwrap();
        evaluator.path_counts[..2].fill(u128::MAX);
        let mut complete = true;
        evaluator
            .activate_transition(1, 1, 0, 1, 0, &language, true, 1, &mut complete)
            .unwrap();
        assert!(complete);
        evaluator
            .activate_transition(1, 1, 0, 1, 0, &language, true, 1, &mut complete)
            .unwrap();
        assert!(!complete);
        let mut complete = true;
        evaluator
            .activate_transition(1, 1, 0, 2, 0, &language, true, 2, &mut complete)
            .unwrap();
        assert!(!complete);
        // Both saturated values are equal, so the destination still broadcasts
        // slot zero. The product overflow must be reported before coalescing.
        assert_eq!(evaluator.product_masks[1], 3);
        assert_ne!(evaluator.product_stamps[1] & UNIFORM_COUNT, 0);
        assert_eq!(evaluator.path_counts[2], u128::MAX);
    }

    #[test]
    fn count_all_broadcast_and_mixed_frontiers_match_independent_lanes() {
        let graph = graph();
        let language = BuildGraphLanguage::new(&graph);
        let mut evaluator = CoverageProductEvaluator {
            count_stride: 64,
            ..Default::default()
        };
        // Exercise the transition kernel directly. Slots 1 and 2 belong to
        // depth one, slots 3 and 4 to depth two, and slot 5 to depth three.
        evaluator.ensure_capacity(6, 3, true).unwrap();
        let high = 1_u64 << 63;
        let root = high | 15;
        for seed in [1, u128::MAX / 10, u128::MAX] {
            for queue in &mut evaluator.depth_queues {
                queue.clear();
            }
            evaluator.begin_generation();
            evaluator.path_counts.fill(0xfeed);
            evaluator
                .activate_root(0, 0, root, &language, true)
                .unwrap();
            evaluator.path_counts[0] = seed;
            let mut reference = [[0_u128; 64]; 6];
            for lane in set_bits(root) {
                reference[0][lane] = seed;
            }
            let mut complete = true;
            let mut exact = true;
            for (from, to, depth, bits, weight) in [
                (0, 1, 1, high | 2, 2),
                (0, 1, 1, high | 2, 1), // identical, still uniform
                (0, 1, 1, 12, 3),       // disjoint and equal
                (0, 2, 1, high | 6, 1),
                (0, 2, 1, 5, 2), // old mask excludes lane zero
                (1, 3, 2, high | 14, 1),
                (2, 3, 2, high | 7, 2), // mixed into uniform
                (2, 4, 2, high | 7, 1), // mixed into empty
                (1, 4, 2, 10, 3),       // uniform into mixed
                (3, 5, 3, high | 13, 4),
                (4, 5, 3, 15, 1),
            ] {
                evaluator
                    .activate_transition(
                        to,
                        depth,
                        0,
                        bits,
                        from,
                        &language,
                        true,
                        weight,
                        &mut complete,
                    )
                    .unwrap();
                for lane in set_bits(bits) {
                    let value = reference[from][lane]
                        .checked_mul(u128::from(weight))
                        .and_then(|v| reference[to][lane].checked_add(v));
                    exact &= value.is_some();
                    reference[to][lane] = value.unwrap_or(u128::MAX);
                }
                assert_eq!(complete, exact);
                let uniform = evaluator.product_stamps[to] & UNIFORM_COUNT != 0;
                if to == 1 {
                    assert!(uniform);
                }
                let mask = evaluator.product_masks[to];
                for (lane, &expected) in reference[to].iter().enumerate() {
                    assert_eq!(mask & (1 << lane) != 0, expected != 0);
                    if expected != 0 {
                        let slot = to * 64 + if uniform { 0 } else { lane };
                        assert_eq!(evaluator.path_counts[slot], expected);
                    }
                }
                // Check terminal reduction independently of earlier overflow.
                let mut total = 7;
                let mut sum_complete = true;
                evaluator.add_accepting_paths(to, mask, &mut total, &mut sum_complete);
                let sum = reference[to]
                    .iter()
                    .copied()
                    .try_fold(7_u128, u128::checked_add);
                assert_eq!(
                    (total, sum_complete),
                    (sum.unwrap_or(u128::MAX), sum.is_some())
                );
            }
            assert_eq!(evaluator.depth_queues[1], [1, 2]);
            assert_eq!(evaluator.depth_queues[2], [3, 4]);
            assert_eq!(evaluator.depth_queues[3], [5]);
        }
    }

    #[test]
    fn uniform_stamps_do_not_survive_generation_wrap_or_boolean_reuse() {
        let graph = graph();
        let language = BuildGraphLanguage::new(&graph);
        let mut evaluator = CoverageProductEvaluator {
            count_stride: 3,
            ..Default::default()
        };
        evaluator.ensure_capacity(2, 1, true).unwrap();
        evaluator.begin_generation();
        evaluator.activate_root(0, 0, 6, &language, true).unwrap();
        evaluator.product_generation = GENERATION_MASK - 1;
        evaluator.begin_generation();
        evaluator.activate_root(1, 0, 4, &language, true).unwrap();
        assert_eq!(evaluator.product_stamps[1], u32::MAX);
        for queue in &mut evaluator.depth_queues {
            queue.clear();
        }
        evaluator.begin_generation();
        assert_eq!(evaluator.product_generation, 1);
        assert_eq!(evaluator.product_stamps, [0, 0]);
        evaluator.count_stride = 0;
        evaluator.activate_root(0, 0, 1, &language, false).unwrap();
        assert_eq!(evaluator.product_stamps[0], 1);
        assert_eq!(evaluator.product_masks[0], 1);
        assert_eq!(evaluator.depth_queues[0], [0]);
    }

    #[test]
    fn extended_coverage_preflight_includes_all_countall_counters_before_growth() {
        let evaluator = CoverageProductEvaluator::default();
        let graph = graph();
        for hold in [false, true] {
            for local in [1, 2, 63, 64, 65, 129] {
                let boolean = evaluator
                    .checked_evaluation_future_bytes(&graph, local, 129, hold, false)
                    .unwrap();
                let countall = evaluator
                    .checked_evaluation_future_bytes(&graph, local, 129, hold, true)
                    .unwrap();
                assert_eq!(
                    countall - boolean,
                    (graph.nodes.len()
                        * if hold { 8 } else { 1 }
                        * local.min(64)
                        * core::mem::size_of::<u128>()) as u128
                );
            }
        }
        assert_eq!(evaluator.retained_bytes(), 0);
    }

    #[test]
    fn extended_coverage_preflight_refuses_before_private_storage_is_created() {
        let evaluator = CoverageProductEvaluator::default();
        let future = evaluator
            .checked_evaluation_future_bytes(&graph(), 1, 1, true, true)
            .unwrap();
        assert!(ExecutionMemoryBound::for_test_cap(1)
            .ensure(0, future)
            .is_err());
        assert_eq!(evaluator.retained_bytes(), 0);
    }
}
