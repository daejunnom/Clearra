//! Independent score maximum for each of the 840 exact queues in TIJLSZOP4.
//! The fixed arms have separate searches. Cross-queue cover is out of scope.
use clearra_core_domain::execution_cancellation::ExecutionControl;
use clearra_core_domain::piece::piece_kind::PieceKind::{I, J, L, O, S, T, Z};
use clearra_core_executor::WasmCpuSearchBackend;
use clearra_objectives::policy::{
    objective_policy::ObjectivePolicy, score_objective_policy::ScoreObjectivePolicy,
};
use clearra_pc_graph::request::{
    PcExecutionPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow,
    RequestedSearchBackend, SupplyWindowSize,
};
use clearra_postprocess::ExactScoringExecutionMaterializer;
use clearra_problem::{ProblemCompiler, SearchProblem};
use clearra_rules::profile::builtin_rules;
use clearra_supply::queue::fixed_sequence::FixedSequence;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

fn compile(queue: PcQueueInput, workers: usize) -> SearchProblem {
    let execution = PcExecutionPolicy::mvp_default()
        .with_requested_backend(RequestedSearchBackend::Cpu)
        .with_allow_backend_fallback(false)
        .with_workers(workers)
        .with_worker_hardware_limit(workers)
        .with_use_all_logical_processors(true)
        .with_cpu_warmup(false)
        .with_exact_legal_board_enabled(false)
        .with_conditioned_reachability_enabled(false)
        .with_tablebase_requested(false);
    let mut query = PcScenarioQuery::new(
        PcScenarioBoard::standard_10(4, 0),
        queue,
        PieceWindow::new(10),
    )
    .with_exact_pieces(Some(10))
    .with_supply_window_size(SupplyWindowSize::new(11))
    .with_min_remaining_queue(0)
    .with_allow_hold(true)
    .with_rule(builtin_rules::srs_plus())
    .with_retained_trace_limit(1)
    .with_execution_policy(execution);
    query = query.with_objective(ObjectivePolicy::all().with_score_summary());
    ProblemCompiler::compile_scenario_pc(&query).unwrap()
}

fn main() {
    let workers: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    let control = ExecutionControl::default().with_parallelism(workers);
    let start = Instant::now();
    let mut elapsed = Duration::ZERO;
    let mut histogram = std::collections::BTreeMap::new();
    let mut fields = std::collections::BTreeSet::new();
    let mut queues = std::collections::BTreeSet::new();
    let mut candidates = 0;
    let mut covered = 0;
    let mut sum = 0u64;
    let mut high = 0u64;
    let mut best_queue = String::new();
    let mut digest = Sha256::new();
    let bag = [T, I, J, L, S, Z, O];
    let mut suffixes = Vec::new();
    for a in bag {
        for b in bag {
            for c in bag {
                for d in bag {
                    if a != b && a != c && a != d && b != c && b != d && c != d {
                        suffixes.push([a, b, c, d]);
                    }
                }
            }
        }
    }
    assert_eq!(suffixes.len(), 840);
    for suffix in suffixes {
        let mut queue = bag.to_vec();
        queue.extend(suffix);
        let name: String = queue.iter().map(|piece| piece.as_ascii() as char).collect();
        assert!(queues.insert(name.clone()));
        let seed = compile(
            PcQueueInput::fixed_sequence(FixedSequence::new(queue.clone())),
            workers,
        );
        let result = WasmCpuSearchBackend::execute_with_control(&seed, &control).unwrap();
        assert_eq!(result.bool_field("objective_search_complete"), Some(true));
        assert_eq!(result.bool_field("resource_truncated"), Some(false));
        let batch = result.exact_scoring_execution_batch().unwrap();
        assert!(batch.complete() && batch.hold_enabled());
        assert!(batch.initial_hold().is_none());
        assert_eq!(batch.initial_cursor(), 0);
        assert!(!batch.projects_unplaced_lookahead() && !batch.projects_standard_bag_lookahead());
        assert_eq!(batch.patterns(), &[queue]);
        let begin = Instant::now();
        let (materialized, _) =
            ExactScoringExecutionMaterializer::materialize_score_cells_with_memory_limit(
                batch,
                ScoreObjectivePolicy::summary(),
                &control,
                0,
                1024 * 1024 * 1024,
            )
            .unwrap();
        elapsed += begin.elapsed();
        assert!(materialized.complete());
        let cells = materialized.scored_executions();
        let best = cells.iter().map(|c| c.score()).max();
        assert_eq!(
            result.usize_field("covered_pattern_count"),
            Some(usize::from(best.is_some()))
        );
        for cell in cells {
            assert_eq!(cell.pattern_id(), 0);
            fields.insert(cell.candidate_identity());
        }
        candidates += cells.len();
        covered += usize::from(best.is_some());
        let score = best.unwrap_or_default();
        sum += score;
        *histogram.entry(score).or_insert(0usize) += 1;
        if score > high {
            best_queue = name.clone();
            high = score;
        }
        digest.update(name.as_bytes());
        digest.update([u8::from(best.is_some())]);
        digest.update(score.to_le_bytes());
        if queues.len() == 1 || queues.len() % 84 == 0 {
            eprintln!(
                "prefix_done={} covered={covered} sum={sum} cells={candidates} wall_s={:.3}",
                queues.len(),
                start.elapsed().as_secs_f64()
            );
        }
    }
    assert_eq!(queues.len(), 840);
    println!(
        "TIJLSZOP4 queues=840 covered={covered} fields={} cells={candidates} sum={sum} average={:.9} high={high} queue={best_queue} score_ms={:.3} digest={:x}",
        fields.len(),
        sum as f64 / 840.0,
        elapsed.as_secs_f64() * 1000.0,
        digest.finalize()
    );
    println!("histogram={histogram:?}");
}
