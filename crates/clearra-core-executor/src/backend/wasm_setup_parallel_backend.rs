#[cfg(not(target_family = "wasm"))]
use std::sync::Arc;

use clearra_core_domain::execution_cancellation::ExecutionControl;
#[cfg(not(target_family = "wasm"))]
use clearra_core_domain::solution::normalized_tiling_solution::StandardBoard64TilingIdentity;
use clearra_problem::SetupSearchQuery;

use crate::CoreExecutionResult;

use super::{
    wasm_cpu::{
        WasmSetupParallelCoordinator as InnerCoordinator, WasmSetupParallelProduce as InnerProduce,
        WasmSetupParallelWorker as InnerWorker,
        WasmSetupParallelWorkerAdvance as InnerWorkerAdvance,
    },
    WasmCpuSearchError,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WasmSetupParallelProduce {
    Pending,
    Initialization(Vec<u8>),
    Batch(Vec<u8>),
    Completed,
    Cancelled,
}

pub struct WasmSetupParallelCoordinator {
    inner: InnerCoordinator,
}

impl WasmSetupParallelCoordinator {
    pub fn new(query: &SetupSearchQuery, worker_count: usize) -> Result<Self, WasmCpuSearchError> {
        Ok(Self {
            inner: InnerCoordinator::new(query, worker_count).map_err(map_error)?,
        })
    }

    pub fn condition_count(&self) -> usize {
        self.inner.condition_count()
    }

    pub fn waiting_for_results(&self) -> bool {
        self.inner.waiting_for_results()
    }

    pub fn final_task_count(&self) -> Option<usize> {
        self.inner.final_task_count()
    }

    pub fn task_count(&self) -> usize {
        self.inner.task_count()
    }

    pub fn geometry_nodes(&self) -> usize {
        self.inner.geometry_nodes()
    }

    pub fn partial_build_nodes(&self) -> usize {
        self.inner.partial_build_nodes()
    }

    pub fn build_progress(&self) -> (usize, usize, usize, usize, usize, usize) {
        self.inner.build_progress()
    }

    pub fn advance(
        &mut self,
        work_budget: usize,
        batch_capacity: usize,
        control: &ExecutionControl,
    ) -> Result<WasmSetupParallelProduce, WasmCpuSearchError> {
        Ok(
            match self
                .inner
                .advance(work_budget, batch_capacity, control)
                .map_err(map_error)?
            {
                InnerProduce::Pending => WasmSetupParallelProduce::Pending,
                InnerProduce::Initialization(bytes) => {
                    WasmSetupParallelProduce::Initialization(bytes)
                }
                InnerProduce::Batch(bytes) => WasmSetupParallelProduce::Batch(bytes),
                InnerProduce::Completed => WasmSetupParallelProduce::Completed,
                InnerProduce::Cancelled => WasmSetupParallelProduce::Cancelled,
            },
        )
    }

    pub fn absorb(&mut self, input: &[u8]) -> Result<(), WasmCpuSearchError> {
        self.inner.absorb(input).map_err(map_error)
    }

    pub fn finish(self, workers_used: usize) -> Result<CoreExecutionResult, WasmCpuSearchError> {
        self.inner.finish(workers_used).map_err(map_error)
    }

    pub fn finish_with_control(
        self,
        workers_used: usize,
        control: &ExecutionControl,
    ) -> Result<CoreExecutionResult, WasmCpuSearchError> {
        self.inner
            .finish_with_control(workers_used, control)
            .map_err(map_error)
    }

    pub fn producer_completed(&self) -> bool {
        self.inner.producer_completed()
    }

    pub fn dispatched_conditions(&self) -> usize {
        self.inner.dispatched_conditions()
    }

    pub fn received_conditions(&self) -> usize {
        self.inner.received_conditions()
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn execute_native(
        query: &SetupSearchQuery,
        worker_count: usize,
        control: &ExecutionControl,
    ) -> Result<CoreExecutionResult, WasmCpuSearchError> {
        // Native observation parallelism partitions whole targets and keeps
        // one shared trie. The native word-only coordinator never drives the
        // browser's second, wire-based observation phase.
        if query
            .queue_observation_policy()
            .requires_observation_policy()
        {
            return super::WasmSetupSearchBackend::execute_with_observation_workers_and_control(
                query,
                worker_count,
                control,
            );
        }
        super::wasm_cpu::execute_setup_parallel_native(query, worker_count, control)
            .map_err(map_error)
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn execute_native_with_complete_precomputed_pc_candidates(
        query: &SetupSearchQuery,
        worker_count: usize,
        candidates: Arc<[StandardBoard64TilingIdentity]>,
        control: &ExecutionControl,
    ) -> Result<CoreExecutionResult, WasmCpuSearchError> {
        if query
            .queue_observation_policy()
            .requires_observation_policy()
        {
            return super::WasmSetupSearchBackend::execute_with_complete_precomputed_pc_candidates_and_control(
                query, candidates, worker_count, control,
            );
        }
        super::wasm_cpu::execute_setup_parallel_native_with_complete_candidates(
            query,
            worker_count,
            candidates,
            control,
        )
        .map_err(map_error)
    }
}

pub struct WasmSetupParallelWorker {
    inner: InnerWorker,
}

pub struct WasmSetupParallelWorkerStep {
    pub candidate_count: usize,
    pub partial: Option<Vec<u8>>,
    pub has_pending_work: bool,
}

impl WasmSetupParallelWorker {
    pub fn accepts_initialization(input: &[u8]) -> bool {
        InnerWorker::accepts_initialization(input)
    }

    pub fn new(input: &[u8]) -> Result<Self, WasmCpuSearchError> {
        Ok(Self {
            inner: InnerWorker::new(input).map_err(map_error)?,
        })
    }

    pub fn consume(
        &mut self,
        input: &[u8],
        control: &ExecutionControl,
    ) -> Result<(usize, Vec<u8>), WasmCpuSearchError> {
        self.inner.consume(input, control).map_err(map_error)
    }

    pub fn enqueue(&mut self, input: &[u8]) -> Result<(), WasmCpuSearchError> {
        self.inner.enqueue(input).map_err(map_error)
    }

    pub fn continue_work(
        &mut self,
        work_budget: usize,
        control: &ExecutionControl,
    ) -> Result<WasmSetupParallelWorkerStep, WasmCpuSearchError> {
        Ok(
            match self
                .inner
                .advance_pending(work_budget, control)
                .map_err(map_error)?
            {
                InnerWorkerAdvance::Pending => WasmSetupParallelWorkerStep {
                    candidate_count: 0,
                    partial: None,
                    has_pending_work: true,
                },
                InnerWorkerAdvance::Complete {
                    candidate_count,
                    partial,
                } => WasmSetupParallelWorkerStep {
                    candidate_count,
                    partial: Some(partial),
                    has_pending_work: false,
                },
                InnerWorkerAdvance::Cancelled => {
                    return Err(map_error(super::wasm_cpu::WasmExactSearchError::Cancelled))
                }
            },
        )
    }

    pub fn has_pending_work(&self) -> bool {
        self.inner.has_pending_work()
    }
}

fn map_error(error: super::wasm_cpu::WasmExactSearchError) -> WasmCpuSearchError {
    match error {
        super::wasm_cpu::WasmExactSearchError::InvalidProblem(reason) => {
            WasmCpuSearchError::InvalidProblem { reason }
        }
        super::wasm_cpu::WasmExactSearchError::ResourceAdmission(resource_report) => {
            WasmCpuSearchError::resource_admission(*resource_report)
        }
        super::wasm_cpu::WasmExactSearchError::Cancelled => WasmCpuSearchError::Cancelled,
    }
}
