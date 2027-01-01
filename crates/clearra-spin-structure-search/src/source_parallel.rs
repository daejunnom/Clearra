//! Spin structure jobs use the existing host producer/worker/result lifecycle.
//! The first compute worker prepares the canonical target manifest. The
//! management coordinator never builds a geometry catalog or explores a target.
use crate::{
    order_parallel::{OrderCompletion, OrderCoordinator, OrderProduce, OrderTask, OrderWorker},
    SpinStructureCoverageAnalysis, SpinStructureOrderCoverageError, SpinStructureParallelMode,
};
use crate::{
    SpinStructureError, SpinStructureQuery, SpinStructureReport, SpinStructureSearcher,
    SpinStructureSourceCompletion, SpinStructureSourceMergeCursor, SpinStructureSourceMerger,
    SpinStructureSourcePlan, SpinStructureSourcePreparation, SpinStructureSourceWorker,
    StructureOperation,
};
use clearra_core_domain::execution_cancellation::ExecutionControl;
use std::collections::{BTreeMap, VecDeque};

#[path = "source_parallel_wire.rs"]
mod wire;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SpinStructureParallelError {
    Search(SpinStructureError),
    Orders(SpinStructureOrderCoverageError),
    InvalidWire(&'static str),
    InvalidState(&'static str),
}
impl From<SpinStructureOrderCoverageError> for Error {
    fn from(error: SpinStructureOrderCoverageError) -> Self {
        Self::Orders(error)
    }
}
type Error = SpinStructureParallelError;
impl From<SpinStructureError> for Error {
    fn from(error: SpinStructureError) -> Self {
        Self::Search(error)
    }
}
impl Error {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Search(SpinStructureError::Cancelled)
            | Self::Orders(SpinStructureOrderCoverageError::Cancelled) => {
                "spin_structure_cancelled"
            }
            Self::Search(SpinStructureError::ParallelExecutionFailed(reason))
            | Self::InvalidWire(reason)
            | Self::InvalidState(reason) => reason,
            Self::Search(_) => "spin_structure_search_invalid",
            Self::Orders(SpinStructureOrderCoverageError::WorkerFailed(reason)) => reason,
            Self::Orders(_) => "spin_structure_order_analysis_invalid",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpinStructureParallelProduce {
    Pending,
    Batch,
    Completed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SpinStructureParallelProgress {
    pub tasks_dispatched: usize,
    pub tasks_completed: usize,
    pub task_count: usize,
    pub preparing: bool,
    pub finalizing: bool,
}

#[derive(Clone)]
enum Task {
    Bootstrap,
    Target {
        ordinal: usize,
        target: StructureOperation,
    },
    Targets {
        first: usize,
        targets: Vec<StructureOperation>,
    },
    Orders(OrderTask),
}

/// A complete source and any exact order analysis produced by its own tasks.
/// Hosts can consume it but cannot manufacture a completed analysis receipt.
pub struct SpinStructureParallelResult {
    mode: SpinStructureParallelMode,
    report: SpinStructureReport,
    coverage: Option<SpinStructureCoverageAnalysis>,
}
impl SpinStructureParallelResult {
    pub fn mode(&self) -> SpinStructureParallelMode {
        self.mode
    }
    pub fn into_parts(self) -> (SpinStructureReport, Option<SpinStructureCoverageAnalysis>) {
        (self.report, self.coverage)
    }
}

const MAX_TARGETS_PER_PACKET: usize = 24;

// Let each ready worker take one target immediately. Later packets amortize
// the host round trip without handing the last few expensive targets to a
// single worker. All units in progress reports remain logical target counts.
fn target_packet_size(next: usize, remaining: usize, workers: usize) -> usize {
    if next < workers {
        1
    } else {
        (remaining / workers.saturating_mul(4)).clamp(1, MAX_TARGETS_PER_PACKET)
    }
}

pub struct SpinStructureParallelCoordinator {
    query: SpinStructureQuery,
    workers: usize,
    bootstrap_issued: bool,
    merger: Option<SpinStructureSourceMerger>,
    next: usize,
    // First ordinal -> number of consecutive target receipts required.
    pending: BTreeMap<usize, usize>,
    incoming: VecDeque<wire::Decoder>,
    finalizer: Option<SpinStructureSourceMergeCursor>,
    result: Option<SpinStructureReport>,
    mode: SpinStructureParallelMode,
    orders: Option<OrderCoordinator>,
    coverage: Option<SpinStructureCoverageAnalysis>,
    progress: SpinStructureParallelProgress,
}

impl SpinStructureParallelCoordinator {
    pub fn new(query: SpinStructureQuery, workers: usize) -> Result<Self, Error> {
        Self::new_with_mode(query, workers, SpinStructureParallelMode::Search)
    }
    pub fn new_with_mode(
        query: SpinStructureQuery,
        workers: usize,
        mode: SpinStructureParallelMode,
    ) -> Result<Self, Error> {
        let query = SpinStructureSearcher::normalize_query(query)?;
        Ok(Self {
            query,
            workers: workers.max(1),
            bootstrap_issued: false,
            merger: None,
            next: 0,
            pending: BTreeMap::new(),
            incoming: VecDeque::new(),
            finalizer: None,
            result: None,
            mode,
            orders: None,
            coverage: None,
            progress: SpinStructureParallelProgress {
                preparing: true,
                ..SpinStructureParallelProgress::default()
            },
        })
    }
    pub fn worker_initialization(&self) -> Vec<u8> {
        wire::initialization(&self.query)
    }
    pub fn waiting_for_results(&self) -> bool {
        if let Some(orders) = &self.orders {
            return self.incoming.is_empty() && orders.waiting_for_results();
        }
        self.incoming.is_empty()
            && self.finalizer.is_none()
            && self.result.is_none()
            && ((self.bootstrap_issued && self.merger.is_none())
                || self.pending.len() >= self.workers.saturating_mul(4)
                || self.merger.as_ref().is_some_and(|merger| {
                    self.next == merger.target_count() && !self.pending.is_empty()
                }))
    }
    pub fn progress(&self) -> SpinStructureParallelProgress {
        let mut progress = self.progress;
        if let Some(orders) = &self.orders {
            let (dispatched, completed, count) = orders.progress();
            progress.tasks_dispatched += dispatched;
            progress.tasks_completed += completed;
            progress.task_count += count;
        }
        progress
    }
    pub fn produce(
        &mut self,
        budget: usize,
        control: &ExecutionControl,
    ) -> Result<(SpinStructureParallelProduce, Vec<u8>), Error> {
        if control.is_cancelled() {
            return Ok((SpinStructureParallelProduce::Cancelled, Vec::new()));
        }
        for _ in 0..budget.max(1) {
            if control.is_cancelled() {
                return Ok((SpinStructureParallelProduce::Cancelled, Vec::new()));
            }
            let Some(decoder) = self.incoming.front_mut() else {
                break;
            };
            if decoder.step(&self.query)? {
                match self.incoming.pop_front().unwrap().finish() {
                    wire::Decoded::Manifest(targets) => {
                        if !self.bootstrap_issued || self.merger.is_some() {
                            return Err(Error::InvalidState("spin_manifest_not_pending"));
                        }
                        self.progress.task_count = targets.len();
                        self.progress.preparing = false;
                        self.merger = Some(SpinStructureSourceMerger::from_manifest(
                            self.query.clone(),
                            targets,
                            self.workers,
                        ));
                    }
                    wire::Decoded::Completions(completions) => {
                        self.absorb_targets(completions)?;
                    }
                    wire::Decoded::Orders(completion) => {
                        self.orders
                            .as_mut()
                            .ok_or(Error::InvalidState("spin_orders_not_pending"))?
                            .absorb(completion)?;
                    }
                }
            }
        }
        if self.result.is_some() {
            return Ok((SpinStructureParallelProduce::Completed, Vec::new()));
        }
        if let Some(orders) = self.orders.as_mut() {
            return match orders.produce(budget, control)? {
                OrderProduce::Pending => Ok((SpinStructureParallelProduce::Pending, Vec::new())),
                OrderProduce::Task(task) => Ok((
                    SpinStructureParallelProduce::Batch,
                    wire::task(&self.query, Task::Orders(task)),
                )),
                OrderProduce::Completed => {
                    let (dispatched, completed, count) = orders.progress();
                    self.progress.tasks_dispatched += dispatched;
                    self.progress.tasks_completed += completed;
                    self.progress.task_count += count;
                    let (report, coverage) = self.orders.take().unwrap().finish()?;
                    self.result = Some(report);
                    self.coverage = coverage;
                    self.progress.finalizing = false;
                    Ok((SpinStructureParallelProduce::Completed, Vec::new()))
                }
            };
        }
        if let Some(finalizer) = self.finalizer.as_mut() {
            if finalizer.advance(budget, control)? {
                let report = self.finalizer.take().unwrap().finish()?;
                if self.mode == SpinStructureParallelMode::Search {
                    self.result = Some(report);
                    self.progress.finalizing = false;
                    return Ok((SpinStructureParallelProduce::Completed, Vec::new()));
                }
                self.orders = Some(OrderCoordinator::new(
                    self.query.clone(),
                    report,
                    self.mode,
                    self.workers,
                )?);
            }
            return Ok((SpinStructureParallelProduce::Pending, Vec::new()));
        }
        if !self.bootstrap_issued {
            self.bootstrap_issued = true;
            return Ok((
                SpinStructureParallelProduce::Batch,
                wire::task(&self.query, Task::Bootstrap),
            ));
        }
        let Some(merger) = self.merger.as_ref() else {
            return Ok((SpinStructureParallelProduce::Pending, Vec::new()));
        };
        if self.next < merger.target_count() && self.pending.len() < self.workers.saturating_mul(4)
        {
            let first = self.next;
            let count = target_packet_size(first, merger.target_count() - first, self.workers);
            let task = if count == 1 {
                Task::Target {
                    ordinal: first,
                    target: merger.target(first).unwrap(),
                }
            } else {
                Task::Targets {
                    first,
                    targets: (first..first + count)
                        .map(|ordinal| merger.target(ordinal).unwrap())
                        .collect(),
                }
            };
            self.next += count;
            self.pending.insert(first, count);
            self.progress.tasks_dispatched += count;
            return Ok((
                SpinStructureParallelProduce::Batch,
                wire::task(&self.query, task),
            ));
        }
        if self.next == merger.target_count() && self.pending.is_empty() && self.incoming.is_empty()
        {
            self.finalizer = Some(self.merger.take().unwrap().begin_finish()?);
            self.progress.finalizing = true;
        }
        Ok((SpinStructureParallelProduce::Pending, Vec::new()))
    }
    fn absorb_targets(
        &mut self,
        completions: Vec<SpinStructureSourceCompletion>,
    ) -> Result<(), Error> {
        let Some(first) = completions.first().map(SpinStructureSourceCompletion::ordinal) else {
            return Err(Error::InvalidWire("spin_empty_source_packet"));
        };
        let count = completions.len();
        if self.pending.get(&first) != Some(&count) {
            return Err(Error::InvalidState("spin_source_task_not_pending"));
        }
        let merger = self
            .merger
            .as_mut()
            .ok_or(Error::InvalidState("spin_source_manifest_missing"))?;
        // Check the whole receipt before accepting any part of it. Pending
        // intervals are disjoint, so all ordinals must be new and in order.
        for (offset, item) in completions.iter().enumerate() {
            if item.ordinal() != first + offset
                || merger.target(item.ordinal()) != Some(item.target)
                || item.report.query.as_ref() != Some(&self.query)
                || !item.report.complete
            {
                return Err(Error::InvalidWire("spin_source_packet_mismatch"));
            }
        }
        for item in completions {
            merger.absorb(item)?;
        }
        self.pending.remove(&first);
        self.progress.tasks_completed += count;
        Ok(())
    }
    pub fn absorb(&mut self, bytes: &[u8], control: &ExecutionControl) -> Result<(), Error> {
        if control.is_cancelled() {
            return Err(SpinStructureError::Cancelled.into());
        }
        if self.incoming.len() >= self.workers.saturating_mul(4) {
            return Err(Error::InvalidState("spin_result_window_exceeded"));
        }
        self.incoming
            .push_back(wire::Decoder::new(bytes, &self.query)?);
        Ok(())
    }
    pub fn finish(self) -> Result<SpinStructureReport, Error> {
        self.result
            .ok_or(Error::InvalidState("spin_source_not_complete"))
    }

    /// A host can drain idle verifiers as well as those that actually
    /// ran a task. Apply the measured number only after source and order
    /// verification have finished under the full admitted worker budget.
    pub fn finish_with_participation(
        self,
        workers_used: usize,
    ) -> Result<SpinStructureParallelResult, Error> {
        let used = workers_used.clamp(1, self.workers.min(u16::MAX as usize));
        let mut result = self.finish_with_analysis()?;
        result.report = result.report.with_workers_used(used as u16);
        Ok(result)
    }

    pub fn finish_with_analysis(self) -> Result<SpinStructureParallelResult, Error> {
        Ok(SpinStructureParallelResult {
            mode: self.mode,
            report: self
                .result
                .ok_or(Error::InvalidState("spin_source_not_complete"))?,
            coverage: self.coverage,
        })
    }
}

enum Encoder {
    Manifest(wire::ManifestEncoder),
    Completion(wire::CompletionEncoder),
}

struct TargetBatch {
    remaining: std::ops::Range<usize>,
    output: Vec<u8>,
}

pub struct SpinStructureParallelWorker {
    query: SpinStructureQuery,
    preparation: Option<SpinStructureSourcePreparation>,
    plan: Option<SpinStructureSourcePlan>,
    task: Option<Task>,
    batch: Option<TargetBatch>,
    source: Option<SpinStructureSourceWorker>,
    encoder: Option<Encoder>,
    orders: Option<OrderWorker>,
}

impl SpinStructureParallelWorker {
    pub fn is_initialization(bytes: &[u8]) -> bool {
        wire::is_init(bytes)
    }
    pub fn new(bytes: &[u8]) -> Result<Self, Error> {
        let query = wire::read_initialization(bytes)?;
        let preparation = SpinStructureSourcePreparation::new(query.clone())?;
        Ok(Self {
            query,
            preparation: Some(preparation),
            plan: None,
            task: None,
            batch: None,
            source: None,
            encoder: None,
            orders: None,
        })
    }
    pub fn has_pending_work(&self) -> bool {
        self.task.is_some()
            || self.batch.is_some()
            || self.source.is_some()
            || self.encoder.is_some()
            || self.orders.is_some()
    }
    pub fn consume(
        &mut self,
        bytes: &[u8],
        control: &ExecutionControl,
    ) -> Result<Option<Vec<u8>>, Error> {
        if self.has_pending_work() {
            return Err(Error::InvalidState("spin_worker_task_already_pending"));
        }
        self.task = Some(wire::read_task(bytes, &self.query)?);
        self.advance(256, control)
    }
    pub fn advance(
        &mut self,
        budget: usize,
        control: &ExecutionControl,
    ) -> Result<Option<Vec<u8>>, Error> {
        if control.is_cancelled() {
            return Err(SpinStructureError::Cancelled.into());
        }
        if matches!(self.task, Some(Task::Orders(_))) {
            let Some(Task::Orders(task)) = self.task.take() else {
                unreachable!()
            };
            self.orders = Some(OrderWorker::new(self.query.clone(), task, control)?);
        }
        if let Some(orders) = self.orders.as_mut() {
            if orders.advance(budget, control)? {
                return Ok(Some(wire::order_completion(
                    &self.query,
                    self.orders.take().unwrap().finish()?,
                )));
            }
            return Ok(None);
        }
        if self.preparation.is_some() && self.task.is_some() {
            if !self
                .preparation
                .as_mut()
                .unwrap()
                .advance(budget, control)?
            {
                return Ok(None);
            }
            self.plan = Some(self.preparation.take().unwrap().finish()?);
            return Ok(None);
        }
        if let Some(task) = self.task.take() {
            let plan = self
                .plan
                .as_ref()
                .ok_or(Error::InvalidState("spin_worker_catalog_missing"))?;
            match task {
                Task::Orders(_) => unreachable!("order tasks do not require a catalog"),
                Task::Bootstrap => {
                    self.encoder = Some(Encoder::Manifest(wire::ManifestEncoder::new(plan)))
                }
                Task::Target { ordinal, target } => {
                    if plan.targets().get(ordinal) != Some(&target) {
                        return Err(Error::InvalidWire("spin_worker_target_source_mismatch"));
                    }
                    self.source = Some(plan.worker(ordinal, control)?);
                }
                Task::Targets { first, targets } => {
                    let end = first
                        .checked_add(targets.len())
                        .ok_or(Error::InvalidWire("spin_source_interval_overflow"))?;
                    if plan.targets().get(first..end) != Some(targets.as_slice()) {
                        return Err(Error::InvalidWire("spin_worker_target_source_mismatch"));
                    }
                    self.source = Some(plan.worker(first, control)?);
                    self.batch = Some(TargetBatch {
                        remaining: first + 1..end,
                        output: wire::batch_header(&self.query, targets.len()),
                    });
                }
            }
        }
        // Charge the whole slice even when a source finishes early. This
        // keeps the original cooperative limit and permits moving directly
        // to the next target without another host yield for each transition.
        let mut left = budget.max(1);
        while left != 0 {
            if control.is_cancelled() {
                return Err(SpinStructureError::Cancelled.into());
            }
            if let Some(source) = self.source.as_mut() {
                let slice = left.min(32);
                left -= slice;
                if source.advance(slice, control)? {
                    let out = self
                        .batch
                        .as_mut()
                        .map(|batch| std::mem::take(&mut batch.output));
                    self.encoder = Some(Encoder::Completion(wire::CompletionEncoder::new(
                        self.source.take().unwrap().finish()?,
                        out,
                    )));
                }
                continue;
            }
            let Some(encoder) = self.encoder.as_mut() else {
                break;
            };
            left -= 1;
            let done = match encoder {
                Encoder::Manifest(encoder) => encoder.step(self.plan.as_ref().unwrap()),
                Encoder::Completion(encoder) => encoder.step(),
            };
            if done {
                let output = match self.encoder.take().unwrap() {
                    Encoder::Manifest(encoder) => encoder.finish(),
                    Encoder::Completion(encoder) => encoder.finish(),
                };
                if let Some(batch) = self.batch.as_mut() {
                    if let Some(ordinal) = batch.remaining.next() {
                        batch.output = output;
                        self.source = Some(self.plan.as_ref().unwrap().worker(ordinal, control)?);
                        continue;
                    }
                    self.batch = None;
                }
                return Ok(Some(output));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PieceInventory, SpinLineRequirement, SpinStructureMode, StructureBoard};
    use clearra_core_domain::piece::piece_kind::PieceKind;
    fn query() -> SpinStructureQuery {
        let mut query = SpinStructureQuery::new(
            PieceInventory::from_pieces([PieceKind::T, PieceKind::I, PieceKind::O]).unwrap(),
            SpinStructureMode::TSpins,
        );
        query.height = 4;
        query.fill_top = 4;
        query.max_placements = Some(3);
        query.line_requirement = SpinLineRequirement::Any;
        query.initial_board = [(4, 2), (6, 2), (4, 0)]
            .into_iter()
            .fold(StructureBoard::EMPTY, |board, (x, y)| {
                board.with_cell(x, y).unwrap()
            });
        query
    }

    fn drive_reordered_workers(
        coordinator: &mut SpinStructureParallelCoordinator,
        flush_at: usize,
    ) -> usize {
        let control = ExecutionControl::default();
        let mut order_receipts = 0;
        let mut next_worker = 0;
        let init = coordinator.worker_initialization();
        let mut workers = (0..coordinator.workers)
            .map(|_| SpinStructureParallelWorker::new(&init).unwrap())
            .collect::<Vec<_>>();
        let mut pending = Vec::new();
        let mut ticks = 0;
        loop {
            let (status, bytes) = coordinator.produce(31, &control).unwrap();
            if status == SpinStructureParallelProduce::Completed {
                break;
            }
            if status == SpinStructureParallelProduce::Batch {
                // Bootstrap is a real packet, but is not a dispatched search task.
                let worker = &mut workers[next_worker];
                next_worker = (next_worker + 1) % coordinator.workers;
                // consume performs the first slice. A small order packet can
                // complete there, while source packets need more slices.
                let mut reply = worker.consume(&bytes, &control).unwrap();
                let output = loop {
                    if let Some(bytes) = reply {
                        assert!(!worker.has_pending_work());
                        break bytes;
                    }
                    assert!(worker.has_pending_work());
                    reply = worker.advance(41, &control).unwrap();
                };
                order_receipts += usize::from(output.starts_with(b"SSOR"));
                pending.push(output);
            }
            if pending.len() >= flush_at || status == SpinStructureParallelProduce::Pending {
                while let Some(output) = pending.pop() {
                    coordinator.absorb(&output, &control).unwrap();
                }
            }
            ticks += 1;
            assert!(ticks < 1_000_000);
        }
        order_receipts
    }

    #[test]
    fn spin_packet_schedule_keeps_first_wave_and_tail_individual() {
        for workers in [1, 2, 6, 8, 32] {
            for total in [1, 7, 33, 600, 662, 4096] {
                let mut next = 0;
                let mut packets = 0;
                while next < total {
                    let remaining = total - next;
                    let count = target_packet_size(next, remaining, workers);
                    assert!((1..=MAX_TARGETS_PER_PACKET.min(remaining)).contains(&count));
                    if next < workers || remaining <= workers * 4 {
                        assert_eq!(count, 1);
                    }
                    next += count;
                    packets += 1;
                }
                assert_eq!(next, total);
                if total >= 600 && workers <= 8 {
                    assert!(packets < total / 2);
                }
            }
        }
    }

    #[test]
    fn spin_target_packets_preserve_ordinals_and_reject_partial_receipts() {
        fn decode(
            bytes: &[u8],
            query: &SpinStructureQuery,
        ) -> Result<Vec<SpinStructureSourceCompletion>, Error> {
            let mut decoder = wire::Decoder::new(bytes, query)?;
            while !decoder.step(query)? {}
            let wire::Decoded::Completions(completions) = decoder.finish() else {
                panic!("expected target receipts")
            };
            Ok(completions)
        }
        let query = query();
        let control = ExecutionControl::default();
        let mut producer = SpinStructureParallelCoordinator::new(query.clone(), 2).unwrap();
        let mut worker =
            SpinStructureParallelWorker::new(&producer.worker_initialization()).unwrap();
        let (_, bootstrap) = producer.produce(1, &control).unwrap();
        let mut result = worker.consume(&bootstrap, &control).unwrap();
        while result.is_none() {
            result = worker.advance(256, &control).unwrap();
        }
        producer.absorb(&result.unwrap(), &control).unwrap();
        for ordinal in 0..2 {
            let (_, packet) = producer.produce(4096, &control).unwrap();
            assert!(matches!(
                wire::read_task(&packet, &query).unwrap(),
                Task::Target { ordinal: actual, .. } if actual == ordinal
            ));
        }
        let (_, packet) = producer.produce(1, &control).unwrap();
        let Task::Targets { first, mut targets } = wire::read_task(&packet, &query).unwrap()
        else {
            panic!("expected a multi-target packet")
        };
        assert_eq!(first, 2);
        let count = targets.len();
        assert_eq!(producer.progress().tasks_dispatched, 2 + count);
        targets.swap(0, 1);
        let foreign = wire::task(&query, Task::Targets { first, targets });
        assert!(worker.consume(&foreign, &control).is_err());
        // Force a yield inside the batch, then cancel without returning a
        // partial receipt. Resuming with the original control is deterministic.
        worker.task = Some(wire::read_task(&packet, &query).unwrap());
        assert!(worker.advance(1, &control).unwrap().is_none());
        assert!(worker.has_pending_work());
        let cancelled = ExecutionControl::default();
        cancelled.cancellation.handle().cancel();
        assert_eq!(
            worker.advance(1, &cancelled),
            Err(Error::Search(SpinStructureError::Cancelled))
        );
        let response = loop {
            if let Some(bytes) = worker.advance(7, &control).unwrap() {
                break bytes;
            }
        };
        assert!(!worker.has_pending_work());
        assert!(decode(&response[..response.len() - 1], &query).is_err());
        let mut invalid = response.clone();
        let count_offset = wire::batch_header(&query, count).len() - 1;
        invalid[count_offset] = 1;
        assert!(decode(&invalid, &query).is_err());
        invalid[count_offset] = (MAX_TARGETS_PER_PACKET + 1) as u8;
        assert!(decode(&invalid, &query).is_err());
        invalid[count_offset] = (count - 1) as u8;
        assert!(decode(&invalid, &query).is_err());
        let mut missing = decode(&response, &query).unwrap();
        missing.pop();
        assert!(producer.absorb_targets(missing).is_err());
        let mut reordered = decode(&response, &query).unwrap();
        reordered.swap(0, 1);
        assert!(producer.absorb_targets(reordered).is_err());
        let mut duplicate = decode(&response, &query).unwrap();
        duplicate[1].ordinal = first;
        assert!(producer.absorb_targets(duplicate).is_err());
        assert_eq!(producer.merger.as_ref().unwrap().completed_tasks(), 0);
        producer
            .absorb_targets(decode(&response, &query).unwrap())
            .unwrap();
        assert_eq!(producer.progress().tasks_completed, count);
        assert!(producer
            .absorb_targets(decode(&response, &query).unwrap())
            .is_err());
        assert!(producer.finish().is_err()); // two singleton receipts are still missing
    }

    #[test]
    fn wire_bootstrap_and_reordered_target_workers_preserve_the_complete_source() {
        let query = query();
        let mut coordinator = SpinStructureParallelCoordinator::new(query.clone(), 4).unwrap();
        assert!(coordinator.merger.is_none());
        assert!(coordinator.progress().preparing);
        assert_eq!(drive_reordered_workers(&mut coordinator, 3), 0);
        let actual = coordinator.finish().unwrap();
        let mut expected = SpinStructureSearcher::run(query)
            .unwrap()
            .with_workers_used(4);
        expected.timings = Default::default();
        assert_eq!(actual, expected);
    }

    #[test]
    fn spin_worker_accounting_keeps_admission_separate_from_participation() {
        let mut q = query();
        q.inventory = PieceInventory::from_pieces([PieceKind::T]).unwrap();
        q.line_requirement = SpinLineRequirement::AtLeast(1);
        let mut coordinator = SpinStructureParallelCoordinator::new(q, 8).unwrap();
        assert_eq!(drive_reordered_workers(&mut coordinator, 8), 0);
        assert_eq!(coordinator.progress().tasks_dispatched, 0);
        let (report, _) = coordinator
            .finish_with_participation(1)
            .unwrap()
            .into_parts();
        assert_eq!(report.workers_used(), 1);
        assert_eq!(report.outcome_count(), 0);
    }

    #[test]
    fn worker_refuses_a_foreign_query_before_doing_catalog_work() {
        let query = query();
        let mut other = query.clone();
        other.fill_top = 3;
        let mut worker = SpinStructureParallelWorker::new(&wire::initialization(&query)).unwrap();
        assert!(worker
            .consume(
                &wire::task(&other, Task::Bootstrap),
                &ExecutionControl::default()
            )
            .is_err());
        assert!(worker.plan.is_none());
    }

    #[test]
    fn source_and_order_wire_preserve_cover_and_guaranteed_products() {
        let query = query();
        let source = SpinStructureSearcher::run(query.clone()).unwrap();
        assert!(source.outcome_count() > 0);
        let expected_coverage = crate::analyze_spin_structure_coverage(&query, &source, 6).unwrap();
        let guaranteed =
            crate::guaranteed_spin_structure_family(&query, &source, PieceKind::T, 6).unwrap();
        for mode in [
            SpinStructureParallelMode::Cover { max_patterns: 6 },
            SpinStructureParallelMode::Guaranteed {
                final_piece: PieceKind::T,
                max_patterns: 6,
            },
        ] {
            for count in [1, 2, 4, 8] {
                let mut coordinator =
                    SpinStructureParallelCoordinator::new_with_mode(query.clone(), count, mode)
                        .unwrap();
                let order_receipts = drive_reordered_workers(&mut coordinator, count);
                assert!(
                    order_receipts > 0,
                    "the product used real order worker packets"
                );
                let result = coordinator.finish_with_analysis().unwrap();
                assert_eq!(result.mode(), mode);
                let (actual, coverage) = result.into_parts();
                let mut expected = match mode {
                    SpinStructureParallelMode::Cover { .. } => {
                        assert_eq!(coverage.as_ref(), Some(&expected_coverage));
                        source.clone()
                    }
                    _ => {
                        assert!(coverage.is_none());
                        guaranteed.clone()
                    }
                }
                .with_workers_used(count as u16);
                expected.timings = Default::default();
                assert_eq!(actual, expected, "mode={mode:?}, N={count}");
            }
        }
    }
}
