use std::{
    collections::{BTreeSet, VecDeque},
    sync::Arc,
};

use clearra_core_domain::{
    execution_cancellation::ExecutionControl,
    piece::{piece_kind::PieceKind, rotation::RotationState},
};
use clearra_rules::profile::rule_profile::RuleProfileId;
use clearra_scoring::{damage::TetrioDamageState, profile::SpinProfileId};

use crate::{
    board::ForwardBoard,
    query::{
        ForwardLineClearPolicy, ForwardSearchMode, ForwardSearchQuery, ForwardSpinCategory,
        ForwardSpinLineRequirement, ForwardSpinTarget,
    },
    reachability::ReachabilityWorkspace,
    result::{
        compare_canonical_outcomes, ForwardPathStep, ForwardSearchOutcome, ForwardSearchReport,
        ForwardSpinGroup,
    },
    search::discovery::distributed::{FieldPartitions, FieldTask},
    search::{
        expand_search_node, validate_query, ExpandedAction, ForwardQueueSession,
        ForwardSearchConfig, ForwardSearchError, SeenLockOutcomes, StateKey,
    },
};

mod field_wire;

const INIT_MAGIC: u32 = u32::from_le_bytes(*b"FWIN");
const TASK_MAGIC: u32 = u32::from_le_bytes(*b"FWTK");
const RESULT_MAGIC: u32 = u32::from_le_bytes(*b"FWRS");
// v16 permits proved attack floors above the speculative first-bag ceiling.
const WIRE_VERSION: u32 = 16;
// Minimum wire sizes with an empty board (one mask byte) and no spin.
const MIN_ACTION_BYTES: usize = 1 + 1 + 1 + 11; // REN tag, board, REN, action step
const MIN_OUTCOME_BYTES: usize = 4 + 4 + 1 + 1 + 4 + 4 + 5 + 1 + 4;
const MIN_STEP_BYTES: usize = 8 + 8 + 1 + 4 + 1;
const MAX_FIXED_TASKS_PER_BATCH: usize = 32;
const MIN_LAYERED_QUEUE_LEN: usize = 4;
// An independent item is a complete queue, much larger than a frontier node.
// Amortize worker handoffs without retaining an unbounded set of reports.
const MAX_PATTERN_TASKS_PER_BATCH: usize = 8;
const PATTERN_REORDER_WAVES: usize = 2;
const MAX_REORDER_BATCHES_PER_WORKER: usize = 4;
pub(crate) const TARGET_ADAPTIVE_BATCHES_PER_WORKER: usize = 8;

#[derive(Clone, Copy, Eq, PartialEq)]
enum BatchTransport {
    Native,
    Encoded,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ForwardParallelBatchPolicy {
    /// Preserves the original fixed 32-task production batches.
    Fixed,
    /// Keeps more independent batches available than compute workers so a
    /// slow expansion cannot strand the rest of the pool behind one coarse
    /// final batch.
    #[default]
    Adaptive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForwardParallelProduce {
    Pending,
    Batch,
    Completed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ForwardParallelProgress {
    pub visited_states: u64,
    pub generated_locks: u64,
    pub tasks_dispatched: u64,
    pub tasks_completed: u64,
    pub outstanding_tasks: usize,
    pub layer_index: usize,
    pub layer_count: usize,
    pub layer_done: usize,
    pub layer_total: usize,
    pub patterns_completed: usize,
    pub pattern_count: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForwardParallelError {
    Search(ForwardSearchError),
    InvalidWire(&'static str),
    InvalidState(&'static str),
}

impl ForwardParallelError {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Search(ForwardSearchError::EmptyQueue) => "forward_search_empty_queue",
            Self::Search(ForwardSearchError::QueueTooLong) => "forward_search_queue_too_long",
            Self::Search(ForwardSearchError::InvalidHeight) => "forward_search_invalid_height",
            Self::Search(ForwardSearchError::BoardOutsideField) => {
                "forward_search_board_outside_field"
            }
            Self::Search(ForwardSearchError::RenInitialComboUnsupported) => {
                "forward_ren_initial_combo_unsupported"
            }
            Self::Search(ForwardSearchError::RenInitialBackToBackUnsupported) => {
                "forward_ren_initial_back_to_back_unsupported"
            }
            Self::Search(ForwardSearchError::RenLineClearPolicyUnsupported) => {
                "forward_ren_line_clear_policy_unsupported"
            }
            Self::Search(ForwardSearchError::RenSpinProfileMustBeDisabled) => {
                "forward_ren_spin_profile_must_be_disabled"
            }
            Self::Search(ForwardSearchError::SpinProfileDisabled) => {
                "forward_search_spin_profile_disabled"
            }
            Self::Search(ForwardSearchError::UnsupportedRuleProfile(reason)) => reason,
            Self::Search(ForwardSearchError::Cancelled) => "forward_search_cancelled",
            Self::InvalidWire(reason) | Self::InvalidState(reason) => reason,
        }
    }
}

impl From<ForwardSearchError> for ForwardParallelError {
    fn from(value: ForwardSearchError) -> Self {
        Self::Search(value)
    }
}

pub struct ForwardParallelCoordinator {
    config: ForwardSearchConfig,
    state: CoordinatorState,
    next_task_id: u64,
    next_absorb_task_id: u64,
    max_outstanding_tasks: usize,
    parallel_workers: usize,
    batch_policy: ForwardParallelBatchPolicy,
    progress: ForwardParallelProgress,
}

enum CoordinatorState {
    Fields {
        source: Arc<ForwardSearchQuery>,
        partitions: Box<FieldPartitions>,
        pending: BTreeSet<u64>,
    },
    Fixed(FixedCoordinator),
    Pattern(PatternCoordinator),
}

// Task IDs form one contiguous interval. Pending input identity and its
// optional result therefore share a single slot until ordered retirement.
// The dispatch window bounds memory even if the oldest worker is delayed.
type PendingTasks = VecDeque<(usize, Option<WireResult>)>;

struct FixedCoordinator {
    session: ForwardQueueSession,
    pending: PendingTasks,
}

struct PatternCoordinator {
    query: ForwardSearchQuery,
    layered: bool,
    next_pattern: usize,
    active_session: Option<ForwardQueueSession>,
    pending: PendingTasks,
    completed: usize,
    peak_frontier: usize,
    outcomes: Vec<ForwardSearchOutcome>,
}

impl PatternCoordinator {
    // Pending tasks retire in increasing source ordinal. The source ordinal
    // is the first canonical comparison key, so different runs can never
    // interleave or deduplicate one another. Merge as each becomes ready.
    fn commit_report(
        &mut self,
        index: usize,
        mut report: ForwardSearchReport,
        control: &ExecutionControl,
    ) -> Result<(), ForwardParallelError> {
        if index != self.completed {
            return Err(ForwardParallelError::InvalidState(
                "forward_parallel_pattern_out_of_order",
            ));
        }
        let base = self.outcomes.len() as u64;
        for (i, outcome) in report.outcomes_mut().iter_mut().enumerate() {
            if control.is_cancelled() {
                return Err(ForwardSearchError::Cancelled.into());
            }
            if outcome.source_pattern_index() as usize != index {
                return Err(ForwardParallelError::InvalidWire(
                    "forward_parallel_pattern_identity_mismatch",
                ));
            }
            outcome.assign_id(base + i as u64 + 1);
        }
        self.peak_frontier = self.peak_frontier.max(report.peak_frontier());
        if self.outcomes.is_empty() && report.outcomes().len() > 1 {
            self.outcomes = std::mem::take(report.outcomes_mut());
        } else {
            self.outcomes.append(report.outcomes_mut());
        }
        self.completed += 1;
        Ok(())
    }
}

enum WireTask {
    Field {
        id: u64,
        task: Box<FieldTask>,
    },
    Expand {
        id: u64,
        key: StateKey,
        damage: TetrioDamageState,
        damage_floor: u8,
        fuse_terminal: bool,
    },
    Pattern {
        id: u64,
        pattern_index: usize,
        queue: Vec<PieceKind>,
    },
    ExpandPattern {
        id: u64,
        pattern_index: usize,
        key: StateKey,
        damage: TetrioDamageState,
        damage_floor: u8,
        fuse_terminal: bool,
    },
}

enum WireResult {
    Field {
        id: u64,
        report: ForwardSearchReport,
    },
    Expansion {
        id: u64,
        generated_locks: u64,
        // Workers can count empty fused tails without shipping a trace.
        folded_terminal_states: u64,
        actions: Vec<ExpandedAction>,
    },
    Pattern {
        id: u64,
        report: ForwardSearchReport,
    },
}

impl WireResult {
    const fn id(&self) -> u64 {
        match self {
            Self::Expansion { id, .. } | Self::Pattern { id, .. } | Self::Field { id, .. } => *id,
        }
    }
}

/// Move-only work packets for hosts whose workers share the same address space.
/// The byte protocol below is a transport adapter for the same packets.
#[derive(Default)]
pub struct ForwardParallelBatch(Vec<WireTask>);

pub struct ForwardParallelResult(Vec<WireResult>);

/// Immutable queues are shared across native workers. Search scratch is private.
#[derive(Clone)]
pub struct ForwardParallelWorkerInitialization {
    fields: Option<Arc<ForwardSearchQuery>>,
    config: ForwardSearchConfig,
    fixed_queue: Option<Arc<[PieceKind]>>,
    pattern_queues: Arc<[Vec<PieceKind>]>,
    bag_cache: Option<crate::search::discovery::BagCache>,
}

pub struct ForwardParallelWorker {
    pending_field: Option<u64>,
    fields: Option<Box<FieldPartitions>>,
    initialization: ForwardParallelWorkerInitialization,
    reachability: ReachabilityWorkspace,
    actions: Vec<ExpandedAction>,
    seen_lock_outcomes: SeenLockOutcomes,
    visited_states: u64,
    generated_locks: u64,
    completed_tasks: u64,
}

impl ForwardParallelCoordinator {
    pub fn is_worthwhile(query: &ForwardSearchQuery, workers: usize) -> bool {
        if workers < 2 {
            return false;
        }
        if query.guarantee().is_some() {
            // A field task owns locks, not source ranks. A fixed pair and
            // both orders of the same pair can expose the same wide frontier.
            return query.piece_source().sequence_len() >= 2;
        }
        // Fixed sources have one rank. A singleton pattern can expose the
        // very same frontier, irrespective of its input spelling.
        let source = query.piece_source();
        let length = source.sequence_len();
        length >= MIN_LAYERED_QUEUE_LEN || source.pattern_count().saturating_mul(length) >= 6
    }

    pub fn new(
        query: ForwardSearchQuery,
        worker_count: usize,
    ) -> Result<Self, ForwardParallelError> {
        Self::new_with_batch_policy(query, worker_count, ForwardParallelBatchPolicy::Adaptive)
    }

    pub fn new_with_batch_policy(
        query: ForwardSearchQuery,
        worker_count: usize,
        batch_policy: ForwardParallelBatchPolicy,
    ) -> Result<Self, ForwardParallelError> {
        validate_query(&query)?;
        let config = ForwardSearchConfig::from_query(&query);
        let state = if query.guarantee().is_some() {
            CoordinatorState::Fields {
                partitions: Box::new(FieldPartitions::coordinator(&query, worker_count)?),
                source: Arc::new(query),
                pending: BTreeSet::new(),
            }
        } else if query.piece_source().is_pattern() {
            let layered = !(config.representative_per_queue
                && query.piece_source().sequence_len() == 7)
                && should_layer_pattern_search(
                    query.piece_source().sequence_len(),
                    query.piece_source().pattern_count(),
                    worker_count,
                );
            let active_session = layered
                .then(|| ForwardQueueSession::new(config, query.piece_source().sequence_at(0), 0));
            CoordinatorState::Pattern(PatternCoordinator {
                query,
                layered,
                next_pattern: usize::from(layered),
                active_session,
                pending: PendingTasks::new(),
                completed: 0,
                peak_frontier: 0,
                outcomes: Vec::new(),
            })
        } else {
            let queue = query.piece_source().sequence_at(0);
            CoordinatorState::Fixed(FixedCoordinator {
                session: ForwardQueueSession::new(config, queue, 0),
                pending: PendingTasks::new(),
            })
        };
        let parallel_workers = worker_count.max(1);
        let window_per_worker = match &state {
            CoordinatorState::Fields { .. } => MAX_REORDER_BATCHES_PER_WORKER,
            CoordinatorState::Pattern(pattern) if !pattern.layered => {
                if batch_policy == ForwardParallelBatchPolicy::Adaptive {
                    let steady = adaptive_batch_capacity(
                        pattern.query.piece_source().pattern_count(),
                        parallel_workers.saturating_mul(TARGET_ADAPTIVE_BATCHES_PER_WORKER),
                        MAX_PATTERN_TASKS_PER_BATCH,
                    );
                    (steady * PATTERN_REORDER_WAVES).max(MAX_REORDER_BATCHES_PER_WORKER)
                } else {
                    MAX_REORDER_BATCHES_PER_WORKER
                }
            }
            CoordinatorState::Fixed(_) | CoordinatorState::Pattern(_) => {
                MAX_FIXED_TASKS_PER_BATCH * MAX_REORDER_BATCHES_PER_WORKER
            }
        };
        let max_outstanding_tasks = parallel_workers.saturating_mul(window_per_worker);
        Ok(Self {
            config,
            state,
            next_task_id: 1,
            next_absorb_task_id: 1,
            max_outstanding_tasks,
            parallel_workers,
            batch_policy,
            progress: ForwardParallelProgress::default(),
        })
    }

    pub fn field_roots(&self) -> bool {
        matches!(self.state, CoordinatorState::Fields { .. })
    }

    /// The host may sleep only when a dispatched result is required for
    /// further production. A pass restart with no pending work must run
    /// locally. An out-of-order reply still leaves the oldest task live.
    pub fn waiting_for_results(&self) -> bool {
        let outstanding = self.outstanding_tasks();
        if outstanding == 0 {
            return false;
        }
        if outstanding >= self.max_outstanding_tasks {
            return true;
        }
        let drained =
            |session: &ForwardQueueSession| session.current_cursor >= session.current.len();
        match &self.state {
            CoordinatorState::Fields { partitions, .. } => partitions.remaining() == 0,
            CoordinatorState::Fixed(fixed) => drained(&fixed.session),
            CoordinatorState::Pattern(pattern) if pattern.layered => {
                pattern.active_session.as_ref().is_some_and(drained)
            }
            CoordinatorState::Pattern(pattern) => {
                pattern.next_pattern >= pattern.query.piece_source().pattern_count()
            }
        }
    }

    pub fn waiting_for_field_results(&self) -> bool {
        self.field_roots() && self.waiting_for_results()
    }

    fn field_source(&self) -> Option<&Arc<ForwardSearchQuery>> {
        match &self.state {
            CoordinatorState::Fields { source, .. } => Some(source),
            _ => None,
        }
    }

    fn worker_queues(&self) -> (Option<&[PieceKind]>, Vec<Vec<PieceKind>>) {
        match &self.state {
            CoordinatorState::Fixed(fixed) => (Some(fixed.session.queue.as_slice()), Vec::new()),
            CoordinatorState::Pattern(pattern) if pattern.layered => (
                None,
                (0..pattern.query.piece_source().pattern_count())
                    .map(|index| pattern.query.piece_source().sequence_at(index))
                    .collect(),
            ),
            CoordinatorState::Pattern(_) | CoordinatorState::Fields { .. } => (None, Vec::new()),
        }
    }

    pub fn worker_setup(&self) -> ForwardParallelWorkerInitialization {
        let (fixed_queue, pattern_queues) = self.worker_queues();
        ForwardParallelWorkerInitialization {
            fields: self.field_source().cloned(),
            config: self.config,
            bag_cache: crate::search::discovery::bag_cache(self.config),
            fixed_queue: fixed_queue.map(Arc::from),
            pattern_queues: pattern_queues.into(),
        }
    }

    pub fn worker_initialization(&self) -> Vec<u8> {
        let (fixed_queue, pattern_queues) = self.worker_queues();
        encode_worker_initialization(
            self.config,
            fixed_queue,
            &pattern_queues,
            self.field_source().map(Arc::as_ref),
        )
    }

    pub fn progress(&self) -> ForwardParallelProgress {
        let mut progress = self.progress;
        match &self.state {
            CoordinatorState::Fields { partitions, .. } => {
                progress.layer_count = 1;
                progress.layer_done = progress.tasks_completed as usize;
                progress.layer_total = progress.tasks_dispatched as usize + partitions.remaining();
            }
            CoordinatorState::Fixed(fixed) => {
                apply_session_progress(
                    &mut progress,
                    &fixed.session,
                    fixed.pending.len(),
                    usize::from(fixed.session.completed),
                    1,
                );
            }
            CoordinatorState::Pattern(pattern) if pattern.layered => {
                let pattern_count = pattern.query.piece_source().pattern_count();
                progress.patterns_completed = pattern.completed;
                progress.pattern_count = pattern_count;
                if let Some(session) = pattern.active_session.as_ref() {
                    apply_session_progress(
                        &mut progress,
                        session,
                        pattern.pending.len(),
                        pattern.completed,
                        pattern_count,
                    );
                }
            }
            CoordinatorState::Pattern(pattern) => {
                progress.patterns_completed = pattern.completed;
                progress.pattern_count = pattern.query.piece_source().pattern_count();
                progress.layer_count = pattern.query.piece_source().sequence_len();
            }
        }
        progress
    }

    pub fn produce(
        &mut self,
        capacity: usize,
        control: &ExecutionControl,
    ) -> Result<(ForwardParallelProduce, Vec<u8>), ForwardParallelError> {
        let (status, batch) =
            self.produce_for_transport(capacity, control, BatchTransport::Encoded)?;
        let bytes = if status == ForwardParallelProduce::Batch {
            encode_tasks(&batch.0)
        } else {
            Vec::new()
        };
        Ok((status, bytes))
    }

    pub fn produce_batch(
        &mut self,
        capacity: usize,
        control: &ExecutionControl,
    ) -> Result<(ForwardParallelProduce, ForwardParallelBatch), ForwardParallelError> {
        self.produce_for_transport(capacity, control, BatchTransport::Native)
    }

    fn produce_for_transport(
        &mut self,
        capacity: usize,
        control: &ExecutionControl,
        transport: BatchTransport,
    ) -> Result<(ForwardParallelProduce, ForwardParallelBatch), ForwardParallelError> {
        if control.is_cancelled() {
            return Ok((
                ForwardParallelProduce::Cancelled,
                ForwardParallelBatch::default(),
            ));
        }
        let available_capacity = self
            .max_outstanding_tasks
            .saturating_sub(self.outstanding_tasks());
        if available_capacity == 0 {
            return Ok((
                ForwardParallelProduce::Pending,
                ForwardParallelBatch::default(),
            ));
        }
        // Seal before sizing the first packet of a layer. Sizing on a
        // drained frontier would issue one item even for a wide next layer.
        match &mut self.state {
            CoordinatorState::Fixed(fixed) => seal_fixed_layer(fixed),
            CoordinatorState::Pattern(pattern) if pattern.layered => {
                match seal_layered_pattern(pattern, self.config, control) {
                    Ok(()) => {}
                    Err(ForwardParallelError::Search(ForwardSearchError::Cancelled)) => {
                        return Ok((
                            ForwardParallelProduce::Cancelled,
                            ForwardParallelBatch::default(),
                        ))
                    }
                    Err(error) => return Err(error),
                }
            }
            CoordinatorState::Pattern(_) | CoordinatorState::Fields { .. } => {}
        }
        let capacity = self
            .selected_batch_capacity(capacity, transport)
            .min(available_capacity);
        let mut tasks = Vec::with_capacity(capacity);
        match &mut self.state {
            CoordinatorState::Fields {
                partitions,
                pending,
                ..
            } => {
                if let Some(task) = partitions.next() {
                    let id = self.next_task_id;
                    self.next_task_id += 1;
                    pending.insert(id);
                    tasks.push(WireTask::Field {
                        id,
                        task: Box::new(task),
                    });
                } else if pending.is_empty() {
                    return Ok((
                        ForwardParallelProduce::Completed,
                        ForwardParallelBatch::default(),
                    ));
                }
            }
            CoordinatorState::Fixed(fixed) => {
                if fixed.session.completed {
                    return Ok((
                        ForwardParallelProduce::Completed,
                        ForwardParallelBatch::default(),
                    ));
                }
                while tasks.len() < capacity
                    && fixed.session.current_cursor < fixed.session.current.len()
                {
                    let index = fixed.session.current_cursor;
                    fixed.session.current_cursor += 1;
                    let (stored_key, damage) = {
                        let node = &fixed.session.current[index];
                        (node.key, node.damage_state())
                    };
                    let key = fixed.session.materialize_state_key(stored_key);
                    let id = self.next_task_id;
                    self.next_task_id = self.next_task_id.saturating_add(1);
                    fixed.pending.push_back((index, None));
                    tasks.push(WireTask::Expand {
                        id,
                        key,
                        damage,
                        damage_floor: fixed.session.config.damage_floor,
                        fuse_terminal: fixed.session.should_fuse_terminal_children()
                            || fixed.session.folds_spin_frontier(),
                    });
                }
            }
            CoordinatorState::Pattern(pattern) => {
                if pattern.layered {
                    let Some(session) = pattern.active_session.as_mut() else {
                        return Ok((
                            ForwardParallelProduce::Completed,
                            ForwardParallelBatch::default(),
                        ));
                    };
                    let pattern_index = session.source_pattern_index as usize;
                    while tasks.len() < capacity && session.current_cursor < session.current.len() {
                        let index = session.current_cursor;
                        session.current_cursor += 1;
                        let (stored_key, damage) = {
                            let node = &session.current[index];
                            (node.key, node.damage_state())
                        };
                        let key = session.materialize_state_key(stored_key);
                        let id = self.next_task_id;
                        self.next_task_id = self.next_task_id.saturating_add(1);
                        pattern.pending.push_back((index, None));
                        tasks.push(WireTask::ExpandPattern {
                            id,
                            pattern_index,
                            key,
                            damage,
                            damage_floor: session.config.damage_floor,
                            fuse_terminal: session.should_fuse_terminal_children()
                                || session.folds_spin_frontier(),
                        });
                    }
                } else {
                    let pattern_count = pattern.query.piece_source().pattern_count();
                    while tasks.len() < capacity && pattern.next_pattern < pattern_count {
                        let pattern_index = pattern.next_pattern;
                        pattern.next_pattern += 1;
                        let id = self.next_task_id;
                        self.next_task_id = self.next_task_id.saturating_add(1);
                        pattern.pending.push_back((pattern_index, None));
                        tasks.push(WireTask::Pattern {
                            id,
                            pattern_index,
                            queue: pattern.query.piece_source().sequence_at(pattern_index),
                        });
                    }
                    if tasks.is_empty() && pattern.pending.is_empty() {
                        return Ok((
                            ForwardParallelProduce::Completed,
                            ForwardParallelBatch::default(),
                        ));
                    }
                }
            }
        }
        if tasks.is_empty() {
            return Ok((
                ForwardParallelProduce::Pending,
                ForwardParallelBatch::default(),
            ));
        }
        self.progress.tasks_dispatched = self
            .progress
            .tasks_dispatched
            .saturating_add(tasks.len() as u64);
        self.progress.outstanding_tasks = self.outstanding_tasks();
        Ok((ForwardParallelProduce::Batch, ForwardParallelBatch(tasks)))
    }

    pub fn absorb(
        &mut self,
        input: &[u8],
        control: &ExecutionControl,
    ) -> Result<usize, ForwardParallelError> {
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled.into());
        }
        self.absorb_batch(
            ForwardParallelResult(decode_results(input, self.config.representative_per_queue)?),
            control,
        )
    }

    pub fn absorb_batch(
        &mut self,
        ForwardParallelResult(results): ForwardParallelResult,
        control: &ExecutionControl,
    ) -> Result<usize, ForwardParallelError> {
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled.into());
        }
        let count = results.len();
        // Field ranks are immutable. A slow earlier subtree cannot block
        // retirement or consume the dispatch window of the other workers.
        if let CoordinatorState::Fields {
            partitions,
            pending,
            ..
        } = &mut self.state
        {
            for result in results {
                if control.is_cancelled() {
                    return Err(ForwardSearchError::Cancelled.into());
                }
                let WireResult::Field { id, report } = result else {
                    return Err(ForwardParallelError::InvalidWire(
                        "forward_parallel_result_kind_mismatch",
                    ));
                };
                if !pending.remove(&id) {
                    return Err(ForwardParallelError::InvalidState(
                        "forward_parallel_task_not_pending",
                    ));
                }
                self.progress.visited_states = self
                    .progress
                    .visited_states
                    .saturating_add(report.visited_states());
                self.progress.generated_locks = self
                    .progress
                    .generated_locks
                    .saturating_add(report.generated_locks());
                partitions.merge(id, report, control)?;
                self.progress.tasks_completed += 1;
            }
            self.progress.outstanding_tasks = pending.len();
            return Ok(count);
        }
        let first = self.next_absorb_task_id;
        let pending = self.pending_mut();
        for result in results {
            let slot = result
                .id()
                .checked_sub(first)
                .and_then(|distance| usize::try_from(distance).ok())
                .and_then(|offset| pending.get_mut(offset))
                .ok_or(ForwardParallelError::InvalidState(
                    "forward_parallel_task_not_pending",
                ))?;
            if slot.1.is_some() {
                return Err(ForwardParallelError::InvalidState(
                    "forward_parallel_task_result_duplicate",
                ));
            }
            slot.1 = Some(result);
        }
        while matches!(self.pending_mut().front(), Some((_, Some(_)))) {
            if control.is_cancelled() {
                return Err(ForwardSearchError::Cancelled.into());
            }
            let (index, result) = self.pending_mut().pop_front().expect("ready task");
            self.absorb_ready_result(index, result.expect("ready result"), control)?;
            self.next_absorb_task_id = self.next_absorb_task_id.saturating_add(1);
            self.progress.tasks_completed = self.progress.tasks_completed.saturating_add(1);
        }
        self.progress.outstanding_tasks = self.outstanding_tasks();
        Ok(count)
    }

    fn pending_mut(&mut self) -> &mut PendingTasks {
        match &mut self.state {
            CoordinatorState::Fields { .. } => unreachable!("field tasks retire independently"),
            CoordinatorState::Fixed(fixed) => &mut fixed.pending,
            CoordinatorState::Pattern(pattern) => &mut pattern.pending,
        }
    }

    fn absorb_ready_result(
        &mut self,
        index: usize,
        result: WireResult,
        control: &ExecutionControl,
    ) -> Result<(), ForwardParallelError> {
        match (&mut self.state, result) {
            (
                CoordinatorState::Fixed(fixed),
                WireResult::Expansion {
                    id: _,
                    generated_locks,
                    folded_terminal_states,
                    actions,
                },
            ) => {
                absorb_expansion(
                    &mut fixed.session,
                    index,
                    generated_locks,
                    folded_terminal_states,
                    actions,
                )?;
                self.progress.visited_states = fixed.session.visited_states;
                self.progress.generated_locks = fixed.session.generated_locks;
            }
            (
                CoordinatorState::Pattern(pattern),
                WireResult::Expansion {
                    id: _,
                    generated_locks,
                    folded_terminal_states,
                    actions,
                },
            ) if pattern.layered => {
                let session =
                    pattern
                        .active_session
                        .as_mut()
                        .ok_or(ForwardParallelError::InvalidState(
                            "forward_parallel_pattern_session_missing",
                        ))?;
                let before = (session.visited_states, session.generated_locks);
                absorb_expansion(
                    session,
                    index,
                    generated_locks,
                    folded_terminal_states,
                    actions,
                )?;
                // A new pattern starts a fresh session. Include fused tails
                // without resetting the coordinator's cumulative progress.
                self.progress.visited_states = self
                    .progress
                    .visited_states
                    .saturating_add(session.visited_states - before.0);
                self.progress.generated_locks = self
                    .progress
                    .generated_locks
                    .saturating_add(session.generated_locks - before.1);
            }
            (CoordinatorState::Pattern(pattern), WireResult::Pattern { id: _, report }) => {
                if pattern.layered {
                    return Err(ForwardParallelError::InvalidWire(
                        "forward_parallel_layered_pattern_result_kind_mismatch",
                    ));
                }
                self.progress.visited_states = self
                    .progress
                    .visited_states
                    .saturating_add(report.visited_states());
                self.progress.generated_locks = self
                    .progress
                    .generated_locks
                    .saturating_add(report.generated_locks());
                pattern.commit_report(index, report, control)?;
            }
            _ => {
                return Err(ForwardParallelError::InvalidWire(
                    "forward_parallel_result_kind_mismatch",
                ));
            }
        }
        Ok(())
    }

    pub fn finish(self, workers_used: usize) -> Result<ForwardSearchReport, ForwardParallelError> {
        self.finish_with_control(workers_used, &ExecutionControl::default())
    }

    pub fn finish_with_control(
        mut self,
        workers_used: usize,
        control: &ExecutionControl,
    ) -> Result<ForwardSearchReport, ForwardParallelError> {
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled.into());
        }
        let workers_used = workers_used.max(1);
        if self.outstanding_tasks() != 0 {
            return Err(ForwardParallelError::InvalidState(
                "forward_parallel_finish_with_outstanding_tasks",
            ));
        }
        match &mut self.state {
            CoordinatorState::Fields { partitions, .. } => {
                if partitions.remaining() != 0 {
                    return Err(ForwardParallelError::InvalidState(
                        "forward_parallel_field_search_incomplete",
                    ));
                }
                Ok(partitions.finish(workers_used))
            }
            CoordinatorState::Fixed(fixed) => {
                seal_fixed_layer(fixed);
                if !fixed.session.completed {
                    return Err(ForwardParallelError::InvalidState(
                        "forward_parallel_fixed_search_incomplete",
                    ));
                }
                let mut report = fixed.session.build_report(control)?;
                if self.config.representative_per_queue {
                    report.keep_representative();
                } else if !self.config.mode.is_ren() {
                    canonicalize_outcomes(report.outcomes_mut(), control)?;
                }
                Ok(report.with_workers_used(workers_used))
            }
            CoordinatorState::Pattern(pattern) => {
                if pattern.layered {
                    seal_layered_pattern(pattern, self.config, control)?;
                    if pattern.active_session.is_some() {
                        return Err(ForwardParallelError::InvalidState(
                            "forward_parallel_layered_pattern_search_incomplete",
                        ));
                    }
                }
                if pattern.next_pattern != pattern.query.piece_source().pattern_count()
                    || pattern.completed != pattern.next_pattern
                {
                    return Err(ForwardParallelError::InvalidState(
                        "forward_parallel_pattern_search_incomplete",
                    ));
                }
                Ok(ForwardSearchReport::new(
                    true,
                    self.config.board.words(),
                    workers_used,
                    self.progress.visited_states,
                    self.progress.generated_locks,
                    pattern.peak_frontier,
                    std::mem::take(&mut pattern.outcomes),
                ))
            }
        }
    }

    fn outstanding_tasks(&self) -> usize {
        match &self.state {
            CoordinatorState::Fields { pending, .. } => pending.len(),
            CoordinatorState::Fixed(fixed) => fixed.pending.len(),
            CoordinatorState::Pattern(pattern) => pattern.pending.len(),
        }
    }

    fn selected_batch_capacity(&self, requested_capacity: usize, transport: BatchTransport) -> usize {
        if self.batch_policy == ForwardParallelBatchPolicy::Fixed {
            return requested_capacity.clamp(1, MAX_FIXED_TASKS_PER_BATCH);
        }
        // Terminal layers cannot grow a successor frontier. Amortize
        // transport over more parents without increasing the outstanding
        // state budget. Small layers and tails still shrink below the cap.
        let frontier = match &self.state {
            CoordinatorState::Fixed(f) => Some(&f.session),
            CoordinatorState::Pattern(p) if p.layered => p.active_session.as_ref(),
            _ => None,
        };
        let terminal = frontier.is_some_and(|s| s.layer_index.saturating_add(1) == s.queue.len());
        let ceiling = if terminal { 3 } else { 2 };
        let mut maximum = requested_capacity.clamp(1, MAX_FIXED_TASKS_PER_BATCH * ceiling);
        let counts = |session: &ForwardQueueSession| {
            let size = session.current.len();
            (size, size.saturating_sub(session.current_cursor))
        };
        let (layer, remaining) = match &self.state {
            CoordinatorState::Fixed(fixed) => counts(&fixed.session),
            CoordinatorState::Pattern(pattern) if pattern.layered => {
                pattern.active_session.as_ref().map_or((0, 0), counts)
            }
            CoordinatorState::Pattern(pattern) => {
                // Batch only the transport. Each queue keeps its own session,
                // ordinal and report, including duplicate projected ranks.
                // An independent REN queue prunes every non-clearing
                // continuation. Keep the same 16 outstanding queues per
                // worker and reserve one quarter for head-of-line skew.
                let packet = if self.config.mode.is_ren() {
                    MAX_PATTERN_TASKS_PER_BATCH * 3 / 2
                } else {
                    MAX_PATTERN_TASKS_PER_BATCH
                };
                maximum = maximum.min(packet);
                let total = pattern.query.piece_source().pattern_count();
                (total, total.saturating_sub(pattern.next_pattern))
            }
            CoordinatorState::Fields { .. } => return 1,
        };
        if transport == BatchTransport::Encoded && frontier.is_some() {
            return encoded_frontier_capacity(layer, remaining, self.parallel_workers, maximum);
        }
        let target_batches = self
            .parallel_workers
            .saturating_mul(TARGET_ADAPTIVE_BATCHES_PER_WORKER)
            .max(1);
        // Keep packets stable across the layer, then shrink only for
        // the last two waves to limit both queue traffic and stragglers.
        let steady = adaptive_batch_capacity(layer, target_batches, maximum);
        adaptive_batch_capacity(remaining, self.parallel_workers.saturating_mul(2), steady)
    }
}

// A browser handoff journals the entire packet, even for a single parent.
// Size two waves of independent expansions and halve packets in the last
// wave, without a long series of tiny final transactions. Only change the
// cuts between consecutive parent IDs. The same layer barriers, pending
// window, damage floor and ordered retirement still govern every parent.
fn encoded_frontier_capacity(
    layer: usize,
    remaining: usize,
    workers: usize,
    maximum: usize,
) -> usize {
    let steady = adaptive_batch_capacity(layer, workers.saturating_mul(2), maximum);
    if remaining <= workers.saturating_mul(steady) {
        steady.div_ceil(2).min(remaining.max(1))
    } else {
        steady
    }
}

fn adaptive_batch_capacity(remaining: usize, target_batches: usize, maximum: usize) -> usize {
    remaining
        .saturating_add(target_batches.saturating_sub(1))
        .checked_div(target_batches.max(1))
        .unwrap_or(1)
        .clamp(1, maximum.max(1))
}

fn should_layer_pattern_search(sequence_len: usize, pattern_count: usize, workers: usize) -> bool {
    // One task per rank can occupy at most pattern_count lanes. Use the
    // same layer expansion as fixed queues when that leaves half the pool
    // idle. Each rank still owns a separate session and ordered report.
    sequence_len >= MIN_LAYERED_QUEUE_LEN && pattern_count > 0 && pattern_count <= workers / 2
}

impl ForwardParallelWorker {
    pub fn field_roots(&self) -> bool {
        self.initialization.fields.is_some()
    }

    pub fn new(input: &[u8]) -> Result<Self, ForwardParallelError> {
        let (config, fixed_queue, pattern_queues, fields) = decode_worker_initialization(input)?;
        Self::from_setup(ForwardParallelWorkerInitialization {
            fields,
            config,
            bag_cache: crate::search::discovery::bag_cache(config),
            fixed_queue: fixed_queue.map(Arc::from),
            pattern_queues: pattern_queues.into(),
        })
    }

    pub fn from_setup(
        initialization: ForwardParallelWorkerInitialization,
    ) -> Result<Self, ForwardParallelError> {
        let config = initialization.config;
        let reachability =
            ReachabilityWorkspace::new(config.height, config.rule_profile).map_err(|reason| {
                ForwardParallelError::Search(ForwardSearchError::UnsupportedRuleProfile(reason))
            })?;
        Ok(Self {
            fields: None,
            pending_field: None,
            initialization,
            reachability,
            actions: Vec::new(),
            seen_lock_outcomes: SeenLockOutcomes::default(),
            visited_states: 0,
            generated_locks: 0,
            completed_tasks: 0,
        })
    }

    pub fn has_pending_work(&self) -> bool {
        self.pending_field.is_some()
    }

    fn require_idle(&self) -> Result<(), ForwardParallelError> {
        if self.has_pending_work() {
            return Err(ForwardParallelError::InvalidState(
                "forward_parallel_field_pending",
            ));
        }
        Ok(())
    }

    fn start_field(
        &mut self,
        id: u64,
        task: FieldTask,
        control: &ExecutionControl,
    ) -> Result<(), ForwardParallelError> {
        let query =
            self.initialization
                .fields
                .as_deref()
                .ok_or(ForwardParallelError::InvalidWire(
                    "forward_parallel_field_task_mismatch",
                ))?;
        if self.fields.is_none() {
            self.fields = Some(Box::new(FieldPartitions::worker(query, control)?));
        }
        self.fields
            .as_mut()
            .unwrap()
            .start(query, id, task, control)?;
        self.pending_field = Some(id);
        Ok(())
    }

    fn advance_field(
        &mut self,
        budget: usize,
        control: &ExecutionControl,
    ) -> Result<Option<WireResult>, ForwardParallelError> {
        let id = self
            .pending_field
            .ok_or(ForwardParallelError::InvalidState(
                "forward_parallel_field_not_started",
            ))?;
        let query = self
            .initialization
            .fields
            .as_deref()
            .expect("field source validated");
        let Some(report) = self
            .fields
            .as_mut()
            .unwrap()
            .advance(query, budget, control)?
        else {
            return Ok(None);
        };
        self.pending_field = None;
        self.visited_states = self.visited_states.saturating_add(report.visited_states());
        self.generated_locks = self
            .generated_locks
            .saturating_add(report.generated_locks());
        Ok(Some(WireResult::Field { id, report }))
    }

    // The coordinator emits exactly one common-field interval per packet.
    // Keep its rank and scratch local until the complete reply is ready.
    pub fn consume_slice(
        &mut self,
        input: &[u8],
        control: &ExecutionControl,
    ) -> Result<Option<(usize, Vec<u8>)>, ForwardParallelError> {
        if !self.field_roots() {
            return self.consume(input, control).map(Some);
        }
        self.require_idle()?;
        let mut tasks = decode_tasks(input)?;
        let Some(WireTask::Field { id, task }) = tasks.pop().filter(|_| tasks.is_empty()) else {
            return Err(ForwardParallelError::InvalidWire(
                "forward_parallel_expected_one_field",
            ));
        };
        self.start_field(id, *task, control)?;
        self.continue_slice(control)
    }

    pub fn continue_slice(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<Option<(usize, Vec<u8>)>, ForwardParallelError> {
        let Some(result) = self.advance_field(1024, control)? else {
            return Ok(None);
        };
        self.completed_tasks = self.completed_tasks.saturating_add(1);
        Ok(Some((1, encode_results(&[result]))))
    }

    pub fn consume(
        &mut self,
        input: &[u8],
        control: &ExecutionControl,
    ) -> Result<(usize, Vec<u8>), ForwardParallelError> {
        let (count, ForwardParallelResult(results)) =
            self.consume_batch(ForwardParallelBatch(decode_tasks(input)?), control)?;
        let output = encode_results(&results);
        for result in results {
            if let WireResult::Expansion { mut actions, .. } = result {
                actions.clear();
                if actions.capacity() > self.actions.capacity() {
                    self.actions = actions;
                }
            }
        }
        Ok((count, output))
    }

    pub fn consume_batch(
        &mut self,
        ForwardParallelBatch(tasks): ForwardParallelBatch,
        control: &ExecutionControl,
    ) -> Result<(usize, ForwardParallelResult), ForwardParallelError> {
        self.require_idle()?;
        let config = self.initialization.config;
        let mut packet_best = 0;
        let count = tasks.len();
        let mut results = Vec::with_capacity(count);
        for task in tasks {
            if control.is_cancelled() {
                return Err(ForwardParallelError::Search(ForwardSearchError::Cancelled));
            }
            let mut config = config;
            if self.initialization.fields.is_some() != matches!(task, WireTask::Field { .. }) {
                return Err(ForwardParallelError::InvalidWire(
                    "forward_parallel_field_task_mismatch",
                ));
            }
            let (id, queue, key, damage, fuse_terminal) = match task {
                WireTask::Field { id, task } => {
                    self.start_field(id, *task, control)?;
                    loop {
                        if let Some(result) = self.advance_field(usize::MAX, control)? {
                            results.push(result);
                            break;
                        }
                    }
                    continue;
                }
                WireTask::Expand {
                    id,
                    key,
                    damage,
                    fuse_terminal,
                    damage_floor,
                } => {
                    config.damage_floor = damage_floor;
                    let queue = self.initialization.fixed_queue.as_deref().ok_or(
                        ForwardParallelError::InvalidState(
                            "forward_parallel_fixed_queue_not_initialized",
                        ),
                    )?;
                    (id, queue, key, damage, fuse_terminal)
                }
                WireTask::Pattern {
                    id,
                    pattern_index,
                    queue,
                } => {
                    let mut session = ForwardQueueSession::new(config, queue, pattern_index);
                    session.bag_cache.clone_from(&self.initialization.bag_cache);
                    let mut report = loop {
                        match session.advance(256, control, &mut self.reachability)? {
                            crate::search::ForwardSearchAdvance::Pending => {}
                            crate::search::ForwardSearchAdvance::Completed(report) => break report,
                            crate::search::ForwardSearchAdvance::Cancelled => {
                                return Err(ForwardParallelError::Search(
                                    ForwardSearchError::Cancelled,
                                ));
                            }
                        }
                    };
                    self.visited_states =
                        self.visited_states.saturating_add(report.visited_states());
                    self.generated_locks = self
                        .generated_locks
                        .saturating_add(report.generated_locks());
                    // Sort/deduplicate per queue concurrently on its owning
                    // worker. Global IDs are assigned at ordered retirement.
                    prepare_pattern_report(config, &mut report, control)?;
                    results.push(WireResult::Pattern { id, report });
                    continue;
                }
                WireTask::ExpandPattern {
                    id,
                    pattern_index,
                    key,
                    damage,
                    fuse_terminal,
                    damage_floor,
                } => {
                    config.damage_floor = damage_floor;
                    let queue = self
                        .initialization
                        .pattern_queues
                        .get(pattern_index)
                        .ok_or(ForwardParallelError::InvalidState(
                            "forward_parallel_pattern_queue_not_initialized",
                        ))?;
                    (id, queue.as_slice(), key, damage, fuse_terminal)
                }
            };
            let generated_locks = expand_search_node(
                config,
                queue,
                key,
                damage,
                control,
                &mut self.reachability,
                &mut self.actions,
                &mut self.seen_lock_outcomes,
            )?;
            let (terminal_states, terminal_locks) = if fuse_terminal {
                expand_terminal_actions(
                    config,
                    queue,
                    control,
                    &mut self.reachability,
                    &mut self.actions,
                    &mut self.seen_lock_outcomes,
                )?
            } else {
                (0, 0)
            };
            self.visited_states = self.visited_states.saturating_add(1 + terminal_states);
            self.generated_locks = self
                .generated_locks
                .saturating_add(generated_locks)
                .saturating_add(terminal_locks);
            let mut generated_locks = generated_locks;
            let mut folded_terminal_states = 0;
            if terminal_states != 0 || matches!(config.mode, ForwardSearchMode::MaximumDamage) {
                folded_terminal_states = fold_packet_terminals(
                    &mut self.actions,
                    config.mode,
                    key,
                    &mut packet_best,
                    &mut generated_locks,
                );
            }
            results.push(WireResult::Expansion {
                id,
                generated_locks,
                folded_terminal_states,
                actions: if self.actions.is_empty() {
                    Vec::new()
                } else {
                    std::mem::take(&mut self.actions)
                },
            });
        }
        self.completed_tasks = self.completed_tasks.saturating_add(count as u64);
        Ok((count, ForwardParallelResult(results)))
    }

    pub fn progress(&self) -> ForwardParallelProgress {
        // Fold live counters into the totals exactly once at completion.
        let (visited, locks) = self.fields.as_deref().map_or((0, 0), FieldPartitions::work);
        ForwardParallelProgress {
            visited_states: self.visited_states.saturating_add(visited),
            generated_locks: self.generated_locks.saturating_add(locks),
            tasks_dispatched: 0,
            tasks_completed: self.completed_tasks,
            outstanding_tasks: usize::from(self.has_pending_work()),
            layer_index: 0,
            layer_count: self
                .initialization
                .fixed_queue
                .as_deref()
                .map_or(0, <[_]>::len),
            layer_done: 0,
            layer_total: 0,
            patterns_completed: 0,
            pattern_count: self.initialization.pattern_queues.len(),
        }
    }
}

// Each packet belongs to one frontier. A larger achieved damage in this
// packet rules out only strictly smaller final candidates, never continuations
// or ties. Prefixes can score at the root or when the lock adds damage.
// Empty fused actions then carry only the two counters used by the reducer.
fn fold_packet_terminals(
    actions: &mut Vec<ExpandedAction>,
    mode: ForwardSearchMode,
    parent: StateKey,
    packet_best: &mut u32,
    generated_locks: &mut u64,
) -> u64 {
    let maximize = matches!(mode, ForwardSearchMode::MaximumDamage);
    let mut folded = 0;
    let mut keep = |action: &ExpandedAction| {
        if let ExpandedAction::DamageTerminal { total_damage, .. } = action {
            if maximize {
                *packet_best = (*packet_best).max(*total_damage);
                return *total_damage == *packet_best;
            }
        }
        true
    };
    actions.retain_mut(|action| {
        let ExpandedAction::TerminalExpansion {
            step,
            actions,
            generated_locks: locks,
            ..
        } = action
        else {
            return keep(action);
        };
        if maximize {
            actions.retain(&mut keep);
        }
        if !actions.is_empty()
            || matches!(mode, ForwardSearchMode::MaximumRen)
            || maximize && (step.damage() > 0 || parent.cursor == 1 && parent.hold.is_none())
        {
            return true;
        }
        folded += 1;
        *generated_locks = generated_locks.saturating_add(*locks);
        false
    });
    folded
}

fn expand_terminal_actions(
    config: ForwardSearchConfig,
    queue: &[PieceKind],
    control: &ExecutionControl,
    reachability: &mut ReachabilityWorkspace,
    actions: &mut [ExpandedAction],
    seen_lock_outcomes: &mut SeenLockOutcomes,
) -> Result<(u64, u64), ForwardSearchError> {
    let mut states = 0_u64;
    let mut locks = 0_u64;
    for action in actions {
        let ExpandedAction::Child {
            key,
            damage_state,
            step,
        } = action
        else {
            continue;
        };
        if (key.cursor as usize) < queue.len() {
            continue;
        }
        let mut terminal = Vec::new();
        let generated_locks = expand_search_node(
            config,
            queue,
            *key,
            *damage_state,
            control,
            reachability,
            &mut terminal,
            seen_lock_outcomes,
        )?;
        let expanded = ExpandedAction::TerminalExpansion {
            key: *key,
            damage_state: *damage_state,
            step: step.clone(),
            generated_locks,
            actions: terminal,
        };
        *action = expanded;
        states += 1;
        locks = locks.saturating_add(generated_locks);
    }
    Ok((states, locks))
}

fn apply_session_progress(
    progress: &mut ForwardParallelProgress,
    session: &ForwardQueueSession,
    pending: usize,
    patterns_completed: usize,
    pattern_count: usize,
) {
    progress.layer_index = session.layer_index;
    progress.layer_count = session.queue.len();
    progress.layer_total = session.current.len();
    progress.layer_done = session
        .current_cursor
        .saturating_sub(pending)
        .min(progress.layer_total);
    progress.patterns_completed = patterns_completed;
    progress.pattern_count = pattern_count;
}

fn absorb_expansion(
    session: &mut ForwardQueueSession,
    index: usize,
    generated_locks: u64,
    folded_terminal_states: u64,
    actions: Vec<ExpandedAction>,
) -> Result<(), ForwardParallelError> {
    if session.folds_spin_frontier() {
        // This layer is retired without a second dispatch. Never accept
        // an unfinished child or a reply from an incompatible worker.
        for action in &actions {
            match action {
                ExpandedAction::Spin { .. } => {}
                ExpandedAction::TerminalExpansion { key, actions, .. }
                    if key.hold.is_none()
                        && key.cursor as usize == session.queue.len()
                        && actions
                            .iter()
                            .all(|a| matches!(a, ExpandedAction::Spin { .. })) => {}
                _ => {
                    return Err(ForwardParallelError::InvalidState(
                        "forward_parallel_unfinished_spin_tail",
                    ))
                }
            }
        }
    }
    let parents = session.current[index].traces;
    session.visited_states = session
        .visited_states
        .saturating_add(1)
        .saturating_add(folded_terminal_states);
    session.generated_locks = session.generated_locks.saturating_add(generated_locks);
    for action in actions {
        session.absorb_action(parents, action);
    }
    Ok(())
}

fn seal_fixed_layer(fixed: &mut FixedCoordinator) {
    seal_session_layer(&mut fixed.session, &fixed.pending);
}

// Fixed and layered pattern queues share exactly the same pass boundary,
// including retrying an unachievable maximum-damage floor.
fn seal_session_layer(session: &mut ForwardQueueSession, pending: &PendingTasks) {
    while !session.completed
        && session.current_cursor >= session.current.len()
        && pending.is_empty()
    {
        if session.folds_spin_frontier() {
            // The index contained only evidence owners for locks that
            // workers have already completed. The last reply has drained.
            session.peak_frontier = session.peak_frontier.max(session.next.len());
            session.next.clear();
            session.next_index.clear();
        }
        if session.next.is_empty() {
            session.finish_pass();
            return;
        }
        session.advance_layer();
    }
}

fn seal_layered_pattern(
    pattern: &mut PatternCoordinator,
    config: ForwardSearchConfig,
    control: &ExecutionControl,
) -> Result<(), ForwardParallelError> {
    loop {
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled.into());
        }
        if pattern.active_session.is_none() {
            let pattern_count = pattern.query.piece_source().pattern_count();
            if pattern.next_pattern >= pattern_count {
                return Ok(());
            }
            let pattern_index = pattern.next_pattern;
            pattern.next_pattern += 1;
            pattern.active_session = Some(ForwardQueueSession::new(
                config,
                pattern.query.piece_source().sequence_at(pattern_index),
                pattern_index,
            ));
        }

        let session = pattern
            .active_session
            .as_mut()
            .expect("layered pattern session exists");
        seal_session_layer(session, &pattern.pending);
        if !session.completed || !pattern.pending.is_empty() {
            return Ok(());
        }

        let pattern_index = session.source_pattern_index as usize;
        let mut report = pattern
            .active_session
            .take()
            .expect("completed layered pattern session")
            .build_report(control)?;
        prepare_pattern_report(config, &mut report, control)?;
        pattern.commit_report(pattern_index, report, control)?;
    }
}

fn prepare_pattern_report(
    config: ForwardSearchConfig,
    report: &mut ForwardSearchReport,
    control: &ExecutionControl,
) -> Result<(), ForwardSearchError> {
    if config.representative_per_queue {
        // Selection already compares score and the full canonical key.
        // Avoid sorting every tie before retaining just the winner.
        report.keep_representative();
    } else if !config.mode.is_ren() {
        // REN is already deduplicated and canonically sorted by build_report.
        order_outcomes(report.outcomes_mut(), control)?;
    }
    Ok(())
}

fn order_outcomes(
    outcomes: &mut Vec<ForwardSearchOutcome>,
    control: &ExecutionControl,
) -> Result<(), ForwardSearchError> {
    if control.is_cancelled() {
        return Err(ForwardSearchError::Cancelled);
    }
    // Every visible field other than its derived ID participates in this
    // comparator. No auxiliary full-report sort buffer is needed.
    if !outcomes.is_sorted_by(|left, right| compare_canonical_outcomes(left, right).is_le()) {
        outcomes.sort_unstable_by(compare_canonical_outcomes);
    }
    if control.is_cancelled() {
        return Err(ForwardSearchError::Cancelled);
    }
    outcomes.dedup_by(|left, right| compare_canonical_outcomes(left, right).is_eq());
    if control.is_cancelled() {
        return Err(ForwardSearchError::Cancelled);
    }
    Ok(())
}
fn canonicalize_outcomes(
    outcomes: &mut Vec<ForwardSearchOutcome>,
    control: &ExecutionControl,
) -> Result<(), ForwardSearchError> {
    order_outcomes(outcomes, control)?;
    for (index, outcome) in outcomes.iter_mut().enumerate() {
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled);
        }
        outcome.assign_id(index as u64 + 1);
    }
    Ok(())
}

fn encode_worker_initialization(
    config: ForwardSearchConfig,
    fixed_queue: Option<&[PieceKind]>,
    pattern_queues: &[Vec<PieceKind>],
    fields: Option<&ForwardSearchQuery>,
) -> Vec<u8> {
    let mut output = Vec::new();
    put_header(&mut output, INIT_MAGIC);
    encode_config(&mut output, config);
    encode_piece_slice(&mut output, fixed_queue.unwrap_or_default());
    put_u32(&mut output, pattern_queues.len() as u32);
    for queue in pattern_queues {
        encode_piece_slice(&mut output, queue);
    }
    output.push(u8::from(fields.is_some()));
    if let Some(query) = fields {
        field_wire::encode_source(&mut output, query);
    }
    output
}

type WorkerInitialization = (
    ForwardSearchConfig,
    Option<Vec<PieceKind>>,
    Vec<Vec<PieceKind>>,
    Option<Arc<ForwardSearchQuery>>,
);

fn decode_worker_initialization(
    input: &[u8],
) -> Result<WorkerInitialization, ForwardParallelError> {
    let mut reader = Reader::new(input);
    reader.require_header(INIT_MAGIC)?;
    let config = decode_config(&mut reader)?;
    let queue = decode_piece_vec(&mut reader)?;
    let pattern_count = reader.collection_count(4)?;
    let mut pattern_queues = Vec::with_capacity(pattern_count);
    for _ in 0..pattern_count {
        pattern_queues.push(decode_piece_vec(&mut reader)?);
    }
    let fields = if reader.bool()? {
        if !queue.is_empty() || !pattern_queues.is_empty() || config.representative_per_queue {
            return Err(ForwardParallelError::InvalidWire(
                "forward_parallel_field_source_mismatch",
            ));
        }
        Some(Arc::new(field_wire::decode_source(&mut reader, config)?))
    } else {
        None
    };
    reader.finish()?;
    Ok((
        config,
        (!queue.is_empty()).then_some(queue),
        pattern_queues,
        fields,
    ))
}

fn encode_tasks(tasks: &[WireTask]) -> Vec<u8> {
    let mut output = Vec::new();
    put_header(&mut output, TASK_MAGIC);
    put_u32(&mut output, tasks.len() as u32);
    for task in tasks {
        match task {
            WireTask::Field { id, task } => {
                output.push(3);
                put_u64(&mut output, *id);
                field_wire::encode_root(&mut output, task);
            }
            WireTask::Expand {
                id,
                key,
                damage,
                fuse_terminal,
                damage_floor,
            } => {
                output.push(0);
                put_u64(&mut output, *id);
                encode_state(&mut output, *key, *damage);
                output.push(u8::from(*fuse_terminal));
                output.push(*damage_floor);
            }
            WireTask::Pattern {
                id,
                pattern_index,
                queue,
            } => {
                output.push(1);
                put_u64(&mut output, *id);
                put_u32(&mut output, *pattern_index as u32);
                encode_piece_slice(&mut output, queue);
            }
            WireTask::ExpandPattern {
                id,
                pattern_index,
                key,
                damage,
                fuse_terminal,
                damage_floor,
            } => {
                output.push(2);
                put_u64(&mut output, *id);
                put_u32(&mut output, *pattern_index as u32);
                encode_state(&mut output, *key, *damage);
                output.push(u8::from(*fuse_terminal));
                output.push(*damage_floor);
            }
        }
    }
    output
}

fn decode_tasks(input: &[u8]) -> Result<Vec<WireTask>, ForwardParallelError> {
    let mut reader = Reader::new(input);
    reader.require_header(TASK_MAGIC)?;
    let count = reader.collection_count(17)?;
    let mut tasks = Vec::with_capacity(count);
    for _ in 0..count {
        let tag = reader.u8()?;
        let id = reader.u64()?;
        tasks.push(match tag {
            3 => WireTask::Field {
                id,
                task: Box::new(field_wire::decode_root(&mut reader)?),
            },
            1 => WireTask::Pattern {
                id,
                pattern_index: reader.count()?,
                queue: decode_piece_vec(&mut reader)?,
            },
            0 | 2 => {
                let pattern = if tag == 2 {
                    Some(reader.count()?)
                } else {
                    None
                };
                let (key, damage) = decode_state(&mut reader)?;
                let fuse_terminal = reader.bool()?;
                let damage_floor = match reader.u8()? {
                    n @ (0 | 2..) => n,
                    _ => {
                        return Err(ForwardParallelError::InvalidWire(
                            "forward_damage_floor_invalid",
                        ))
                    }
                };
                match pattern {
                    Some(pattern_index) => WireTask::ExpandPattern {
                        id,
                        pattern_index,
                        key,
                        damage,
                        damage_floor,
                        fuse_terminal,
                    },
                    None => WireTask::Expand {
                        id,
                        key,
                        damage,
                        damage_floor,
                        fuse_terminal,
                    },
                }
            }
            _ => {
                return Err(ForwardParallelError::InvalidWire(
                    "forward_task_tag_invalid",
                ))
            }
        });
    }
    reader.finish()?;
    Ok(tasks)
}

fn encode_results(results: &[WireResult]) -> Vec<u8> {
    let mut output = Vec::new();
    put_header(&mut output, RESULT_MAGIC);
    put_u32(&mut output, results.len() as u32);
    for result in results {
        match result {
            WireResult::Field { id, report } => {
                output.push(2);
                put_u64(&mut output, *id);
                encode_report(&mut output, report);
            }
            WireResult::Expansion {
                id,
                generated_locks,
                folded_terminal_states,
                actions,
            } => {
                output.push(if *folded_terminal_states == 0 { 0 } else { 3 });
                put_u64(&mut output, *id);
                put_u64(&mut output, *generated_locks);
                if *folded_terminal_states != 0 {
                    put_u32(&mut output, *folded_terminal_states as u32);
                }
                put_u32(&mut output, actions.len() as u32);
                for action in actions {
                    encode_action(&mut output, action);
                }
            }
            WireResult::Pattern { id, report } => {
                output.push(1);
                put_u64(&mut output, *id);
                encode_report(&mut output, report);
            }
        }
    }
    output
}

fn decode_results(
    input: &[u8],
    representative: bool,
) -> Result<Vec<WireResult>, ForwardParallelError> {
    let mut reader = Reader::new(input);
    reader.require_header(RESULT_MAGIC)?;
    let count = reader.collection_count(21)?;
    let mut results = Vec::with_capacity(count);
    for _ in 0..count {
        let tag = reader.u8()?;
        let id = reader.u64()?;
        results.push(match tag {
            2 => WireResult::Field {
                id,
                report: decode_report(&mut reader, false, true)?,
            },
            0 | 3 => {
                let generated_locks = reader.u64()?;
                let folded_terminal_states = if tag == 3 {
                    u64::from(reader.u32()?)
                } else {
                    0
                };
                let action_count = reader.collection_count(MIN_ACTION_BYTES)?;
                let mut actions = Vec::with_capacity(action_count);
                for _ in 0..action_count {
                    actions.push(decode_action(&mut reader)?);
                }
                WireResult::Expansion {
                    id,
                    generated_locks,
                    folded_terminal_states,
                    actions,
                }
            }
            1 => WireResult::Pattern {
                id,
                report: decode_report(&mut reader, representative, false)?,
            },
            _ => {
                return Err(ForwardParallelError::InvalidWire(
                    "forward_result_tag_invalid",
                ))
            }
        });
    }
    reader.finish()?;
    Ok(results)
}

fn encode_spin_target(output: &mut Vec<u8>, target: ForwardSpinTarget) {
    output.push(match target.line_requirement() {
        ForwardSpinLineRequirement::Any => u8::MAX,
        ForwardSpinLineRequirement::Exact(lines) => lines,
        ForwardSpinLineRequirement::AtLeast(lines) => 0x80 | lines,
    });
    output.push(match target.category() {
        ForwardSpinCategory::Any => 0,
        ForwardSpinCategory::T => 1,
        ForwardSpinCategory::Other => 2,
    });
}

fn decode_spin_target(reader: &mut Reader<'_>) -> Result<ForwardSpinTarget, ForwardParallelError> {
    let lines = match reader.u8()? {
        u8::MAX => ForwardSpinLineRequirement::Any,
        value @ 0..=4 => ForwardSpinLineRequirement::Exact(value),
        value @ 0x80..=0x84 => ForwardSpinLineRequirement::AtLeast(value & 0x7f),
        _ => {
            return Err(ForwardParallelError::InvalidWire(
                "forward_spin_lines_invalid",
            ))
        }
    };
    let category = match reader.u8()? {
        0 => ForwardSpinCategory::Any,
        1 => ForwardSpinCategory::T,
        2 => ForwardSpinCategory::Other,
        _ => {
            return Err(ForwardParallelError::InvalidWire(
                "forward_spin_category_invalid",
            ))
        }
    };
    Ok(ForwardSpinTarget::with_line_requirement(lines, category))
}

fn encode_config(output: &mut Vec<u8>, config: ForwardSearchConfig) {
    encode_board(output, config.board);
    output.push(config.height);
    output.push(u8::from(config.hold_enabled));
    output.push(u8::from(config.representative_per_queue));
    output.push(rule_code(config.rule_profile));
    output.push(spin_profile_code(config.spin_profile));
    output.push(match config.line_clear_policy {
        ForwardLineClearPolicy::Any => 0,
        ForwardLineClearPolicy::PreserveBackToBack => 1,
    });
    encode_option_u16(output, config.initial_combo);
    encode_option_u16(output, config.initial_back_to_back);
    match config.mode {
        ForwardSearchMode::MaximumDamage => output.push(0),
        ForwardSearchMode::DamageAtLeast(minimum) => {
            output.push(2);
            put_u32(output, minimum);
        }
        ForwardSearchMode::SpinFinder(target) => {
            output.push(1);
            encode_spin_target(output, target);
        }
        ForwardSearchMode::MaximumRen => output.push(3),
    }
}

fn decode_config(reader: &mut Reader<'_>) -> Result<ForwardSearchConfig, ForwardParallelError> {
    let board = decode_board(reader)?;
    let height = reader.u8()?;
    let hold_enabled = reader.bool()?;
    let representative_per_queue = reader.bool()?;
    let rule_profile = rule_from_code(reader.u8()?)?;
    let spin_profile = spin_profile_from_code(reader.u8()?)?;
    let line_clear_policy = match reader.u8()? {
        0 => ForwardLineClearPolicy::Any,
        1 => ForwardLineClearPolicy::PreserveBackToBack,
        _ => {
            return Err(ForwardParallelError::InvalidWire(
                "forward_line_clear_policy_invalid",
            ))
        }
    };
    let initial_combo = reader.option_u16()?;
    let initial_back_to_back = reader.option_u16()?;
    let mode = match reader.u8()? {
        0 => ForwardSearchMode::MaximumDamage,
        2 => ForwardSearchMode::DamageAtLeast(reader.u32()?),
        1 => ForwardSearchMode::SpinFinder(decode_spin_target(reader)?),
        3 => ForwardSearchMode::MaximumRen,
        _ => return Err(ForwardParallelError::InvalidWire("forward_mode_invalid")),
    };
    Ok(ForwardSearchConfig {
        board,
        height,
        hold_enabled,
        rule_profile,
        spin_profile,
        initial_combo,
        initial_back_to_back,
        line_clear_policy,
        mode,
        damage_floor: 0,
        representative_per_queue,
    })
}

fn encode_state(output: &mut Vec<u8>, key: StateKey, damage: TetrioDamageState) {
    encode_board(output, key.board);
    output.push(piece_code(key.active));
    put_u32(output, key.cursor);
    output.push(key.hold.map_or(u8::MAX, piece_code));
    encode_option_u16(output, damage.combo());
    encode_option_u16(output, damage.back_to_back());
    put_u32(output, damage.total_damage());
}

fn decode_state(
    reader: &mut Reader<'_>,
) -> Result<(StateKey, TetrioDamageState), ForwardParallelError> {
    let board = decode_board(reader)?;
    let active = piece_from_code(reader.u8()?)?;
    let cursor = reader.u32()?;
    let hold = match reader.u8()? {
        u8::MAX => None,
        code => Some(piece_from_code(code)?),
    };
    let combo = reader.option_u16()?;
    let back_to_back = reader.option_u16()?;
    let total_damage = reader.u32()?;
    let damage = TetrioDamageState::from_parts(combo, back_to_back, total_damage);
    Ok((
        StateKey {
            board,
            active,
            cursor,
            hold,
            combo,
            back_to_back,
        },
        damage,
    ))
}

fn encode_action(output: &mut Vec<u8>, action: &ExpandedAction) {
    match action {
        ExpandedAction::Child {
            key,
            damage_state,
            step,
        } => {
            output.push(0);
            encode_state(output, *key, *damage_state);
            encode_action_step(output, step);
        }
        ExpandedAction::TerminalExpansion {
            key,
            damage_state,
            step,
            generated_locks,
            actions,
        } => {
            output.push(4);
            encode_state(output, *key, *damage_state);
            encode_action_step(output, step);
            put_u64(output, *generated_locks);
            put_u32(output, actions.len() as u32);
            for action in actions {
                encode_action(output, action);
            }
        }
        ExpandedAction::DamageTerminal {
            board,
            total_damage,
            step,
        } => {
            output.push(1);
            encode_board(output, *board);
            put_u32(output, *total_damage);
            encode_action_step(output, step);
        }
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
            output.push(2);
            encode_board(output, *board);
            output.push(rotation.quarter_turns());
            output.push(*x as u8);
            output.push(*y as u8);
            output.push(piece_code(*piece));
            output.push(u8::from(*mini));
            output.push(*lines);
            put_u32(output, *total_damage);
            encode_action_step(output, step);
        }
        ExpandedAction::RenTerminal {
            board,
            ren_count,
            step,
        } => {
            output.push(3);
            encode_board(output, *board);
            output.push(*ren_count);
            encode_action_step(output, step);
        }
    }
}

fn decode_action(reader: &mut Reader<'_>) -> Result<ExpandedAction, ForwardParallelError> {
    decode_action_level(reader, true)
}

fn decode_action_level(
    reader: &mut Reader<'_>,
    allow_terminal: bool,
) -> Result<ExpandedAction, ForwardParallelError> {
    match reader.u8()? {
        0 => {
            let (key, damage_state) = decode_state(reader)?;
            Ok(ExpandedAction::Child {
                key,
                damage_state,
                step: decode_action_step(reader)?,
            })
        }
        1 => Ok(ExpandedAction::DamageTerminal {
            board: decode_board(reader)?,
            total_damage: reader.u32()?,
            step: decode_action_step(reader)?,
        }),
        2 => Ok(ExpandedAction::Spin {
            board: decode_board(reader)?,
            rotation: RotationState::from_quarter_turns(reader.u8()?)
                .map_err(|_| ForwardParallelError::InvalidWire("forward_rotation_invalid"))?,
            x: reader.u8()? as i8,
            y: reader.u8()? as i8,
            piece: piece_from_code(reader.u8()?)?,
            mini: reader.bool()?,
            lines: reader.u8()?,
            total_damage: reader.u32()?,
            step: decode_action_step(reader)?,
        }),
        3 => Ok(ExpandedAction::RenTerminal {
            board: decode_board(reader)?,
            ren_count: reader.u8()?,
            step: decode_action_step(reader)?,
        }),
        4 if allow_terminal => {
            let (key, damage_state) = decode_state(reader)?;
            let step = decode_action_step(reader)?;
            let generated_locks = reader.u64()?;
            let count = reader.collection_count(MIN_ACTION_BYTES)?;
            let mut actions = Vec::with_capacity(count);
            for _ in 0..count {
                actions.push(decode_action_level(reader, false)?);
            }
            Ok(ExpandedAction::TerminalExpansion {
                key,
                damage_state,
                step,
                generated_locks,
                actions,
            })
        }
        _ => Err(ForwardParallelError::InvalidWire(
            "forward_action_tag_invalid",
        )),
    }
}

fn encode_report(output: &mut Vec<u8>, report: &ForwardSearchReport) {
    encode_board(output, ForwardBoard::from_words(report.initial_board()));
    put_u64(output, report.visited_states());
    put_u64(output, report.generated_locks());
    put_u32(output, report.peak_frontier() as u32);
    put_u32(output, report.outcomes().len() as u32);
    for outcome in report.outcomes() {
        put_u32(output, outcome.source_pattern_index());
        encode_piece_slice(output, outcome.source_queue());
        output.push(match outcome.group() {
            None => 0,
            Some(ForwardSpinGroup::T) => 1,
            Some(ForwardSpinGroup::Other) => 2,
            Some(ForwardSpinGroup::Integrated) => 3,
        });
        encode_board(output, ForwardBoard::from_words(outcome.final_board()));
        output.push(outcome.spin_piece().map_or(u8::MAX, piece_code));
        output.push(u8::from(outcome.spin_mini()));
        output.push(outcome.spin_lines());
        output.push(outcome.ren_count().unwrap_or(u8::MAX));
        put_u32(output, outcome.total_damage());
        put_decimal_string(output, outcome.evidence_path_count());
        output.push(u8::from(outcome.evidence_complete()));
        put_u32(output, outcome.path().len() as u32);
        for step in outcome.path() {
            encode_step(output, step);
        }
    }
}

fn decode_report(
    reader: &mut Reader<'_>,
    representative: bool,
    fields: bool,
) -> Result<ForwardSearchReport, ForwardParallelError> {
    let initial_board = decode_board(reader)?.words();
    let visited_states = reader.u64()?;
    let generated_locks = reader.u64()?;
    let peak_frontier = reader.count()?;
    let outcome_count = reader.collection_count(MIN_OUTCOME_BYTES)?;
    let mut outcomes = Vec::with_capacity(outcome_count);
    // Equal wire slices have the same decoded source. Keep accepting mixed
    // queues and validate every byte whenever the source changes.
    let mut previous: Option<(&[u8], Arc<[PieceKind]>)> = None;
    for _ in 0..outcome_count {
        let source_pattern_index = reader.u32()?;
        let queue_len = reader.collection_count(1)?;
        let bytes = reader.take(queue_len)?;
        let source_queue = match &previous {
            Some((known, queue)) if *known == bytes => Arc::clone(queue),
            _ => {
                let queue: Arc<[PieceKind]> = bytes
                    .iter()
                    .copied()
                    .map(piece_from_code)
                    .collect::<Result<_, _>>()?;
                previous = Some((bytes, Arc::clone(&queue)));
                queue
            }
        };
        let group = match reader.u8()? {
            0 => None,
            1 => Some(ForwardSpinGroup::T),
            2 => Some(ForwardSpinGroup::Other),
            3 => Some(ForwardSpinGroup::Integrated),
            _ => {
                return Err(ForwardParallelError::InvalidWire(
                    "forward_spin_group_invalid",
                ))
            }
        };
        let final_board = decode_board(reader)?.words();
        let spin_piece = match reader.u8()? {
            u8::MAX => None,
            code => Some(piece_from_code(code)?),
        };
        let spin_mini = reader.bool()?;
        let spin_lines = reader.u8()?;
        let ren_count = match reader.u8()? {
            u8::MAX => None,
            value => Some(value),
        };
        let total_damage = reader.u32()?;
        let evidence_path_count = reader.decimal_string()?;
        let evidence_complete = reader.bool()?;
        if !evidence_complete
            && !((fields || representative && outcome_count == 1) && evidence_path_count == "1")
        {
            return Err(ForwardParallelError::InvalidWire(
                "forward_evidence_incomplete",
            ));
        }
        let path_count = reader.collection_count(MIN_STEP_BYTES)?;
        let mut path = Vec::with_capacity(path_count);
        for _ in 0..path_count {
            path.push(decode_step(reader)?);
        }
        let mut outcome = ForwardSearchOutcome::new(
            0,
            source_pattern_index,
            source_queue,
            group,
            final_board,
            spin_piece,
            spin_mini,
            spin_lines,
            ren_count,
            total_damage,
            path,
        )
        .with_evidence_path_count(evidence_path_count);
        if !evidence_complete {
            outcome.mark_representative();
        }
        outcomes.push(outcome);
    }
    Ok(ForwardSearchReport::new(
        true,
        initial_board,
        1,
        visited_states,
        generated_locks,
        peak_frontier,
        outcomes,
    ))
}

fn encode_step(output: &mut Vec<u8>, step: &ForwardPathStep) {
    output.push(piece_code(step.piece()));
    output.push(step.rotation().quarter_turns());
    output.push(step.placement_rotation().quarter_turns());
    output.push(step.x() as u8);
    output.push(step.y() as u8);
    output.push(match step.hold_decision() {
        "none" => 0,
        "store" => 1,
        "swap" => 2,
        _ => u8::MAX,
    });
    output.push(step.cleared_lines());
    match step.spin() {
        None => output.push(0),
        Some((piece, mini)) => {
            output.push(1);
            output.push(piece_code(
                PieceKind::from_ascii(piece).expect("standard spin piece"),
            ));
            output.push(u8::from(mini));
        }
    }
    put_u32(output, step.damage());
    put_u32(output, step.total_damage());
    encode_board(output, ForwardBoard::from_words(step.placement_mask()));
    put_u32(output, step.cleared_row_mask());
    encode_board(output, ForwardBoard::from_words(step.board_after()));
}

fn encode_action_step(output: &mut Vec<u8>, step: &ForwardPathStep) {
    output.push(piece_code(step.piece()));
    output.push(step.placement_rotation().quarter_turns());
    output.push(step.x() as u8);
    output.push(step.y() as u8);
    output.push(match step.hold_decision() {
        "none" => 0,
        "store" => 1,
        "swap" => 2,
        _ => u8::MAX,
    });
    output.push(step.cleared_lines());
    match step.spin() {
        None => output.push(0),
        Some((piece, mini)) => {
            output.push(1);
            output.push(piece_code(
                PieceKind::from_ascii(piece).expect("standard spin piece"),
            ));
            output.push(u8::from(mini));
        }
    }
    put_u32(output, step.damage());
}

fn decode_step(reader: &mut Reader<'_>) -> Result<ForwardPathStep, ForwardParallelError> {
    let piece = piece_from_code(reader.u8()?)?;
    let rotation = RotationState::from_quarter_turns(reader.u8()?)
        .map_err(|_| ForwardParallelError::InvalidWire("forward_step_rotation_invalid"))?;
    let placement_rotation = RotationState::from_quarter_turns(reader.u8()?)
        .map_err(|_| ForwardParallelError::InvalidWire("forward_placement_rotation_invalid"))?;
    let x = reader.u8()? as i8;
    let y = reader.u8()? as i8;
    let hold = match reader.u8()? {
        0 => "none",
        1 => "store",
        2 => "swap",
        _ => return Err(ForwardParallelError::InvalidWire("forward_hold_invalid")),
    };
    let cleared_lines = reader.u8()?;
    let spin = match reader.u8()? {
        0 => None,
        1 => Some((piece_from_code(reader.u8()?)?.as_ascii(), reader.bool()?)),
        _ => {
            return Err(ForwardParallelError::InvalidWire(
                "forward_spin_flag_invalid",
            ))
        }
    };
    let damage = reader.u32()?;
    let total_damage = reader.u32()?;
    let placement_mask = decode_board(reader)?.words();
    let cleared_row_mask = reader.u32()?;
    let board_after = decode_board(reader)?.words();
    Ok(ForwardPathStep::new(
        piece,
        rotation,
        placement_rotation,
        x,
        y,
        hold,
        cleared_lines,
        spin,
        damage,
        total_damage,
        placement_mask,
        cleared_row_mask,
        board_after,
    ))
}

fn decode_action_step(reader: &mut Reader<'_>) -> Result<ForwardPathStep, ForwardParallelError> {
    let piece = piece_from_code(reader.u8()?)?;
    let rotation = RotationState::from_quarter_turns(reader.u8()?)
        .map_err(|_| ForwardParallelError::InvalidWire("forward_step_rotation_invalid"))?;
    let x = reader.u8()? as i8;
    let y = reader.u8()? as i8;
    let hold = match reader.u8()? {
        0 => "none",
        1 => "store",
        2 => "swap",
        _ => return Err(ForwardParallelError::InvalidWire("forward_hold_invalid")),
    };
    let cleared_lines = reader.u8()?;
    let spin = match reader.u8()? {
        0 => None,
        1 => Some((piece_from_code(reader.u8()?)?.as_ascii(), reader.bool()?)),
        _ => {
            return Err(ForwardParallelError::InvalidWire(
                "forward_spin_flag_invalid",
            ))
        }
    };
    let damage = reader.u32()?;
    Ok(ForwardPathStep::new(
        piece,
        rotation,
        rotation,
        x,
        y,
        hold,
        cleared_lines,
        spin,
        damage,
        0,
        [0; 4],
        0,
        [0; 4],
    ))
}

// Shallow locks usually occupy only word zero. Encode the actual nonzero
// words, not the configured height. This also handles floating and wide
// placements without truncation or reconstructing any lock at the receiver.
fn encode_board(output: &mut Vec<u8>, board: ForwardBoard) {
    let [low, b, c, d] = board.words();
    if (b | c | d) == 0 {
        output.push(u8::from(low != 0));
        if low != 0 {
            put_u64(output, low);
        }
        return;
    }
    let mask = u8::from(low != 0)
        | (u8::from(b != 0) << 1)
        | (u8::from(c != 0) << 2)
        | (u8::from(d != 0) << 3);
    output.push(mask);
    for word in [low, b, c, d] {
        if word != 0 {
            put_u64(output, word);
        }
    }
}

fn decode_board(reader: &mut Reader<'_>) -> Result<ForwardBoard, ForwardParallelError> {
    let mut mask = reader.u8()?;
    if mask > 15 {
        return Err(ForwardParallelError::InvalidWire(
            "forward_board_mask_invalid",
        ));
    }
    let mut words = [0; 4];
    while mask != 0 {
        words[mask.trailing_zeros() as usize] = reader.u64()?;
        mask &= mask - 1;
    }
    Ok(ForwardBoard::from_words(words))
}

fn encode_piece_slice(output: &mut Vec<u8>, pieces: &[PieceKind]) {
    put_u32(output, pieces.len() as u32);
    output.extend(pieces.iter().map(|piece| piece_code(*piece)));
}

fn decode_piece_vec(reader: &mut Reader<'_>) -> Result<Vec<PieceKind>, ForwardParallelError> {
    let count = reader.collection_count(1)?;
    let mut pieces = Vec::with_capacity(count);
    for _ in 0..count {
        pieces.push(piece_from_code(reader.u8()?)?);
    }
    Ok(pieces)
}

fn piece_code(piece: PieceKind) -> u8 {
    PieceKind::STANDARD_TETROMINOES
        .iter()
        .position(|candidate| *candidate == piece)
        .expect("standard piece") as u8
}

fn piece_from_code(code: u8) -> Result<PieceKind, ForwardParallelError> {
    PieceKind::STANDARD_TETROMINOES
        .get(usize::from(code))
        .copied()
        .ok_or(ForwardParallelError::InvalidWire("forward_piece_invalid"))
}

fn rule_code(profile: RuleProfileId) -> u8 {
    match profile {
        RuleProfileId::SrsPlus => 0,
        RuleProfileId::Srs => 1,
        RuleProfileId::SrsX => 2,
        RuleProfileId::NoKick => 3,
        RuleProfileId::Asc => 4,
        RuleProfileId::Ars => 5,
        RuleProfileId::Custom => 6,
        RuleProfileId::Jstris180 => 7,
    }
}

fn rule_from_code(code: u8) -> Result<RuleProfileId, ForwardParallelError> {
    match code {
        0 => Ok(RuleProfileId::SrsPlus),
        1 => Ok(RuleProfileId::Srs),
        2 => Ok(RuleProfileId::SrsX),
        3 => Ok(RuleProfileId::NoKick),
        4 => Ok(RuleProfileId::Asc),
        5 => Ok(RuleProfileId::Ars),
        6 => Ok(RuleProfileId::Custom),
        7 => Ok(RuleProfileId::Jstris180),
        _ => Err(ForwardParallelError::InvalidWire("forward_rule_invalid")),
    }
}

fn spin_profile_code(profile: SpinProfileId) -> u8 {
    match profile {
        SpinProfileId::Disabled => 0,
        SpinProfileId::TSpinSimple => 1,
        SpinProfileId::TSpins => 2,
        SpinProfileId::TSpinsPlus => 3,
        SpinProfileId::AllSpin => 4,
        SpinProfileId::AllSpinPlus => 5,
        SpinProfileId::AllMini => 6,
        SpinProfileId::AllMiniPlus => 7,
    }
}

fn spin_profile_from_code(code: u8) -> Result<SpinProfileId, ForwardParallelError> {
    match code {
        0 => Ok(SpinProfileId::Disabled),
        1 => Ok(SpinProfileId::TSpinSimple),
        2 => Ok(SpinProfileId::TSpins),
        3 => Ok(SpinProfileId::TSpinsPlus),
        4 => Ok(SpinProfileId::AllSpin),
        5 => Ok(SpinProfileId::AllSpinPlus),
        6 => Ok(SpinProfileId::AllMini),
        7 => Ok(SpinProfileId::AllMiniPlus),
        _ => Err(ForwardParallelError::InvalidWire(
            "forward_spin_profile_invalid",
        )),
    }
}

fn encode_option_u16(output: &mut Vec<u8>, value: Option<u16>) {
    put_u16(output, value.unwrap_or(u16::MAX));
}

fn put_header(output: &mut Vec<u8>, magic: u32) {
    put_u32(output, magic);
    put_u32(output, WIRE_VERSION);
}

fn put_u16(output: &mut Vec<u8>, value: u16) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn put_u64(output: &mut Vec<u8>, value: u64) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn put_decimal_string(output: &mut Vec<u8>, value: &str) {
    debug_assert!(!value.is_empty());
    debug_assert!(value.bytes().all(|byte| byte.is_ascii_digit()));
    debug_assert!(value == "0" || !value.starts_with('0'));
    put_u32(
        output,
        u32::try_from(value.len()).expect("forward decimal count length fits the wire"),
    );
    output.extend_from_slice(value.as_bytes());
}

struct Reader<'a> {
    input: &'a [u8],
    cursor: usize,
}

impl<'a> Reader<'a> {
    const fn new(input: &'a [u8]) -> Self {
        Self { input, cursor: 0 }
    }

    fn require_header(&mut self, magic: u32) -> Result<(), ForwardParallelError> {
        if self.u32()? != magic {
            return Err(ForwardParallelError::InvalidWire(
                "forward_wire_magic_mismatch",
            ));
        }
        if self.u32()? != WIRE_VERSION {
            return Err(ForwardParallelError::InvalidWire(
                "forward_wire_version_unsupported",
            ));
        }
        Ok(())
    }

    fn count(&mut self) -> Result<usize, ForwardParallelError> {
        Ok(self.u32()? as usize)
    }

    /// A packet cannot declare more elements than its remaining encoded
    /// bytes. Numeric metadata is independent of allocation and has no
    /// unrelated product-level item ceiling.
    fn collection_count(
        &mut self,
        minimum_encoded_bytes: usize,
    ) -> Result<usize, ForwardParallelError> {
        let count = self.count()?;
        if count > (self.input.len() - self.cursor) / minimum_encoded_bytes {
            return Err(ForwardParallelError::InvalidWire(
                "forward_wire_count_exceeded",
            ));
        }
        Ok(count)
    }

    fn bool(&mut self) -> Result<bool, ForwardParallelError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ForwardParallelError::InvalidWire("forward_bool_invalid")),
        }
    }

    fn decimal_string(&mut self) -> Result<&'a str, ForwardParallelError> {
        let length = self.collection_count(1)?;
        let bytes = self.take(length)?;
        if bytes.is_empty()
            || !bytes.iter().all(u8::is_ascii_digit)
            || bytes == b"0"
            || (bytes.len() > 1 && bytes[0] == b'0')
        {
            return Err(ForwardParallelError::InvalidWire(
                "forward_decimal_count_invalid",
            ));
        }
        std::str::from_utf8(bytes)
            .map_err(|_| ForwardParallelError::InvalidWire("forward_decimal_count_invalid"))
    }

    fn option_u16(&mut self) -> Result<Option<u16>, ForwardParallelError> {
        Ok(match self.u16()? {
            u16::MAX => None,
            value => Some(value),
        })
    }

    fn u8(&mut self) -> Result<u8, ForwardParallelError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, ForwardParallelError> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("two bytes"),
        ))
    }

    fn u32(&mut self) -> Result<u32, ForwardParallelError> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn u64(&mut self) -> Result<u64, ForwardParallelError> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], ForwardParallelError> {
        let end = self
            .cursor
            .checked_add(length)
            .ok_or(ForwardParallelError::InvalidWire(
                "forward_wire_length_overflow",
            ))?;
        let value = self
            .input
            .get(self.cursor..end)
            .ok_or(ForwardParallelError::InvalidWire("forward_wire_truncated"))?;
        self.cursor = end;
        Ok(value)
    }

    fn finish(self) -> Result<(), ForwardParallelError> {
        if self.cursor == self.input.len() {
            Ok(())
        } else {
            Err(ForwardParallelError::InvalidWire(
                "forward_wire_trailing_bytes",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use clearra_core_domain::{
        board::standard_pc_board::Board256Mask,
        execution_cancellation::{ExecutionCancellationToken, ExecutionControl},
    };
    use clearra_rules::profile::rule_profile::RuleProfileId;
    use clearra_scoring::profile::SpinProfileId;
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

    use super::*;
    use crate::{ForwardPieceSource, ForwardSearchSession};

    fn run_serial(query: ForwardSearchQuery) -> ForwardSearchReport {
        let control = ExecutionControl::new(ExecutionCancellationToken::new());
        ForwardSearchSession::new(query)
            .expect("serial session")
            .run_to_completion(&control)
            .expect("serial search")
    }

    #[test]
    fn fused_worker_tail_matches_serial_terminal_oracle_including_evidence() {
        let control = ExecutionControl::default();
        let mut saw_folded = false;
        for mode in [
            ForwardSearchMode::MaximumDamage,
            ForwardSearchMode::DamageAtLeast(0),
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::default()),
        ] {
            // Leave a double for O after an off-center T. The spin fixture
            // needs real corner support to survive the worker's prefilter.
            let (board, profile) = if matches!(mode, ForwardSearchMode::SpinFinder(_)) {
                (0x100005, SpinProfileId::AllMiniPlus)
            } else {
                (0x3fc | (0x3fc << 10), SpinProfileId::TSpins)
            };
            let query = ForwardSearchQuery::new(
                Board256Mask::from_words([board, 0, 0, 0]),
                4,
                vec![PieceKind::T, PieceKind::O],
                true,
                RuleProfileId::SrsPlus,
                profile,
                None,
                None,
                mode,
            );
            let config = ForwardSearchConfig::from_query(&query);
            let queue = query.piece_source().sequence_at(0);
            let mut serial = ForwardQueueSession::new(config, queue.clone(), 0);
            let mut parallel = ForwardQueueSession::new(config, queue.clone(), 0);
            let key = serial.materialize_state_key(serial.current[0].key);
            let damage = serial.current[0].damage_state();
            let parents = serial.current[0].traces;
            let mut workspace =
                ReachabilityWorkspace::new(config.height, config.rule_profile).unwrap();
            let mut actions = Vec::new();
            let mut seen = SeenLockOutcomes::default();
            let generated = expand_search_node(
                config,
                &queue,
                key,
                damage,
                &control,
                &mut workspace,
                &mut actions,
                &mut seen,
            )
            .unwrap();
            let expected_fused = actions
                .iter()
                .filter(|action| {
                    matches!(action,
                ExpandedAction::Child { key, .. } if (key.cursor as usize) >= queue.len())
                })
                .count();
            assert!(expected_fused > 0);
            for action in actions {
                match action {
                    ExpandedAction::Child {
                        key,
                        damage_state,
                        step,
                    } if (key.cursor as usize) >= queue.len() => serial
                        .expand_terminal_child(
                            parents,
                            key,
                            damage_state,
                            step,
                            &control,
                            &mut workspace,
                        )
                        .unwrap(),
                    other => serial.absorb_action(parents, other),
                }
            }
            let coordinator = ForwardParallelCoordinator::new(query, 8).unwrap();
            let mut worker =
                ForwardParallelWorker::new(&coordinator.worker_initialization()).unwrap();
            let (_, bytes) = worker
                .consume(
                    &encode_tasks(&[WireTask::Expand {
                        id: 1,
                        key,
                        damage,
                        damage_floor: 0,
                        fuse_terminal: true,
                    }]),
                    &control,
                )
                .unwrap();
            let WireResult::Expansion {
                generated_locks,
                folded_terminal_states,
                actions,
                ..
            } = decode_results(&bytes, false).unwrap().pop().unwrap()
            else {
                panic!("expansion");
            };
            saw_folded |= folded_terminal_states > 0;
            parallel.visited_states += folded_terminal_states;
            parallel.generated_locks += generated_locks - generated;
            assert_eq!(
                folded_terminal_states as usize
                    + actions
                        .iter()
                        .filter(|action| matches!(action, ExpandedAction::TerminalExpansion { .. }))
                        .count(),
                expected_fused
            );
            for action in actions {
                parallel.absorb_action(parents, action);
            }
            let oracle = serial.build_report(&control).unwrap();
            assert_eq!(parallel.build_report(&control).unwrap(), oracle);

            // Typed and wire transports must emit exactly the same packet.
            let mut native = ForwardQueueSession::new(config, queue, 0);
            let (_, mut result) = worker
                .consume_batch(
                    ForwardParallelBatch(vec![WireTask::Expand {
                        id: 1,
                        key,
                        damage,
                        damage_floor: 0,
                        fuse_terminal: true,
                    }]),
                    &control,
                )
                .unwrap();
            assert_eq!(encode_results(&result.0), bytes);
            let WireResult::Expansion {
                generated_locks,
                folded_terminal_states,
                actions,
                ..
            } = result.0.pop().unwrap()
            else {
                panic!("native expansion");
            };
            native.visited_states += folded_terminal_states;
            native.generated_locks += generated_locks - generated;
            for action in actions {
                native.absorb_action(parents, action);
            }
            assert_eq!(native.build_report(&control).unwrap(), oracle);
        }
        assert!(saw_folded);
    }

    #[test]
    fn wire_omits_only_zero_words_and_checks_bounds() {
        for mask in 0_u8..16 {
            let words = std::array::from_fn(|i| {
                if mask & (1 << i) == 0 {
                    0
                } else {
                    u64::MAX - i as u64
                }
            });
            let mut bytes = Vec::new();
            encode_board(&mut bytes, ForwardBoard::from_words(words));
            assert_eq!(bytes.len(), 1 + 8 * mask.count_ones() as usize);
            let mut reader = Reader::new(&bytes);
            assert_eq!(decode_board(&mut reader).unwrap().words(), words);
            reader.finish().unwrap();
            bytes.pop();
            assert!(decode_board(&mut Reader::new(&bytes)).is_err());
        }
        assert!(decode_board(&mut Reader::new(&[16])).is_err());
    }

    #[test]
    fn wire_counts_admit_real_metadata_and_reject_unbacked_allocations() {
        let value = 10_000_001_u32.to_le_bytes();
        assert_eq!(Reader::new(&value).count().unwrap(), 10_000_001);
        assert!(Reader::new(&value).collection_count(1).is_err());
        let mut tasks = Vec::new();
        put_header(&mut tasks, TASK_MAGIC);
        put_u32(&mut tasks, u32::MAX);
        assert!(decode_tasks(&tasks).is_err());
    }

    fn run_parallel(
        query: ForwardSearchQuery,
        reported_workers_used: usize,
    ) -> ForwardSearchReport {
        let control = ExecutionControl::new(ExecutionCancellationToken::new());
        let mut coordinator = ForwardParallelCoordinator::new(query, 4).expect("coordinator");
        let initialization = coordinator.worker_initialization();
        let mut workers = (0..3)
            .map(|_| ForwardParallelWorker::new(&initialization).expect("worker"))
            .collect::<Vec<_>>();

        loop {
            let mut partials = Vec::new();
            let mut completed = false;
            for worker in &mut workers {
                let (status, batch) = coordinator.produce(256, &control).expect("produce");
                match status {
                    ForwardParallelProduce::Batch => {
                        let (_, partial) = worker.consume(&batch, &control).expect("consume");
                        partials.push(partial);
                    }
                    ForwardParallelProduce::Completed => {
                        completed = true;
                        break;
                    }
                    ForwardParallelProduce::Pending => break,
                    ForwardParallelProduce::Cancelled => panic!("unexpected cancellation"),
                }
            }
            for partial in partials.into_iter().rev() {
                coordinator.absorb(&partial, &control).expect("absorb");
            }
            if completed {
                break;
            }
        }
        coordinator
            .finish_with_control(reported_workers_used, &control)
            .expect("parallel finish")
    }

    #[test]
    fn folded_spin_tail_keeps_first_path_and_all_parent_weights() {
        use PieceKind::*;
        let mut nonempty = 0;
        let mut weighted_terminal = false;
        for hold in [false, true] {
            for policy in [
                ForwardLineClearPolicy::Any,
                ForwardLineClearPolicy::PreserveBackToBack,
            ] {
                for (profile, target) in [
                    (
                        SpinProfileId::TSpinsPlus,
                        ForwardSpinTarget::new(Some(1), ForwardSpinCategory::T),
                    ),
                    (
                        SpinProfileId::AllMiniPlus,
                        ForwardSpinTarget::at_least(1, ForwardSpinCategory::Other),
                    ),
                    (SpinProfileId::AllSpinPlus, ForwardSpinTarget::default()),
                ] {
                    let query = ForwardSearchQuery::new(
                        Board256Mask::from_words([0x280f8ffff8f, 0, 0, 0]),
                        8,
                        vec![I, O, T, S],
                        hold,
                        RuleProfileId::SrsPlus,
                        profile,
                        None,
                        None,
                        ForwardSearchMode::SpinFinder(target),
                    )
                    .with_line_clear_policy(policy);
                    let mut expected = run_serial(query.clone());
                    canonicalize_outcomes(expected.outcomes_mut(), &ExecutionControl::default())
                        .expect("canonicalize serial outcomes");
                    let actual = run_parallel(query, 4);
                    nonempty += usize::from(!expected.outcomes().is_empty());
                    weighted_terminal |= actual
                        .outcomes()
                        .iter()
                        .any(|o| o.path().len() == 4 && o.evidence_path_count() != "1");
                    assert_eq!(
                        actual.outcomes(),
                        expected.outcomes(),
                        "{hold:?} {policy:?} {profile:?}"
                    );
                }
            }
        }
        assert!(nonempty > 0 && weighted_terminal);
    }

    fn field_query(source: ForwardPieceSource, hold: bool, board: u64) -> ForwardSearchQuery {
        ForwardSearchQuery::new_with_source(
            Board256Mask::from_words([board, 0, 0, 0]),
            8,
            source,
            hold,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        )
        .with_guarantee(crate::ForwardGuarantee {
            kind: crate::ForwardGuaranteeKind::Build,
            all_locks: false,
        })
    }

    #[test]
    fn retired_field_proof_crosses_isolates_without_losing_the_first_witness() {
        // Both I then O and O then I empty the field. Each root goes to a
        // fresh worker, so only the wire can prevent duplicate PC proofs.
        let q = field_query(
            ForwardPieceSource::pattern(QueuePatternExpression::parse("[IO]!", 2).unwrap()),
            true,
            0xff | (0xf0 << 10),
        )
        .with_guarantee(crate::ForwardGuarantee {
            kind: crate::ForwardGuaranteeKind::Build,
            all_locks: true,
        });
        let oracle = run_serial(q.clone());
        assert!(oracle.outcomes().iter().any(|o| o.final_board() == [0; 4]));
        let mut coordinator = ForwardParallelCoordinator::new(q, 3).unwrap();
        let init = coordinator.worker_initialization();
        let control = ExecutionControl::default();
        let mut saved = false;
        loop {
            let (status, bytes) = coordinator.produce(1, &control).unwrap();
            if status == ForwardParallelProduce::Completed {
                break;
            }
            assert_eq!(status, ForwardParallelProduce::Batch);
            let execute = |input: &[u8]| {
                ForwardParallelWorker::new(&init)
                    .unwrap()
                    .consume(input, &control)
                    .unwrap()
                    .1
            };
            let partial = execute(&bytes);
            let mut tasks = decode_tasks(&bytes).unwrap();
            let WireTask::Field { task, .. } = &mut tasks[0] else {
                panic!("field task")
            };
            if task.retired.contains(&ForwardBoard::EMPTY) {
                task.retired.clear();
                let reference = execute(&encode_tasks(&tasks));
                if partial.len() < reference.len() {
                    saved = true;
                }
            }
            coordinator.absorb(&partial, &control).unwrap();
        }
        assert!(saved, "the second PC witness was already covered");
        assert_eq!(coordinator.finish(3).unwrap().outcomes(), oracle.outcomes());
    }

    #[test]
    fn field_wire_matches_serial_under_reversed_completion() {
        // Compare final IDs, canonical witnesses (including placement
        // rotations), automatic reflection, and full source cardinality.
        let pattern =
            |s| ForwardPieceSource::pattern(QueuePatternExpression::parse(s, 5040).unwrap());
        for q in [
            field_query(
                ForwardPieceSource::fixed_queue(vec![PieceKind::I; 3]),
                true,
                0,
            ),
            field_query(pattern("[JL]!"), false, 0),
            field_query(pattern("[IO]!"), false, 1),
            field_query(pattern("[IOT]!"), true, 0)
                .with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack),
            field_query(pattern("TI"), false, 0b1110001111 | (0b1111011111 << 10)),
        ] {
            let locks = q.piece_source().sequence_len();
            let serial = run_serial(q.clone());
            let parallel = run_parallel(q, 3);
            assert!(serial.outcomes().iter().all(|o| o.path().len() == locks));
            assert_eq!(serial.guarantee(), parallel.guarantee());
            assert_eq!(serial.outcomes(), parallel.outcomes());
            assert_eq!(parallel.workers_used(), 3);
        }
    }

    #[test]
    fn field_workers_continue_after_an_intermediate_perfect_clear() {
        let control = ExecutionControl::default().with_parallelism(3);
        let query = field_query(
            ForwardPieceSource::fixed_queue(vec![PieceKind::O, PieceKind::I]),
            false,
            0x3fc | (0x3fc << 10),
        );
        let serial = run_serial(query.clone());
        let native = crate::discover_guaranteed_fields(query.clone(), &control).unwrap();
        let wire = run_parallel(query, 3);
        for parallel in [native, wire] {
            assert_eq!(parallel.guarantee(), serial.guarantee());
            assert_eq!(parallel.outcomes(), serial.outcomes());
        }
        // O fills x=0,1 in the two bottom rows. Only I can follow,
        // and all 17 of its empty-board placements must survive.
        let mut remaining: std::collections::HashSet<_> = (0..7)
            .map(|x| 15u64 << x)
            .chain((0..10).map(|x| 0x40100401u64 << x))
            .collect();
        for o in serial.outcomes() {
            let path = o.path();
            assert_eq!(path.len(), 2);
            assert_ne!(o.final_board(), [0; 4]);
            if path[0].board_after() != [0; 4] {
                continue;
            }
            assert_eq!(path[0].piece(), PieceKind::O);
            assert_eq!(path[0].cleared_lines(), 2);
            assert_eq!(path[1].piece(), PieceKind::I);
            assert_eq!(path[1].cleared_lines(), 0);
            assert_eq!(path[1].placement_mask(), o.final_board());
            assert!(remaining.remove(&o.final_board()[0]));
        }
        assert!(remaining.is_empty());
    }

    #[test]
    fn field_roots_preserve_b2b_witnesses_and_native_activity() {
        use clearra_core_domain::execution_cancellation::{ExecutionProgress, ProgressSink};
        use std::sync::Mutex;
        #[derive(Default)]
        struct Samples {
            active: Mutex<Vec<ExecutionProgress>>,
            participants: Mutex<std::collections::HashSet<std::thread::ThreadId>>,
        }
        impl ProgressSink for Samples {
            fn report(&self, sample: ExecutionProgress) {
                match sample.stage {
                    "forward-search-workers" => self.active.lock().unwrap().push(sample),
                    "forward-search" => {
                        self.participants
                            .lock()
                            .unwrap()
                            .insert(std::thread::current().id());
                    }
                    _ => {}
                }
            }
        }
        let query = ForwardSearchQuery::new(
            Board256Mask::from_words([0x3f8, 0, 0, 0]),
            8,
            vec![PieceKind::T; 3],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpinSimple,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        )
        .with_guarantee(crate::ForwardGuarantee {
            kind: crate::ForwardGuaranteeKind::Build,
            all_locks: false,
        })
        .with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
        let samples = Arc::new(Samples::default());
        let control = ExecutionControl::default()
            .with_parallelism(9)
            .with_progress_sink(samples.clone());
        let serial = run_serial(query.clone());
        let wire = run_parallel(query.clone(), 3);
        let native = crate::discover_guaranteed_fields(query, &control).unwrap();
        assert!(!serial.outcomes().is_empty());
        assert_eq!(wire.outcomes(), serial.outcomes());
        assert_eq!(native.outcomes(), serial.outcomes());
        let participants = samples.participants.lock().unwrap().len();
        let snapshots = samples.active.lock().unwrap();
        assert_eq!(native.workers_used(), participants);
        assert!(snapshots
            .iter()
            .all(|p| p.total == Some(9) && p.completed <= participants as u64));
        assert_eq!(snapshots.last().unwrap().completed, 0);
        let peak = snapshots.iter().map(|p| p.completed).max().unwrap();
        assert!(peak > 0);
        eprintln!(
            "TTT fields={} native_participants={participants} peak={peak}/9",
            serial.outcomes().len()
        );
    }

    #[test]
    fn field_wire_carries_projected_ranks_without_expanding_p7() {
        let source = QueuePatternExpression::parse("[IOSZ]!P7", 0)
            .unwrap()
            .prefix(4);
        let q = field_query(ForwardPieceSource::pattern(source), true, 1)
            .with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
        assert!(ForwardParallelCoordinator::is_worthwhile(&q, 9));
        assert!(!ForwardParallelCoordinator::is_worthwhile(&q, 1));
        let coordinator = ForwardParallelCoordinator::new(q.clone(), 9).unwrap();
        let init = coordinator.worker_initialization();
        assert!(init.len() < 128);
        assert!(coordinator.field_roots());
        let worker = ForwardParallelWorker::new(&init).unwrap();
        assert_eq!(worker.initialization.fields.as_deref(), Some(&q));
        assert!(ForwardParallelWorker::new(&init[..init.len() - 1]).is_err());
    }

    fn split_field_query(all_locks: bool) -> ForwardSearchQuery {
        // Leave three open rows above a floor with single-cell side
        // gaps. The O fits one layer and five locks can clear two lines.
        // Many DFS partitions therefore reach the same final field.
        let mut floor = [0_u64; 4];
        for y in 0..21 {
            for x in 1..9 {
                let i = y * 10 + x;
                floor[i / 64] |= 1 << (i % 64);
            }
        }
        ForwardSearchQuery::new(
            Board256Mask::from_words(floor),
            24,
            vec![PieceKind::O; 5],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        )
        .with_guarantee(crate::ForwardGuarantee {
            kind: crate::ForwardGuaranteeKind::Build,
            all_locks,
        })
    }

    #[test]
    fn field_packets_scale_with_worker_waves_across_the_frontier() {
        for length in 4..=9 {
            let query = field_query(
                ForwardPieceSource::fixed_queue(vec![PieceKind::O; length]),
                false,
                0,
            );
            let roots = ForwardParallelCoordinator::new(query.clone(), 1)
                .unwrap()
                .progress()
                .layer_total;
            for workers in [2, 4, 9] {
                let packets = ForwardParallelCoordinator::new(query.clone(), workers)
                    .unwrap()
                    .progress()
                    .layer_total;
                let target = workers * TARGET_ADAPTIVE_BATCHES_PER_WORKER
                    * (length - 2).div_ceil(2);
                assert!(packets >= roots && packets >= workers);
                assert!(packets < target + roots);
                assert_eq!(packets % roots, 0);
            }
        }
    }

    #[test]
    fn field_intervals_reuse_second_locks_across_gaps_and_rebuild_late_parts() {
        let q = field_query(
            ForwardPieceSource::fixed_queue(vec![PieceKind::O; 4]),
            false,
            0,
        );
        let ctl = ExecutionControl::default();
        let mut coordinator = ForwardParallelCoordinator::new(q.clone(), 4).unwrap();
        let init = coordinator.worker_initialization();
        let mut worker = ForwardParallelWorker::new(&init).unwrap();
        let mut packets = Vec::new();
        for part in 0..3 {
            let (status, packet) = coordinator.produce(1, &ctl).unwrap();
            assert_eq!(status, ForwardParallelProduce::Batch);
            let mut tasks = decode_tasks(&packet).unwrap();
            let WireTask::Field { task, .. } = tasks.pop().unwrap() else {
                panic!("field task")
            };
            assert_eq!(task.part, part);
            packets.push(packet);
        }
        // The first and third intervals land on the same worker. The
        // second arrives late, after its actions have been discarded.
        let run = |worker: &mut ForwardParallelWorker, index: usize| {
            let (_, result) = worker.consume(&packets[index], &ctl).unwrap();
            let mut reports = decode_results(&result, false).unwrap();
            let WireResult::Field { report, .. } = reports.pop().unwrap() else {
                panic!("field report")
            };
            report
        };
        for index in [0, 2, 1] {
            let reference = run(&mut ForwardParallelWorker::new(&init).unwrap(), index);
            let actual = run(&mut worker, index);
            assert_eq!(actual.outcomes(), reference.outcomes());
            assert_eq!(
                actual.visited_states() + u64::from(index == 2),
                reference.visited_states()
            );
        }
        let serial = run_serial(q.clone());
        let wire = run_parallel(q.clone(), 3);
        let native = crate::discover_guaranteed_fields(q, &ctl.with_parallelism(4)).unwrap();
        assert!(!serial.outcomes().is_empty());
        assert_eq!(wire.outcomes(), serial.outcomes());
        assert_eq!(native.outcomes(), serial.outcomes());
    }

    #[test]
    fn field_slices_report_live_work_and_one_identical_reply() {
        let ctl = ExecutionControl::default();
        let q = field_query(
            ForwardPieceSource::fixed_queue(vec![
                PieceKind::T,
                PieceKind::T,
                PieceKind::I,
                PieceKind::O,
            ]),
            false,
            0x21000a5,
        )
        .with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
        let mut c = ForwardParallelCoordinator::new(q, 3).unwrap();
        let init = c.worker_initialization();
        let mut sliced = ForwardParallelWorker::new(&init).unwrap();
        let mut reference = ForwardParallelWorker::new(&init).unwrap();
        let mut yields = 0;
        for done in 0..2 {
            let (status, bytes) = c.produce(1, &ctl).unwrap();
            assert_eq!(status, ForwardParallelProduce::Batch);
            let expected = reference.consume(&bytes, &ctl).unwrap();
            let mut result = sliced.consume_slice(&bytes, &ctl).unwrap();
            let mut last = 0;
            while result.is_none() {
                yields += 1;
                let progress = sliced.progress();
                assert!(progress.visited_states >= last);
                last = progress.visited_states;
                assert!(last > 0);
                assert_eq!(progress.tasks_completed, done);
                assert!(sliced.has_pending_work());
                assert!(sliced.consume_slice(&bytes, &ctl).is_err());
                result = sliced.continue_slice(&ctl).unwrap();
            }
            assert!(!sliced.has_pending_work());
            assert!(sliced.continue_slice(&ctl).is_err());
            assert_eq!(result.unwrap(), expected);
            assert_eq!(
                sliced.progress().visited_states,
                reference.progress().visited_states
            );
            assert_eq!(
                sliced.progress().generated_locks,
                reference.progress().generated_locks
            );
            assert_eq!(sliced.progress().tasks_completed, done + 1);
        }
        assert!(yields > 0);
    }

    #[test]
    fn split_fields_keep_only_full_supply_witnesses() {
        let control = ExecutionControl::default().with_parallelism(9);
        for all_locks in [false, true] {
            let q = split_field_query(all_locks);
            let serial = run_serial(q.clone());
            // Five O pieces fill the only available layer, leaving
            // exactly the initial floor after the two-row clear.
            assert_eq!(serial.outcomes().len(), 1);
            let out = &serial.outcomes()[0];
            assert_eq!(out.final_board(), serial.initial_board());
            assert_eq!(out.path().len(), 5);
            assert!(out.path().iter().all(|s| s.piece() == PieceKind::O));
            assert!(out.path()[..4].iter().all(|s| s.cleared_lines() == 0));
            assert_eq!(out.path()[4].cleared_lines(), 2);
            let native = crate::discover_guaranteed_fields(q.clone(), &control).unwrap();
            let wire = run_parallel(q, 3);
            for parallel in [native, wire] {
                assert_eq!(parallel.guarantee(), serial.guarantee());
                assert_eq!(parallel.outcomes(), serial.outcomes());
            }
        }
    }

    #[test]
    fn slow_first_field_does_not_block_dispatch_or_change_witness_order() {
        let q = split_field_query(false);
        let serial = run_serial(q.clone());
        let control = ExecutionControl::default();
        let roots = ForwardParallelCoordinator::new(q.clone(), 1)
            .unwrap()
            .progress()
            .layer_total;
        let mut c = ForwardParallelCoordinator::new(q, 2).unwrap();
        let mut worker = ForwardParallelWorker::new(&c.worker_initialization()).unwrap();
        let total = c.progress().layer_total;
        assert!(total > roots && total > c.max_outstanding_tasks);
        let mut window = VecDeque::new();
        for _ in 0..c.max_outstanding_tasks {
            let (status, bytes) = c.produce(1, &control).unwrap();
            assert_eq!(status, ForwardParallelProduce::Batch);
            window.push_back(bytes);
        }
        assert!(c.waiting_for_field_results());
        assert_eq!(
            c.produce(1, &control).unwrap().0,
            ForwardParallelProduce::Pending
        );
        let slow = window.pop_front().unwrap();
        let (count, partial) = worker
            .consume(&window.pop_back().unwrap(), &control)
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(c.absorb(&partial, &control), Ok(1));
        assert!(!c.waiting_for_field_results());
        assert_eq!(c.progress().layer_done, 1);
        assert!(c.absorb(&partial, &control).is_err());
        // Dispatch and retire every other packet while rank 1 is held.
        while c.progress().tasks_dispatched < total as u64 {
            let (status, bytes) = c.produce(1, &control).unwrap();
            assert_eq!(status, ForwardParallelProduce::Batch);
            let (_, partial) = worker.consume(&bytes, &control).unwrap();
            c.absorb(&partial, &control).unwrap();
        }
        for bytes in window.into_iter().rev() {
            let (_, partial) = worker.consume(&bytes, &control).unwrap();
            c.absorb(&partial, &control).unwrap();
        }
        assert_eq!(c.progress().outstanding_tasks, 1);
        assert_eq!(c.progress().layer_done, total - 1);
        let (_, last) = worker.consume(&slow, &control).unwrap();
        let token = ExecutionCancellationToken::new();
        token.handle().cancel();
        assert_eq!(
            c.absorb(&last, &ExecutionControl::new(token)),
            Err(ForwardSearchError::Cancelled.into())
        );
        assert_eq!(c.progress().outstanding_tasks, 1);
        c.absorb(&last, &control).unwrap();
        assert_eq!(
            c.produce(1, &control).unwrap().0,
            ForwardParallelProduce::Completed
        );
        assert_eq!(c.finish(2).unwrap().outcomes(), serial.outcomes());
    }

    fn assert_exact_equivalence(query: ForwardSearchQuery) {
        let mut serial = run_serial(query.clone());
        let parallel = run_parallel(query, 4);
        canonicalize_outcomes(serial.outcomes_mut(), &ExecutionControl::default())
            .expect("canonicalize serial outcomes");
        assert_eq!(serial.initial_board(), parallel.initial_board());
        assert_eq!(serial.visited_states(), parallel.visited_states());
        assert_eq!(serial.generated_locks(), parallel.generated_locks());
        assert_eq!(serial.peak_frontier(), parallel.peak_frontier());
        assert_eq!(serial.maximum_damage(), parallel.maximum_damage());
        assert_eq!(serial.outcomes(), parallel.outcomes());
        assert_eq!(parallel.workers_used(), 4);
    }

    fn assert_same_search_semantics(mut left: ForwardSearchReport, mut right: ForwardSearchReport) {
        let control = ExecutionControl::default();
        canonicalize_outcomes(left.outcomes_mut(), &control).expect("canonicalize left outcomes");
        canonicalize_outcomes(right.outcomes_mut(), &control).expect("canonicalize right outcomes");
        assert_eq!(left.complete(), right.complete());
        assert_eq!(left.initial_board(), right.initial_board());
        assert_eq!(left.visited_states(), right.visited_states());
        assert_eq!(left.generated_locks(), right.generated_locks());
        assert_eq!(left.peak_frontier(), right.peak_frontier());
        assert_eq!(left.maximum_damage(), right.maximum_damage());
        assert_eq!(left.outcomes(), right.outcomes());
    }

    #[test]
    fn report_wire_reuses_equal_sources_and_checks_changed_sources() {
        let outcomes = [PieceKind::I, PieceKind::I, PieceKind::O]
            .into_iter()
            .map(|piece| {
                ForwardSearchOutcome::new(
                    0,
                    0,
                    Arc::from([piece]),
                    None,
                    [0; 4],
                    None,
                    false,
                    0,
                    None,
                    0,
                    Vec::new(),
                )
            })
            .collect();
        let report = ForwardSearchReport::new(true, [0; 4], 1, 0, 0, 0, outcomes);
        let mut bytes = Vec::new();
        encode_report(&mut bytes, &report);
        let decoded = decode_report(&mut Reader::new(&bytes), false, false).unwrap();
        assert_eq!(decoded, report);
        let rows = decoded.outcomes();
        assert!(std::ptr::eq(rows[0].source_queue(), rows[1].source_queue()));
        assert_ne!(rows[1].source_queue(), rows[2].source_queue());
        assert_eq!(rows[0].evidence_path_count(), "1");
    }

    #[test]
    fn report_wire_preserves_arbitrary_precision_spin_evidence_count() {
        let expected = "340282366920938463463374607431768211456";
        let report = ForwardSearchReport::new(
            true,
            [0; 4],
            1,
            0,
            0,
            0,
            vec![ForwardSearchOutcome::new(
                1,
                0,
                Arc::from([PieceKind::T]),
                Some(ForwardSpinGroup::T),
                [0; 4],
                Some(PieceKind::T),
                false,
                1,
                None,
                0,
                Vec::new(),
            )
            .with_evidence_path_count(expected.to_owned())],
        );
        let mut bytes = Vec::new();
        encode_report(&mut bytes, &report);
        let mut reader = Reader::new(&bytes);
        let decoded = decode_report(&mut reader, false, false).expect("decode report");
        reader.finish().expect("consume report bytes");

        assert_eq!(decoded.outcomes()[0].evidence_path_count(), expected);
        assert!(decoded.outcomes()[0].evidence_complete());
    }

    #[test]
    fn serial_and_partitioned_boundaries_normalize_completed_initial_rows() {
        let full = 0x3ff_u64;
        let raw_board = full | (0x003 << 10) | (full << 20) | (0x004 << 30);
        let normalized_board = 0x003 | (0x004 << 10);
        let query = |board, mode| {
            ForwardSearchQuery::new(
                Board256Mask::from_words([board, 0, 0, 0]),
                4,
                vec![PieceKind::T],
                false,
                RuleProfileId::SrsPlus,
                SpinProfileId::TSpins,
                None,
                None,
                mode,
            )
        };

        for mode in [
            ForwardSearchMode::MaximumDamage,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::default()),
        ] {
            let raw_serial = run_serial(query(raw_board, mode));
            let normalized_serial = run_serial(query(normalized_board, mode));
            let raw_parallel = run_parallel(query(raw_board, mode), 4);
            let normalized_parallel = run_parallel(query(normalized_board, mode), 4);

            for report in [
                &raw_serial,
                &normalized_serial,
                &raw_parallel,
                &normalized_parallel,
            ] {
                assert_eq!(report.initial_board(), [normalized_board, 0, 0, 0]);
            }
            assert_same_search_semantics(raw_serial.clone(), normalized_serial);
            assert_same_search_semantics(raw_parallel.clone(), normalized_parallel);
            assert_same_search_semantics(raw_serial, raw_parallel);
        }
    }

    #[test]
    fn finish_reports_the_actual_participating_worker_count() {
        let query = ForwardSearchQuery::new(
            Board256Mask::from_words([0; 4]),
            4,
            vec![PieceKind::O, PieceKind::O],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        let expected = run_parallel(query.clone(), 4);
        let actual = run_parallel(query, 2);

        assert_eq!(actual.workers_used(), 2);
        assert_eq!(actual.visited_states(), expected.visited_states());
        assert_eq!(actual.generated_locks(), expected.generated_locks());
        assert_eq!(actual.peak_frontier(), expected.peak_frontier());
        assert_eq!(actual.maximum_damage(), expected.maximum_damage());
        assert_eq!(actual.outcomes(), expected.outcomes());
    }

    #[test]
    fn reorder_window_rejects_unissued_duplicate_and_retired_ids() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            vec![PieceKind::O, PieceKind::T],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::DamageAtLeast(0),
        );
        let mut coordinator = ForwardParallelCoordinator::new(query, 4).unwrap();
        let control = ExecutionControl::default();
        let mut worker = ForwardParallelWorker::from_setup(coordinator.worker_setup()).unwrap();
        let (_, root) = coordinator.produce_batch(1, &control).unwrap();
        let (_, result) = worker.consume_batch(root, &control).unwrap();
        coordinator.absorb_batch(result, &control).unwrap();
        let (_, earlier) = coordinator.produce_batch(1, &control).unwrap();
        let (_, later) = coordinator.produce_batch(1, &control).unwrap();
        let (_, first) = worker.consume_batch(earlier, &control).unwrap();
        let (_, second) = worker.consume_batch(later, &control).unwrap();
        let resend = |id| {
            ForwardParallelResult(vec![WireResult::Expansion {
                id,
                generated_locks: 0,
                folded_terminal_states: 0,
                actions: Vec::new(),
            }])
        };
        let id = second.0[0].id();
        coordinator.absorb_batch(second, &control).unwrap();
        assert_eq!(
            coordinator.absorb_batch(resend(id), &control),
            Err(ForwardParallelError::InvalidState(
                "forward_parallel_task_result_duplicate"
            ))
        );
        assert_eq!(
            coordinator.absorb_batch(resend(u64::MAX), &control),
            Err(ForwardParallelError::InvalidState(
                "forward_parallel_task_not_pending"
            ))
        );
        assert_eq!(coordinator.progress().outstanding_tasks, 2);
        coordinator.absorb_batch(first, &control).unwrap();
        assert_eq!(coordinator.progress().outstanding_tasks, 0);
        assert_eq!(
            coordinator.absorb_batch(resend(id), &control),
            Err(ForwardParallelError::InvalidState(
                "forward_parallel_task_not_pending"
            ))
        );
    }

    #[test]
    fn typed_packets_match_wire_transport_with_reversed_completions() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            vec![PieceKind::O, PieceKind::T],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::DamageAtLeast(0),
        );
        let wire = run_parallel(query.clone(), 4);
        let control = ExecutionControl::default();
        let mut coordinator = ForwardParallelCoordinator::new(query, 4).unwrap();
        let mut worker = ForwardParallelWorker::from_setup(coordinator.worker_setup()).unwrap();
        let mut reversed = false;
        loop {
            let mut partials = Vec::new();
            let mut done = false;
            for _ in 0..3 {
                let (status, batch) = coordinator.produce_batch(1, &control).unwrap();
                match status {
                    ForwardParallelProduce::Batch => {
                        partials.push(worker.consume_batch(batch, &control).unwrap());
                    }
                    ForwardParallelProduce::Pending => break,
                    ForwardParallelProduce::Completed => {
                        done = true;
                        break;
                    }
                    ForwardParallelProduce::Cancelled => panic!("unexpected cancellation"),
                }
            }
            reversed |= partials.len() > 1;
            for (items, partial) in partials.into_iter().rev() {
                assert_eq!(coordinator.absorb_batch(partial, &control).unwrap(), items);
            }
            if done {
                break;
            }
        }
        assert!(reversed);
        assert_eq!(coordinator.finish_with_control(4, &control).unwrap(), wire);
    }

    #[test]
    fn bounded_passes_keep_all_optimal_paths_through_wire_and_retries() {
        // First feasible pass, one failed pass, and a short queue for
        // which neither positive threshold is possible.
        for (name, expected) in [
            ("OIZLSTJ", Some((4, 2))),
            ("OIJZTSL", Some((3, 3))),
            ("OISLTJZ", Some((2, 4))),
            ("IOSZT", None),
        ] {
            let query = ForwardSearchQuery::new(
                Board256Mask::from_words([0; 4]),
                8,
                name.chars()
                    .map(|c| PieceKind::from_ascii(c).unwrap())
                    .collect(),
                false,
                RuleProfileId::SrsPlus,
                SpinProfileId::AllMiniPlus,
                None,
                None,
                ForwardSearchMode::MaximumDamage,
            );
            let actual = run_serial(query.clone());
            if let Some((score, count)) = expected {
                assert_eq!(
                    (actual.maximum_damage(), actual.outcomes().len()),
                    (Some(score), count)
                );
            } else {
                assert_eq!(actual.maximum_damage(), Some(0));
                assert!(actual.outcomes().iter().all(|o| o.path().len() == 1));
            }
            assert_exact_equivalence(query);
        }
    }

    #[test]
    fn fixed_queue_layer_map_reduce_matches_serial_search_exactly() {
        let two_rows = (1_u64 << 20) - 1;
        let two_o_holes = 0b11_u64 | (0b11_u64 << 8) | (0b11_u64 << 10) | (0b11_u64 << 18);
        assert_exact_equivalence(ForwardSearchQuery::new(
            Board256Mask::from_words([two_rows & !two_o_holes, 0, 0, 0]),
            4,
            vec![PieceKind::O, PieceKind::O],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        ));
    }

    #[test]
    fn ren_public_candidate_ids_match_without_posthoc_serial_reordering() {
        let query = ForwardSearchQuery::new(
            Board256Mask::from_words([0x3fd, 0, 0, 0]),
            4,
            vec![PieceKind::T, PieceKind::I, PieceKind::I, PieceKind::I],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::Disabled,
            None,
            None,
            ForwardSearchMode::MaximumRen,
        );
        let serial = run_serial(query.clone());
        let parallel = run_parallel(query, 4);

        assert!(
            serial.outcomes().len() > 1,
            "fixture must exercise a tie family"
        );
        assert_eq!(serial.outcomes(), parallel.outcomes());
        assert_eq!(serial.canonical_outcome(), parallel.canonical_outcome());
    }

    #[test]
    fn damage_threshold_layer_map_reduce_matches_serial_search_exactly() {
        let row_without_left_cell = ((1_u64 << 10) - 1) & !1_u64;
        let board = row_without_left_cell | (row_without_left_cell << 10);
        assert_exact_equivalence(ForwardSearchQuery::new(
            Board256Mask::from_words([board, 0, 0, 0]),
            4,
            vec![PieceKind::I, PieceKind::O, PieceKind::T, PieceKind::J],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::DamageAtLeast(1),
        ));
    }

    #[test]
    fn pattern_queue_tasks_match_serial_search_exactly() {
        let right_blockers = (1_u64 << 2) | (1_u64 << 12);
        let pattern = QueuePatternExpression::parse("[OT]", 8).expect("pattern");
        assert_exact_equivalence(ForwardSearchQuery::new_with_source(
            Board256Mask::from_words([right_blockers, 0, 0, 0]),
            4,
            ForwardPieceSource::pattern(pattern),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::new(
                Some(0),
                ForwardSpinCategory::Other,
            )),
        ));
    }

    #[test]
    fn long_single_pattern_uses_exact_layer_map_reduce() {
        let pattern = QueuePatternExpression::parse("OOOOOO", 8).expect("pattern");
        assert_exact_equivalence(ForwardSearchQuery::new_with_source(
            Board256Mask::from_words([(1_u64 << 40) - 1, 0, 0, 0]),
            4,
            ForwardPieceSource::pattern(pattern),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::default()),
        ));
    }

    #[test]
    fn expanded_cursor_and_phase_round_trip_without_narrowing() {
        let key = StateKey {
            board: ForwardBoard::EMPTY,
            active: PieceKind::T,
            cursor: 65537,
            hold: None,
            combo: None,
            back_to_back: None,
        };
        let mut bytes = encode_tasks(&[WireTask::ExpandPattern {
            id: 1,
            pattern_index: 5,
            key,
            damage: TetrioDamageState::default(),
            damage_floor: 3,
            fuse_terminal: false,
        }]);
        let task = decode_tasks(&bytes).unwrap().pop().unwrap();
        let WireTask::ExpandPattern {
            key: round_trip,
            damage_floor,
            ..
        } = task
        else {
            panic!("pattern task")
        };
        assert_eq!(round_trip, key);
        assert_eq!(damage_floor, 3);
        *bytes.last_mut().unwrap() = 12;
        assert!(matches!(
            decode_tasks(&bytes).unwrap()[0],
            WireTask::ExpandPattern {
                damage_floor: 12,
                ..
            }
        ));
        *bytes.last_mut().unwrap() = 1;
        assert!(matches!(
            decode_tasks(&bytes),
            Err(ForwardParallelError::InvalidWire(
                "forward_damage_floor_invalid"
            ))
        ));
    }

    #[test]
    fn layered_damage_retries_and_independent_patterns_keep_each_queue() {
        for (pattern, mode, profile, board) in [
            (
                "OISLTJZ",
                ForwardSearchMode::MaximumDamage,
                SpinProfileId::AllMiniPlus,
                0,
            ),
            (
                "[IO]T",
                ForwardSearchMode::MaximumDamage,
                SpinProfileId::AllMiniPlus,
                0,
            ),
            (
                "[TI]III",
                ForwardSearchMode::MaximumRen,
                SpinProfileId::Disabled,
                0x3fd,
            ),
        ] {
            for one in [false, true] {
                let query = ForwardSearchQuery::new_with_source(
                    Board256Mask::from_words([board, 0, 0, 0]),
                    8,
                    ForwardPieceSource::pattern(QueuePatternExpression::parse(pattern, 8).unwrap()),
                    false,
                    RuleProfileId::SrsPlus,
                    profile,
                    None,
                    None,
                    mode,
                )
                .with_representative_per_queue(one);
                let report = run_parallel(query.clone(), 4);
                if pattern == "OISLTJZ" {
                    assert_eq!(report.maximum_damage(), Some(2));
                    assert_eq!(report.outcomes().len(), if one { 1 } else { 4 });
                }
                // Specialized summary solvers may visit fewer states than
                // layered traversal, but each canonical result must match.
                if one {
                    let serial = run_serial(query);
                    assert_eq!(serial.maximum_damage(), report.maximum_damage());
                    assert_eq!(serial.maximum_ren(), report.maximum_ren());
                    assert_eq!(serial.outcomes().len(), report.outcomes().len());
                    assert!(report.outcomes().windows(2).all(|pair| pair[0]
                        .source_pattern_index()
                        < pair[1].source_pattern_index()));
                } else {
                    assert_exact_equivalence(query);
                }
            }
        }
    }

    #[test]
    fn broad_independent_queues_batch_then_shrink_and_retire_in_order() {
        // With a single nearly full row, REN stops after at most one clear.
        // The 720 different queues cover both successful and empty reports.
        let query = ForwardSearchQuery::new_with_source(
            Board256Mask::from_words([0x3fe, 0, 0, 0]),
            4,
            ForwardPieceSource::pattern(QueuePatternExpression::parse("[IOTSZJ]!", 720).unwrap()),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::Disabled,
            None,
            None,
            ForwardSearchMode::MaximumRen,
        );
        let workers = 4;
        let fixed = ForwardParallelCoordinator::new_with_batch_policy(
            query.clone(),
            workers,
            ForwardParallelBatchPolicy::Fixed,
        )
        .unwrap();
        assert_eq!(fixed.max_outstanding_tasks, workers * 4);
        assert_eq!(fixed.selected_batch_capacity(256, BatchTransport::Native), 32);
        let serial = run_serial(query.clone());
        assert!(!serial.outcomes().is_empty());
        let mut coordinator = ForwardParallelCoordinator::new(query, workers).unwrap();
        assert_eq!(coordinator.max_outstanding_tasks, workers * 2 * 8);
        assert_eq!(coordinator.selected_batch_capacity(3, BatchTransport::Native), 3);
        let ctl = ExecutionControl::default();
        let mut worker = ForwardParallelWorker::new(&coordinator.worker_initialization()).unwrap();
        let mut pending = Vec::new();
        let mut sizes = Vec::new();
        loop {
            let (status, bytes) = coordinator.produce(256, &ctl).unwrap();
            match status {
                ForwardParallelProduce::Batch => {
                    let (count, reply) = worker.consume(&bytes, &ctl).unwrap();
                    assert!((1..=12).contains(&count));
                    sizes.push(count);
                    pending.push((count, reply));
                    assert!(coordinator.outstanding_tasks() <= workers * 16);
                }
                ForwardParallelProduce::Pending => {
                    assert!(coordinator.waiting_for_results());
                    assert!(!pending.is_empty());
                    while let Some((count, reply)) = pending.pop() {
                        assert_eq!(coordinator.absorb(&reply, &ctl).unwrap(), count);
                    }
                }
                ForwardParallelProduce::Completed => break,
                ForwardParallelProduce::Cancelled => panic!("unexpected cancellation"),
            }
        }
        assert_eq!(sizes.first(), Some(&12));
        assert_eq!(sizes.last(), Some(&1));
        assert!(sizes.len() < 120);
        assert_eq!(coordinator.progress().tasks_completed, 720);
        let parallel = coordinator.finish(workers).unwrap();
        assert_eq!(parallel.maximum_ren(), serial.maximum_ren());
        assert_same_search_semantics(serial, parallel);
    }

    #[test]
    fn broad_pattern_universe_keeps_pattern_level_parallelism() {
        assert!(should_layer_pattern_search(6, 1, 8));
        assert!(should_layer_pattern_search(8, 2, 8));
        assert!(should_layer_pattern_search(4, 1, 2));
        assert!(should_layer_pattern_search(5, 2, 4));
        assert!(!should_layer_pattern_search(3, 1, 8));
        assert!(!should_layer_pattern_search(6, 0, 8));
        assert!(should_layer_pattern_search(6, 3, 8));
        assert!(!should_layer_pattern_search(6, 5, 8));
        assert!(!should_layer_pattern_search(7, 5_040, 8));
    }

    #[test]
    fn forward_admission_includes_long_single_and_two_pattern_queries() {
        let long_single = QueuePatternExpression::parse("IIIIII", 8).expect("pattern");
        let two_short = QueuePatternExpression::parse("[IO]!T", 8).expect("pattern");
        let singleton = QueuePatternExpression::parse("IIII", 8).expect("pattern");
        let below_threshold = QueuePatternExpression::parse("III", 8).expect("pattern");
        let query = |pattern| {
            ForwardSearchQuery::new_with_source(
                Board256Mask::EMPTY,
                8,
                ForwardPieceSource::pattern(pattern),
                false,
                RuleProfileId::SrsPlus,
                SpinProfileId::TSpins,
                None,
                None,
                ForwardSearchMode::MaximumDamage,
            )
        };

        assert!(ForwardParallelCoordinator::is_worthwhile(
            &query(long_single),
            8
        ));
        assert!(ForwardParallelCoordinator::is_worthwhile(
            &query(two_short),
            8
        ));
        assert!(ForwardParallelCoordinator::is_worthwhile(
            &query(singleton),
            2
        ));
        assert!(!ForwardParallelCoordinator::is_worthwhile(
            &query(below_threshold),
            8
        ));
    }

    #[test]
    fn sparse_layered_patterns_keep_ranked_witnesses_with_and_without_hold() {
        for expression in ["OOOO", "[IO]OOOO"] {
            for hold in [false, true] {
                for representative in [false, true] {
                    let query = ForwardSearchQuery::new_with_source(
                        Board256Mask::from_words([0x3fc | (0x3fc << 10), 0, 0, 0]),
                        2,
                        ForwardPieceSource::pattern(
                            QueuePatternExpression::parse(expression, 8).unwrap(),
                        ),
                        hold,
                        RuleProfileId::SrsPlus,
                        SpinProfileId::TSpins,
                        None,
                        None,
                        ForwardSearchMode::MaximumDamage,
                    )
                    .with_representative_per_queue(representative);
                    let coordinator = ForwardParallelCoordinator::new(query.clone(), 4).unwrap();
                    assert!(matches!(
                        coordinator.state,
                        CoordinatorState::Pattern(PatternCoordinator { layered: true, .. })
                    ));
                    // Reverse-order worker replies exercise the rank barrier.
                    let mut expected = run_serial(query.clone());
                    canonicalize_outcomes(expected.outcomes_mut(), &ExecutionControl::default())
                        .unwrap();
                    let actual = run_parallel(query, 4);
                    assert!(!actual.outcomes().is_empty());
                    assert_eq!(actual.outcomes(), expected.outcomes());
                }
            }
        }
    }

    #[test]
    fn encoded_frontier_bounds_handoffs_and_fills_available_lanes() {
        for workers in [2, 3, 6, 9, 16] {
            for layer in [1, 2, 26, 32, 304, 3207, 8192] {
                for limit in [1, 5, 64, 96] {
                    let mut remaining = layer;
                    let mut packets = 0;
                    while remaining > 0 {
                        let count = encoded_frontier_capacity(layer, remaining, workers, limit);
                        assert!((1..=remaining.min(limit)).contains(&count));
                        remaining -= count;
                        packets += 1;
                    }
                    assert!(packets >= workers.min(layer));
                    assert!(packets <= layer.div_ceil(limit) + 3 * workers);
                }
            }
        }
        assert_eq!(encoded_frontier_capacity(304, 304, 6, 64), 26);
        assert_eq!(encoded_frontier_capacity(304, 104, 6, 64), 13);
    }

    #[test]
    fn adaptive_batches_keep_eight_waves_per_compute_worker_without_synthetic_roots() {
        assert_eq!(adaptive_batch_capacity(140, 7 * 8, 32), 3);
        assert_eq!(adaptive_batch_capacity(10, 7 * 8, 32), 1);
        assert_eq!(adaptive_batch_capacity(10_000, 7 * 8, 32), 32);
        assert_eq!(adaptive_batch_capacity(0, 7 * 8, 32), 1);
    }

    #[test]
    fn forward_parallel_wire_preserves_jstris_180_rule_identity() {
        let id = RuleProfileId::Jstris180;

        assert_eq!(rule_from_code(rule_code(id)).expect("Jstris rule code"), id);
    }

    #[test]
    fn compact_action_wire_preserves_the_actual_placement_rotation() {
        let step = ForwardPathStep::new(
            PieceKind::I,
            RotationState::Zero,
            RotationState::Two,
            2,
            3,
            "swap",
            1,
            None,
            4,
            9,
            [1, 2, 3, 4],
            5,
            [6, 7, 8, 9],
        );
        let mut wire = Vec::new();
        encode_action_step(&mut wire, &step);

        let mut reader = Reader::new(&wire);
        let decoded = decode_action_step(&mut reader).expect("compact action step");
        reader.finish().expect("complete compact action step");

        assert_eq!(decoded.piece(), PieceKind::I);
        assert_eq!(decoded.rotation(), RotationState::Two);
        assert_eq!(decoded.placement_rotation(), RotationState::Two);
        assert_eq!(decoded.x(), 2);
        assert_eq!(decoded.y(), 3);
        assert_eq!(decoded.hold_decision(), "swap");
        assert_eq!(decoded.cleared_lines(), 1);
        assert_eq!(decoded.damage(), 4);
    }

    #[test]
    fn host_waits_for_fixed_layered_and_independent_results_only_when_drained() {
        let ctl = ExecutionControl::default();
        let pattern = |s| ForwardPieceSource::pattern(QueuePatternExpression::parse(s, 8).unwrap());
        for (source, initial_batches) in [
            (ForwardPieceSource::fixed_queue(vec![PieceKind::O; 4]), 1),
            (pattern("OOOOOO"), 1),
            (pattern("[IO]!T"), 2),
        ] {
            let q = ForwardSearchQuery::new_with_source(
                Board256Mask::EMPTY,
                4,
                source,
                false,
                RuleProfileId::SrsPlus,
                SpinProfileId::TSpins,
                None,
                None,
                ForwardSearchMode::DamageAtLeast(0),
            );
            let mut coordinator = ForwardParallelCoordinator::new(q, 4).unwrap();
            let mut worker =
                ForwardParallelWorker::new(&coordinator.worker_initialization()).unwrap();
            let mut replies = Vec::new();
            for _ in 0..initial_batches {
                assert!(!coordinator.waiting_for_results());
                let (status, bytes) = coordinator.produce(64, &ctl).unwrap();
                assert_eq!(status, ForwardParallelProduce::Batch);
                replies.push(worker.consume(&bytes, &ctl).unwrap().1);
            }
            assert_eq!(
                coordinator.produce(64, &ctl).unwrap().0,
                ForwardParallelProduce::Pending
            );
            for reply in replies.into_iter().rev() {
                assert!(coordinator.waiting_for_results());
                coordinator.absorb(&reply, &ctl).unwrap();
            }
            assert!(!coordinator.waiting_for_results());
        }
    }

    #[test]
    fn coordinator_backpressures_a_full_reorder_window() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            vec![PieceKind::I, PieceKind::O, PieceKind::T, PieceKind::S],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        let mut coordinator = ForwardParallelCoordinator::new(query, 4).expect("coordinator");
        let max_outstanding_tasks = coordinator.max_outstanding_tasks;
        assert_eq!(max_outstanding_tasks, 4 * 32 * 4);
        let CoordinatorState::Fixed(fixed) = &mut coordinator.state else {
            panic!("fixed coordinator");
        };
        fixed
            .pending
            .resize_with(max_outstanding_tasks, || (0, None));

        let control = ExecutionControl::new(ExecutionCancellationToken::new());
        let (status, batch) = coordinator
            .produce(256, &control)
            .expect("backpressure result");
        assert_eq!(status, ForwardParallelProduce::Pending);
        assert!(coordinator.waiting_for_results());
        assert!(batch.is_empty());
    }

    #[test]
    fn cancelled_absorb_short_circuits_before_wire_decoding() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            vec![PieceKind::I, PieceKind::O, PieceKind::T, PieceKind::S],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        let mut coordinator = ForwardParallelCoordinator::new(query, 4).expect("coordinator");
        let cancellation = ExecutionCancellationToken::new();
        cancellation.handle().cancel();
        let control = ExecutionControl::new(cancellation);

        assert_eq!(
            coordinator
                .absorb(&[0xff], &control)
                .expect_err("cancelled absorb"),
            ForwardParallelError::Search(ForwardSearchError::Cancelled)
        );
    }
}
// SRP rationale: this module has one behavior-level change reason: the exact coordinator/worker protocol and its bounded, deterministic multi-worker scheduling.
