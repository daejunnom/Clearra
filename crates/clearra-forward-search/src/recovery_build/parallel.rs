//! Bounded FIRST-source shards with symbolic second-stage continuations.
//! Coordinator metrics count original pairs; neither worker enumerates pairs.
use super::{
    population::{PopulationAccumulator, PreparedPopulation},
    staged::{Block, BlockResult, Geometry, SecondBlueprint},
    RecoveryBuildError, RecoveryBuildExample, RecoveryBuildFixedReport, RecoveryBuildPopulation,
    RecoveryBuildQuery, RecoveryBuildStatus,
};
use clearra_core_domain::execution_cancellation::ExecutionControl;
use std::{collections::BTreeMap, sync::Arc};
pub(super) mod wire;
const MAX_BATCH: usize = 32;

/// Validated, immutable request input shared by workers in one native process.
/// Mutable diagrams, geometry caches and in-flight batches remain worker-owned.
/// The byte initializer remains the authority at a process/WASM boundary.
#[derive(Clone)]
pub struct RecoveryBuildParallelWorkerInitialization {
    source: Arc<PreparedPopulation>,
    initialization: Arc<[u8]>,
}

#[cfg(test)]
mod prepared_owner_tests {
    use super::*;

    #[test]
    fn native_workers_share_prepared_population_and_wire_identity() {
        for all_solutions in [false, true] {
            let mut query = super::super::parallel_tests::query();
            query.all_solutions = all_solutions;
            let coordinator = RecoveryBuildParallelCoordinator::new(query, 2).unwrap();
            let initialization = coordinator.shared_worker_initialization();
            for _ in 0..2 {
                let worker =
                    RecoveryBuildParallelWorker::from_shared(initialization.clone()).unwrap();
                assert!(Arc::ptr_eq(&coordinator.source, &worker.source));
                assert!(Arc::ptr_eq(
                    &coordinator.initialization,
                    &worker.initialization
                ));
                assert_eq!(worker.catalog.is_some(), all_solutions);
                assert_eq!(worker.progress().possible, coordinator.progress().possible);
            }
            // A transport boundary still validates its own input and cannot
            // silently borrow another request's prepared population.
            let remote =
                RecoveryBuildParallelWorker::new(&coordinator.worker_initialization()).unwrap();
            assert!(!Arc::ptr_eq(&coordinator.source, &remote.source));
            assert_eq!(coordinator.initialization, remote.initialization);
        }
    }

    #[test]
    fn coordinator_and_catalog_preparation_respect_request_cancellation() {
        let control = ExecutionControl::default();
        control.cancellation.handle().cancel();
        let mut query = super::super::parallel_tests::query();
        query.all_solutions = true;
        assert!(matches!(
            RecoveryBuildParallelCoordinator::new_with_control(query.clone(), 2, &control),
            Err(RecoveryBuildParallelError::Search(
                RecoveryBuildError::Cancelled
            ))
        ));

        let prepared = Arc::new(PreparedPopulation::new(query).unwrap());
        let initialization = wire::encode_initialization(&prepared.query);
        assert!(matches!(
            super::super::catalog::Coordinator::new(prepared, initialization.into(), 2, &control),
            Err(RecoveryBuildParallelError::Search(
                RecoveryBuildError::Cancelled
            ))
        ));
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecoveryBuildParallelError {
    Search(RecoveryBuildError),
    InvalidWire(&'static str),
    InvalidState(&'static str),
}
impl RecoveryBuildParallelError {
    pub const fn reason(&self) -> &'static str {
        match self {
            Self::Search(RecoveryBuildError::Cancelled) => "recovery-build cancelled",
            Self::Search(_) => "recovery-build stage search failed",
            Self::InvalidWire(reason) | Self::InvalidState(reason) => reason,
        }
    }
}
impl From<RecoveryBuildError> for RecoveryBuildParallelError {
    fn from(error: RecoveryBuildError) -> Self {
        Self::Search(error)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryBuildParallelProduce {
    Pending,
    Batch,
    Completed,
    Cancelled,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RecoveryBuildParallelProgress {
    pub possible: u128,
    pub issued: u128,
    pub completed: u128,
    pub states: u128,
}
#[derive(Clone, Copy)]
struct Task {
    start: u128,
    count: usize,
    examples: u8,
}
struct ResultBatch {
    task: Task,
    block: BlockResult,
}

pub struct RecoveryBuildParallelCoordinator {
    pub(super) catalog: Option<super::catalog::Coordinator>,
    source: Arc<PreparedPopulation>,
    initialization: Arc<[u8]>,
    accumulator: PopulationAccumulator,
    issued: BTreeMap<u128, Task>,
    completed: BTreeMap<u128, ResultBatch>,
    next: u128,
    merged: u128,
    finished_pairs: u128,
    finished_states: u128,
    capacity: usize,
    batch_size: usize,
}
impl RecoveryBuildParallelCoordinator {
    pub fn new(
        query: RecoveryBuildQuery,
        workers: usize,
    ) -> Result<Self, RecoveryBuildParallelError> {
        Self::new_with_control(query, workers, &ExecutionControl::default())
    }

    /// Prepare with the request's cancellation authority. The supply
    /// materializer itself has no incremental cancellation API, so check on
    /// both sides and pass the same control into catalog initialization.
    pub fn new_with_control(
        query: RecoveryBuildQuery,
        workers: usize,
        control: &ExecutionControl,
    ) -> Result<Self, RecoveryBuildParallelError> {
        if workers == 0 {
            return Err(RecoveryBuildParallelError::InvalidState(
                "zero recovery workers",
            ));
        }
        if control.is_cancelled() {
            return Err(RecoveryBuildError::Cancelled.into());
        }
        let source = Arc::new(PreparedPopulation::new_with_control(query, control)?);
        if control.is_cancelled() {
            return Err(RecoveryBuildError::Cancelled.into());
        }
        let initialization: Arc<[u8]> = wire::encode_initialization(&source.query).into();
        // Fixed partitioning makes all worker counts use identical arithmetic
        // and search quotients. Parallelism does not change a probability space.
        let rows = source.first.pattern_count();
        let batch_size = if source.query.allow_piece_exchange {
            // Let adjacent prefixes share the solver and suffix memo. Exchange
            // has the widest frontier, so keep 64 independent shards when
            // possible and never group more than 4096 pairs (or a single row).
            (rows / 64)
                .min(4096 / source.second.pattern_count())
                .clamp(1, 8)
        } else if rows <= 64 {
            1
        } else {
            MAX_BATCH
        };
        let accumulator = PopulationAccumulator::new(&source);
        let catalog = if source.query.all_solutions {
            Some(super::catalog::Coordinator::new(
                Arc::clone(&source),
                Arc::clone(&initialization),
                workers,
                control,
            )?)
        } else {
            None
        };
        Ok(Self {
            catalog,
            source,
            initialization,
            accumulator,
            issued: BTreeMap::new(),
            completed: BTreeMap::new(),
            next: 0,
            merged: 0,
            finished_pairs: 0,
            finished_states: 0,
            capacity: workers.saturating_mul(4).max(1),
            batch_size,
        })
    }
    pub fn has_pending_preparation(&self) -> bool {
        self.catalog.as_ref().is_some_and(|c| !c.enumeration_done())
    }
    /// No local quantum can advance until an issued worker result is merged.
    /// Keep this distinct from a catalog that still has Geometry to enumerate.
    pub fn waiting_for_results(&self) -> bool {
        if let Some(catalog) = &self.catalog {
            return catalog.waiting_for_results();
        }
        !self.issued.is_empty()
            && (self.next == self.source.first.pattern_count() as u128
                || self.issued.len() >= self.capacity)
    }
    pub fn worker_initialization(&self) -> Vec<u8> {
        self.initialization.to_vec()
    }
    pub fn shared_worker_initialization(&self) -> RecoveryBuildParallelWorkerInitialization {
        RecoveryBuildParallelWorkerInitialization {
            source: Arc::clone(&self.source),
            initialization: Arc::clone(&self.initialization),
        }
    }
    pub fn progress(&self) -> RecoveryBuildParallelProgress {
        if let Some(catalog) = &self.catalog {
            return catalog.progress();
        }
        RecoveryBuildParallelProgress {
            possible: self.source.possible,
            issued: self.next * self.source.second.pattern_count() as u128,
            completed: self.finished_pairs,
            states: self.finished_states,
        }
    }
    pub fn produce(
        &mut self,
        maximum_rows: usize,
        control: &ExecutionControl,
    ) -> Result<(RecoveryBuildParallelProduce, Vec<u8>), RecoveryBuildParallelError> {
        use RecoveryBuildParallelProduce::*;
        if let Some(catalog) = &mut self.catalog {
            return catalog.produce(control);
        }
        if control.is_cancelled() {
            return Ok((Cancelled, Vec::new()));
        }
        if self.next == self.source.first.pattern_count() as u128 {
            return Ok((
                if self.issued.is_empty() && self.completed.is_empty() {
                    Completed
                } else {
                    Pending
                },
                Vec::new(),
            ));
        }
        if self.next == 0 && self.source.impossible_source_quota() {
            // All queue words have the same length. This one certificate
            // covers the original product, including non-uniform weights.
            let rows = self.source.first.pattern_count();
            self.accumulator.record_block(
                &self.source,
                0,
                rows,
                BlockResult {
                    counts: [0, 0, self.source.possible],
                    probabilities: [0.0, 0.0, 1.0],
                    states: 0,
                    normal: None,
                    recovery: None,
                },
            )?;
            self.next = rows as u128;
            self.merged = self.next;
            self.finished_pairs = self.source.possible;
            self.source.progress(self.finished_pairs, control);
            return Ok((Completed, Vec::new()));
        }
        // Only active work occupies dispatch slots. Completed scalar summaries
        // wait in rank order without starving idle workers behind a slow shard.
        if self.issued.len() >= self.capacity {
            return Ok((Pending, Vec::new()));
        }
        let count = self
            .batch_size
            .min(maximum_rows.max(1))
            .min((self.source.first.pattern_count() as u128 - self.next) as usize);
        let examples = u8::from(self.accumulator.report.normal_example.is_none())
            | (u8::from(self.accumulator.report.recovery_example.is_none()) << 1);
        let task = Task {
            start: self.next,
            count,
            examples,
        };
        self.next += count as u128;
        self.issued.insert(task.start, task);
        Ok((Batch, wire::encode_task(&self.initialization, task)))
    }
    pub fn absorb(
        &mut self,
        bytes: &[u8],
        control: &ExecutionControl,
    ) -> Result<(), RecoveryBuildParallelError> {
        if let Some(catalog) = &mut self.catalog {
            return catalog.absorb(bytes, control);
        }
        if control.is_cancelled() {
            return Err(RecoveryBuildError::Cancelled.into());
        }
        let mut batch = wire::decode_result(bytes, &self.initialization)?;
        let expected =
            self.issued
                .get(&batch.task.start)
                .ok_or(RecoveryBuildParallelError::InvalidState(
                    "unknown or already merged recovery task",
                ))?;
        if expected.count != batch.task.count
            || expected.examples != batch.task.examples
            || self.completed.contains_key(&batch.task.start)
        {
            return Err(RecoveryBuildParallelError::InvalidState(
                "duplicate or mismatched recovery result",
            ));
        }
        let represented = (batch.task.count as u128) * self.source.second.pattern_count() as u128;
        let total = batch
            .block
            .counts
            .iter()
            .try_fold(0_u128, |sum, n| sum.checked_add(*n));
        if total != Some(represented) {
            return Err(RecoveryBuildParallelError::InvalidWire(
                "stage counts do not partition the issued universe",
            ));
        }
        let start =
            usize::try_from(batch.task.start).map_err(|_| RecoveryBuildError::CounterOverflow)?;
        let mass: f64 = (start..start + batch.task.count)
            .map(|i| self.source.first.weight_at(i).get())
            .sum();
        if batch
            .block
            .probabilities
            .iter()
            .any(|p| !p.is_finite() || *p < 0.0 || *p > 1.0)
            || (batch.block.probabilities.iter().sum::<f64>() - mass).abs() > 1e-10
        {
            return Err(RecoveryBuildParallelError::InvalidWire(
                "invalid stage probability measure",
            ));
        }
        for (category, slot) in [(0, &mut batch.block.normal), (1, &mut batch.block.recovery)] {
            let needed =
                expected.examples & (1 << category) != 0 && batch.block.counts[category] > 0;
            if needed != slot.is_some() {
                return Err(RecoveryBuildParallelError::InvalidWire(
                    "missing or redundant stage example",
                ));
            }
            if let Some(example) = slot {
                let status = if category == 0 {
                    RecoveryBuildStatus::Normal
                } else {
                    RecoveryBuildStatus::Recovery
                };
                if example.first_pattern < start
                    || example.first_pattern >= start + batch.task.count
                    || example.second_pattern >= self.source.second.pattern_count()
                    || example.path.status != status
                    || example.path.steps.is_empty()
                {
                    return Err(RecoveryBuildParallelError::InvalidWire(
                        "stage example outside task",
                    ));
                }
                example.first_queue = self
                    .source
                    .first
                    .sequence_at(example.first_pattern)
                    .to_vec();
                example.second_queue = self
                    .source
                    .second
                    .sequence_at(example.second_pattern)
                    .to_vec();
                let n = example.first_queue.len() + example.second_queue.len();
                if example.path.steps.iter().any(|s| s.source_index >= n) {
                    return Err(RecoveryBuildParallelError::InvalidWire(
                        "stage example source outside supplies",
                    ));
                }
            }
        }
        self.finished_pairs = self
            .finished_pairs
            .checked_add(represented)
            .ok_or(RecoveryBuildError::CounterOverflow)?;
        self.finished_states = self
            .finished_states
            .checked_add(batch.block.states)
            .ok_or(RecoveryBuildError::CounterOverflow)?;
        // Retain only the lexicographically earliest witness, even while a
        // lower-ranked shard is outstanding. Do not buffer every replay path.
        for (incoming, retained) in [
            (
                &mut batch.block.normal,
                &mut self.accumulator.report.normal_example,
            ),
            (
                &mut batch.block.recovery,
                &mut self.accumulator.report.recovery_example,
            ),
        ] {
            if let Some(example) = incoming.take() {
                if retained.as_ref().is_none_or(|old| {
                    (example.first_pattern, example.second_pattern)
                        < (old.first_pattern, old.second_pattern)
                }) {
                    *retained = Some(example);
                }
            }
        }
        // Membership was validated above. Removing this active lease now is
        // essential: ordered reduction must not impose ordered scheduling.
        self.issued.remove(&batch.task.start);
        self.completed.insert(batch.task.start, batch);
        while let Some(batch) = self.completed.remove(&self.merged) {
            self.accumulator.record_block(
                &self.source,
                self.merged as usize,
                batch.task.count,
                batch.block,
            )?;
            self.merged += batch.task.count as u128;
        }
        self.source.progress(self.finished_pairs, control);
        Ok(())
    }
    pub fn finish(
        self,
        control: &ExecutionControl,
    ) -> Result<RecoveryBuildPopulation, RecoveryBuildParallelError> {
        if let Some(catalog) = self.catalog {
            return catalog.finish(control);
        }
        if control.is_cancelled() {
            return Err(RecoveryBuildError::Cancelled.into());
        }
        if !self.issued.is_empty()
            || !self.completed.is_empty()
            || self.accumulator.report.evaluated != self.source.possible
        {
            return Err(RecoveryBuildParallelError::InvalidState(
                "recovery product is incomplete",
            ));
        }
        Ok(self.accumulator.finish())
    }
}
struct PendingBatch {
    task: Task,
    block: Block,
}
pub struct RecoveryBuildParallelWorker {
    catalog: Option<super::catalog::Worker>,
    source: Arc<PreparedPopulation>,
    initialization: Arc<[u8]>,
    geometry: Option<Geometry>,
    blueprint: SecondBlueprint,
    pending: Option<PendingBatch>,
    progress: RecoveryBuildParallelProgress,
}
impl RecoveryBuildParallelWorker {
    pub fn is_initialization(bytes: &[u8]) -> bool {
        bytes.starts_with(wire::INIT)
    }
    pub fn new(bytes: &[u8]) -> Result<Self, RecoveryBuildParallelError> {
        Self::from_shared(RecoveryBuildParallelWorkerInitialization {
            source: Arc::new(PreparedPopulation::new(wire::decode_initialization(
                bytes,
            )?)?),
            initialization: bytes.into(),
        })
    }
    pub fn from_shared(
        input: RecoveryBuildParallelWorkerInitialization,
    ) -> Result<Self, RecoveryBuildParallelError> {
        let RecoveryBuildParallelWorkerInitialization {
            source,
            initialization,
        } = input;
        let possible = source.possible;
        let catalog = if source.query.all_solutions {
            Some(super::catalog::Worker::new(
                Arc::clone(&source),
                Arc::clone(&initialization),
            )?)
        } else {
            None
        };
        Ok(Self {
            catalog,
            source,
            initialization,
            geometry: None,
            blueprint: SecondBlueprint::default(),
            pending: None,
            progress: RecoveryBuildParallelProgress {
                possible,
                ..Default::default()
            },
        })
    }
    pub fn has_pending_work(&self) -> bool {
        if let Some(catalog) = &self.catalog {
            return catalog.has_pending_work();
        }
        self.pending.is_some()
    }
    pub fn progress(&self) -> RecoveryBuildParallelProgress {
        if let Some(catalog) = &self.catalog {
            return catalog.progress();
        }
        let mut result = self.progress;
        if let Some(pending) = &self.pending {
            result.states = result.states.saturating_add(pending.block.states());
        }
        result
    }
    pub fn consume(
        &mut self,
        bytes: &[u8],
        control: &ExecutionControl,
    ) -> Result<Option<Vec<u8>>, RecoveryBuildParallelError> {
        if let Some(catalog) = &mut self.catalog {
            return catalog.consume(bytes, control);
        }
        if control.is_cancelled() {
            return Err(RecoveryBuildError::Cancelled.into());
        }
        if self.pending.is_some() {
            return Err(RecoveryBuildParallelError::InvalidState(
                "recovery worker busy",
            ));
        }
        let task = wire::decode_task(bytes, &self.initialization)?;
        if task
            .start
            .checked_add(task.count as u128)
            .is_none_or(|end| end > self.source.first.pattern_count() as u128)
        {
            return Err(RecoveryBuildParallelError::InvalidWire(
                "recovery shard outside first source",
            ));
        }
        let geometry = match self.geometry.take() {
            Some(value) => value,
            None => Geometry::new(&self.source, control)?,
        };
        let block = Block::new(
            &self.source,
            geometry,
            &mut self.blueprint,
            task.start as usize,
            task.count,
            task.examples,
            control,
        )?;
        self.progress.issued += task.count as u128 * self.source.second.pattern_count() as u128;
        self.pending = Some(PendingBatch { task, block });
        // Return to the host even for a one-row shard, before solver expansion.
        Ok(None)
    }
    /// Bounded diagram/state-machine work per host quantum, including while a
    /// single first queue has a very large second-source continuation language.
    pub fn advance(
        &mut self,
        control: &ExecutionControl,
    ) -> Result<Option<Vec<u8>>, RecoveryBuildParallelError> {
        if let Some(catalog) = &mut self.catalog {
            return catalog.advance(control);
        }
        if control.is_cancelled() {
            self.pending = None;
            return Err(RecoveryBuildError::Cancelled.into());
        }
        let Some(pending) = &mut self.pending else {
            return Ok(None);
        };
        if !pending.block.advance(control)? {
            return Ok(None);
        }
        let PendingBatch { task, block } =
            self.pending
                .take()
                .ok_or(RecoveryBuildParallelError::InvalidState(
                    "missing stage shard",
                ))?;
        let (block, mut geometry) = block.finish(&self.source, control)?;
        geometry.retire_shard_cache()?;
        self.geometry = Some(geometry);
        self.progress.completed += task.count as u128 * self.source.second.pattern_count() as u128;
        self.progress.states = self
            .progress
            .states
            .checked_add(block.states)
            .ok_or(RecoveryBuildError::CounterOverflow)?;
        Ok(Some(wire::encode_result(
            &self.initialization,
            &ResultBatch { task, block },
        )))
    }
}
pub(super) fn search_serial(
    query: RecoveryBuildQuery,
    control: &ExecutionControl,
) -> Result<RecoveryBuildPopulation, RecoveryBuildParallelError> {
    let mut c = RecoveryBuildParallelCoordinator::new_with_control(query, 1, control)?;
    if control.is_cancelled() {
        return Err(RecoveryBuildError::Cancelled.into());
    }
    let mut w = RecoveryBuildParallelWorker::from_shared(c.shared_worker_initialization())?;
    loop {
        let (status, bytes) = c.produce(MAX_BATCH, control)?;
        match status {
            RecoveryBuildParallelProduce::Completed => return c.finish(control),
            RecoveryBuildParallelProduce::Cancelled => {
                return Err(RecoveryBuildError::Cancelled.into())
            }
            RecoveryBuildParallelProduce::Pending => {
                if c.has_pending_preparation() {
                    continue;
                }
                return Err(RecoveryBuildParallelError::InvalidState(
                    "serial stage without work",
                ));
            }
            RecoveryBuildParallelProduce::Batch => {
                let mut result = w.consume(&bytes, control)?;
                while result.is_none() {
                    result = w.advance(control)?;
                }
                c.absorb(
                    &result.ok_or(RecoveryBuildParallelError::InvalidState(
                        "stage did not return",
                    ))?,
                    control,
                )?;
            }
        }
    }
}
