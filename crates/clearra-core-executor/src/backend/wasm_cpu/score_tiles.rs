//! Bounded graph producer for exact compact PC score reductions. Each worker
//! borrows one graph until its visitor finishes all queue tiles for that graph.
pub mod bag_split;

use super::{
    buildup::{exact_scoring_execution_graph_memory_projection, BuildCompletion, BuildUpWorkspace},
    catalog::GeometryCatalog,
    ensure_connected_kick_profile, WasmExactSearchError,
};
use crate::{
    backend::wasm_cpu_search_backend::WasmCpuSearchBackend,
    resource::{
        admit_budget_bound_search_execution,
        admit_budget_bound_search_execution_under_terminal_authority, ExecutionMemoryOwner,
        SharedExecutionMemoryBudget, WasmCpuTerminalResourceAuthority,
    },
    CoreExecutionResult,
};
use clearra_core_domain::{
    execution_cancellation::ExecutionControl,
    parallel_work::{try_for_each_chunk, ParallelWorkError},
    solution::normalized_tiling_solution::StandardBoard64TilingIdentity,
};
use clearra_problem::SearchProblem;
use clearra_replay::ExactScoringExecutionGraph;
use std::sync::atomic::{AtomicUsize, Ordering};

const OVERFLOW: &str = "score_graph_stream_projection_overflow";
const MEMORY: &str = "score_graph_stream_memory_exhausted";
const CANCELLED: &str = "wasm_cpu_search_cancelled";

struct Worker<T> {
    workspace: BuildUpWorkspace,
    owner: ExecutionMemoryOwner,
    state: T,
}

impl WasmCpuSearchBackend {
    /// Visit one complete scoring graph for every supplied compact identity.
    /// The caller owns inventory completeness and the final ordered reduction.
    /// The callback receives the original zero-based ordinal, independently
    /// of dynamic work assignment. A failed run must discard partial outputs.
    ///
    /// Pass the peak of other shared allocations in `retained_bytes`, excluding
    /// the supplied slice and problem. Charge the callback's extra private
    /// backing and temporary space to `worker_bytes`. The returned value is
    /// the admitted peak including catalog construction, not measured RSS.
    #[allow(clippy::too_many_arguments)]
    pub fn visit_scoring_graphs<T: Send>(
        problem: &SearchProblem,
        identities: &[StandardBoard64TilingIdentity],
        control: &ExecutionControl,
        retained_bytes: u128,
        worker_bytes: u128,
        cap_bytes: u128,
        init: impl Fn(usize) -> Result<T, &'static str> + Sync,
        visit: impl Fn(&mut T, usize, &ExactScoringExecutionGraph) -> Result<(), &'static str> + Sync,
    ) -> Result<u128, &'static str> {
        let retained_bytes = retained_bytes
            .checked_add(core::mem::size_of_val(identities) as u128)
            .ok_or(OVERFLOW)?;
        Self::visit_score_rows(
            problem,
            identities.len(),
            |i| Ok(identities[i]),
            control,
            retained_bytes,
            worker_bytes,
            cap_bytes,
            None,
            init,
            visit,
        )
    }

    /// Read each identity directly from the packed result after the inventory
    /// child returns its slots. The parent remains live through both phases.
    /// The consumer owns validation of the source and its final projection.
    #[allow(clippy::too_many_arguments)]
    pub fn visit_score_inventory_under_authority<T: Send>(
        problem: &SearchProblem,
        inventory: &CoreExecutionResult,
        control: &ExecutionControl,
        retained_bytes: u128,
        worker_bytes: u128,
        authority: &WasmCpuTerminalResourceAuthority,
        init: impl Fn(usize) -> Result<T, &'static str> + Sync,
        visit: impl Fn(&mut T, usize, &ExactScoringExecutionGraph) -> Result<(), &'static str> + Sync,
    ) -> Result<u128, &'static str> {
        let retained_bytes = inventory
            .checked_resource_retained_bytes()
            .and_then(|b| b.checked_add(retained_bytes))
            .ok_or(OVERFLOW)?;
        Self::visit_score_rows(
            problem,
            inventory.normalized_identity_count(),
            |i| {
                let mut id = None;
                inventory.for_each_normalized_identity(i, 1, |v| id = Some(v))?;
                id.ok_or("score_inventory_missing_identity")
            },
            control,
            retained_bytes,
            worker_bytes,
            authority.memory_capacity_bytes(),
            Some(authority),
            init,
            visit,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn visit_score_rows<T: Send>(
        problem: &SearchProblem,
        count: usize,
        identity: impl Fn(usize) -> Result<StandardBoard64TilingIdentity, &'static str> + Sync,
        control: &ExecutionControl,
        retained_bytes: u128,
        worker_bytes: u128,
        cap_bytes: u128,
        parent: Option<&WasmCpuTerminalResourceAuthority>,
        init: impl Fn(usize) -> Result<T, &'static str> + Sync,
        visit: impl Fn(&mut T, usize, &ExactScoringExecutionGraph) -> Result<(), &'static str> + Sync,
    ) -> Result<u128, &'static str> {
        if control.is_cancelled() {
            return Err(CANCELLED);
        }
        if !problem.objective().score().requested()
            || problem.rule_profile().verified_kick_profile().is_some()
        {
            return Err("score_graph_stream_requires_builtin_score_problem");
        }
        ensure_connected_kick_profile(problem).map_err(|e| e.reason())?;
        let control = control
            .clone()
            .with_parallelism_if_unbound(problem.backend_policy().workers());
        let workers = control.parallelism();
        let admission = match parent {
            Some(authority) => admit_budget_bound_search_execution_under_terminal_authority(
                problem,
                retained_bytes,
                authority,
                workers,
            ),
            None => admit_budget_bound_search_execution(problem, workers),
        }
        .map_err(|e| WasmExactSearchError::resource_admission(e).reason())?;
        let bound = admission
            .memory_bound()
            .with_cap(cap_bytes.min(admission.memory_cap_bytes()))
            .map_err(|_| MEMORY)?;
        let base = problem
            .checked_compact_exact_pointee_retained_bytes()
            .and_then(|b| {
                b.checked_add(control.compute_budget().shared_allocation_retained_bytes())
            })
            .and_then(|b| b.checked_add(core::mem::size_of::<GeometryCatalog>() as u128))
            .and_then(|b| b.checked_add(retained_bytes))
            .ok_or(OVERFLOW)?;
        let preparation =
            GeometryCatalog::checked_compile_peak_upper_bound(problem).ok_or(OVERFLOW)?;
        bound.ensure(base, preparation).map_err(|_| MEMORY)?;
        let catalog = GeometryCatalog::compile(problem).map_err(|e| e.reason())?;
        let private = (core::mem::size_of::<Worker<T>>() as u128)
            .checked_add(worker_bytes)
            .and_then(|b| b.checked_add(2048))
            .and_then(|b| b.checked_mul(workers.min(count) as u128))
            .ok_or(OVERFLOW)?;
        let fixed = base
            .checked_add(catalog.retained_bytes() as u128)
            .and_then(|b| b.checked_add(private))
            .ok_or(OVERFLOW)?;
        let memory = SharedExecutionMemoryBudget::new(bound, fixed, workers).map_err(|_| MEMORY)?;
        let next_worker = AtomicUsize::new(0);
        try_for_each_chunk(
            &control,
            count,
            1,
            || {
                let id = next_worker.fetch_add(1, Ordering::Relaxed);
                if id >= workers {
                    return Err("score_graph_stream_worker_overflow");
                }
                Ok(Worker {
                    workspace: BuildUpWorkspace::default(),
                    owner: memory.owner(id),
                    state: init(id)?,
                })
            },
            |worker, range| {
                for ordinal in range {
                    let projection = exact_scoring_execution_graph_memory_projection(
                        problem,
                        &catalog,
                        identity(ordinal)?,
                    )
                    .map_err(|e| e.reason())?;
                    let projected = projection
                        .peak_additional_bytes
                        .checked_add(worker.workspace.retained_bytes() as u128)
                        .ok_or(OVERFLOW)?;
                    worker.owner.ensure(projected).map_err(|_| MEMORY)?;
                    let candidate = u64::try_from(ordinal)
                        .ok()
                        .and_then(|i| i.checked_add(1))
                        .ok_or(OVERFLOW)?;
                    let graph = projection
                        .rows
                        .execute(
                            problem,
                            &catalog,
                            candidate,
                            &mut worker.workspace,
                            BuildCompletion::ClearToEmpty,
                            &control,
                        )
                        .map_err(|e| e.reason())?
                        .ok_or("score_graph_stream_unbuildable_identity")?;
                    let nested = graph.checked_nested_retained_bytes().ok_or(OVERFLOW)?;
                    if nested > projection.retained_graph_nested_bytes {
                        return Err(OVERFLOW);
                    }
                    let retained = worker.workspace.retained_bytes() as u128;
                    let live = retained
                        .checked_add(nested)
                        .and_then(|b| {
                            b.checked_add(
                                    core::mem::size_of::<ExactScoringExecutionGraph>() as u128
                                )
                        })
                        .ok_or(OVERFLOW)?;
                    worker.owner.ensure(live).map_err(|_| MEMORY)?;
                    visit(&mut worker.state, ordinal, &graph)?;
                    drop(graph);
                    worker.owner.ensure(retained).map_err(|_| MEMORY)?;
                }
                Ok(())
            },
        )
        .map_err(|error| match error {
            ParallelWorkError::Worker(reason) => reason,
            ParallelWorkError::Cancelled => CANCELLED,
            ParallelWorkError::ThreadSpawnFailed => "score_graph_stream_worker_spawn_failed",
            ParallelWorkError::WorkerPanicked => "score_graph_stream_worker_panicked",
        })?;
        if control.is_cancelled() {
            return Err(CANCELLED);
        }
        Ok(memory
            .admitted_peak_bytes()
            .max(base.checked_add(preparation).ok_or(OVERFLOW)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clearra_core_domain::piece::piece_kind::PieceKind;
    use clearra_objectives::policy::objective_policy::ObjectivePolicy;
    use clearra_pc_graph::request::{
        PcExecutionPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow,
        RequestedSearchBackend,
    };
    use clearra_problem::ProblemCompiler;
    use clearra_supply::queue::fixed_sequence::FixedSequence;

    #[test]
    fn score_stream_preserves_graph_and_rejects_unadmitted_or_cancelled_work() {
        let query = PcScenarioQuery::new(
            PcScenarioBoard::standard_10(1, 0x3f0),
            PcQueueInput::fixed_sequence(FixedSequence::new(vec![PieceKind::I])),
            PieceWindow::new(1),
        )
        .with_allow_hold(false)
        .with_exact_pieces(Some(1))
        .with_retained_trace_limit(1)
        .with_objective(ObjectivePolicy::all().with_score_summary())
        .with_execution_policy(
            PcExecutionPolicy::mvp_default()
                .with_requested_backend(RequestedSearchBackend::Cpu)
                .with_workers(1)
                .with_max_memory_mib(Some(64)),
        );
        let problem = ProblemCompiler::compile_scenario_pc(&query).unwrap();
        let control = ExecutionControl::default().with_parallelism(1);
        let ordinary = WasmCpuSearchBackend::execute_with_control(&problem, &control).unwrap();
        let ids = ordinary.normalized_solution_identities();
        let expected = ordinary.exact_scoring_execution_batch().unwrap().graphs();
        assert_eq!((ids.len(), expected.len()), (1, 1));
        let visits = AtomicUsize::new(0);
        let run = |cap| {
            WasmCpuSearchBackend::visit_scoring_graphs(
                &problem,
                ids,
                &control,
                0,
                0,
                cap,
                |worker| Ok(worker),
                |worker, ordinal, graph| {
                    assert_eq!((*worker, ordinal), (0, 0));
                    assert_eq!(graph, &expected[ordinal]);
                    visits.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                },
            )
        };
        let cap = 64 * 1024 * 1024;
        let peak = run(cap).unwrap();
        assert!((1..=cap).contains(&peak));
        assert_eq!(run(peak - 1), Err(MEMORY));
        control.cancellation.handle().cancel();
        assert_eq!(run(cap), Err(CANCELLED));
        assert_eq!(visits.load(Ordering::Relaxed), 1);
    }
}
