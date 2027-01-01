use std::{
    collections::{BTreeMap, HashSet},
    ops::{Index, IndexMut},
    sync::Arc,
};

use clearra_core_domain::{
    execution_cancellation::ExecutionControl,
    piece::{piece_kind::PieceKind, rotation::RotationState},
};
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;
use clearra_replay::ScoringExecutionEdge;
use clearra_rules::profile::rule_profile::RuleProfileId;
use clearra_scoring::{
    b2b_preservation::{BackToBackPreservationPolicy, BeforeSpinEvidenceDecision},
    damage::{TetrioDamageAction, TetrioDamageProfile, TetrioDamageState},
    event::{SpinDetector, SpinEvent},
    profile::{SpinProfile, SpinProfileId, TSpinRecognition},
};

use crate::{
    board::{clear_placed_10, place_and_clear, ForwardBoard, ForwardBoardCatalog},
    query::{
        ForwardLineClearPolicy, ForwardSearchMode, ForwardSearchQuery, ForwardSpinCategory,
        ForwardSpinLineRequirement, ForwardSpinTarget,
    },
    reachability::ReachabilityWorkspace,
    result::{
        compare_canonical_outcomes, ForwardPathStep, ForwardSearchOutcome, ForwardSearchReport,
        ForwardSpinGroup,
    },
    t_spin_acceleration::TSpinAcceleration,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForwardSearchError {
    EmptyQueue,
    QueueTooLong,
    InvalidHeight,
    BoardOutsideField,
    RenInitialComboUnsupported,
    RenInitialBackToBackUnsupported,
    RenLineClearPolicyUnsupported,
    RenSpinProfileMustBeDisabled,
    SpinProfileDisabled,
    UnsupportedRuleProfile(&'static str),
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ForwardSearchAdvance {
    Pending,
    Completed(ForwardSearchReport),
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct StateKey {
    pub(crate) board: ForwardBoard,
    pub(crate) active: PieceKind,
    pub(crate) cursor: u32,
    pub(crate) hold: Option<PieceKind>,
    pub(crate) combo: Option<u16>,
    pub(crate) back_to_back: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct StateIndexKey {
    state: StoredStateKey,
    total_damage: u32,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct StoredStateKey {
    board_id: u32,
    active: PieceKind,
    cursor: u32,
    hold: Option<PieceKind>,
    combo: Option<u16>,
    back_to_back: Option<u16>,
}

#[derive(Clone, Debug)]
pub(crate) struct SearchNode {
    pub(crate) key: StoredStateKey,
    total_damage: u32,
    pub(crate) traces: TraceChain,
}

impl SearchNode {
    pub(crate) fn damage_state(&self) -> TetrioDamageState {
        TetrioDamageState::from_parts(self.key.combo, self.key.back_to_back, self.total_damage)
    }

    fn index_key(&self, mode: ForwardSearchMode) -> StateIndexKey {
        StateIndexKey {
            state: self.key,
            total_damage: if matches!(mode, ForwardSearchMode::DamageAtLeast(_)) {
                self.total_damage
            } else {
                0
            },
        }
    }
}

const TERMINAL_FUSION_MIN_PARENT_STATES: usize = 1 << 18;
const NODE_CHUNK_SHIFT: usize = 15;
const NODE_CHUNK_LEN: usize = 1 << NODE_CHUNK_SHIFT;
const NODE_CHUNK_MASK: usize = NODE_CHUNK_LEN - 1;

#[derive(Default)]
pub(crate) struct SearchNodeArena {
    chunks: Vec<Vec<SearchNode>>,
    len: usize,
}

impl SearchNodeArena {
    fn from_node(node: SearchNode) -> Self {
        let mut arena = Self::default();
        arena.push(node);
        arena
    }

    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn push(&mut self, node: SearchNode) {
        let chunk_index = self.len >> NODE_CHUNK_SHIFT;
        if chunk_index == self.chunks.len() {
            self.chunks.push(Vec::with_capacity(NODE_CHUNK_LEN));
        }
        self.chunks[chunk_index].push(node);
        self.len += 1;
    }

    pub(crate) fn clear(&mut self) {
        for chunk in &mut self.chunks {
            chunk.clear();
        }
        self.len = 0;
    }

    fn iter(&self) -> impl Iterator<Item = &SearchNode> {
        self.chunks.iter().flat_map(|chunk| chunk.iter())
    }
}

impl Index<usize> for SearchNodeArena {
    type Output = SearchNode;

    fn index(&self, index: usize) -> &Self::Output {
        &self.chunks[index >> NODE_CHUNK_SHIFT][index & NODE_CHUNK_MASK]
    }
}

impl IndexMut<usize> for SearchNodeArena {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        &mut self.chunks[index >> NODE_CHUNK_SHIFT][index & NODE_CHUNK_MASK]
    }
}

pub(crate) struct StateIndexTable {
    slots: Vec<u32>,
    len: usize,
    mode: ForwardSearchMode,
}

impl StateIndexTable {
    fn new(mode: ForwardSearchMode) -> Self {
        Self {
            slots: vec![0; 16],
            len: 0,
            mode,
        }
    }

    fn get(&self, key: &StateIndexKey, nodes: &SearchNodeArena) -> Option<usize> {
        let mut slot = state_index_hash(*key) as usize & (self.slots.len() - 1);
        loop {
            let encoded = self.slots[slot];
            if encoded == 0 {
                return None;
            }
            let index = (encoded - 1) as usize;
            if nodes[index].index_key(self.mode) == *key {
                return Some(index);
            }
            slot = (slot + 1) & (self.slots.len() - 1);
        }
    }

    fn reserve_for_insert(&mut self, nodes: &SearchNodeArena) {
        if (self.len + 1) * 10 <= self.slots.len() * 7 {
            return;
        }
        self.slots = vec![0; self.slots.len() * 2];
        self.len = 0;
        for (index, node) in nodes.iter().enumerate() {
            self.insert_without_grow(node.index_key(self.mode), index);
        }
    }

    fn insert(&mut self, key: StateIndexKey, index: usize) {
        debug_assert!(index < u32::MAX as usize);
        self.insert_without_grow(key, index);
    }

    fn insert_without_grow(&mut self, key: StateIndexKey, index: usize) {
        let mut slot = state_index_hash(key) as usize & (self.slots.len() - 1);
        while self.slots[slot] != 0 {
            slot = (slot + 1) & (self.slots.len() - 1);
        }
        self.slots[slot] = index as u32 + 1;
        self.len += 1;
    }

    pub(crate) fn clear(&mut self) {
        self.slots.fill(0);
        self.len = 0;
    }
}

fn state_index_hash(key: StateIndexKey) -> u64 {
    let state = key.state;
    let mut hash = 0x9e37_79b9_7f4a_7c15;
    hash = mix_state_index_word(hash, u64::from(state.board_id));
    hash = mix_state_index_word(
        hash,
        u64::from(state.active.as_ascii() as u32)
            | (u64::from(state.cursor) << 8)
            | (u64::from(state.hold.map_or(0, |piece| piece.as_ascii() as u32)) << 40),
    );
    hash = mix_state_index_word(hash, option_u16_hash_word(state.combo));
    hash = mix_state_index_word(hash, option_u16_hash_word(state.back_to_back));
    mix_state_index_word(hash, u64::from(key.total_damage))
}

fn option_u16_hash_word(value: Option<u16>) -> u64 {
    value.map_or(1_u64 << 16, u64::from)
}

fn mix_state_index_word(hash: u64, value: u64) -> u64 {
    (hash ^ value.wrapping_add(0x9e37_79b9_7f4a_7c15))
        .rotate_left(27)
        .wrapping_mul(0x94d0_49bb_1331_11eb)
}

const NO_TRACE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TraceChain {
    head: u32,
    tail: u32,
}

impl TraceChain {
    const EMPTY: Self = Self {
        head: NO_TRACE,
        tail: NO_TRACE,
    };

    const fn singleton(trace: u32) -> Self {
        Self {
            head: trace,
            tail: trace,
        }
    }

    const fn is_empty(self) -> bool {
        self.head == NO_TRACE
    }
}

#[derive(Clone, Copy, Debug)]
enum TraceHoldDecision {
    None,
    Store,
    Swap,
}

impl TraceHoldDecision {
    fn from_label(label: &'static str) -> Self {
        match label {
            "none" => Self::None,
            "store" => Self::Store,
            "swap" => Self::Swap,
            _ => panic!("unknown forward-search hold decision"),
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Store => "store",
            Self::Swap => "swap",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct TraceStep {
    piece: PieceKind,
    rotation: RotationState,
    x: i8,
    y: i8,
    hold: TraceHoldDecision,
    cleared_lines: u8,
    spin: Option<(PieceKind, bool)>,
    damage: u32,
}

impl TraceStep {
    // Exactly the public damage/REN identity. The two public rotation
    // fields are identical after materialization.
    fn outcome_key(self) -> DamagePathStepKey {
        (
            self.piece,
            canonical_result_rotation(self.piece, self.rotation),
            self.x,
            self.y,
            self.hold.label(),
            self.cleared_lines,
            self.spin.map(|(piece, mini)| (piece.as_ascii(), mini)),
            self.damage,
        )
    }

    fn compact(step: ForwardPathStep) -> Self {
        Self {
            piece: step.piece(),
            rotation: step.placement_rotation(),
            x: step.x(),
            y: step.y(),
            hold: TraceHoldDecision::from_label(step.hold_decision()),
            cleared_lines: step.cleared_lines(),
            spin: step.spin().map(|(piece, mini)| {
                (
                    PieceKind::from_ascii(piece).expect("standard forward-search spin piece"),
                    mini,
                )
            }),
            damage: step.damage(),
        }
    }
}

// Compare in the same order as Vec<ForwardPathStep>. Equal prefixes
// imply equal cumulative damage and equal boards. At an equal step key
// only raw rotation can change the placement. Compare its mask first,
// then the cleared rows and the new board are determined as well.
fn compare_spin_paths(left: &[TraceStep], right: &[TraceStep]) -> std::cmp::Ordering {
    for (&a, &b) in left.iter().rev().zip(right.iter().rev()) {
        let order = a.outcome_key().cmp(&b.outcome_key());
        if !order.is_eq() {
            return order;
        }
        if a.rotation != b.rotation {
            let a_mask = trace_placement(a.piece, a.rotation, a.x, a.y).words();
            let b_mask = trace_placement(b.piece, b.rotation, b.x, b.y).words();
            let order = a_mask.cmp(&b_mask);
            if !order.is_eq() {
                return order;
            }
        }
    }
    left.len().cmp(&right.len())
}

#[derive(Clone, Debug)]
struct TraceNode {
    parent_head: u32,
    // A spin prefix keeps only its first witness, so its sibling link is
    // available for the number of paths reaching the same semantic state.
    // Damage, REN and spin terminal lists always use a regular next link.
    next_or_count: u32,
    step: TraceStep,
}

const TRACE_CHUNK_SHIFT: usize = 15;
const TRACE_CHUNK_LEN: usize = 1 << TRACE_CHUNK_SHIFT;
const TRACE_CHUNK_MASK: usize = TRACE_CHUNK_LEN - 1;

#[derive(Default)]
struct TraceArena {
    chunks: Vec<Vec<TraceNode>>,
    len: u32,
    // Only spin prefixes whose multiplicity needs more than one limb.
    spin_overflow: BTreeMap<u32, ExactPathCount>,
}

impl TraceArena {
    fn push(&mut self, node: TraceNode) -> u32 {
        let id = self.len;
        assert!(id != u32::MAX, "forward trace arena exceeds u32");
        let chunk_index = id as usize >> TRACE_CHUNK_SHIFT;
        if chunk_index == self.chunks.len() {
            self.chunks.push(Vec::with_capacity(TRACE_CHUNK_LEN));
        }
        self.chunks[chunk_index].push(node);
        self.len += 1;
        id
    }

    fn get(&self, id: u32) -> &TraceNode {
        &self.chunks[id as usize >> TRACE_CHUNK_SHIFT][id as usize & TRACE_CHUNK_MASK]
    }

    fn get_mut(&mut self, id: u32) -> &mut TraceNode {
        &mut self.chunks[id as usize >> TRACE_CHUNK_SHIFT][id as usize & TRACE_CHUNK_MASK]
    }

    fn append(&mut self, chain: &mut TraceChain, trace: u32) {
        if chain.is_empty() {
            *chain = TraceChain::singleton(trace);
            return;
        }
        self.get_mut(chain.tail).next_or_count = trace;
        chain.tail = trace;
    }

    fn spin_weight(&self, parent: u32) -> u32 {
        if parent == NO_TRACE {
            1
        } else {
            self.get(parent).next_or_count
        }
    }

    fn add_spin_weight(&self, sum: &mut ExactPathCount, parent: u32) {
        let weight = self.spin_weight(parent);
        if weight == NO_TRACE {
            sum.add_assign(&self.spin_overflow[&parent]);
        } else {
            sum.add_limbs(&[weight]);
        }
    }

    // The previous layer is sealed before any child is visited. Each
    // distinct action contributes its parent's full multiplicity exactly
    // once, including actions arriving through a fused final expansion.
    fn merge_spin_prefix(&mut self, trace: u32, parent: u32) {
        let current = self.get(trace).next_or_count;
        let incoming = self.spin_weight(parent);
        if u64::from(current) + u64::from(incoming) < ExactPathCount::BASE {
            self.get_mut(trace).next_or_count = current + incoming;
            return;
        }
        let mut count = if current == NO_TRACE {
            self.spin_overflow
                .remove(&trace)
                .expect("large spin prefix")
        } else {
            ExactPathCount {
                limbs: vec![current],
            }
        };
        self.add_spin_weight(&mut count, parent);
        self.spin_overflow.insert(trace, count);
        self.get_mut(trace).next_or_count = NO_TRACE;
    }
}

fn trace_placement(piece: PieceKind, rotation: RotationState, x: i8, y: i8) -> ForwardBoard {
    let shape = standard_tetromino_registry()
        .get(piece)
        .expect("standard forward-search piece")
        .shape(rotation);
    let mut mask = ForwardBoard::EMPTY;
    for cell in shape.cells() {
        let cell_x = i16::from(x) + i16::from(cell.x());
        let cell_y = i16::from(y) + i16::from(cell.y());
        debug_assert!((0..10).contains(&cell_x));
        debug_assert!(cell_y >= 0);
        let inserted = mask.insert(cell_y as u16 * 10 + cell_x as u16);
        debug_assert!(inserted);
    }
    mask
}

#[derive(Clone, Copy)]
struct PlacementSource {
    piece: PieceKind,
    cursor_after_selection: u32,
    hold_after_selection: Option<PieceKind>,
    hold_decision: &'static str,
}

pub(crate) enum ExpandedAction {
    Child {
        key: StateKey,
        damage_state: TetrioDamageState,
        step: ForwardPathStep,
    },
    /// One final held-piece expansion, computed by the same worker that
    /// expanded its parent. The coordinator only applies canonical reduction.
    TerminalExpansion {
        key: StateKey,
        damage_state: TetrioDamageState,
        step: ForwardPathStep,
        generated_locks: u64,
        actions: Vec<ExpandedAction>,
    },
    DamageTerminal {
        board: ForwardBoard,
        total_damage: u32,
        step: ForwardPathStep,
    },
    Spin {
        board: ForwardBoard,
        rotation: RotationState,
        x: i8,
        y: i8,
        piece: PieceKind,
        mini: bool,
        lines: u8,
        total_damage: u32,
        step: ForwardPathStep,
    },
    RenTerminal {
        board: ForwardBoard,
        ren_count: u8,
        step: ForwardPathStep,
    },
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct SpinOutcomeKey {
    board: ForwardBoard,
    placement: ForwardBoard,
    piece: PieceKind,
    lines: u8,
    mini: bool,
    group: ForwardSpinGroup,
}

#[derive(Clone)]
struct DamageOutcome {
    board: ForwardBoard,
    traces: Vec<u32>,
    total_damage: u32,
}

#[derive(Clone)]
struct RenOutcome {
    board: ForwardBoard,
    traces: Vec<u32>,
    ren_count: u8,
}

/// Small dependency-free arbitrary-precision counter used for trace-DAG path cardinality.
///
/// Queue length is bounded by the typed request, but a multi-parent DAG can still represent far
/// more witnesses than any machine integer. Result completeness must not silently saturate.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct ExactPathCount {
    /// Little-endian base-1e9 limbs.
    limbs: Vec<u32>,
}

impl ExactPathCount {
    const BASE: u64 = 1_000_000_000;

    fn add_assign(&mut self, other: &Self) {
        self.add_limbs(&other.limbs);
    }

    fn add_limbs(&mut self, limbs: &[u32]) {
        if self.limbs.len() < limbs.len() {
            self.limbs.resize(limbs.len(), 0);
        }
        let mut carry = 0_u64;
        for index in 0..self.limbs.len() {
            let right = limbs.get(index).copied().unwrap_or(0) as u64;
            let sum = self.limbs[index] as u64 + right + carry;
            self.limbs[index] = (sum % Self::BASE) as u32;
            carry = sum / Self::BASE;
        }
        if carry != 0 {
            self.limbs.push(carry as u32);
        }
    }

    fn decimal(&self) -> String {
        let Some((most_significant, remaining)) = self.limbs.split_last() else {
            return "0".to_owned();
        };
        let mut output = most_significant.to_string();
        for limb in remaining.iter().rev() {
            use std::fmt::Write as _;
            write!(&mut output, "{limb:09}").expect("writing to String cannot fail");
        }
        output
    }
}

type DamagePathStepKey = (
    PieceKind,
    RotationState,
    i8,
    i8,
    &'static str,
    u8,
    Option<(char, bool)>,
    u32,
);

#[derive(Eq, Hash, PartialEq)]
struct DamagePathKey {
    board: ForwardBoard,
    steps: Vec<DamagePathStepKey>,
}

// Reset for each placement source. For a fixed tetromino, normalized
// rotation and (x,y) identify its mask bijectively. Each pose can still
// produce three distinct scoring outcomes through different arrivals.
#[derive(Default)]
pub(crate) struct SeenLockOutcomes {
    rows: [[[u32; 10]; 4]; 3],
}

impl SeenLockOutcomes {
    fn insert(&mut self, rotation: RotationState, x: i8, y: i8, mini: Option<bool>) -> bool {
        let class = match mini {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        let row = &mut self.rows[class][rotation.quarter_turns() as usize][x as usize];
        let bit = 1_u32 << y;
        let fresh = *row & bit == 0;
        *row |= bit;
        fresh
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ForwardSearchConfig {
    pub(crate) board: ForwardBoard,
    pub(crate) height: u8,
    pub(crate) hold_enabled: bool,
    pub(crate) rule_profile: RuleProfileId,
    pub(crate) spin_profile: SpinProfileId,
    pub(crate) initial_combo: Option<u16>,
    pub(crate) initial_back_to_back: Option<u16>,
    pub(crate) line_clear_policy: ForwardLineClearPolicy,
    pub(crate) mode: ForwardSearchMode,
    // Optional lower bound for one exact maximum-damage pass.
    pub(crate) damage_floor: u8,
    pub(crate) representative_per_queue: bool,
}

impl ForwardSearchConfig {
    pub(crate) fn from_query(query: &ForwardSearchQuery) -> Self {
        let (board, _, _) =
            place_and_clear(10, query.height(), ForwardBoard::from_mask(query.board()));
        Self {
            board,
            height: query.height(),
            hold_enabled: query.hold_enabled(),
            rule_profile: query.rule_profile(),
            spin_profile: query.spin_profile(),
            initial_combo: query.initial_combo(),
            initial_back_to_back: query.initial_back_to_back(),
            line_clear_policy: query.line_clear_policy(),
            mode: query.mode(),
            damage_floor: 0,
            representative_per_queue: query.representative_per_queue(),
        }
    }
}

pub struct ForwardSearchSession {
    query: ForwardSearchQuery,
    config: ForwardSearchConfig,
    reachability: ReachabilityWorkspace,
    pattern_index: usize,
    active: ForwardQueueSession,
    discovery: Option<Box<discovery::Discovery>>,
    outcomes: Vec<ForwardSearchOutcome>,
    pub(crate) visited_states: u64,
    pub(crate) generated_locks: u64,
    pub(crate) peak_frontier: usize,
    pub(crate) completed: bool,
}

impl ForwardSearchSession {
    pub fn new(query: ForwardSearchQuery) -> Result<Self, ForwardSearchError> {
        validate_query(&query)?;
        let reachability = ReachabilityWorkspace::new(query.height(), query.rule_profile())
            .map_err(ForwardSearchError::UnsupportedRuleProfile)?;
        let config = ForwardSearchConfig::from_query(&query);
        let queue = query.piece_source().sequence_at(0);
        let mut active = ForwardQueueSession::new(config, queue, 0);
        active.bag_cache = discovery::bag_cache(config);
        Ok(Self {
            query,
            config,
            reachability,
            pattern_index: 0,
            active,
            discovery: None,
            outcomes: Vec::new(),
            visited_states: 0,
            generated_locks: 0,
            peak_frontier: 1,
            completed: false,
        })
    }

    pub fn advance(
        &mut self,
        work_budget: usize,
        control: &ExecutionControl,
    ) -> Result<ForwardSearchAdvance, ForwardSearchError> {
        if self.query.guarantee().is_some() {
            if self.discovery.is_none() {
                self.discovery = Some(Box::new(discovery::Discovery::new(&self.query, control)?));
            }
            return self
                .discovery
                .as_mut()
                .unwrap()
                .advance(&self.query, work_budget, control);
        }
        if self.completed {
            return completed_report_advance(self.build_report(control));
        }
        match self
            .active
            .advance(work_budget, control, &mut self.reachability)?
        {
            ForwardSearchAdvance::Pending => Ok(ForwardSearchAdvance::Pending),
            ForwardSearchAdvance::Cancelled => Ok(ForwardSearchAdvance::Cancelled),
            ForwardSearchAdvance::Completed(mut report) => {
                self.visited_states = self.visited_states.saturating_add(report.visited_states());
                self.generated_locks = self
                    .generated_locks
                    .saturating_add(report.generated_locks());
                self.peak_frontier = self.peak_frontier.max(report.peak_frontier());
                if self.config.representative_per_queue {
                    report.keep_representative();
                }
                for mut outcome in report.outcomes_mut().drain(..) {
                    if control.is_cancelled() {
                        return Ok(ForwardSearchAdvance::Cancelled);
                    }
                    outcome.assign_id(self.outcomes.len() as u64 + 1);
                    self.outcomes.push(outcome);
                }

                self.pattern_index += 1;
                let pattern_count = self.query.piece_source().pattern_count();
                control.report_progress(
                    "forward-search-patterns",
                    self.pattern_index as u64,
                    Some(pattern_count as u64),
                );
                if self.pattern_index >= pattern_count {
                    self.completed = true;
                    completed_report_advance(self.build_report(control))
                } else {
                    let queue = self.query.piece_source().sequence_at(self.pattern_index);
                    let cache = self.active.bag_cache.take();
                    self.active = ForwardQueueSession::new(self.config, queue, self.pattern_index);
                    self.active.bag_cache = cache;
                    Ok(ForwardSearchAdvance::Pending)
                }
            }
        }
    }

    pub fn run_to_completion(
        mut self,
        control: &ExecutionControl,
    ) -> Result<ForwardSearchReport, ForwardSearchError> {
        loop {
            match self.advance(256, control)? {
                ForwardSearchAdvance::Pending => {}
                ForwardSearchAdvance::Completed(report) => return Ok(report),
                ForwardSearchAdvance::Cancelled => return Err(ForwardSearchError::Cancelled),
            }
        }
    }

    pub(crate) fn build_report(
        &self,
        control: &ExecutionControl,
    ) -> Result<ForwardSearchReport, ForwardSearchError> {
        let mut outcomes = Vec::with_capacity(self.outcomes.len());
        for outcome in &self.outcomes {
            if control.is_cancelled() {
                return Err(ForwardSearchError::Cancelled);
            }
            outcomes.push(outcome.clone());
        }
        Ok(ForwardSearchReport::new(
            true,
            self.config.board.words(),
            1,
            self.visited_states,
            self.generated_locks,
            self.peak_frontier,
            outcomes,
        ))
    }
}

fn completed_report_advance(
    report: Result<ForwardSearchReport, ForwardSearchError>,
) -> Result<ForwardSearchAdvance, ForwardSearchError> {
    match report {
        Ok(report) => Ok(ForwardSearchAdvance::Completed(report)),
        Err(ForwardSearchError::Cancelled) => Ok(ForwardSearchAdvance::Cancelled),
        Err(error) => Err(error),
    }
}

pub(crate) struct ForwardQueueSession {
    pub(crate) config: ForwardSearchConfig,
    pub(crate) queue: Vec<PieceKind>,
    pub(crate) source_pattern_index: u32,
    pub(crate) current: SearchNodeArena,
    pub(crate) current_cursor: usize,
    pub(crate) layer_index: usize,
    pub(crate) next: SearchNodeArena,
    pub(crate) next_index: StateIndexTable,
    boards: ForwardBoardCatalog,
    trace: TraceArena,
    spin_outcomes: BTreeMap<SpinOutcomeKey, TraceChain>,
    damage_outcomes: BTreeMap<(u32, ForwardBoard), DamageOutcome>,
    maximum_damage: Option<u32>,
    ren_outcomes: BTreeMap<(u8, ForwardBoard), RenOutcome>,
    maximum_ren: Option<u8>,
    pub(crate) visited_states: u64,
    pub(crate) generated_locks: u64,
    pub(crate) peak_frontier: usize,
    pub(crate) completed: bool,
    probe: Option<Box<discovery::Probe>>,
    pub(crate) bag_cache: Option<discovery::BagCache>,
    expansion_actions: Vec<ExpandedAction>,
    terminal_actions: Vec<ExpandedAction>,
    seen_lock_outcomes: SeenLockOutcomes,
}

impl ForwardQueueSession {
    pub(crate) fn new(
        config: ForwardSearchConfig,
        queue: Vec<PieceKind>,
        pattern_index: usize,
    ) -> Self {
        let mut config = config;
        if matches!(config.mode, ForwardSearchMode::MaximumDamage)
            && bag::Bag::compile(config, &queue, 0).is_some()
        {
            // Start high only when the T has enough preparation. This is
            // a scheduling choice, never an assumption of attainability.
            config.damage_floor = match queue.iter().position(|&p| p == PieceKind::T) {
                Some(_) if config.hold_enabled && queue.len() >= 6 => 4,
                Some(5..) => 4,
                Some(4) => 3,
                _ => 0,
            };
        }
        Self::start_pass(config, queue, pattern_index)
    }

    // A recorded scoring prefix is an attainable lower bound. Promote
    // it only after ordered retirement of the entire layer, so the floor
    // and the work counts cannot depend on the worker completion order.
    // Saturation weakens the bound for very large attacks and never drops
    // a tie. A speculative higher pass floor must still retry on failure.
    pub(crate) fn advance_layer(&mut self) {
        if matches!(self.config.mode, ForwardSearchMode::MaximumDamage) {
            if let Some(best @ 2..) = self.maximum_damage {
                self.config.damage_floor = self.config.damage_floor.max(best.min(255) as u8);
            }
        }
        std::mem::swap(&mut self.current, &mut self.next);
        self.next.clear();
        self.current_cursor = 0;
        self.layer_index = self.layer_index.saturating_add(1);
        self.next_index.clear();
        self.peak_frontier = self.peak_frontier.max(self.current.len());
    }

    /// Called only after the whole frontier, including in-flight packets, drained.
    /// A failed pass proves that no optimum was discarded above its floor.
    /// The final unbounded pass also preserves zero-damage first-step ties.
    pub(crate) fn finish_pass(&mut self) {
        let floor = self.config.damage_floor;
        if floor == 0 || self.maximum_damage.is_some_and(|n| n >= u32::from(floor)) {
            self.completed = true;
            return;
        }
        let mut config = self.config;
        config.damage_floor = if floor > 2 { floor - 1 } else { 0 };
        let mut next = Self::start_pass(
            config,
            std::mem::take(&mut self.queue),
            self.source_pattern_index as usize,
        );
        next.visited_states = self.visited_states;
        next.generated_locks = self.generated_locks;
        next.peak_frontier = self.peak_frontier;
        *self = next;
    }

    fn start_pass(
        config: ForwardSearchConfig,
        queue: Vec<PieceKind>,
        pattern_index: usize,
    ) -> Self {
        let active = queue[0];
        let initial_damage =
            TetrioDamageState::new(config.initial_combo, config.initial_back_to_back);
        let mut boards = ForwardBoardCatalog::new(config.height);
        let initial_board_id = boards.intern(config.board);
        let initial = SearchNode {
            key: StoredStateKey {
                board_id: initial_board_id,
                active,
                cursor: 1,
                hold: None,
                combo: initial_damage.combo(),
                back_to_back: initial_damage.back_to_back(),
            },
            total_damage: initial_damage.total_damage(),
            traces: TraceChain::EMPTY,
        };
        Self {
            config,
            queue,
            source_pattern_index: u32::try_from(pattern_index).unwrap_or(u32::MAX),
            current: SearchNodeArena::from_node(initial),
            current_cursor: 0,
            layer_index: 0,
            next: SearchNodeArena::default(),
            next_index: StateIndexTable::new(config.mode),
            boards,
            trace: TraceArena::default(),
            spin_outcomes: BTreeMap::new(),
            damage_outcomes: BTreeMap::new(),
            maximum_damage: None,
            ren_outcomes: BTreeMap::new(),
            maximum_ren: None,
            visited_states: 0,
            generated_locks: 0,
            peak_frontier: 1,
            completed: false,
            probe: None,
            bag_cache: None,
            expansion_actions: Vec::new(),
            terminal_actions: Vec::new(),
            seen_lock_outcomes: SeenLockOutcomes::default(),
        }
    }

    pub(crate) fn advance(
        &mut self,
        work_budget: usize,
        control: &ExecutionControl,
        reachability: &mut ReachabilityWorkspace,
    ) -> Result<ForwardSearchAdvance, ForwardSearchError> {
        if self.completed {
            return completed_report_advance(self.build_report(control));
        }
        if self.config.representative_per_queue && self.visited_states == 0 {
            if self.probe.is_none() {
                self.probe = discovery::Probe::new(
                    self.config,
                    &self.queue,
                    self.bag_cache.clone(),
                    control,
                )?;
            }
            if let Some(probe) = self.probe.as_mut() {
                if let Some(status) =
                    probe.advance(work_budget, self.source_pattern_index, &self.queue, control)?
                {
                    return Ok(status);
                }
                (
                    self.visited_states,
                    self.generated_locks,
                    self.peak_frontier,
                ) = probe.work();
                self.probe = None;
            }
        }
        let budget = work_budget.max(1);
        let mut processed = 0_usize;
        while processed < budget {
            if control.is_cancelled() {
                return Ok(ForwardSearchAdvance::Cancelled);
            }
            if self.current_cursor >= self.current.len() {
                if self.next.is_empty() {
                    self.finish_pass();
                    if !self.completed {
                        continue;
                    }
                    return completed_report_advance(self.build_report(control));
                }
                self.advance_layer();
            }
            let node = self.current[self.current_cursor].clone();
            self.current_cursor += 1;
            self.visited_states = self.visited_states.saturating_add(1);
            let generated_locks = expand_search_node(
                self.config,
                &self.queue,
                self.materialize_state_key(node.key),
                node.damage_state(),
                control,
                reachability,
                &mut self.expansion_actions,
                &mut self.seen_lock_outcomes,
            )?;
            self.generated_locks = self.generated_locks.saturating_add(generated_locks);
            let mut actions = std::mem::take(&mut self.expansion_actions);
            for action in actions.drain(..) {
                self.absorb_expanded_action(node.traces, action, control, reachability)?;
            }
            self.expansion_actions = actions;
            processed += 1;
        }
        control.report_progress("forward-search", self.visited_states, None);
        Ok(ForwardSearchAdvance::Pending)
    }

    pub(crate) fn absorb_expanded_action(
        &mut self,
        parents: TraceChain,
        action: ExpandedAction,
        control: &ExecutionControl,
        reachability: &mut ReachabilityWorkspace,
    ) -> Result<(), ForwardSearchError> {
        match action {
            ExpandedAction::Child {
                key,
                damage_state,
                step,
            } if self.should_fuse_terminal_children()
                && key.cursor as usize >= self.queue.len() =>
            {
                self.expand_terminal_child(
                    parents,
                    key,
                    damage_state,
                    step,
                    control,
                    reachability,
                )?;
            }
            action => self.absorb_action(parents, action),
        }
        Ok(())
    }

    // A worker can finish the last lock in the same transaction as its
    // parent. Only the spin projection factors through an exact multiplicity
    // and one representative. Leave small queues and the existing large
    // frontier policy alone. The serial path remains a differential oracle.
    pub(crate) fn folds_spin_frontier(&self) -> bool {
        matches!(self.config.mode, ForwardSearchMode::SpinFinder(_))
            && self.layer_index.checked_add(2) == Some(self.queue.len())
            && (32..TERMINAL_FUSION_MIN_PARENT_STATES).contains(&self.current.len())
    }

    pub(crate) fn should_fuse_terminal_children(&self) -> bool {
        self.current.len() >= TERMINAL_FUSION_MIN_PARENT_STATES
            || (matches!(self.config.mode, ForwardSearchMode::MaximumDamage)
                && !self.config.hold_enabled
                && self.current.len() >= 2048)
    }

    pub(crate) fn expand_terminal_child(
        &mut self,
        parents: TraceChain,
        key: StateKey,
        damage_state: TetrioDamageState,
        step: ForwardPathStep,
        control: &ExecutionControl,
        reachability: &mut ReachabilityWorkspace,
    ) -> Result<(), ForwardSearchError> {
        let mut terminal_actions = std::mem::take(&mut self.terminal_actions);
        let generated_locks = expand_search_node(
            self.config,
            &self.queue,
            key,
            damage_state,
            control,
            reachability,
            &mut terminal_actions,
            &mut self.seen_lock_outcomes,
        )?;
        self.absorb_terminal_expansion(
            parents,
            key,
            damage_state,
            step,
            generated_locks,
            &mut terminal_actions,
        );
        self.terminal_actions = terminal_actions;
        Ok(())
    }

    fn absorb_terminal_expansion(
        &mut self,
        parents: TraceChain,
        key: StateKey,
        damage_state: TetrioDamageState,
        step: ForwardPathStep,
        generated_locks: u64,
        terminal_actions: &mut Vec<ExpandedAction>,
    ) {
        self.visited_states = self.visited_states.saturating_add(1);
        self.generated_locks = self.generated_locks.saturating_add(generated_locks);
        if self.folds_spin_frontier() {
            debug_assert!(key.hold.is_none() && key.cursor as usize == self.queue.len());
            debug_assert!(terminal_actions
                .iter()
                .all(|a| matches!(a, ExpandedAction::Spin { .. })));
            if !terminal_actions.is_empty() {
                // The serial queue reduces equal state keys before expanding.
                // Keep precisely that prefix node. Repeated arrivals update
                // its weight, already referenced by each terminal trace.
                // An empty continuation cannot contribute any evidence.
                let previous = self.next.len();
                self.insert_child(key, damage_state, parents, step);
                if self.next.len() != previous {
                    let parents = self.next[previous].traces;
                    for action in terminal_actions.drain(..) {
                        self.absorb_action(parents, action);
                    }
                }
            }
            terminal_actions.clear();
            return;
        }
        let record_damage_prefix = matches!(self.config.mode, ForwardSearchMode::MaximumDamage)
            && (parents.is_empty() || step.damage() > 0)
            && self
                .maximum_damage
                .is_none_or(|best| damage_state.total_damage() >= best);
        let record_ren_prefix = matches!(self.config.mode, ForwardSearchMode::MaximumRen);
        let retain_terminal = terminal_actions
            .iter()
            .any(|action| self.terminal_action_is_retainable(action));
        if record_damage_prefix || record_ren_prefix || retain_terminal {
            let trace = self.push_prefix_trace(parents, step);
            let child_parents = TraceChain::singleton(trace);
            if record_damage_prefix {
                self.record_damage_candidate(key.board, trace, damage_state.total_damage());
            }
            if record_ren_prefix {
                self.record_ren_candidate(
                    key.board,
                    trace,
                    ren_count_from_damage_state(damage_state),
                );
            }
            for action in terminal_actions.drain(..) {
                if self.terminal_action_is_retainable(&action) {
                    self.absorb_action(child_parents, action);
                }
            }
        } else {
            terminal_actions.clear();
        }
    }

    fn terminal_action_is_retainable(&self, action: &ExpandedAction) -> bool {
        match action {
            ExpandedAction::DamageTerminal {
                total_damage, step, ..
            } => match self.config.mode {
                ForwardSearchMode::MaximumDamage => {
                    step.damage() > 0
                        && self.maximum_damage.is_none_or(|best| *total_damage >= best)
                }
                ForwardSearchMode::DamageAtLeast(minimum) => *total_damage >= minimum,
                ForwardSearchMode::SpinFinder(_) | ForwardSearchMode::MaximumRen => false,
            },
            ExpandedAction::RenTerminal { ren_count, .. } => {
                self.maximum_ren.is_none_or(|maximum| *ren_count >= maximum)
            }
            ExpandedAction::Spin { .. }
            | ExpandedAction::Child { .. }
            | ExpandedAction::TerminalExpansion { .. } => true,
        }
    }

    pub(crate) fn absorb_action(&mut self, parents: TraceChain, action: ExpandedAction) {
        match action {
            ExpandedAction::Child {
                key,
                damage_state,
                step,
            } => self.insert_child(key, damage_state, parents, step),
            ExpandedAction::TerminalExpansion {
                key,
                damage_state,
                step,
                generated_locks,
                mut actions,
            } => {
                self.absorb_terminal_expansion(
                    parents,
                    key,
                    damage_state,
                    step,
                    generated_locks,
                    &mut actions,
                );
            }
            ExpandedAction::DamageTerminal {
                board,
                total_damage,
                step,
            } => self.record_damage_terminal(board, parents, step, total_damage),
            ExpandedAction::Spin {
                board,
                rotation,
                x,
                y,
                piece,
                mini,
                lines,
                total_damage,
                step,
            } => {
                let trace = self.push_trace(parents, step);
                self.record_spin_outcome(
                    board,
                    rotation,
                    x,
                    y,
                    piece,
                    mini,
                    lines,
                    trace,
                    total_damage,
                );
            }
            ExpandedAction::RenTerminal {
                board,
                ren_count,
                step,
            } => {
                let trace = self.push_trace(parents, step);
                self.record_ren_candidate(board, trace, ren_count);
            }
        }
    }

    fn push_trace(&mut self, parents: TraceChain, step: ForwardPathStep) -> u32 {
        self.trace.push(TraceNode {
            parent_head: parents.head,
            next_or_count: NO_TRACE,
            step: TraceStep::compact(step),
        })
    }

    fn push_prefix_trace(&mut self, parents: TraceChain, step: ForwardPathStep) -> u32 {
        let trace = self.push_trace(parents, step);
        if matches!(self.config.mode, ForwardSearchMode::SpinFinder(_)) {
            self.trace.get_mut(trace).next_or_count = 0;
            self.trace.merge_spin_prefix(trace, parents.head);
        }
        trace
    }

    fn insert_child(
        &mut self,
        key: StateKey,
        damage_state: TetrioDamageState,
        parents: TraceChain,
        step: ForwardPathStep,
    ) {
        let board = key.board;
        let record_maximum_damage_prefix =
            matches!(self.config.mode, ForwardSearchMode::MaximumDamage)
                && (parents.is_empty() || step.damage() > 0);
        let record_maximum_ren_prefix = matches!(self.config.mode, ForwardSearchMode::MaximumRen);
        let stored_key = self.store_state_key(key);
        let index_key = state_index_key(self.config.mode, stored_key, damage_state);
        let trace = if let Some(index) = self.next_index.get(&index_key, &self.next) {
            if matches!(self.config.mode, ForwardSearchMode::SpinFinder(_)) {
                // The existing first parent determines reconstruction. All
                // later arrivals have the same continuation language and
                // per-step damage, since combo and B2B are in the key.
                self.trace
                    .merge_spin_prefix(self.next[index].traces.head, parents.head);
                return;
            }
            if matches!(self.config.mode, ForwardSearchMode::MaximumRen) {
                let trace = self.push_trace(parents, step);
                let mut traces = self.next[index].traces;
                self.trace.append(&mut traces, trace);
                self.next[index].traces = traces;
                if record_maximum_ren_prefix {
                    self.record_ren_candidate(
                        board,
                        trace,
                        ren_count_from_damage_state(damage_state),
                    );
                }
                return;
            }
            let candidate_damage = damage_state.total_damage();
            let existing_damage = self.next[index].total_damage;
            if candidate_damage < existing_damage {
                return;
            }
            if candidate_damage > existing_damage {
                let trace = self.push_trace(parents, step);
                self.next[index] = SearchNode {
                    key: stored_key,
                    total_damage: candidate_damage,
                    traces: TraceChain::singleton(trace),
                };
                trace
            } else if self.config.mode.preserves_all_paths() {
                let trace = self.push_trace(parents, step);
                let mut traces = self.next[index].traces;
                self.trace.append(&mut traces, trace);
                self.next[index].traces = traces;
                trace
            } else {
                return;
            }
        } else {
            self.next_index.reserve_for_insert(&self.next);
            let index = self.next.len();
            let trace = self.push_prefix_trace(parents, step);
            self.next.push(SearchNode {
                key: stored_key,
                total_damage: damage_state.total_damage(),
                traces: TraceChain::singleton(trace),
            });
            self.next_index.insert(index_key, index);
            trace
        };
        if record_maximum_damage_prefix {
            self.record_damage_candidate(board, trace, damage_state.total_damage());
        }
        if record_maximum_ren_prefix {
            self.record_ren_candidate(board, trace, ren_count_from_damage_state(damage_state));
        }
    }

    pub(crate) fn materialize_state_key(&self, key: StoredStateKey) -> StateKey {
        StateKey {
            board: self.boards.get(key.board_id),
            active: key.active,
            cursor: key.cursor,
            hold: key.hold,
            combo: key.combo,
            back_to_back: key.back_to_back,
        }
    }

    fn store_state_key(&mut self, key: StateKey) -> StoredStateKey {
        StoredStateKey {
            board_id: self.boards.intern(key.board),
            active: key.active,
            cursor: key.cursor,
            hold: key.hold,
            combo: key.combo,
            back_to_back: key.back_to_back,
        }
    }

    fn record_damage_terminal(
        &mut self,
        board: ForwardBoard,
        parents: TraceChain,
        step: ForwardPathStep,
        total_damage: u32,
    ) {
        match self.config.mode {
            ForwardSearchMode::MaximumDamage => {
                if (!parents.is_empty() && step.damage() == 0)
                    || self.maximum_damage.is_some_and(|best| total_damage < best)
                {
                    return;
                }
            }
            ForwardSearchMode::DamageAtLeast(minimum) => {
                if total_damage < minimum {
                    return;
                }
            }
            ForwardSearchMode::SpinFinder(_) => return,
            ForwardSearchMode::MaximumRen => return,
        }
        let trace = self.push_trace(parents, step);
        self.record_damage_candidate(board, trace, total_damage);
    }

    fn record_damage_candidate(&mut self, board: ForwardBoard, trace: u32, total_damage: u32) {
        match self.config.mode {
            ForwardSearchMode::MaximumDamage => {
                if self.maximum_damage.is_some_and(|best| total_damage < best) {
                    return;
                }
                if self.maximum_damage.is_none_or(|best| total_damage > best) {
                    self.maximum_damage = Some(total_damage);
                    self.damage_outcomes.clear();
                }
            }
            ForwardSearchMode::DamageAtLeast(_) => {
                self.maximum_damage = Some(
                    self.maximum_damage
                        .map_or(total_damage, |best| best.max(total_damage)),
                );
            }
            ForwardSearchMode::SpinFinder(_) => return,
            ForwardSearchMode::MaximumRen => return,
        }
        self.damage_outcomes
            .entry((total_damage, board))
            .or_insert_with(|| DamageOutcome {
                board,
                traces: Vec::new(),
                total_damage,
            })
            .traces
            .push(trace);
    }

    fn record_ren_candidate(&mut self, board: ForwardBoard, trace: u32, ren_count: u8) {
        if self.maximum_ren.is_some_and(|best| ren_count < best) {
            return;
        }
        if self.maximum_ren.is_none_or(|best| ren_count > best) {
            self.maximum_ren = Some(ren_count);
            self.ren_outcomes.clear();
        }
        self.ren_outcomes
            .entry((ren_count, board))
            .or_insert_with(|| RenOutcome {
                board,
                traces: Vec::new(),
                ren_count,
            })
            .traces
            .push(trace);
    }

    // This hot-path boundary mirrors the decomposed `ExpandedAction::Spin`
    // payload and avoids allocating a second transient carrier per outcome.
    #[allow(clippy::too_many_arguments)]
    fn record_spin_outcome(
        &mut self,
        board: ForwardBoard,
        rotation: RotationState,
        x: i8,
        y: i8,
        piece: PieceKind,
        mini: bool,
        lines: u8,
        trace: u32,
        _total_damage: u32,
    ) {
        let group = spin_group(self.config.spin_profile, piece.as_ascii());
        let key = SpinOutcomeKey {
            board,
            placement: trace_placement(piece, rotation, x, y),
            piece,
            lines,
            mini,
            group,
        };
        // Each terminal action owns a newly allocated trace. Link those
        // traces in insertion order without a per-outcome allocation.
        let pending = self.spin_outcomes.entry(key).or_insert(TraceChain::EMPTY);
        self.trace.append(pending, trace);
    }

    pub(crate) fn build_report(
        &self,
        control: &ExecutionControl,
    ) -> Result<ForwardSearchReport, ForwardSearchError> {
        // All witnesses of this rank share a single immutable source.
        // Empty reports should never have to allocate it.
        let mut queue: Option<Arc<[PieceKind]>> = None;
        let mut share_queue = || {
            Arc::clone(queue.get_or_insert_with(|| Arc::from(self.queue.as_slice())))
        };
        let outcomes = match self.config.mode {
            ForwardSearchMode::MaximumDamage | ForwardSearchMode::DamageAtLeast(_) => {
                let mut outcomes = Vec::new();
                let mut seen = HashSet::new();
                for best in self.damage_outcomes.values() {
                    if control.is_cancelled() {
                        return Err(ForwardSearchError::Cancelled);
                    }
                    for trace in &best.traces {
                        self.for_each_compact_path(*trace, control, |reverse| {
                            let key = DamagePathKey {
                                board: best.board,
                                steps: reverse.iter().rev().map(|s| s.outcome_key()).collect(),
                            };
                            if !seen.insert(key) {
                                return Ok(());
                            }
                            let path = self.materialize_reverse_path(reverse, control)?;
                            outcomes.push(ForwardSearchOutcome::new(
                                outcomes.len() as u64 + 1,
                                self.source_pattern_index,
                                share_queue(),
                                None,
                                best.board.words(),
                                None,
                                false,
                                0,
                                None,
                                best.total_damage,
                                path,
                            ));
                            Ok(())
                        })?;
                    }
                }
                if matches!(self.config.mode, ForwardSearchMode::MaximumDamage) {
                    if control.is_cancelled() {
                        return Err(ForwardSearchError::Cancelled);
                    }
                    outcomes.sort_by_key(|outcome| outcome.path().len());
                    if control.is_cancelled() {
                        return Err(ForwardSearchError::Cancelled);
                    }
                }
                outcomes
            }
            ForwardSearchMode::SpinFinder(_) => {
                let mut outcomes = Vec::with_capacity(self.spin_outcomes.len());
                let mut best = Vec::new();
                let mut candidate = Vec::new();
                let mut evidence_path_count = ExactPathCount::default();
                for (index, (key, pending)) in self.spin_outcomes.iter().enumerate() {
                    if control.is_cancelled() {
                        return Err(ForwardSearchError::Cancelled);
                    }
                    evidence_path_count.limbs.clear();
                    best.clear();
                    let mut trace = pending.head;
                    while trace != NO_TRACE {
                        if control.is_cancelled() {
                            return Err(ForwardSearchError::Cancelled);
                        }
                        let node = self.trace.get(trace);
                        self.trace
                            .add_spin_weight(&mut evidence_path_count, node.parent_head);
                        self.first_reverse_path(trace, control, &mut candidate)?;
                        trace = node.next_or_count;
                        if best.is_empty() || compare_spin_paths(&candidate, &best).is_lt() {
                            std::mem::swap(&mut best, &mut candidate);
                        }
                    }
                    debug_assert!(!best.is_empty());
                    let path = self.materialize_reverse_path(&best, control)?;
                    let total_damage = path.last().map_or(0, ForwardPathStep::total_damage);
                    let mut outcome = ForwardSearchOutcome::new(
                        index as u64 + 1,
                        self.source_pattern_index,
                        share_queue(),
                        Some(key.group),
                        key.board.words(),
                        Some(key.piece),
                        key.mini,
                        key.lines,
                        None,
                        total_damage,
                        path,
                    );
                    if evidence_path_count.limbs != [1] {
                        outcome = outcome.with_evidence_path_count(evidence_path_count.decimal());
                    }
                    outcomes.push(outcome);
                }
                outcomes
            }
            ForwardSearchMode::MaximumRen => {
                let mut outcomes = Vec::new();
                let mut seen = HashSet::new();
                for best in self.ren_outcomes.values() {
                    if control.is_cancelled() {
                        return Err(ForwardSearchError::Cancelled);
                    }
                    for trace in &best.traces {
                        self.for_each_compact_path(*trace, control, |reverse| {
                            let key = DamagePathKey {
                                board: best.board,
                                steps: reverse.iter().rev().map(|s| s.outcome_key()).collect(),
                            };
                            if !seen.insert(key) {
                                return Ok(());
                            }
                            let path = self.materialize_reverse_path(reverse, control)?;
                            let total_damage = path.last().map_or(0, ForwardPathStep::total_damage);
                            outcomes.push(ForwardSearchOutcome::new(
                                0,
                                self.source_pattern_index,
                                share_queue(),
                                None,
                                best.board.words(),
                                None,
                                false,
                                0,
                                Some(best.ren_count),
                                total_damage,
                                path,
                            ));
                            Ok(())
                        })?;
                    }
                }
                outcomes.sort_by(compare_canonical_outcomes);
                for (index, outcome) in outcomes.iter_mut().enumerate() {
                    outcome.assign_id(index as u64 + 1);
                }
                outcomes
            }
        };
        Ok(ForwardSearchReport::new(
            true,
            self.config.board.words(),
            1,
            self.visited_states,
            self.generated_locks,
            self.peak_frontier,
            outcomes,
        ))
    }

    fn first_reverse_path(
        &self,
        mut trace: u32,
        control: &ExecutionControl,
        reverse_path: &mut Vec<TraceStep>,
    ) -> Result<(), ForwardSearchError> {
        reverse_path.clear();
        loop {
            if control.is_cancelled() {
                return Err(ForwardSearchError::Cancelled);
            }
            let node = self.trace.get(trace);
            reverse_path.push(node.step);
            if node.parent_head == NO_TRACE {
                break;
            }
            trace = node.parent_head;
        }
        Ok(())
    }

    #[cfg(test)]
    fn for_each_reconstructed_path(
        &self,
        trace: u32,
        control: &ExecutionControl,
        mut visit: impl FnMut(Vec<ForwardPathStep>) -> Result<(), ForwardSearchError>,
    ) -> Result<(), ForwardSearchError> {
        self.for_each_compact_path(trace, control, |reverse_path| {
            visit(self.materialize_reverse_path(reverse_path, control)?)
        })
    }

    fn for_each_compact_path(
        &self,
        trace: u32,
        control: &ExecutionControl,
        mut visit: impl FnMut(&[TraceStep]) -> Result<(), ForwardSearchError>,
    ) -> Result<(), ForwardSearchError> {
        struct TraceFrame {
            next_parent: u32,
        }

        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled);
        }
        let first = self.trace.get(trace);
        let mut reverse_path = vec![first.step];
        if first.parent_head == NO_TRACE {
            return visit(&reverse_path);
        }
        let mut frames = vec![TraceFrame {
            next_parent: first.parent_head,
        }];

        while let Some(frame) = frames.last_mut() {
            if control.is_cancelled() {
                return Err(ForwardSearchError::Cancelled);
            }
            if frame.next_parent == NO_TRACE {
                frames.pop();
                reverse_path.pop();
                continue;
            }

            let parent = frame.next_parent;
            let node = self.trace.get(parent);
            frame.next_parent = node.next_or_count;
            reverse_path.push(node.step);
            if node.parent_head == NO_TRACE {
                visit(&reverse_path)?;
                reverse_path.pop();
            } else {
                frames.push(TraceFrame {
                    next_parent: node.parent_head,
                });
            }
        }
        Ok(())
    }

    fn materialize_reverse_path(
        &self,
        reverse_path: &[TraceStep],
        control: &ExecutionControl,
    ) -> Result<Vec<ForwardPathStep>, ForwardSearchError> {
        let mut board = self.config.board;
        let mut total_damage = 0_u32;
        let mut path = Vec::with_capacity(reverse_path.len());
        for step in reverse_path.iter().rev().copied() {
            if control.is_cancelled() {
                return Err(ForwardSearchError::Cancelled);
            }
            let placement = trace_placement(step.piece, step.rotation, step.x, step.y);
            let placed = board.union_for_height(placement, self.config.height);
            let (board_after, cleared_row_mask, cleared_lines) =
                place_and_clear(10, self.config.height, placed);
            debug_assert_eq!(cleared_lines, step.cleared_lines);
            total_damage = total_damage.saturating_add(step.damage);
            board = board_after;
            path.push(ForwardPathStep::new(
                step.piece,
                canonical_result_rotation(step.piece, step.rotation),
                canonical_result_rotation(step.piece, step.rotation),
                step.x,
                step.y,
                step.hold.label(),
                step.cleared_lines,
                step.spin.map(|(piece, mini)| (piece.as_ascii(), mini)),
                step.damage,
                total_damage,
                placement.words(),
                cleared_row_mask,
                board_after.words(),
            ));
        }
        Ok(path)
    }
}

mod bag;
pub(crate) mod discovery;
mod discovery_target;
pub use discovery::discover_guaranteed_fields;
mod demand;
mod pair;
#[cfg(test)]
mod proof;
mod spin_preimage;

#[allow(clippy::too_many_arguments)]
pub(crate) fn expand_search_node(
    config: ForwardSearchConfig,
    queue: &[PieceKind],
    key: StateKey,
    damage_state: TetrioDamageState,
    control: &ExecutionControl,
    reachability: &mut ReachabilityWorkspace,
    actions: &mut Vec<ExpandedAction>,
    seen_lock_outcomes: &mut SeenLockOutcomes,
) -> Result<u64, ForwardSearchError> {
    expand_locks::<false>(
        config,
        queue,
        key,
        damage_state,
        control,
        reachability,
        actions,
        seen_lock_outcomes,
        None,
        None,
        None,
    )
}

// Shared by ordinary scoring and the exact build proof. Distinct
// arrivals with the same footprint can have different spin evidence.
#[inline]
fn scoring_edge(
    before: ForwardBoard,
    height: u8,
    piece: PieceKind,
    lock: crate::reachability::ReachableLock,
    cleared_lines: u8,
    perfect_clear: bool,
    needs_t_corners: bool,
) -> ScoringExecutionEdge {
    let (blocked, front) = if needs_t_corners {
        t_corner_counts(before, height, piece, lock.rotation, lock.x, lock.y)
    } else {
        (0, 0)
    };
    ScoringExecutionEdge::new(
        0,
        0,
        piece,
        lock.rotation,
        lock.x,
        lock.y,
        cleared_lines,
        blocked,
        front,
        lock.evidence.scoring(lock.rotation, lock.immobile),
    )
    .with_perfect_clear(perfect_clear)
}

// This is a necessary condition only. Simple T recognition does not need a
// rotation. Every other spin needs one, and a non-T also needs immobility.
#[inline]
fn may_spin(
    profile: SpinProfile,
    piece: PieceKind,
    lock: crate::reachability::ReachableLock,
) -> bool {
    if piece == PieceKind::T {
        match profile.t_spin_recognition() {
            TSpinRecognition::Disabled => false,
            TSpinRecognition::Simple => true,
            TSpinRecognition::ThreeCorner | TSpinRecognition::ThreeCornerOrImmobileMini => {
                lock.evidence.last_action_was_rotation()
            }
        }
    } else {
        lock.immobile
            && profile.recognizes_non_t_immobile_spins()
            && lock.evidence.last_action_was_rotation()
    }
}

// A discovery walk must continue after a matching spin: a later event
// may produce a different common field, including on the last lock.
#[allow(clippy::too_many_arguments)]
fn expand_locks<const DISCOVER: bool>(
    config: ForwardSearchConfig,
    queue: &[PieceKind],
    key: StateKey,
    damage_state: TetrioDamageState,
    control: &ExecutionControl,
    reachability: &mut ReachabilityWorkspace,
    actions: &mut Vec<ExpandedAction>,
    seen_lock_outcomes: &mut SeenLockOutcomes,
    target: Option<&discovery_target::Target>,
    allowed_masks: Option<&[ForwardBoard]>,
    line_filter: Option<discovery::LockFilter>,
) -> Result<u64, ForwardSearchError> {
    actions.clear();
    let mut generated_locks = 0_u64;
    let spin_profile = SpinProfile::builtin(config.spin_profile);
    let t_spin_acceleration = TSpinAcceleration::for_search(config.mode, config.spin_profile);
    let retain_matching_continuations = matches!(
        config.mode,
        ForwardSearchMode::SpinFinder(target)
            if matches!(
                target.line_requirement(),
                ForwardSpinLineRequirement::AtLeast(_)
            )
    );
    if t_spin_acceleration
        .is_some_and(|acceleration| !acceleration.state_can_reach_target(queue, key))
    {
        return Ok(0);
    }
    let spin_search = matches!(config.mode, ForwardSearchMode::SpinFinder(_));
    let unconstrained = matches!(config.mode, ForwardSearchMode::DamageAtLeast(0));
    // A target probe knows the latest admissible stop. Before choosing
    // active vs hold, every lock spends four cells of the same budget.
    // Fold it once per parent, then filter BEFORE scoring or creating an
    // action. Any shorter stop only reduces the deletion allowance.
    let mut footprints = allowed_masks.map(discovery_target::Footprints::Listed);
    let mut after_lock = target;
    let mut no_more = false;
    let mut multi = None;
    if let Some(t) = target.filter(|_| DISCOVER && unconstrained) {
        let d = if t.compiled() {
            usize::from(!t.no_more_clears(key.board))
        } else {
            let remaining = 1 + queue.len() - key.cursor as usize + usize::from(key.hold.is_some());
            let Some(d) = t.clear_budget(key.board, remaining) else {
                return Ok(0);
            };
            d
        };
        no_more = d == 0;
        if no_more {
            // All remaining cells survive, including after an intermediate PC.
            debug_assert!(footprints.is_none());
            footprints = t.surviving_footprints(key.board);
            if footprints.is_none() {
                return Ok(0);
            }
            after_lock = None;
        } else if t.gap_free_pc {
            // Beyond the physical ceiling every lock fits.
            if d <= usize::from(config.height) {
                let Some(free) = t.pc_holes(key.board, d) else {
                    return Ok(0);
                };
                debug_assert!(footprints.is_none());
                footprints = Some(discovery_target::Footprints::Free(free));
            }
            after_lock = None;
        } else if !t.compiled() {
            multi = Some((t, d));
        }
    }
    // A pure probe never reports a path. If the target forces zero
    // further clears, no surviving edge can break the B2B condition.
    let geometry_only = DISCOVER
        && unconstrained
        && target.is_some()
        && (config.line_clear_policy == ForwardLineClearPolicy::Any || no_more);
    if spin_search
        && (key.cursor == 1 || config.hold_enabled)
        && (key.hold.is_some() || (key.cursor as usize) < queue.len())
        && !spin_preimage::possible(config, queue, key)
    {
        return Ok(0);
    }
    // A one-piece input has no parent that can prefilter it. Discovery
    // also retains its own edge stopping semantics. Ordinary held-piece
    // searches test the last lock on its producer, before trace creation.
    let defer_spin = spin_search && config.hold_enabled;
    if (DISCOVER && defer_spin || queue.len() == 1 && spin_search)
        && (key.cursor != 1 || !(0..config.height).any(|y| key.board.row_10(y) == 0x3ff))
        && demand::Demand::compile(config, queue, key.active, key.cursor, key.hold)
            .is_some_and(|goal| !goal.accepts(key.board, damage_state))
    {
        return Ok(0);
    }
    for source in placement_sources(config.hold_enabled, queue, key) {
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled);
        }
        // With an empty reserve and two equal draws, storing and playing
        // the second copy leaves precisely the active copy's continuation
        // language. Pure discovery keeps the earlier active witness. Other
        // searches still account for both histories and their multiplicity.
        if DISCOVER && unconstrained && source.piece == key.active && source.hold_decision == "store" {
            continue;
        }
        *seen_lock_outcomes = SeenLockOutcomes::default();
        // A mobile non-T can never spin. An immobile pose has no legal
        // predecessor above or on either side, so every arrival is a
        // rotation. A single representative suffices in either case.
        // T corner spins still distinguish rotation and kick classes.
        let retain_rotation_evidence = !geometry_only
            && source.piece == PieceKind::T
            && rotation_evidence_affects_result(config.spin_profile, source.piece);
        let measure_immobility =
            !geometry_only && immobility_affects_result(config.spin_profile, source.piece);
        // REN excludes spin profiles and reports ordered lock poses, not
        // the BFS predecessor. It can use the same movement planes as the
        // other modes. Its line-clearing paths coalesce across many queues.
        // Other ordinary searches mostly reuse their opening prefixes.
        let reuse = if DISCOVER {
            target.is_some()
        } else {
            config.mode.is_ren() || key.cursor <= 2
        };
        let locks = if reuse {
            let depth = (key.cursor as usize).saturating_sub(1 + usize::from(key.hold.is_some()));
            reachability.cached_forward_locks(
                key.board,
                source.piece,
                retain_rotation_evidence,
                measure_immobility,
                depth,
            )
        } else {
            reachability.collect_forward_locks(
                key.board,
                source.piece,
                retain_rotation_evidence,
                measure_immobility,
                true,
            )
        };
        generated_locks = generated_locks.saturating_add(locks.len() as u64);
        let (next_piece, next_cursor, next_hold) = next_active(
            queue,
            source.cursor_after_selection,
            source.hold_after_selection,
        );
        let contribution = line_filter.and_then(|filter| {
            filter.contribution(key.board, next_piece?, next_hold, &queue[next_cursor as usize..])
        });
        let continuation_can_reach_target = next_piece.is_some_and(|active| {
            t_spin_acceleration.is_none_or(|acceleration| {
                acceleration.supply_can_reach_target(queue, active, next_cursor, next_hold)
            })
        });
        let demand = next_piece
            .filter(|_| {
                !unconstrained
                    && (!defer_spin
                        || !DISCOVER && next_hold.is_none() && next_cursor as usize == queue.len())
            })
            .and_then(|active| {
                demand::Demand::compile(config, queue, active, next_cursor, next_hold)
            });
        let needs_rotation = spin_search
            && !continuation_can_reach_target
            && config.spin_profile != SpinProfileId::TSpinSimple;
        let needs_clear = config.mode.is_ren()
            || next_piece.is_none()
                && match config.mode {
                    ForwardSearchMode::MaximumDamage => key.cursor != 1 || key.hold.is_some(),
                    ForwardSearchMode::DamageAtLeast(goal) => damage_state.total_damage() < goal,
                    ForwardSearchMode::SpinFinder(target) => target.lines().unwrap_or(0) > 0,
                    ForwardSearchMode::MaximumRen => true,
                };
        for lock in locks.iter().copied() {
            if DISCOVER && footprints.as_ref().is_some_and(|f| !f.admits(lock.mask)) {
                continue;
            }
            if needs_rotation && !lock.evidence.last_action_was_rotation() {
                continue;
            }
            let rotation = canonical_result_rotation(source.piece, lock.rotation);
            // A non-spin arrival fixes the entire outcome for this footprint
            // and source. Deduplicate before compaction, keeping the first pose.
            // Potential spins still enter the regular/mini channels separately.
            let check_spin = !geometry_only && may_spin(spin_profile, source.piece, lock);
            if !check_spin && !seen_lock_outcomes.insert(rotation, lock.x, lock.y, None) {
                continue;
            }
            let placed = key.board.union_for_height(lock.mask, config.height);
            if DISCOVER && contribution.as_ref().is_some_and(|rows| !rows.admits(placed)) {
                continue;
            }
            // Every discovery target comes from a post-clear witness.
            // Any subset of that orientation is also free of full rows.
            let (board_after, cleared_rows, cleared_lines) = if DISCOVER && no_more {
                (placed, 0, 0)
            } else {
                clear_placed_10(config.height, placed)
            };
            if DISCOVER
                && line_filter.is_some_and(|f| !f.admits(board_after, cleared_lines, next_piece))
            {
                continue;
            }
            if needs_clear && cleared_lines == 0 {
                continue;
            }
            if DISCOVER {
                if let Some((t, d)) = multi {
                    if usize::from(cleared_lines) > d
                        || !t.embeds(board_after, d - usize::from(cleared_lines))
                    {
                        continue;
                    }
                } else if after_lock
                    .is_some_and(|filter| !filter.allows(board_after, source.piece, cleared_lines))
                {
                    continue;
                }
            }
            let perfect_clear = board_after.is_empty() && cleared_lines > 0;
            let spin = if check_spin {
                let needs_t_corners = t_spin_acceleration.map_or_else(
                    || t_corners_affect_result(config.spin_profile, source.piece),
                    |acceleration| acceleration.needs_corner_counts(source.piece, lock.evidence),
                );
                let edge = scoring_edge(
                    key.board,
                    config.height,
                    source.piece,
                    lock,
                    cleared_lines,
                    perfect_clear,
                    needs_t_corners,
                );
                let needs_confirmation = t_spin_acceleration.is_none_or(|acceleration| {
                    acceleration.needs_exact_confirmation(
                        source.piece,
                        lock.evidence,
                        lock.immobile,
                        edge.blocked_t_corners(),
                    )
                });
                needs_confirmation
                    .then(|| SpinDetector::detect_scoring_edge_with_profile(edge, spin_profile))
                    .flatten()
            } else {
                None
            };
            if spin.is_none()
                && config.line_clear_policy == ForwardLineClearPolicy::PreserveBackToBack
                && BackToBackPreservationPolicy::new(spin_profile).before_spin_evidence(
                    source.piece,
                    cleared_lines,
                    perfect_clear,
                ) != BeforeSpinEvidenceDecision::Preserves
            {
                continue;
            }
            let matching_spin = match config.mode {
                ForwardSearchMode::SpinFinder(target) => {
                    spin.filter(|event| spin_matches(target, *event))
                }
                ForwardSearchMode::MaximumDamage
                | ForwardSearchMode::DamageAtLeast(_)
                | ForwardSearchMode::MaximumRen => None,
            };
            if matches!(config.mode, ForwardSearchMode::SpinFinder(_))
                && matching_spin.is_none()
                && !continuation_can_reach_target
            {
                continue;
            }
            debug_assert!(spin.is_none_or(|event| event.piece() == source.piece.as_ascii()));
            if check_spin
                && !seen_lock_outcomes.insert(
                    rotation,
                    lock.x,
                    lock.y,
                    spin.map(|event| event.is_mini()),
                )
            {
                continue;
            }
            let damage = TetrioDamageProfile.evaluate(
                damage_state,
                TetrioDamageAction::from_clear(cleared_lines, spin),
                perfect_clear,
            );
            // A threshold result must consume the whole queue. Maximum
            // damage instead accepts the first step and every scoring prefix.
            let child_key = |active| StateKey {
                board: board_after,
                active,
                cursor: next_cursor,
                hold: next_hold,
                combo: damage.state().combo(),
                back_to_back: damage.state().back_to_back(),
            };
            let extend = continuation_can_reach_target
                && demand
                    .as_ref()
                    .is_none_or(|d| d.accepts(board_after, damage.state()))
                // With fixed supply, discard an impossible child on the
                // producing worker, before trace allocation and transfer.
                && (!spin_search
                    || defer_spin
                    || next_cursor as usize >= queue.len()
                    || spin_preimage::possible(config, queue, child_key(next_piece.expect("continuation"))));
            if !extend && matching_spin.is_none() {
                match config.mode {
                    ForwardSearchMode::SpinFinder(_) => continue,
                    ForwardSearchMode::DamageAtLeast(goal)
                        if next_piece.is_some() || damage.state().total_damage() < goal =>
                    {
                        continue
                    }
                    ForwardSearchMode::MaximumDamage
                        if damage.state().total_damage() < u32::from(config.damage_floor)
                            || damage.damage() == 0 && (key.cursor != 1 || key.hold.is_some()) =>
                    {
                        continue
                    }
                    _ => {}
                }
            }
            let step = ForwardPathStep::new(
                source.piece,
                rotation,
                lock.rotation,
                lock.x,
                lock.y,
                source.hold_decision,
                cleared_lines,
                spin.map(|event| (event.piece(), event.is_mini())),
                damage.damage(),
                damage.state().total_damage(),
                lock.mask.words(),
                cleared_rows,
                board_after.words(),
            );
            if let Some(spin) = matching_spin.filter(|_| !DISCOVER || !extend) {
                let spin_action = |step| ExpandedAction::Spin {
                    board: board_after,
                    rotation: lock.rotation,
                    x: lock.x,
                    y: lock.y,
                    piece: PieceKind::from_ascii(spin.piece()).expect("standard spin piece"),
                    mini: spin.is_mini(),
                    lines: spin.lines(),
                    total_damage: damage.state().total_damage(),
                    step,
                };
                if retain_matching_continuations && extend {
                    actions.push(spin_action(step.clone()));
                } else {
                    actions.push(spin_action(step));
                    continue;
                }
            }

            if let Some(active) = next_piece.filter(|_| extend) {
                actions.push(ExpandedAction::Child {
                    key: child_key(active),
                    damage_state: damage.state(),
                    step,
                });
            } else if config.mode.is_damage() {
                actions.push(ExpandedAction::DamageTerminal {
                    board: board_after,
                    total_damage: damage.state().total_damage(),
                    step,
                });
            } else if config.mode.is_ren() {
                actions.push(ExpandedAction::RenTerminal {
                    board: board_after,
                    ren_count: ren_count_from_damage_state(damage.state()),
                    step,
                });
            }
        }
    }
    Ok(generated_locks)
}

fn ren_count_from_damage_state(state: TetrioDamageState) -> u8 {
    // Every accepted REN lock adds four cells and clears at least ten. An
    // initially normalized 24-row field has at most 24 * 9 occupied cells,
    // hence at most 36 consecutive clearing locks, independently of queue
    // length. The byte-sized public REN value is therefore a physical bound.
    u8::try_from(state.combo().unwrap_or(0)).expect("REN is bounded by normalized field area")
}

fn state_index_key(
    mode: ForwardSearchMode,
    state: StoredStateKey,
    damage: TetrioDamageState,
) -> StateIndexKey {
    StateIndexKey {
        state,
        total_damage: if matches!(mode, ForwardSearchMode::DamageAtLeast(_)) {
            damage.total_damage()
        } else {
            0
        },
    }
}

fn rotation_evidence_affects_result(profile: SpinProfileId, piece: PieceKind) -> bool {
    if piece == PieceKind::T {
        matches!(
            profile,
            SpinProfileId::TSpins
                | SpinProfileId::TSpinsPlus
                | SpinProfileId::AllSpin
                | SpinProfileId::AllSpinPlus
                | SpinProfileId::AllMini
                | SpinProfileId::AllMiniPlus
        )
    } else {
        profile.recognizes_non_t_immobile_spins()
    }
}

fn immobility_affects_result(profile: SpinProfileId, piece: PieceKind) -> bool {
    if piece == PieceKind::T {
        profile.allows_immobile_t_fallback()
    } else {
        profile.recognizes_non_t_immobile_spins()
    }
}

fn t_corners_affect_result(profile: SpinProfileId, piece: PieceKind) -> bool {
    piece == PieceKind::T
        && !matches!(
            profile,
            SpinProfileId::Disabled | SpinProfileId::TSpinSimple
        )
}

pub(crate) fn validate_query(query: &ForwardSearchQuery) -> Result<(), ForwardSearchError> {
    if query.build_lines() != ForwardSpinLineRequirement::Any
        && !query
            .guarantee()
            .is_some_and(|g| g.kind == crate::ForwardGuaranteeKind::Build)
    {
        return Err(ForwardSearchError::UnsupportedRuleProfile(
            "line total requires a common build",
        ));
    }
    if query.piece_source().sequence_len() == 0 {
        return Err(ForwardSearchError::EmptyQueue);
    }
    // Both the position and the source ordinal are sent as u32 values.
    // Fail closed on unrepresentable identities before enumerating patterns.
    if u32::try_from(query.piece_source().sequence_len()).is_err()
        || u32::try_from(query.piece_source().pattern_count()).is_err()
    {
        return Err(ForwardSearchError::QueueTooLong);
    }
    query
        .validate_guarantee_supply(query.guarantee())
        .map_err(ForwardSearchError::UnsupportedRuleProfile)?;
    if query.mode().is_ren() {
        if query.initial_combo().is_some() {
            return Err(ForwardSearchError::RenInitialComboUnsupported);
        }
        if query.initial_back_to_back().is_some() {
            return Err(ForwardSearchError::RenInitialBackToBackUnsupported);
        }
        if query.line_clear_policy() != ForwardLineClearPolicy::Any {
            return Err(ForwardSearchError::RenLineClearPolicyUnsupported);
        }
        if query.spin_profile() != SpinProfileId::Disabled {
            return Err(ForwardSearchError::RenSpinProfileMustBeDisabled);
        }
    }
    if !(1..=crate::FORWARD_BOARD_HEIGHT).contains(&query.height()) {
        return Err(ForwardSearchError::InvalidHeight);
    }
    if !query
        .board()
        .fits_cell_count(u16::from(query.height()) * 10)
        .unwrap_or(false)
    {
        return Err(ForwardSearchError::BoardOutsideField);
    }
    if matches!(query.mode(), ForwardSearchMode::SpinFinder(_))
        && query.spin_profile() == SpinProfileId::Disabled
    {
        return Err(ForwardSearchError::SpinProfileDisabled);
    }
    Ok(())
}

fn placement_sources(
    hold_enabled: bool,
    queue: &[PieceKind],
    key: StateKey,
) -> impl Iterator<Item = PlacementSource> {
    let mut sources = [None, None];
    sources[0] = Some(PlacementSource {
        piece: key.active,
        cursor_after_selection: key.cursor,
        hold_after_selection: key.hold,
        hold_decision: "none",
    });
    sources[1] = if !hold_enabled {
        None
    } else {
        match key.hold {
            Some(held) if held != key.active => Some(PlacementSource {
                piece: held,
                cursor_after_selection: key.cursor,
                hold_after_selection: Some(key.active),
                hold_decision: "swap",
            }),
            Some(_) => None,
            None if (key.cursor as usize) < queue.len() => Some(PlacementSource {
                piece: queue[key.cursor as usize],
                cursor_after_selection: key.cursor.saturating_add(1),
                hold_after_selection: Some(key.active),
                hold_decision: "store",
            }),
            None => None,
        }
    };
    sources.into_iter().flatten()
}

fn next_active(
    queue: &[PieceKind],
    cursor: u32,
    hold: Option<PieceKind>,
) -> (Option<PieceKind>, u32, Option<PieceKind>) {
    if let Some(piece) = queue.get(cursor as usize).copied() {
        return (Some(piece), cursor.saturating_add(1), hold);
    }
    hold.map_or((None, cursor, None), |piece| (Some(piece), cursor, None))
}

fn spin_matches(target: ForwardSpinTarget, spin: SpinEvent) -> bool {
    if !target.matches_lines(spin.lines()) {
        return false;
    }
    match target.category() {
        ForwardSpinCategory::Any => true,
        ForwardSpinCategory::T => spin.piece() == 'T',
        ForwardSpinCategory::Other => spin.piece() != 'T',
    }
}

fn spin_group(profile: SpinProfileId, piece: char) -> ForwardSpinGroup {
    match profile {
        SpinProfileId::AllMini | SpinProfileId::AllMiniPlus => {
            if piece == 'T' {
                ForwardSpinGroup::T
            } else {
                ForwardSpinGroup::Other
            }
        }
        SpinProfileId::AllSpin | SpinProfileId::AllSpinPlus => ForwardSpinGroup::Integrated,
        SpinProfileId::Disabled
        | SpinProfileId::TSpinSimple
        | SpinProfileId::TSpins
        | SpinProfileId::TSpinsPlus => ForwardSpinGroup::T,
    }
}

fn canonical_result_rotation(piece: PieceKind, rotation: RotationState) -> RotationState {
    match piece {
        PieceKind::O => RotationState::Zero,
        PieceKind::I | PieceKind::S | PieceKind::Z => match rotation {
            RotationState::Two => RotationState::Zero,
            RotationState::Left => RotationState::Right,
            other => other,
        },
        PieceKind::T | PieceKind::J | PieceKind::L => rotation,
    }
}

pub(crate) fn t_corner_counts(
    board: ForwardBoard,
    height: u8,
    piece: PieceKind,
    rotation: RotationState,
    x: i8,
    y: i8,
) -> (u8, u8) {
    if piece != PieceKind::T {
        return (0, 0);
    }
    let (center_x, center_y) = match rotation {
        RotationState::Zero => (i16::from(x) + 1, i16::from(y)),
        RotationState::Right => (i16::from(x), i16::from(y) + 1),
        RotationState::Two | RotationState::Left => (i16::from(x) + 1, i16::from(y) + 1),
    };
    let blocked = t_blocked_corners(board, height, center_x, center_y);
    let front = match rotation {
        RotationState::Zero => [(-1, 1), (1, 1)],
        RotationState::Right => [(1, -1), (1, 1)],
        RotationState::Two => [(-1, -1), (1, -1)],
        RotationState::Left => [(-1, -1), (-1, 1)],
    };
    let blocked_front = front
        .into_iter()
        .filter(|(dx, dy)| corner_blocked(board, height, center_x + dx, center_y + dy))
        .count() as u8;
    (blocked, blocked_front)
}

fn t_blocked_corners(board: ForwardBoard, height: u8, center_x: i16, center_y: i16) -> u8 {
    [(-1, -1), (1, -1), (-1, 1), (1, 1)]
        .into_iter()
        .filter(|(dx, dy)| corner_blocked(board, height, center_x + dx, center_y + dy))
        .count() as u8
}

fn corner_blocked(board: ForwardBoard, height: u8, x: i16, y: i16) -> bool {
    if !(0..10).contains(&x) || y < 0 {
        return true;
    }
    if y >= i16::from(height) {
        return false;
    }
    board.contains(y as u16 * 10 + x as u16)
}

#[cfg(test)]
mod tests {
    use clearra_core_domain::{
        board::standard_pc_board::Board256Mask, execution_cancellation::ExecutionCancellationToken,
    };
    use clearra_rules::profile::rule_profile::RuleProfileId;
    use clearra_scoring::profile::SpinProfileId;
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

    use super::*;
    use crate::query::ForwardPieceSource;

    #[test]
    fn early_alias_filter_matches_full_scoring_in_physical_order() {
        use SpinProfileId::*;
        let control = ExecutionControl::new(ExecutionCancellationToken::new());
        let mut cfg = ForwardSearchConfig::from_query(&fixed_queue_query(1));
        cfg.height = 8;
        cfg.mode = ForwardSearchMode::DamageAtLeast(0);
        let mut full = ReachabilityWorkspace::new(cfg.height, cfg.rule_profile).unwrap();
        let mut fast = ReachabilityWorkspace::new(cfg.height, cfg.rule_profile).unwrap();
        let mut actions = Vec::new();
        for bits in [0, 0x100005, 0x3fcff, 0x300c0f03e1f8f, 0x280f8ffff8f] {
            let board =
                place_and_clear(10, cfg.height, ForwardBoard::from_words([bits, 0, 0, 0])).0;
            cfg.board = board;
            for piece in PieceKind::STANDARD_TETROMINOES {
                let key = StateKey {
                    board,
                    active: piece,
                    cursor: 1,
                    hold: None,
                    combo: None,
                    back_to_back: None,
                };
                let locks = full.reachable_locks(board, piece, true, true);
                for profile in [
                    Disabled,
                    TSpinSimple,
                    TSpins,
                    TSpinsPlus,
                    AllSpin,
                    AllSpinPlus,
                    AllMini,
                    AllMiniPlus,
                ] {
                    cfg.spin_profile = profile;
                    let policy = BackToBackPreservationPolicy::new(SpinProfile::builtin(profile));
                    for preserve in [false, true] {
                        cfg.line_clear_policy = if preserve {
                            ForwardLineClearPolicy::PreserveBackToBack
                        } else {
                            ForwardLineClearPolicy::Any
                        };
                        let mut seen = HashSet::new();
                        let mut expected = Vec::new();
                        for &lock in locks {
                            let (after, rows, lines) =
                                place_and_clear(10, cfg.height, board.union(lock.mask));
                            let edge = scoring_edge(
                                board,
                                cfg.height,
                                piece,
                                lock,
                                lines,
                                lines > 0 && after.is_empty(),
                                true,
                            );
                            if preserve && !policy.allows(edge) {
                                continue;
                            }
                            let mini = SpinDetector::detect_scoring_edge(edge, profile)
                                .map(|spin| spin.is_mini());
                            if seen.insert((lock.mask, mini)) {
                                expected.push((lock.mask.words(), lock.rotation, rows, mini));
                            }
                        }
                        expand_search_node(
                            cfg,
                            &[piece],
                            key,
                            TetrioDamageState::default(),
                            &control,
                            &mut fast,
                            &mut actions,
                            &mut SeenLockOutcomes::default(),
                        )
                        .unwrap();
                        let actual: Vec<_> = actions
                            .iter()
                            .map(|action| {
                                let ExpandedAction::DamageTerminal { step, .. } = action else {
                                    panic!("one lock must complete the queue")
                                };
                                (
                                    step.placement_mask(),
                                    step.placement_rotation(),
                                    step.cleared_row_mask(),
                                    step.spin().map(|(_, mini)| mini),
                                )
                            })
                            .collect();
                        assert_eq!(
                            actual, expected,
                            "{bits:x} {piece:?} {profile:?} {preserve}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn dense_lock_identity_matches_mask_and_spin_for_every_standard_pose() {
        use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;
        for piece in PieceKind::STANDARD_TETROMINOES {
            let definition = standard_tetromino_registry().get(piece).unwrap();
            let mut dense = SeenLockOutcomes::default();
            let mut reference = HashSet::new();
            for rotation in RotationState::ALL {
                for x in 0..10_i8 {
                    'pose: for y in 0..24_i8 {
                        let mut mask = ForwardBoard::EMPTY;
                        for cell in definition.shape(rotation).cells() {
                            let cx = i16::from(x) + i16::from(cell.x());
                            let cy = i16::from(y) + i16::from(cell.y());
                            if !(0..10).contains(&cx) || !(0..24).contains(&cy) {
                                continue 'pose;
                            }
                            mask.insert((cy * 10 + cx) as u16);
                        }
                        for mini in [None, Some(false), Some(true), None] {
                            assert_eq!(
                                dense.insert(
                                    canonical_result_rotation(piece, rotation),
                                    x,
                                    y,
                                    mini
                                ),
                                reference.insert((mask, mini)),
                                "{piece:?} {rotation:?} {x} {y}"
                            );
                        }
                    }
                }
            }
        }
    }

    fn run(query: ForwardSearchQuery) -> ForwardSearchReport {
        let token = ExecutionCancellationToken::new();
        let control = ExecutionControl::new(token);
        ForwardSearchSession::new(query)
            .expect("session")
            .run_to_completion(&control)
            .expect("search")
    }

    fn fixed_queue_query(queue_len: usize) -> ForwardSearchQuery {
        ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            vec![PieceKind::O; queue_len],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        )
    }

    fn fixed_pattern_query(queue_len: usize) -> ForwardSearchQuery {
        let expression = QueuePatternExpression::parse(&"I".repeat(queue_len), 1)
            .expect("single concrete pattern");
        ForwardSearchQuery::new_with_source(
            Board256Mask::EMPTY,
            4,
            ForwardPieceSource::pattern(expression),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::default()),
        )
    }

    fn ren_query(
        board: Board256Mask,
        height: u8,
        queue: Vec<PieceKind>,
        hold: bool,
    ) -> ForwardSearchQuery {
        ForwardSearchQuery::new(
            board,
            height,
            queue,
            hold,
            RuleProfileId::SrsPlus,
            SpinProfileId::Disabled,
            None,
            None,
            ForwardSearchMode::MaximumRen,
        )
    }

    fn rows_missing_left_cell(row_count: u8) -> Board256Mask {
        let mut words = [0_u64; 4];
        for y in 0..row_count {
            for x in 1_u16..10 {
                let index = u16::from(y) * 10 + x;
                words[usize::from(index / 64)] |= 1_u64 << (index % 64);
            }
        }
        Board256Mask::from_words(words)
    }

    fn compact_o_step(x: i8) -> TraceStep {
        TraceStep {
            piece: PieceKind::O,
            rotation: RotationState::Zero,
            x,
            y: 0,
            hold: TraceHoldDecision::None,
            cleared_lines: 0,
            spin: None,
            damage: 0,
        }
    }

    fn push_trace_choice(
        session: &mut ForwardQueueSession,
        parent_head: u32,
        left_x: i8,
        right_x: i8,
    ) -> u32 {
        let left = session.trace.push(TraceNode {
            parent_head,
            next_or_count: NO_TRACE,
            step: compact_o_step(left_x),
        });
        let right = session.trace.push(TraceNode {
            parent_head,
            next_or_count: NO_TRACE,
            step: compact_o_step(right_x),
        });
        session.trace.get_mut(left).next_or_count = right;
        left
    }

    #[test]
    fn compact_selection_matches_full_step_order_and_damage_identity() {
        let config = ForwardSearchConfig::from_query(&fixed_queue_query(2));
        let session = ForwardQueueSession::new(config, vec![PieceKind::O; 2], 0);
        let control = ExecutionControl::default();
        let mut paths = vec![vec![compact_o_step(0)]];
        for piece in PieceKind::STANDARD_TETROMINOES {
            for rotation in RotationState::ALL {
                let mut step = TraceStep {
                    piece,
                    rotation,
                    ..compact_o_step(4)
                };
                paths.push(vec![step, compact_o_step(0)]);
                step.hold = TraceHoldDecision::Store;
                paths.push(vec![step, compact_o_step(0)]);
                step.spin = Some((piece, true));
                step.damage = 2;
                paths.push(vec![step, compact_o_step(0)]);
            }
        }
        let full: Vec<_> = paths
            .iter()
            .map(|p| session.materialize_reverse_path(p, &control).unwrap())
            .collect();
        for (i, left) in paths.iter().enumerate() {
            for (j, right) in paths.iter().enumerate() {
                assert_eq!(compare_spin_paths(left, right), full[i].cmp(&full[j]));
            }
            for (step, visible) in left.iter().rev().zip(&full[i]) {
                assert_eq!(
                    step.outcome_key(),
                    (
                        visible.piece(),
                        visible.rotation(),
                        visible.x(),
                        visible.y(),
                        visible.hold_decision(),
                        visible.cleared_lines(),
                        visible.spin(),
                        visible.damage(),
                    )
                );
            }
        }
    }

    #[test]
    fn trace_reconstruction_preserves_parent_chain_order() {
        let query = fixed_queue_query(1);
        let config = ForwardSearchConfig::from_query(&query);
        let mut session = ForwardQueueSession::new(config, vec![PieceKind::O], 0);
        let parents = push_trace_choice(&mut session, NO_TRACE, 0, 2);
        let terminal = session.trace.push(TraceNode {
            parent_head: parents,
            next_or_count: NO_TRACE,
            step: compact_o_step(4),
        });
        let control = ExecutionControl::default();
        let mut paths = Vec::new();

        session
            .for_each_reconstructed_path(terminal, &control, |path| {
                paths.push(path.iter().map(ForwardPathStep::x).collect::<Vec<_>>());
                Ok(())
            })
            .expect("reconstruct paths");

        assert_eq!(paths, vec![vec![0, 4], vec![2, 4]]);
    }

    #[test]
    fn spin_terminal_identity_folds_multi_parent_paths_into_exact_evidence() {
        let queue = vec![PieceKind::O, PieceKind::O, PieceKind::T];
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            queue.clone(),
            true,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::default()),
        );
        let config = ForwardSearchConfig::from_query(&query);
        let mut session = ForwardQueueSession::new(config, queue, 0);
        let board = trace_placement(PieceKind::O, RotationState::Zero, 0, 0)
            .union(trace_placement(PieceKind::O, RotationState::Zero, 2, 0));
        let key = StateKey {
            board,
            active: PieceKind::T,
            cursor: 3,
            hold: None,
            combo: None,
            back_to_back: None,
        };
        let control = ExecutionControl::default();
        // The first witness must survive even when a later arrival has a smaller x.
        for (first, second) in [(2, 0), (0, 2)] {
            let mut path = session
                .materialize_reverse_path(
                    &[compact_o_step(second), compact_o_step(first)],
                    &control,
                )
                .expect("two placements")
                .into_iter();
            let parent = session.push_prefix_trace(TraceChain::EMPTY, path.next().unwrap());
            session.insert_child(
                key,
                TetrioDamageState::new(None, None),
                TraceChain::singleton(parent),
                path.next().unwrap(),
            );
        }
        assert_eq!(session.next.len(), 1);
        assert_eq!(session.trace.len, 3);
        let parents = session.next[0].traces.head;
        let terminal = session.trace.push(TraceNode {
            parent_head: parents,
            next_or_count: NO_TRACE,
            step: TraceStep {
                piece: PieceKind::T,
                rotation: RotationState::Zero,
                x: 4,
                y: 0,
                hold: TraceHoldDecision::None,
                cleared_lines: 0,
                spin: Some((PieceKind::T, false)),
                damage: 0,
            },
        });
        session.record_spin_outcome(
            board.union(trace_placement(PieceKind::T, RotationState::Zero, 4, 0)),
            RotationState::Zero,
            4,
            0,
            PieceKind::T,
            false,
            0,
            terminal,
            0,
        );

        let report = session
            .build_report(&ExecutionControl::default())
            .expect("spin report");

        assert_eq!(report.outcomes().len(), 1);
        assert_eq!(report.outcomes()[0].evidence_path_count(), "2");
        assert!(report.outcomes()[0].evidence_complete());
        assert_eq!(report.outcomes()[0].path().len(), 3);
        assert_eq!(report.outcomes()[0].path()[0].x(), 2);

        // A distinct terminal trace for the same outcome contributes its
        // whole weight and competes with the previous first-parent path.
        let mut held = compact_o_step(0);
        held.hold = TraceHoldDecision::Store;
        let mut swapped = compact_o_step(2);
        swapped.hold = TraceHoldDecision::Swap;
        let mut path = session
            .materialize_reverse_path(&[session.trace.get(terminal).step, swapped, held], &control)
            .expect("held route")
            .into_iter();
        let first = session.push_prefix_trace(TraceChain::EMPTY, path.next().unwrap());
        let second = session.push_prefix_trace(TraceChain::singleton(first), path.next().unwrap());
        let alternate = session.push_trace(TraceChain::singleton(second), path.next().unwrap());
        session.record_spin_outcome(
            board.union(trace_placement(PieceKind::T, RotationState::Zero, 4, 0)),
            RotationState::Zero,
            4,
            0,
            PieceKind::T,
            false,
            0,
            alternate,
            0,
        );
        let report = session.build_report(&control).expect("merged spin report");
        assert_eq!(report.outcomes().len(), 1);
        assert_eq!(report.outcomes()[0].evidence_path_count(), "3");
        assert_eq!(report.outcomes()[0].path()[0].x(), 0);
        assert_eq!(report.outcomes()[0].path()[0].hold_decision(), "store");
    }

    #[test]
    fn spin_prefix_counts_promote_and_propagate_beyond_u128() {
        let mut arena = TraceArena::default();
        let mut parent = NO_TRACE;
        for _ in 0..128 {
            let trace = arena.push(TraceNode {
                parent_head: parent,
                next_or_count: 0,
                step: compact_o_step(0),
            });
            arena.merge_spin_prefix(trace, parent);
            arena.merge_spin_prefix(trace, parent);
            parent = trace;
        }
        let mut sum = ExactPathCount::default();
        arena.add_spin_weight(&mut sum, parent);
        assert_eq!(sum.decimal(), "340282366920938463463374607431768211456");
    }

    #[test]
    fn exact_path_count_does_not_saturate_machine_integers() {
        let mut count = ExactPathCount { limbs: vec![1] };
        for _ in 0..128 {
            let previous = count.clone();
            count.add_assign(&previous);
        }
        assert_eq!(count.decimal(), "340282366920938463463374607431768211456");
    }

    #[test]
    fn cancellation_bounds_exponential_trace_dag_materialization() {
        let query = fixed_queue_query(1);
        let config = ForwardSearchConfig::from_query(&query);
        let mut session = ForwardQueueSession::new(config, vec![PieceKind::O], 0);
        let mut parents = push_trace_choice(&mut session, NO_TRACE, 0, 2);
        for _ in 0..39 {
            parents = push_trace_choice(&mut session, parents, 0, 2);
        }
        let terminal = session.trace.push(TraceNode {
            parent_head: parents,
            next_or_count: NO_TRACE,
            step: compact_o_step(4),
        });
        let token = ExecutionCancellationToken::new();
        let cancellation = token.handle();
        let control = ExecutionControl::new(token);
        let mut materialized = 0_usize;

        let result = session.for_each_reconstructed_path(terminal, &control, |_| {
            materialized += 1;
            cancellation.cancel();
            Ok(())
        });

        assert_eq!(result, Err(ForwardSearchError::Cancelled));
        assert_eq!(materialized, 1);
    }

    #[test]
    fn fixed_and_pattern_cursors_advance_past_a_short_word() {
        let len = usize::from(u16::MAX) + 1;
        assert!(ForwardSearchSession::new(fixed_queue_query(len)).is_ok());
        assert!(ForwardSearchSession::new(fixed_pattern_query(len)).is_ok());
        let queue = vec![PieceKind::I; len];
        let next = next_active(&queue, u32::from(u16::MAX), Some(PieceKind::O));
        assert_eq!(next, (Some(PieceKind::I), len as u32, Some(PieceKind::O)));
        assert_eq!(
            next_active(&queue, next.1, next.2),
            (Some(PieceKind::O), len as u32, None)
        );
    }

    #[test]
    fn completed_layers_promote_only_proven_damage_and_keep_ties() {
        let q = fixed_queue_query(4);
        let config = ForwardSearchConfig::from_query(&q);
        for (old, best, expected) in [(4, 2, 4), (0, 1, 0), (3, 12, 12), (0, 300, 255)] {
            let mut session = ForwardQueueSession::new(config, vec![PieceKind::O; 4], 0);
            session.config.damage_floor = old;
            session.maximum_damage = Some(best);
            session.advance_layer();
            assert_eq!(session.config.damage_floor, expected);
        }
    }

    #[test]
    fn fixed_queue_forward_damage_search_returns_a_real_terminal_path() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            8,
            vec![PieceKind::I, PieceKind::O],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        let report = run(query);
        assert_eq!(report.maximum_damage(), Some(0));
        assert!(report.complete());
        assert!(!report.outcomes().is_empty());
        assert!(report
            .outcomes()
            .iter()
            .all(|outcome| outcome.path().len() == 1));
    }

    #[test]
    fn damage_search_preserves_all_distinct_routes_tied_for_the_maximum() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            8,
            vec![PieceKind::O],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );

        let report = run(query);
        assert_eq!(report.maximum_damage(), Some(0));
        assert!(report.outcomes().len() > 1);
        let routes = report
            .outcomes()
            .iter()
            .map(|outcome| {
                let step = &outcome.path()[0];
                (step.rotation(), step.x(), step.y())
            })
            .collect::<HashSet<_>>();
        assert_eq!(routes.len(), report.outcomes().len());
    }

    #[test]
    fn hold_store_consumes_the_next_queue_piece_without_reordering_source_state() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            8,
            vec![PieceKind::T, PieceKind::I],
            true,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        let report = run(query);
        assert!(report
            .outcomes()
            .iter()
            .all(|outcome| outcome.path().len() == 1));
        assert!(report.outcomes()[0]
            .path()
            .iter()
            .all(|step| matches!(step.hold_decision(), "none" | "store" | "swap")));
    }

    #[test]
    fn spin_finder_rejects_disabled_spin_profile() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            8,
            vec![PieceKind::T],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::Disabled,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::default()),
        );
        assert!(matches!(
            ForwardSearchSession::new(query),
            Err(ForwardSearchError::SpinProfileDisabled)
        ));
    }

    #[test]
    fn forward_damage_search_scores_a_real_double() {
        let row_without_left_cell = ((1_u64 << 10) - 1) & !1_u64;
        let board = row_without_left_cell | (row_without_left_cell << 10);
        let query = ForwardSearchQuery::new(
            Board256Mask::from_words([board, 0, 0, 0]),
            4,
            vec![PieceKind::I],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );

        let report = run(query);
        assert_eq!(report.maximum_damage(), Some(1));
        assert_eq!(report.outcomes()[0].path()[0].cleared_lines(), 2);
    }

    #[test]
    fn damage_threshold_preserves_lower_scoring_terminal_routes() {
        let row_without_left_cell = ((1_u64 << 10) - 1) & !1_u64;
        let board = row_without_left_cell | (row_without_left_cell << 10);
        let report = run(ForwardSearchQuery::new(
            Board256Mask::from_words([board, 0, 0, 0]),
            4,
            vec![PieceKind::I],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::DamageAtLeast(0),
        ));

        let damages = report
            .outcomes()
            .iter()
            .map(ForwardSearchOutcome::total_damage)
            .collect::<HashSet<_>>();
        assert_eq!(report.maximum_damage(), Some(1));
        assert!(damages.contains(&0));
        assert!(damages.contains(&1));
    }

    #[test]
    fn damage_search_finds_the_oljtt_eight_damage_fixture_without_hold() {
        let board = 0x38f_u64
            | (0x387_u64 << 10)
            | (0x303_u64 << 20)
            | (0x303_u64 << 30)
            | (0x300_u64 << 40);
        let query = ForwardSearchQuery::new(
            Board256Mask::from_words([board, 0, 0, 0]),
            8,
            vec![
                PieceKind::O,
                PieceKind::L,
                PieceKind::J,
                PieceKind::T,
                PieceKind::T,
            ],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );

        let report = run(query);
        assert_eq!(report.maximum_damage(), Some(8));
        assert_eq!(report.outcomes().len(), 1);
        assert!(report
            .outcomes()
            .iter()
            .all(|outcome| outcome.total_damage() == 8));
        assert!(report
            .outcomes()
            .iter()
            .all(|outcome| outcome.path().len() == 5));
        assert_eq!(report.outcomes()[0].path()[0].piece(), PieceKind::O);
        assert_eq!(
            report.outcomes()[0].path()[0].rotation(),
            RotationState::Zero
        );
    }

    #[test]
    fn spin_finder_reports_a_reachable_zero_line_t_spin() {
        let blockers = (1_u64 << 0) | (1_u64 << 2) | (1_u64 << 20);
        let query = ForwardSearchQuery::new(
            Board256Mask::from_words([blockers, 0, 0, 0]),
            4,
            vec![PieceKind::T],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::default()),
        );

        let report = run(query);
        assert!(!report.outcomes().is_empty());
        assert!(report
            .outcomes()
            .iter()
            .all(|outcome| outcome.spin_piece() == Some(PieceKind::T)));
    }

    #[test]
    fn spin_result_grouping_follows_the_selected_profile() {
        assert_eq!(spin_group(SpinProfileId::AllMini, 'T'), ForwardSpinGroup::T);
        assert_eq!(
            spin_group(SpinProfileId::AllMiniPlus, 'J'),
            ForwardSpinGroup::Other
        );
        assert_eq!(
            spin_group(SpinProfileId::AllSpin, 'T'),
            ForwardSpinGroup::Integrated
        );
        assert_eq!(
            spin_group(SpinProfileId::AllSpinPlus, 'L'),
            ForwardSpinGroup::Integrated
        );
    }

    #[test]
    fn all_mini_rejects_open_roof_non_t_rotation() {
        let right_blockers = (1_u64 << 2) | (1_u64 << 12);
        let query = ForwardSearchQuery::new(
            Board256Mask::from_words([right_blockers, 0, 0, 0]),
            4,
            vec![PieceKind::O],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::new(
                Some(0),
                ForwardSpinCategory::Other,
            )),
        );

        let report = run(query);
        assert!(report.outcomes().is_empty());
    }

    #[test]
    fn spin_finder_runs_each_concrete_pattern_as_an_exact_queue() {
        let t_spin_blockers = (1_u64 << 0) | (1_u64 << 2) | (1_u64 << 20);
        let pattern = QueuePatternExpression::parse("[OT]", 8).expect("pattern");
        let query = ForwardSearchQuery::new_with_source(
            Board256Mask::from_words([t_spin_blockers, 0, 0, 0]),
            4,
            ForwardPieceSource::pattern(pattern),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::new(
                Some(0),
                ForwardSpinCategory::Any,
            )),
        );

        let report = run(query);
        assert!(report.outcomes().iter().any(|outcome| {
            outcome.source_queue() == [PieceKind::T]
                && outcome.source_pattern_index() < 2
                && outcome.spin_piece() == Some(PieceKind::T)
        }));
    }

    #[test]
    fn spin_and_damage_accept_patterns_and_preserve_queue_identity() {
        let long_pattern = QueuePatternExpression::parse("IOTSZLJIO", 8).expect("pattern");
        let long_query = ForwardSearchQuery::new_with_source(
            Board256Mask::EMPTY,
            8,
            ForwardPieceSource::pattern(long_pattern),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::default()),
        );
        assert!(ForwardSearchSession::new(long_query).is_ok());

        let damage_pattern = QueuePatternExpression::parse("[TI]", 8).expect("pattern");
        let damage_query = ForwardSearchQuery::new_with_source(
            Board256Mask::EMPTY,
            8,
            ForwardPieceSource::pattern(damage_pattern),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        let source = damage_query.piece_source().clone();
        let damage = run(damage_query);
        for i in 0..source.pattern_count() {
            let sequence = source.sequence_at(i);
            assert!(damage
                .outcomes()
                .iter()
                .any(|o| o.source_pattern_index() == i as u32 && o.source_queue() == sequence));
        }
    }

    #[test]
    fn ren_normalizes_initial_completed_rows_without_counting_them() {
        let report = run(ren_query(
            Board256Mask::from_words([0x3ff, 0, 0, 0]),
            4,
            vec![PieceKind::I],
            false,
        ));

        assert_eq!(report.initial_board(), [0; 4]);
        assert_eq!(report.maximum_ren(), None);
        assert!(report.outcomes().is_empty());
    }

    #[test]
    fn ren_requires_the_first_lock_to_clear_and_counts_multiline_locks_once() {
        let no_clear = run(ren_query(Board256Mask::EMPTY, 4, vec![PieceKind::I], false));
        assert_eq!(no_clear.maximum_ren(), None);

        let report = run(ren_query(
            rows_missing_left_cell(8),
            8,
            vec![PieceKind::I, PieceKind::I],
            false,
        ));
        assert_eq!(report.maximum_ren(), Some(1));
        assert_eq!(report.maximum_damage(), None);
        assert!(!report.outcomes().is_empty());
        assert!(report.outcomes().iter().all(|outcome| {
            outcome.ren_count() == Some(1)
                && outcome.path().len() == 2
                && outcome.path().iter().all(|step| step.cleared_lines() == 4)
        }));
    }

    #[test]
    fn ren_hold_starts_empty_and_can_diverge_from_no_hold() {
        let board = rows_missing_left_cell(4);
        let without_hold = run(ren_query(board, 4, vec![PieceKind::O, PieceKind::I], false));
        let with_hold = run(ren_query(board, 4, vec![PieceKind::O, PieceKind::I], true));

        assert_eq!(without_hold.maximum_ren(), None);
        assert_eq!(with_hold.maximum_ren(), Some(0));
        assert!(with_hold
            .outcomes()
            .iter()
            .any(|outcome| outcome.path()[0].hold_decision() == "store"));
    }

    #[test]
    fn ren_accepts_long_queues_and_processes_each_pattern_independently() {
        assert!(ForwardSearchSession::new(ren_query(
            Board256Mask::EMPTY,
            4,
            vec![PieceKind::I; usize::from(u16::MAX) + 1],
            true,
        ))
        .is_ok());

        let expression = QueuePatternExpression::parse("[IO]!", 2).expect("pattern");
        let pattern_query = ForwardSearchQuery::new_with_source(
            rows_missing_left_cell(4),
            4,
            ForwardPieceSource::pattern(expression),
            true,
            RuleProfileId::SrsPlus,
            SpinProfileId::Disabled,
            None,
            None,
            ForwardSearchMode::MaximumRen,
        );
        let report = run(pattern_query);
        assert_eq!(report.maximum_ren(), Some(0));
        for i in 0..2 {
            assert!(report
                .outcomes()
                .iter()
                .any(|o| o.source_pattern_index() == i));
        }
    }
}
// SRP rationale: this module has one behavior-level change reason: exact forward lock-search state expansion and canonical output.
