//! Bounded non-publishing score-cell benchmark. Every selected graph is
//! evaluated against the entire native P7P4 supply. Selection is biased
//! toward the four fixed-sequence seeds and does not represent a full search.
use clearra_core_domain::execution_cancellation::ExecutionControl;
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
use clearra_replay::{ExactScoringExecutionBatch, ExactScoringExecutionGraph};
use clearra_rules::profile::builtin_rules;
use clearra_supply::queue::fixed_sequence::FixedSequence;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

const TOTAL: usize = 5040 * 840;
const TILE: usize = 65536;

fn compile(queue: PcQueueInput, workers: usize, score: bool) -> SearchProblem {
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
    if score {
        query = query.with_objective(ObjectivePolicy::all().with_score_summary());
    }
    ProblemCompiler::compile_scenario_pc(&query).unwrap()
}

fn main() {
    let workers: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    let control = ExecutionControl::default().with_parallelism(workers);
    let problem = compile(PcQueueInput::standard_7_bag(), workers, false);
    let universe = problem.piece_source().materialized_universe().unwrap();
    assert_eq!(universe.pattern_count(), TOTAL);
    assert_eq!(universe.sequence_len_at(0), 11);
    assert!(problem.supply().hold_enabled());
    assert!(!problem.supply().projects_unplaced_lookahead());
    assert!(!problem.supply().projects_standard_bag_lookahead());
    eprintln!(
        "cell_size={} bytes",
        std::mem::size_of::<clearra_postprocess::ExactScoredExecution>()
    );
    let mut meta = None;
    let mut graphs: Vec<ExactScoringExecutionGraph> = Vec::new();
    let mut digest = Sha256::new();
    for id in [
        211, 1_319_563, 2_431_602, 3_684_951, 859_943, 3_215_078, 414_367, 2_123_579,
    ] {
        let queue = universe.sequence_at(id).into_owned();
        let seed = compile(
            PcQueueInput::fixed_sequence(FixedSequence::new(queue.clone())),
            workers,
            true,
        );
        let result = WasmCpuSearchBackend::execute_with_control(&seed, &control).unwrap();
        let Some(source) = result.exact_scoring_execution_batch() else {
            continue;
        };
        assert!(source.complete() && source.hold_enabled());
        assert!(source.initial_hold().is_none());
        assert_eq!(source.initial_cursor(), 0);
        assert!(!source.projects_unplaced_lookahead() && !source.projects_standard_bag_lookahead());
        assert_eq!(source.patterns()[0], queue);
        meta = Some((
            source.layout(),
            source.initial_occupied(),
            source.kick_table_id(),
            source.rule_profile_id(),
        ));
        let row = source.graphs();
        let mut added = 0;
        for i in 0..row.len().min(8) {
            let g = &row[i * row.len() / 8];
            if graphs
                .iter()
                .any(|previous| previous.identity() == g.identity())
            {
                continue;
            }
            digest.update(format!("{:?}", g.identity()).as_bytes());
            graphs.push(ExactScoringExecutionGraph::new(
                graphs.len() as u64 + 1,
                g.identity(),
                g.root(),
                (0..g.node_count())
                    .map(|j| g.node(j as u32).unwrap())
                    .collect(),
                g.all_edges().to_vec(),
            ));
            added += 1;
            if graphs.len() == 32 {
                break;
            }
        }
        eprintln!("seed_rank={id} families={} added={added}", row.len());
        if graphs.len() == 32 {
            break;
        }
    }
    let n = graphs.len();
    assert!(n >= 4);
    let (layout, board, kick, rule) = meta.unwrap();
    let mut elapsed = Duration::ZERO;
    let mut totals = vec![0u64; n];
    let mut successes = vec![0u64; n];
    let mut covered = 0usize;
    let mut global_sum = 0u64;
    let mut highest = 0u64;
    let mut best_rank = None;
    let mut peak = 0u128;
    let mut first = true;
    for start in (0..TOTAL).step_by(TILE) {
        let end = (start + TILE).min(TOTAL);
        let patterns = (start..end)
            .map(|k| universe.sequence_at(k).into_owned())
            .collect();
        let batch = ExactScoringExecutionBatch::new(
            layout,
            board,
            patterns,
            0,
            None,
            true,
            false,
            false,
            kick,
            rule,
            graphs.clone(),
            true,
        );
        let begin = Instant::now();
        let (result, report) =
            ExactScoringExecutionMaterializer::materialize_score_cells_with_memory_limit(
                &batch,
                ScoreObjectivePolicy::summary(),
                &control,
                0,
                1024 * 1024 * 1024,
            )
            .unwrap();
        elapsed += begin.elapsed();
        assert!(result.complete());
        peak = peak.max(report.projection.required_peak_bytes);
        if first {
            eprintln!(
                "graphs={n} nodes={:?} tile={TILE} workers={workers}",
                graphs.iter().map(|g| g.node_count()).collect::<Vec<_>>()
            );
            first = false;
        }
        let mut best = vec![None::<u64>; end - start];
        let mut previous = None;
        for cell in result.scored_executions() {
            let ordinal = cell.source_ordinal();
            assert!(previous.is_none_or(|p| p < ordinal));
            previous = Some(ordinal);
            let index = ordinal / (end - start);
            assert_eq!(graphs[index].identity(), cell.candidate_identity());
            assert_eq!(ordinal % (end - start), cell.pattern_id());
            successes[index] += 1;
            totals[index] += cell.score();
            let v = &mut best[cell.pattern_id()];
            *v = Some(v.unwrap_or_default().max(cell.score()));
            digest.update((index as u64).to_le_bytes());
            digest.update(((start + cell.pattern_id()) as u64).to_le_bytes());
            digest.update(cell.score().to_le_bytes());
            digest.update(cell.attack().to_le_bytes());
            digest.update(cell.trace_identity().as_bytes());
        }
        for (offset, value) in best.into_iter().enumerate() {
            if let Some(score) = value {
                covered += 1;
                global_sum += score;
                if best_rank.is_none() || score > highest {
                    highest = score;
                    best_rank = Some(start + offset);
                }
            }
        }
    }
    assert!(successes.iter().all(|&s| s > 0));
    eprintln!(
        "score_ms={:.3} projected_tile_bytes={peak}",
        elapsed.as_secs_f64() * 1000.0
    );
    let best_queue: String = universe
        .sequence_at(best_rank.unwrap())
        .iter()
        .map(|piece| piece.as_ascii() as char)
        .collect();
    println!(
        "graphs={n} queues={TOTAL} pairs={} successes={} covered={covered} sum={global_sum} max={highest} best_queue={best_queue} average={:.9} digest={:x}",
        n * TOTAL,
        successes.iter().sum::<u64>(),
        global_sum as f64 / TOTAL as f64,
        digest.finalize()
    );
    println!("field_scores={totals:?} field_successes={successes:?}");
}
