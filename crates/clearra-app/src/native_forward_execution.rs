//! Native host driver for move-only forward-search batches.
//!
//! Native hosts dedicate all requested compute workers to persistent Rust
//! threads. Frontier production and ordered reduction move with their owner
//! through that same pool. Management observes progress and cancellation.

use std::{
    collections::VecDeque,
    sync::{
        mpsc::{self, Receiver, SyncSender},
        Arc, Condvar, Mutex, OnceLock,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use clearra_core_domain::{
    execution_cancellation::ExecutionControl,
    parallel_work::{
        try_for_each_chunk, with_compute_coordinator, with_compute_worker, ParallelWorkError,
    },
};
use clearra_forward_search::{
    ForwardParallelBatch, ForwardParallelCoordinator, ForwardParallelError, ForwardParallelProduce,
    ForwardParallelProgress, ForwardParallelResult, ForwardParallelWorker,
    ForwardParallelWorkerInitialization, ForwardSearchError, ForwardSearchQuery,
    ForwardSearchReport, ForwardSearchSession,
};

const FORWARD_BATCH_CAPACITY: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeForwardExecutionPlan {
    Serial,
    Parallel {
        total_workers: usize,
        worker_threads: usize,
    },
}

impl NativeForwardExecutionPlan {
    fn for_query(query: &ForwardSearchQuery, requested_workers: usize) -> Self {
        let total_workers = requested_workers.max(1);
        if total_workers == 1 || query.guarantee().is_some() {
            return Self::Serial;
        }
        Self::Parallel {
            total_workers,
            worker_threads: total_workers,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeForwardExecutionError {
    Search(ForwardSearchError),
    Parallel(ForwardParallelError),
    WorkerSpawn,
    WorkerChannelClosed,
    WorkerPanicked,
    WorkerResultCountMismatch,
    CoordinatorStalled,
}

impl NativeForwardExecutionError {
    pub(crate) const fn is_cancelled(self) -> bool {
        matches!(
            self,
            Self::Search(ForwardSearchError::Cancelled)
                | Self::Parallel(ForwardParallelError::Search(ForwardSearchError::Cancelled))
        )
    }

    pub(crate) const fn is_request_error(self) -> bool {
        self.request_error().is_some()
    }

    pub(crate) const fn request_error(self) -> Option<ForwardSearchError> {
        match self {
            Self::Search(ForwardSearchError::Cancelled)
            | Self::Parallel(ForwardParallelError::Search(ForwardSearchError::Cancelled)) => None,
            Self::Search(error) | Self::Parallel(ForwardParallelError::Search(error)) => {
                Some(error)
            }
            Self::Parallel(ForwardParallelError::InvalidWire(_))
            | Self::Parallel(ForwardParallelError::InvalidState(_))
            | Self::WorkerSpawn
            | Self::WorkerChannelClosed
            | Self::WorkerPanicked
            | Self::WorkerResultCountMismatch
            | Self::CoordinatorStalled => None,
        }
    }

    pub(crate) const fn reason(self) -> &'static str {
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
            Self::Parallel(error) => error.reason(),
            Self::WorkerSpawn => "forward_native_worker_spawn_failed",
            Self::WorkerChannelClosed => "forward_native_worker_channel_closed",
            Self::WorkerPanicked => "forward_native_worker_panicked",
            Self::WorkerResultCountMismatch => "forward_native_worker_result_count_mismatch",
            Self::CoordinatorStalled => "forward_native_coordinator_stalled",
        }
    }
}

impl From<ForwardSearchError> for NativeForwardExecutionError {
    fn from(value: ForwardSearchError) -> Self {
        Self::Search(value)
    }
}

impl From<ForwardParallelError> for NativeForwardExecutionError {
    fn from(value: ForwardParallelError) -> Self {
        Self::Parallel(value)
    }
}

enum WorkerRequest {
    Consume(ForwardParallelBatch),
    Produce {
        coordinator: Box<ForwardParallelCoordinator>,
        completed: Vec<(usize, ForwardParallelResult)>,
        available_packets: usize,
    },
}

enum WorkerCompletion {
    Progress,
    Completed(ForwardSearchReport, ForwardParallelProgress),
    Failed(NativeForwardExecutionError),
}

struct ProducedForwardWork {
    coordinator: Box<ForwardParallelCoordinator>,
    status: ForwardParallelProduce,
    batches: Vec<ForwardParallelBatch>,
    progress: ForwardParallelProgress,
}

// A compute worker borrows the sole frontier owner to produce or retire
// packets. The lock protects only the handoff. Other workers can continue
// taking prepared packets while the owner reduces a previous wave.
struct FrontierExchange {
    initialization: OnceLock<ForwardParallelWorkerInitialization>,
    state: Mutex<FrontierState>,
    ready: Condvar,
    workers: usize,
    report_progress: bool,
}

struct FrontierState {
    owner: Option<Box<ForwardParallelCoordinator>>,
    queue: VecDeque<ForwardParallelBatch>,
    completed: Vec<(usize, ForwardParallelResult)>,
    consuming: usize,
    wait_for_results: bool,
    stopped: bool,
    latest_progress: ForwardParallelProgress,
    progress_queued: bool,
}

impl FrontierExchange {
    #[cfg(test)]
    fn new(coordinator: ForwardParallelCoordinator, workers: usize, report_progress: bool) -> Self {
        let mut exchange = Self::starting(workers, report_progress);
        exchange.state.get_mut().unwrap().owner = Some(Box::new(coordinator));
        exchange
    }

    fn starting(workers: usize, report_progress: bool) -> Self {
        Self {
            initialization: OnceLock::new(),
            workers,
            report_progress,
            state: Mutex::new(FrontierState {
                owner: None,
                queue: VecDeque::with_capacity(workers),
                completed: Vec::with_capacity(workers),
                consuming: 0,
                wait_for_results: false,
                stopped: false,
                latest_progress: ForwardParallelProgress::default(),
                progress_queued: false,
            }),
            ready: Condvar::new(),
        }
    }

    fn event_channel(&self) -> (SyncSender<WorkerCompletion>, Receiver<WorkerCompletion>) {
        // One progress notification and at most one terminal event per worker.
        // Even if management is still acquiring permits, no exiting worker
        // must wait for it to drain the channel before releasing its permit.
        mpsc::sync_channel(self.workers.saturating_add(1))
    }

    fn take_progress(&self) -> Result<ForwardParallelProgress, NativeForwardExecutionError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| NativeForwardExecutionError::WorkerPanicked)?;
        state.progress_queued = false;
        Ok(state.latest_progress)
    }

    fn stop(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stopped = true;
        self.ready.notify_all();
    }

    fn claim(
        &self,
        completed: Option<(usize, ForwardParallelResult)>,
        control: &ExecutionControl,
    ) -> Result<Option<WorkerRequest>, NativeForwardExecutionError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| NativeForwardExecutionError::WorkerPanicked)?;
        if let Some(result) = completed {
            state.consuming = state
                .consuming
                .checked_sub(1)
                .ok_or(NativeForwardExecutionError::WorkerResultCountMismatch)?;
            state.completed.push(result);
        }
        loop {
            if state.stopped {
                return Ok(None);
            }
            if control.is_cancelled() {
                return Err(ForwardSearchError::Cancelled.into());
            }
            // Keep a reserve of ready packets to overlap issuance and
            // reduction with the remaining consumers. At most N are queued,
            // with the core's smaller outstanding-state cap always enforced.
            if state.queue.len() <= self.workers / 2
                && (!state.wait_for_results || !state.completed.is_empty())
            {
                if let Some(coordinator) = state.owner.take() {
                    return Ok(Some(WorkerRequest::Produce {
                        coordinator,
                        completed: std::mem::take(&mut state.completed),
                        available_packets: self.workers - state.queue.len(),
                    }));
                }
            }
            if let Some(batch) = state.queue.pop_front() {
                state.consuming += 1;
                return Ok(Some(WorkerRequest::Consume(batch)));
            }
            if state.owner.is_some() && state.consuming == 0 {
                return Err(NativeForwardExecutionError::CoordinatorStalled);
            }
            // The manager observes cancellation independently and calls stop
            // on all exit paths, including progress callback panics.
            state = self
                .ready
                .wait(state)
                .map_err(|_| NativeForwardExecutionError::WorkerPanicked)?;
        }
    }

    fn publish(
        &self,
        work: ProducedForwardWork,
        requested: usize,
        events: &SyncSender<WorkerCompletion>,
        control: &ExecutionControl,
    ) -> Result<bool, NativeForwardExecutionError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| NativeForwardExecutionError::WorkerPanicked)?;
        if state.stopped {
            return Ok(false);
        }
        if state.owner.is_some()
            || work.batches.len() > requested
            || state.queue.len() + work.batches.len() > self.workers
        {
            return Err(NativeForwardExecutionError::WorkerResultCountMismatch);
        }
        match work.status {
            ForwardParallelProduce::Cancelled => return Err(ForwardSearchError::Cancelled.into()),
            ForwardParallelProduce::Completed => {
                if !state.queue.is_empty() || !state.completed.is_empty() || state.consuming != 0 {
                    return Err(NativeForwardExecutionError::WorkerResultCountMismatch);
                }
                state.stopped = true;
                drop(state);
                self.ready.notify_all();
                // Release peers before reconstruction so the final producer
                // can reuse spare compute permits during a large projection.
                // Management never waits for joins before projection starts.
                let report = work
                    .coordinator
                    .finish_with_control(self.workers, control)?;
                events
                    .send(WorkerCompletion::Completed(report, work.progress))
                    .map_err(|_| NativeForwardExecutionError::WorkerChannelClosed)?;
                return Ok(false);
            }
            ForwardParallelProduce::Batch | ForwardParallelProduce::Pending => {}
        }
        state.wait_for_results = work.batches.len() < requested;
        let wake = work.batches.len();
        state.queue.extend(work.batches);
        state.owner = Some(work.coordinator);
        // The manager only observes progress. Coalesce hot-loop reports and
        // send the final snapshot unconditionally with the completed owner.
        let p = work.progress;
        if self.report_progress
            && (state.latest_progress.visited_states == 0 && p.visited_states != 0
                || p.layer_index != state.latest_progress.layer_index
                || p.patterns_completed != state.latest_progress.patterns_completed
                || p.visited_states
                    .saturating_sub(state.latest_progress.visited_states)
                    >= 4096)
        {
            state.latest_progress = p;
            if !state.progress_queued {
                events
                    .try_send(WorkerCompletion::Progress)
                    .map_err(|_| NativeForwardExecutionError::WorkerChannelClosed)?;
                state.progress_queued = true;
            }
        }
        drop(state);
        if wake > 1 {
            self.ready.notify_all();
        } else if wake == 1 {
            self.ready.notify_one();
        }
        Ok(true)
    }
}

fn on_forward_compute_worker<T: Send>(
    control: &ExecutionControl,
    operation: impl FnOnce() -> Result<T, NativeForwardExecutionError> + Send,
) -> Result<T, NativeForwardExecutionError> {
    let operation = Mutex::new(Some(operation));
    let result = Mutex::new(None);
    try_for_each_chunk(
        control,
        1,
        1,
        || Ok::<_, NativeForwardExecutionError>(()),
        |_, _| {
            let operation = operation
                .lock()
                .map_err(|_| NativeForwardExecutionError::WorkerPanicked)?
                .take()
                .ok_or(NativeForwardExecutionError::WorkerResultCountMismatch)?;
            let completed = operation()?;
            *result
                .lock()
                .map_err(|_| NativeForwardExecutionError::WorkerPanicked)? = Some(completed);
            Ok(())
        },
    )
    .map_err(|error| match error {
        ParallelWorkError::Worker(error) => error,
        ParallelWorkError::Cancelled => ForwardSearchError::Cancelled.into(),
        ParallelWorkError::ThreadSpawnFailed => NativeForwardExecutionError::WorkerSpawn,
        ParallelWorkError::WorkerPanicked => NativeForwardExecutionError::WorkerPanicked,
    })?;
    result
        .into_inner()
        .map_err(|_| NativeForwardExecutionError::WorkerPanicked)?
        .ok_or(NativeForwardExecutionError::WorkerResultCountMismatch)
}

pub(crate) fn run_native_forward_search(
    query: ForwardSearchQuery,
    requested_workers: usize,
    control: &ExecutionControl,
) -> Result<ForwardSearchReport, NativeForwardExecutionError> {
    let control = control
        .clone()
        .with_parallelism_if_unbound(requested_workers.max(1));
    if control.is_cancelled() {
        return Err(NativeForwardExecutionError::Search(
            ForwardSearchError::Cancelled,
        ));
    }
    if query.guarantee().is_some() {
        return clearra_forward_search::discover_guaranteed_fields(query, &control)
            .map_err(Into::into);
    }
    match NativeForwardExecutionPlan::for_query(&query, control.parallelism()) {
        NativeForwardExecutionPlan::Serial => on_forward_compute_worker(&control, || {
            control.report_progress("forward-search-workers", 1, Some(1));
            let result = ForwardSearchSession::new(query)?
                .run_to_completion(&control)
                .map_err(NativeForwardExecutionError::from);
            control.report_progress("forward-search-workers", 0, Some(1));
            result
        }),
        NativeForwardExecutionPlan::Parallel {
            total_workers,
            worker_threads,
        } => run_parallel_forward_search(query, total_workers, worker_threads, &control),
    }
}

fn run_parallel_forward_search(
    query: ForwardSearchQuery,
    total_workers: usize,
    worker_threads: usize,
    control: &ExecutionControl,
) -> Result<ForwardSearchReport, NativeForwardExecutionError> {
    debug_assert!(worker_threads > 0);
    debug_assert_eq!(total_workers, worker_threads);

    // The caller only admits, observes and drains workers. If it already
    // owns a slot, lend that slot to the same pool for the whole call.
    let exchange = Arc::new(FrontierExchange::starting(
        worker_threads,
        control.progress_sink.is_some(),
    ));
    with_compute_coordinator(control, || {
        let mut initial = Some(query);
        let (events, receiver) = exchange.event_channel();
        let mut handles = Vec::with_capacity(worker_threads);
        for worker_index in 0..worker_threads {
            let sender = events.clone();
            // Independent pattern sessions can also emit local progress.
            // Only the manager publishes cumulative request-level counters.
            let mut worker_control = control.clone();
            worker_control.progress_sink = None;
            // The first worker prepares the query as soon as it starts.
            // Subsequent workers attach to the same immutable setup lazily.
            let bootstrap = initial.take();
            let pool = Arc::clone(&exchange);
            let Some(permit) = control
                .compute_budget()
                .acquire_worker(&control.cancellation)
            else {
                exchange.stop();
                drop(receiver);
                let _ = join_workers(handles);
                return Err(ForwardSearchError::Cancelled.into());
            };
            let handle = match thread::Builder::new()
                .name(format!("clearra-forward-{worker_index}"))
                .spawn(move || {
                    with_compute_worker(permit, || {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let worker = if let Some(query) = bootstrap {
                                let Some(worker) =
                                    start_frontier(query, &pool, &sender, &worker_control)?
                                else {
                                    return Ok(());
                                };
                                Some(worker)
                            } else {
                                None
                            };
                            forward_worker_main(worker, &pool, &sender, &worker_control)
                        }))
                        .unwrap_or(Err(NativeForwardExecutionError::WorkerPanicked));
                        if let Err(error) = result {
                            pool.stop();
                            let _ = sender.send(WorkerCompletion::Failed(error));
                        }
                    });
                }) {
                Ok(handle) => handle,
                Err(_) => {
                    control.cancellation.handle().cancel();
                    exchange.stop();
                    drop(receiver);
                    let _ = join_workers(handles);
                    return Err(NativeForwardExecutionError::WorkerSpawn);
                }
            };
            handles.push(handle);
        }
        drop(events);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drive_parallel_coordinator(&exchange, &receiver, control)
        }))
        .unwrap_or(Err(NativeForwardExecutionError::WorkerPanicked));
        if result
            .as_ref()
            .is_err_and(|error| !error.is_request_error())
        {
            control.cancellation.handle().cancel();
        }
        exchange.stop();
        drop(receiver);
        let joined = join_workers(handles);
        let report = result?;
        joined?;
        Ok(report)
    })
}

fn drive_parallel_coordinator(
    exchange: &FrontierExchange,
    receiver: &Receiver<WorkerCompletion>,
    control: &ExecutionControl,
) -> Result<ForwardSearchReport, NativeForwardExecutionError> {
    let mut previous = ForwardParallelProgress::default();
    let mut last_workers = None;
    loop {
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled.into());
        }
        if exchange.report_progress {
            let active = {
                let state = exchange
                    .state
                    .lock()
                    .map_err(|_| NativeForwardExecutionError::WorkerPanicked)?;
                // The owner moves to one worker during setup, production and
                // reduction. Workers waiting for an issued batch are idle.
                state.consuming + usize::from(state.owner.is_none())
            };
            if last_workers != Some(active) {
                control.report_progress(
                    "forward-search-workers",
                    active as u64,
                    Some(exchange.workers as u64),
                );
                last_workers = Some(active);
            }
        }
        match receiver.recv_timeout(Duration::from_millis(25)) {
            Ok(WorkerCompletion::Progress) => {
                report_progress(control, exchange.take_progress()?, &mut previous)
            }
            Ok(WorkerCompletion::Completed(report, p)) => {
                report_progress(control, p, &mut previous);
                control.report_progress("forward-search-workers", 0, Some(exchange.workers as u64));
                if control.is_cancelled() {
                    return Err(ForwardSearchError::Cancelled.into());
                }
                return Ok(report);
            }
            Ok(WorkerCompletion::Failed(error)) => return Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) if control.is_cancelled() => {
                return Err(ForwardSearchError::Cancelled.into())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(NativeForwardExecutionError::WorkerChannelClosed)
            }
        }
    }
}

fn produce_forward_work(
    mut coordinator: Box<ForwardParallelCoordinator>,
    completed: Vec<(usize, ForwardParallelResult)>,
    available_packets: usize,
    control: &ExecutionControl,
) -> Result<ProducedForwardWork, NativeForwardExecutionError> {
    for (actual_items, partial) in completed {
        let absorbed_items = coordinator.absorb_batch(partial, control)?;
        if absorbed_items != actual_items {
            return Err(NativeForwardExecutionError::WorkerResultCountMismatch);
        }
    }
    // Both ordered frontier reduction and layered pattern report construction
    // happen on the worker that owns this production request's compute permit.
    let mut batches = Vec::with_capacity(available_packets);
    let mut status = ForwardParallelProduce::Pending;
    for _ in 0..available_packets {
        let (next, batch) = coordinator.produce_batch(FORWARD_BATCH_CAPACITY, control)?;
        if next == ForwardParallelProduce::Pending {
            break;
        }
        status = next;
        if status != ForwardParallelProduce::Batch {
            break;
        }
        batches.push(batch);
    }
    let progress = coordinator.progress();
    Ok(ProducedForwardWork {
        coordinator,
        status,
        batches,
        progress,
    })
}

// The only ready root can be consumed on the initiating worker without
// sending an empty wave through the exchange. Publish at the first fan-out.
// A query that finishes here never constructs a second movement workspace.
fn start_frontier(
    query: ForwardSearchQuery,
    exchange: &FrontierExchange,
    events: &SyncSender<WorkerCompletion>,
    control: &ExecutionControl,
) -> Result<Option<ForwardParallelWorker>, NativeForwardExecutionError> {
    let coordinator = Box::new(ForwardParallelCoordinator::new(query, exchange.workers)?);
    let setup = coordinator.worker_setup();
    let mut worker = ForwardParallelWorker::from_setup(setup.clone())?;
    exchange
        .initialization
        .set(setup)
        .map_err(|_| NativeForwardExecutionError::WorkerResultCountMismatch)?;
    let mut work = produce_forward_work(coordinator, Vec::new(), exchange.workers, control)?;
    while work.status == ForwardParallelProduce::Batch && work.batches.len() == 1 {
        let root = work.batches.pop().expect("one ready batch");
        let completed = worker.consume_batch(root, control)?;
        work = produce_forward_work(work.coordinator, vec![completed], exchange.workers, control)?;
    }
    if exchange.publish(work, exchange.workers, events, control)? {
        Ok(Some(worker))
    } else {
        Ok(None)
    }
}

fn forward_worker_main(
    mut worker: Option<ForwardParallelWorker>,
    exchange: &FrontierExchange,
    events: &SyncSender<WorkerCompletion>,
    control: &ExecutionControl,
) -> Result<(), NativeForwardExecutionError> {
    let mut result = None;
    while let Some(job) = exchange.claim(result.take(), control)? {
        match job {
            WorkerRequest::Consume(batch) => {
                if worker.is_none() {
                    let setup = exchange
                        .initialization
                        .get()
                        .ok_or(NativeForwardExecutionError::CoordinatorStalled)?;
                    worker = Some(ForwardParallelWorker::from_setup(setup.clone())?);
                }
                let active = worker.as_mut().expect("worker ready");
                result = Some(active.consume_batch(batch, control)?)
            }
            WorkerRequest::Produce {
                coordinator,
                completed,
                available_packets,
            } => {
                let produced =
                    produce_forward_work(coordinator, completed, available_packets, control)?;
                if !exchange.publish(produced, available_packets, events, control)? {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn join_workers(handles: Vec<JoinHandle<()>>) -> Result<(), NativeForwardExecutionError> {
    let mut panicked = false;
    for handle in handles {
        panicked |= handle.join().is_err();
    }
    if panicked {
        Err(NativeForwardExecutionError::WorkerPanicked)
    } else {
        Ok(())
    }
}

fn report_progress(
    control: &ExecutionControl,
    progress: ForwardParallelProgress,
    previous: &mut ForwardParallelProgress,
) {
    if progress.visited_states != previous.visited_states {
        control.report_progress("forward-search", progress.visited_states, None);
    }
    if progress.patterns_completed != previous.patterns_completed {
        control.report_progress(
            "forward-search-patterns",
            progress.patterns_completed as u64,
            Some(progress.pattern_count as u64),
        );
    }
    *previous = progress;
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use clearra_core_domain::{
        board::standard_pc_board::Board256Mask,
        execution_cancellation::{ExecutionCancellationToken, ExecutionProgress, ProgressSink},
        piece::piece_kind::PieceKind,
    };
    use clearra_host_contract::ResourceBudget;
    use clearra_rules::profile::rule_profile::RuleProfileId;
    use clearra_scoring::profile::SpinProfileId;
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

    use super::*;
    use crate::{
        AppCommand, AppContext, AppRenderModel, AppRequest, DamageAppCommand, SpinFinderAppCommand,
    };
    use clearra_forward_search::{
        ForwardPathStep, ForwardPieceSource, ForwardSearchMode, ForwardSpinCategory,
        ForwardSpinGroup, ForwardSpinTarget,
    };

    fn damage_query() -> ForwardSearchQuery {
        let row_without_left_cell = ((1_u64 << 10) - 1) & !1_u64;
        let board = row_without_left_cell | (row_without_left_cell << 10);
        ForwardSearchQuery::new(
            Board256Mask::from_words([board, 0, 0, 0]),
            4,
            vec![PieceKind::I, PieceKind::O, PieceKind::T, PieceKind::J],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::DamageAtLeast(1),
        )
    }

    fn spin_query() -> ForwardSearchQuery {
        ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            vec![PieceKind::T, PieceKind::I, PieceKind::O, PieceKind::S],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpinsPlus,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::new(None, ForwardSpinCategory::T)),
        )
    }

    fn control() -> ExecutionControl {
        ExecutionControl::new(ExecutionCancellationToken::new())
    }

    #[test]
    fn preparation_and_finish_owner_preserves_all_slots_without_using_caller() {
        let caller = thread::current().id();
        for workers in [1, 2, 8] {
            let control = control().with_parallelism(workers);
            on_forward_compute_worker(&control, || {
                assert_ne!(thread::current().id(), caller);
                let mut spare = Vec::new();
                while let Some(permit) = control.compute_budget().try_acquire_worker() {
                    spare.push(permit);
                }
                assert_eq!(spare.len(), workers - 1, "preparation owns one slot");
                drop(spare);

                with_compute_coordinator(&control, || {
                    let mut pool = Vec::new();
                    while let Some(permit) = control.compute_budget().try_acquire_worker() {
                        pool.push(permit);
                    }
                    assert_eq!(pool.len(), workers, "management reserves no compute slot");
                });

                let mut spare = Vec::new();
                while let Some(permit) = control.compute_budget().try_acquire_worker() {
                    spare.push(permit);
                }
                assert_eq!(spare.len(), workers - 1, "finish reacquires its slot");
                Ok(())
            })
            .unwrap();
            let mut returned = Vec::new();
            while let Some(permit) = control.compute_budget().try_acquire_worker() {
                returned.push(permit);
            }
            assert_eq!(returned.len(), workers, "all owners drained");
        }
    }

    #[test]
    fn bound_compute_owner_reuses_budget_and_drains_nested_pool() {
        let control = control().with_parallelism(2);
        let caller = thread::current().id();
        on_forward_compute_worker(&control, || {
            let owner = thread::current().id();
            assert_ne!(owner, caller);
            let report = run_native_forward_search(damage_query(), 8, &control)?;
            assert_eq!(
                report.workers_used(),
                2,
                "bound parent owns worker authority"
            );
            assert_eq!(thread::current().id(), owner);
            let spare = control.compute_budget().try_acquire_worker().unwrap();
            assert!(control.compute_budget().try_acquire_worker().is_none());
            drop(spare);
            Ok(())
        })
        .unwrap();
        let first = control.compute_budget().try_acquire_worker().unwrap();
        let second = control.compute_budget().try_acquire_worker().unwrap();
        assert!(control.compute_budget().try_acquire_worker().is_none());
        drop((first, second));
    }

    #[test]
    fn manager_delegates_unadvanced_frontier_and_preserves_producer_failure() {
        let coordinator = ForwardParallelCoordinator::new(damage_query(), 2).unwrap();
        let exchange = FrontierExchange::new(coordinator, 2, false);
        let worker_control = ExecutionControl::new(ExecutionCancellationToken::new());
        let (completions, completed) = exchange.event_channel();
        thread::scope(|scope| {
            let pool = &exchange;
            let worker = scope.spawn(move || {
                let WorkerRequest::Produce {
                    coordinator,
                    completed,
                    available_packets,
                } = pool.claim(None, &worker_control).unwrap().unwrap()
                else {
                    panic!("manager must delegate production before any search batch");
                };
                assert_eq!(coordinator.progress().tasks_dispatched, 0);
                assert_eq!(available_packets, 2);
                assert!(completed.is_empty());
                assert!(completions
                    .send(WorkerCompletion::Failed(
                        NativeForwardExecutionError::WorkerResultCountMismatch
                    ))
                    .is_ok());
            });
            assert_eq!(
                drive_parallel_coordinator(&exchange, &completed, &control()).err(),
                Some(NativeForwardExecutionError::WorkerResultCountMismatch)
            );
            worker.join().unwrap();
        });
    }

    #[test]
    fn manager_observes_cancellation_while_production_is_in_flight() {
        let coordinator = ForwardParallelCoordinator::new(damage_query(), 2).unwrap();
        let control = control();
        let cancellation = control.cancellation.handle();
        let exchange = FrontierExchange::new(coordinator, 2, false);
        let worker_control = ExecutionControl::new(ExecutionCancellationToken::new());
        let (completions, completed) = exchange.event_channel();
        let (release, released) = mpsc::sync_channel(1);
        thread::scope(|scope| {
            let pool = &exchange;
            let worker = scope.spawn(move || {
                let request = pool.claim(None, &worker_control).unwrap().unwrap();
                assert!(matches!(request, WorkerRequest::Produce { .. }));
                cancellation.cancel();
                // Keep the owner and completion channel live until management
                // returns; cancellation must not depend on a result arriving.
                released.recv_timeout(Duration::from_secs(5)).unwrap();
                drop(request);
                drop(completions);
            });
            let error = drive_parallel_coordinator(&exchange, &completed, &control)
                .err()
                .expect("in-flight cancellation");
            assert!(error.is_cancelled());
            release.send(()).unwrap();
            worker.join().unwrap();
        });
    }

    #[test]
    fn manager_fails_if_production_owner_loses_completion_channel() {
        let coordinator = ForwardParallelCoordinator::new(damage_query(), 2).unwrap();
        let exchange = FrontierExchange::new(coordinator, 2, false);
        let worker_control = ExecutionControl::new(ExecutionCancellationToken::new());
        let (completions, completed) = exchange.event_channel();
        thread::scope(|scope| {
            let pool = &exchange;
            let worker = scope.spawn(move || {
                let request = pool.claim(None, &worker_control).unwrap().unwrap();
                assert!(matches!(request, WorkerRequest::Produce { .. }));
                drop(request);
                drop(completions);
            });
            assert_eq!(
                drive_parallel_coordinator(&exchange, &completed, &control()).err(),
                Some(NativeForwardExecutionError::WorkerChannelClosed)
            );
            worker.join().unwrap();
        });
    }

    #[test]
    fn delayed_manager_retains_one_progress_event_and_every_exit_slot() {
        let control = control();
        let coordinator = ForwardParallelCoordinator::new(damage_query(), 2).unwrap();
        let worker = ForwardParallelWorker::from_setup(coordinator.worker_setup()).unwrap();
        let exchange = FrontierExchange::new(coordinator, 2, true);
        let (events, receiver) = exchange.event_channel();

        // One worker finishes during startup, before management can poll.
        forward_worker_main(Some(worker), &exchange, &events, &control).unwrap();
        assert!(events
            .try_send(WorkerCompletion::Failed(
                NativeForwardExecutionError::WorkerPanicked
            ))
            .is_ok());
        assert!(matches!(
            receiver.try_recv(),
            Ok(WorkerCompletion::Progress)
        ));
        let latest = exchange.take_progress().unwrap();
        let Ok(WorkerCompletion::Completed(_, final_progress)) = receiver.try_recv() else {
            panic!("missing completion");
        };
        assert!(latest.visited_states > 0);
        assert!(latest.visited_states <= final_progress.visited_states);
        assert_eq!(
            final_progress.tasks_dispatched,
            final_progress.tasks_completed
        );
        assert!(matches!(
            receiver.try_recv(),
            Ok(WorkerCompletion::Failed(
                NativeForwardExecutionError::WorkerPanicked
            ))
        ));
    }

    #[test]
    fn production_rejects_consumed_item_count_mismatch() {
        let control = control();
        let coordinator = ForwardParallelCoordinator::new(damage_query(), 2).unwrap();
        let mut worker = ForwardParallelWorker::from_setup(coordinator.worker_setup()).unwrap();
        let mut produced =
            produce_forward_work(Box::new(coordinator), Vec::new(), 1, &control).unwrap();
        assert_eq!(produced.status, ForwardParallelProduce::Batch);
        let (items, partial) = worker
            .consume_batch(produced.batches.pop().unwrap(), &control)
            .unwrap();
        assert_eq!(
            produce_forward_work(
                produced.coordinator,
                vec![(items + 1, partial)],
                1,
                &control
            )
            .err(),
            Some(NativeForwardExecutionError::WorkerResultCountMismatch)
        );
    }

    #[test]
    fn a_single_lock_finishes_before_peer_preparation_and_late_workers_exit() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            vec![PieceKind::O],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        let single = run_native_forward_search(query.clone(), 1, &control()).unwrap();
        let pool = FrontierExchange::starting(9, true);
        let (events, rx) = pool.event_channel();
        let control = control().with_parallelism(9);
        // No peer has entered the exchange. Even the last projection
        // completes on the first compute worker.
        on_forward_compute_worker(&control, || {
            assert!(start_frontier(query, &pool, &events, &control)?.is_none());
            Ok(())
        })
        .unwrap();
        let report = drive_parallel_coordinator(&pool, &rx, &control).unwrap();
        assert_eq!(report.workers_used(), 9);
        assert_exact_search_semantics(&single, &report);
        assert!(pool.claim(None, &control).unwrap().is_none());
    }

    #[test]
    fn boot_failure_wakes_idle_peers_without_cancelling_the_parent() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            Vec::new(),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        let control = control().with_parallelism(3);
        let error = run_native_forward_search(query, 3, &control).unwrap_err();
        assert_eq!(error.request_error(), Some(ForwardSearchError::EmptyQueue));
        assert!(!control.is_cancelled());
        let permits: Vec<_> = (0..3)
            .map(|_| control.compute_budget().try_acquire_worker().unwrap())
            .collect();
        assert_eq!(permits.len(), 3);
    }

    #[test]
    fn first_worker_can_expand_alone_then_fill_idle_slots_in_one_request() {
        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            vec![PieceKind::O; 4],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::DamageAtLeast(0),
        );
        let coordinator = ForwardParallelCoordinator::new(query, 4).unwrap();
        let mut worker = ForwardParallelWorker::from_setup(coordinator.worker_setup()).unwrap();
        let control = control();
        let exchange = FrontierExchange::new(coordinator, 4, false);
        let (events, _rx) = exchange.event_channel();
        let Some(WorkerRequest::Produce {
            coordinator,
            completed,
            available_packets,
        }) = exchange.claim(None, &control).unwrap()
        else {
            panic!("missing initial producer")
        };
        let root =
            produce_forward_work(coordinator, completed, available_packets, &control).unwrap();
        assert_eq!(root.progress.tasks_dispatched, 1);
        assert!(exchange
            .publish(root, available_packets, &events, &control)
            .unwrap());
        let Some(WorkerRequest::Consume(batch)) = exchange.claim(None, &control).unwrap() else {
            panic!("missing root packet")
        };
        let result = worker.consume_batch(batch, &control).unwrap();
        let Some(WorkerRequest::Produce {
            coordinator,
            completed,
            available_packets,
        }) = exchange.claim(Some(result), &control).unwrap()
        else {
            panic!("missing next producer")
        };
        let next =
            produce_forward_work(coordinator, completed, available_packets, &control).unwrap();
        assert_eq!(next.batches.len(), 4);
        assert_eq!(next.progress.tasks_completed, 1);
        assert_eq!(next.progress.outstanding_tasks, 4);
    }

    fn assert_exact_search_semantics(serial: &ForwardSearchReport, parallel: &ForwardSearchReport) {
        assert_eq!(serial.complete(), parallel.complete());
        assert_eq!(serial.initial_board(), parallel.initial_board());
        assert_eq!(serial.visited_states(), parallel.visited_states());
        assert_eq!(serial.generated_locks(), parallel.generated_locks());
        assert_eq!(serial.peak_frontier(), parallel.peak_frontier());
        assert_eq!(serial.maximum_damage(), parallel.maximum_damage());
        assert_eq!(canonical_outcomes(serial), canonical_outcomes(parallel));
    }

    #[allow(clippy::type_complexity)]
    fn canonical_outcomes(
        report: &ForwardSearchReport,
    ) -> Vec<(
        u32,
        Vec<PieceKind>,
        Option<ForwardSpinGroup>,
        [u64; 4],
        Option<PieceKind>,
        bool,
        u8,
        u32,
        String,
        bool,
        Vec<ForwardPathStep>,
    )> {
        let mut outcomes = report
            .outcomes()
            .iter()
            .map(|outcome| {
                (
                    outcome.source_pattern_index(),
                    outcome.source_queue().to_vec(),
                    outcome.group(),
                    outcome.final_board(),
                    outcome.spin_piece(),
                    outcome.spin_mini(),
                    outcome.spin_lines(),
                    outcome.total_damage(),
                    outcome.evidence_path_count().to_owned(),
                    outcome.evidence_complete(),
                    outcome.path().to_vec(),
                )
            })
            .collect::<Vec<_>>();
        outcomes.sort_unstable();
        outcomes
    }

    #[test]
    fn worker_plan_keeps_coordinator_outside_all_requested_compute_workers() {
        let query = damage_query();
        assert_eq!(
            NativeForwardExecutionPlan::for_query(&query, 1),
            NativeForwardExecutionPlan::Serial
        );
        assert_eq!(
            NativeForwardExecutionPlan::for_query(&query, 2),
            NativeForwardExecutionPlan::Parallel {
                total_workers: 2,
                worker_threads: 2,
            }
        );
        assert_eq!(
            NativeForwardExecutionPlan::for_query(&query, 8),
            NativeForwardExecutionPlan::Parallel {
                total_workers: 8,
                worker_threads: 8,
            }
        );

        let short_query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            4,
            vec![PieceKind::I, PieceKind::O, PieceKind::T],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        assert_eq!(
            NativeForwardExecutionPlan::for_query(&short_query, 8),
            NativeForwardExecutionPlan::Parallel {
                total_workers: 8,
                worker_threads: 8
            }
        );
    }

    #[test]
    fn two_worker_damage_is_exactly_equivalent_to_serial() {
        let query = damage_query();
        let serial = run_native_forward_search(query.clone(), 1, &control()).expect("serial");
        let parallel = run_native_forward_search(query, 2, &control()).expect("two workers");

        assert_eq!(serial.workers_used(), 1);
        assert_eq!(parallel.workers_used(), 2);
        assert_exact_search_semantics(&serial, &parallel);
    }

    #[test]
    fn nine_worker_empty_field_maximum_preserves_all_ties_and_counters() {
        use PieceKind::{I, J, L, O, S, T};

        let query = ForwardSearchQuery::new(
            Board256Mask::EMPTY,
            8,
            vec![I, O, T, S, J, L],
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        );
        let serial = run_native_forward_search(query.clone(), 1, &control()).unwrap();
        let parallel = run_native_forward_search(query, 9, &control()).unwrap();
        assert_eq!(parallel.workers_used(), 9);
        assert_eq!(parallel.maximum_damage(), Some(1));
        assert_eq!(parallel.outcomes().len(), 32);
        assert_exact_search_semantics(&serial, &parallel);
    }

    #[test]
    fn eight_worker_spin_is_exactly_equivalent_and_deterministic() {
        let query = spin_query();
        let serial = run_native_forward_search(query.clone(), 1, &control()).expect("serial");
        let parallel_a =
            run_native_forward_search(query.clone(), 8, &control()).expect("eight workers");
        let parallel_b = run_native_forward_search(query, 8, &control()).expect("repeat");

        assert_eq!(parallel_a.workers_used(), 8);
        assert_eq!(parallel_a, parallel_b);
        assert_exact_search_semantics(&serial, &parallel_a);
    }

    #[test]
    fn layered_pattern_reduction_and_report_match_serial() {
        let query = ForwardSearchQuery::new_with_source(
            Board256Mask::EMPTY,
            1,
            ForwardPieceSource::pattern(QueuePatternExpression::parse("IIIIII", 8).unwrap()),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::new(None, ForwardSpinCategory::Other)),
        );
        let serial = run_native_forward_search(query.clone(), 1, &control()).unwrap();
        let parallel = run_native_forward_search(query, 8, &control()).unwrap();
        assert!(serial.visited_states() > 0);
        assert!(serial.generated_locks() > 0);
        assert_eq!(parallel.workers_used(), 8);
        assert_exact_search_semantics(&serial, &parallel);
    }

    #[test]
    fn app_context_routes_forward_resource_budget_to_native_workers() {
        let response = AppContext::default().run(
            AppRequest::new(AppCommand::Damage(DamageAppCommand::new(damage_query())))
                .with_resource_budget(ResourceBudget::new(2, None, None)),
        );

        let Some(AppRenderModel::Damage(report)) = response.render_model() else {
            panic!("damage render model");
        };
        assert_eq!(report.workers_used(), 2);
    }

    #[derive(Default)]
    struct RecordingProgressSink(Mutex<Vec<ExecutionProgress>>);

    impl ProgressSink for RecordingProgressSink {
        fn report(&self, progress: ExecutionProgress) {
            self.0.lock().expect("progress lock").push(progress);
        }
    }

    #[test]
    fn independent_pattern_progress_is_cumulative_and_matches_report() {
        let query = ForwardSearchQuery::new_with_source(
            Board256Mask::EMPTY,
            4,
            ForwardPieceSource::pattern(QueuePatternExpression::parse("[IO]OSJT", 8).unwrap()),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::TSpins,
            None,
            None,
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::new(None, ForwardSpinCategory::T)),
        );
        let sink = Arc::new(RecordingProgressSink::default());
        let progress_control = control().with_progress_sink(sink.clone());
        let report = run_native_forward_search(query, 2, &progress_control).unwrap();
        let visits: Vec<_> = sink
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.stage == "forward-search")
            .map(|p| p.completed)
            .collect();
        assert!(visits.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(visits.last().copied(), Some(report.visited_states()));
        let recorded = sink.0.lock().unwrap();
        let workers: Vec<_> = recorded
            .iter()
            .filter(|p| p.stage == "forward-search-workers")
            .collect();
        assert!(workers
            .iter()
            .all(|p| p.total == Some(2) && p.completed <= 2));
        assert!(workers.iter().any(|p| p.completed > 0));
        assert_eq!(workers.last().unwrap().completed, 0);
    }

    struct CancellingProgressSink {
        cancellation: ExecutionCancellationToken,
    }

    impl ProgressSink for CancellingProgressSink {
        fn report(&self, progress: ExecutionProgress) {
            if progress.stage == "forward-search" {
                self.cancellation.handle().cancel();
            }
        }
    }

    #[test]
    fn cancellation_during_parallel_progress_drains_every_compute_permit() {
        let cancellation = ExecutionCancellationToken::new();
        let control = ExecutionControl::new(cancellation.clone())
            .with_parallelism(2)
            .with_progress_sink(Arc::new(CancellingProgressSink { cancellation }));
        let error = run_native_forward_search(damage_query(), 2, &control)
            .expect_err("cancelled after real parallel progress");
        assert!(error.is_cancelled());
        let mut returned = Vec::new();
        while let Some(permit) = control.compute_budget().try_acquire_worker() {
            returned.push(permit);
        }
        assert_eq!(
            returned.len(),
            2,
            "all worker and suspended owner permits returned"
        );
    }

    struct PanickingProgressSink;

    impl ProgressSink for PanickingProgressSink {
        fn report(&self, progress: ExecutionProgress) {
            if progress.stage == "forward-search" {
                panic!("injected management progress failure");
            }
        }
    }

    #[test]
    fn management_callback_panic_joins_pool_before_returning() {
        let control = control()
            .with_parallelism(2)
            .with_progress_sink(Arc::new(PanickingProgressSink));
        assert_eq!(
            run_native_forward_search(damage_query(), 2, &control).err(),
            Some(NativeForwardExecutionError::WorkerPanicked)
        );
        let mut returned = Vec::new();
        while let Some(permit) = control.compute_budget().try_acquire_worker() {
            returned.push(permit);
        }
        assert_eq!(
            returned.len(),
            2,
            "panic drained both workers before return"
        );
    }

    #[test]
    fn native_parallel_preserves_progress_and_cancellation_contracts() {
        let sink = Arc::new(RecordingProgressSink::default());
        let progress_control = control().with_progress_sink(sink.clone());
        run_native_forward_search(damage_query(), 2, &progress_control).expect("parallel search");
        assert!(sink
            .0
            .lock()
            .expect("progress lock")
            .iter()
            .any(|progress| progress.stage == "forward-search"));

        let cancellation = ExecutionCancellationToken::new();
        cancellation.handle().cancel();
        let error =
            run_native_forward_search(spin_query(), 8, &ExecutionControl::new(cancellation))
                .expect_err("pre-cancelled search");
        assert!(error.is_cancelled());
    }

    #[test]
    fn spin_app_context_also_uses_the_native_forward_driver() {
        let response = AppContext::default().run(
            AppRequest::new(AppCommand::SpinFinder(SpinFinderAppCommand::new(
                spin_query(),
            )))
            .with_resource_budget(ResourceBudget::new(2, None, None)),
        );

        let Some(AppRenderModel::SpinFinder(report)) = response.render_model() else {
            panic!("spin render model");
        };
        assert_eq!(report.workers_used(), 2);
    }
}
