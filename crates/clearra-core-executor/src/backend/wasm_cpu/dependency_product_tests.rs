//! Small differential boundaries for the Boolean dependency consumers. The
//! endpoint checks retain the concrete BuildUp verifier as an independent
//! movement reference and check that CountAll and explicit memory admission
//! retain their existing concrete producer contracts.

use std::sync::{Mutex, MutexGuard};

use clearra_core_domain::{execution_cancellation::ExecutionControl, piece::piece_kind::PieceKind};
use clearra_coverage::pattern::pattern_bitset::PatternBitSet;
use clearra_pc_graph::request::{
    PcCountPolicy, PcExecutionPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery,
    PcSolutionProbabilityPolicy, PieceWindow, RequestedSearchBackend, SupplyWindowSize,
};
use clearra_problem::{ProblemCompiler, SearchOutputPolicy, SearchProblem};
use clearra_rules::profile::builtin_rules::srs_plus;
use clearra_supply::queue::{
    fixed_sequence::FixedSequence, queue_pattern_expression::QueuePatternExpression,
};

use super::{buildup::with_product_verifier_counts, with_pc_placement_dependency_reference};
use crate::{CoreExecutionResult, WasmCpuSearchBackend};

const O_CAVITY: u64 = 0xf3fcf;

// These endpoint checks acquire the process-wide terminal resource lease.
// Keep their unbounded requests from contending with one another while the
// reference/product TLS and the real product admission rules stay intact.
static PRODUCT_TEST_LOCK: Mutex<()> = Mutex::new(());

fn product_test_guard() -> MutexGuard<'static, ()> {
    PRODUCT_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn one_lock_problem(
    board: PcScenarioBoard,
    source: PcQueueInput,
    draws: usize,
    hold_enabled: bool,
    held: Option<PieceKind>,
    count: PcCountPolicy,
    max_memory_mib: Option<u64>,
) -> SearchProblem {
    ProblemCompiler::compile_scenario_pc(
        &PcScenarioQuery::new(board, source, PieceWindow::new(1))
            .with_rule(srs_plus())
            .with_allow_hold(hold_enabled)
            .with_hold_piece(held)
            .with_exact_pieces(Some(1))
            .with_supply_window_size(SupplyWindowSize::new(draws))
            .with_count_policy(count)
            .with_solution_probability_policy(PcSolutionProbabilityPolicy::Include)
            .with_retained_trace_limit(1)
            .with_execution_policy(
                PcExecutionPolicy::mvp_default()
                    .with_requested_backend(RequestedSearchBackend::Cpu)
                    .with_allow_backend_fallback(false)
                    .with_workers(1)
                    .with_max_memory_mib(max_memory_mib)
                    .with_tablebase_requested(false)
                    .with_precompute_build_dependencies(false),
            ),
    )
    .expect("bounded one-lock source")
    .with_output_policy(SearchOutputPolicy::Summary)
}

fn assert_consumer_parity(reference: &CoreExecutionResult, dependency: &CoreExecutionResult) {
    assert!(reference.solution_found());
    assert!(!reference.solution_coverages().is_empty());
    assert_eq!(
        dependency.normalized_solution_identities(),
        reference.normalized_solution_identities()
    );
    assert_eq!(
        dependency.coverage_pattern_words(),
        reference.coverage_pattern_words()
    );
    assert_eq!(
        dependency.solution_coverages(),
        reference.solution_coverages()
    );
    assert_eq!(
        dependency.normalized_solution_coverages(),
        reference.normalized_solution_coverages()
    );
    assert_eq!(
        dependency.solution_probabilities(),
        reference.solution_probabilities()
    );
    assert_eq!(dependency.path_steps(), reference.path_steps());
    for field in [
        "unique_solution_count",
        "normalized_solution_set_hash",
        "coverage_pattern_count",
        "covered_pattern_count",
        "coverage_probability",
        "count_complete",
        "probability_complete",
        "resource_truncated",
    ] {
        assert_eq!(dependency.field(field), reference.field(field), "{field}");
    }
    for result in [reference, dependency] {
        assert_eq!(result.bool_field("count_complete"), Some(true));
        assert_eq!(result.bool_field("probability_complete"), Some(true));
        assert_eq!(result.bool_field("resource_truncated"), Some(false));
        assert_eq!(result.path_steps().len(), 1);
        assert_eq!(result.path_steps()[0].piece(), PieceKind::O);
    }
    assert!(reference.usize_field("total_build_order_nodes").unwrap() > 0);
    assert_eq!(dependency.usize_field("total_build_order_nodes"), Some(0));
    assert_eq!(dependency.usize_field("total_reachability_states"), Some(0));
}

#[test]
fn dependency_fixed_and_materialized_pc_preserve_hold_coverage_and_replay() {
    let _guard = product_test_guard();
    use PieceKind::{I, O};

    let fixed = |pieces| PcQueueInput::fixed_sequence(FixedSequence::new(pieces));
    for (source, draws, hold_enabled, held) in [
        (fixed(vec![O]), 1, false, None),
        (fixed(vec![I, O]), 2, true, None),
        (fixed(vec![I]), 1, true, Some(O)),
        (
            PcQueueInput::pattern_expression(QueuePatternExpression::parse("[IOT]", 7).unwrap()),
            1,
            false,
            None,
        ),
    ] {
        let problem = one_lock_problem(
            PcScenarioBoard::standard_10(2, O_CAVITY),
            source,
            draws,
            hold_enabled,
            held,
            PcCountPolicy::CountUnique,
            None,
        );
        let execute = || {
            with_product_verifier_counts(|| {
                WasmCpuSearchBackend::execute_with_control(&problem, &ExecutionControl::default())
                    .expect("complete one-O PC")
            })
        };
        let (reference, (reference_graph, reference_dependency)) =
            with_pc_placement_dependency_reference(execute);
        let (dependency, (dependency_graph, dependency_proof)) = execute();
        assert!(reference_graph > 0);
        assert_eq!(reference_dependency, 0);
        assert_eq!(dependency_graph, 0);
        assert!(dependency_proof > 0);
        assert_consumer_parity(&reference, &dependency);
        assert_eq!(dependency.path_steps()[0].cleared_lines(), 2);

        // Compute the expected original IDs from the request's immutable
        // universe, independently of either candidate's local pattern index.
        let universe = problem.piece_source().materialized_universe().unwrap();
        let expected = PatternBitSet::from_pattern_indices(
            universe.pattern_count(),
            (0..universe.pattern_count())
                .filter(|&ordinal| {
                    let queue = universe.sequence_at(ordinal);
                    queue.first() == Some(&O)
                        || (hold_enabled
                            && (held == Some(O) || (held.is_none() && queue.get(1) == Some(&O))))
                })
                .map(|ordinal| ordinal as u32)
                .collect(),
        )
        .unwrap();
        assert_eq!(
            dependency.coverage_pattern_words(),
            expected.to_owned_words()
        );
        let ordinal = dependency.usize_field("representative_pattern_id").unwrap();
        assert_ne!(
            dependency.coverage_pattern_words()[ordinal / 64] & (1 << (ordinal % 64)),
            0
        );
    }
}

#[test]
fn dependency_boolean_scope_keeps_count_all_and_explicit_budget_on_concrete_producer() {
    let _guard = product_test_guard();
    for (count, max_memory_mib) in [
        (PcCountPolicy::CountAll, None),
        (PcCountPolicy::CountUnique, Some(256)),
    ] {
        let problem = one_lock_problem(
            PcScenarioBoard::standard_10(2, O_CAVITY),
            PcQueueInput::fixed_sequence(FixedSequence::new(vec![PieceKind::O])),
            1,
            false,
            None,
            count,
            max_memory_mib,
        );
        let (result, (graph_calls, dependency_calls)) = with_product_verifier_counts(|| {
            WasmCpuSearchBackend::execute_with_control(&problem, &ExecutionControl::default())
                .unwrap()
        });
        assert!(graph_calls > 0);
        assert_eq!(dependency_calls, 0);
        assert!(result.usize_field("total_build_order_nodes").unwrap() > 0);
        assert!(result.solution_found());
        assert_eq!(result.coverage_pattern_words(), [1]);
        assert_eq!(result.bool_field("count_complete"), Some(true));
        if count == PcCountPolicy::CountAll {
            assert!(result.usize_field("build_variant_count").unwrap() > 0);
        }
        assert_eq!(result.path_steps().len(), 1);
        assert_eq!(result.path_steps()[0].piece(), PieceKind::O);
    }
}

#[test]
fn dependency_product_selects_trace_and_summary_for_every_builtin_without_legacy_flag() {
    let _guard = product_test_guard();
    use clearra_rules::profile::builtin_rules;

    for rule in [
        builtin_rules::srs(),
        builtin_rules::srs_plus(),
        builtin_rules::srs_x(),
        builtin_rules::jstris_180(),
        builtin_rules::no_kick(),
    ] {
        for output in [SearchOutputPolicy::Trace, SearchOutputPolicy::Summary] {
            let problem = ProblemCompiler::compile_scenario_pc(
                &PcScenarioQuery::new(
                    PcScenarioBoard::standard_10(2, O_CAVITY),
                    PcQueueInput::fixed_sequence(FixedSequence::new(vec![PieceKind::O])),
                    PieceWindow::new(1),
                )
                .with_rule(rule.clone())
                .with_allow_hold(false)
                .with_exact_pieces(Some(1))
                .with_supply_window_size(SupplyWindowSize::new(1))
                .with_count_policy(PcCountPolicy::CountUnique)
                .with_solution_probability_policy(PcSolutionProbabilityPolicy::Include)
                .with_retained_trace_limit(1)
                .with_execution_policy(
                    PcExecutionPolicy::mvp_default()
                        .with_requested_backend(RequestedSearchBackend::Cpu)
                        .with_allow_backend_fallback(false)
                        .with_workers(1)
                        .with_tablebase_requested(false)
                        .with_precompute_build_dependencies(false),
                ),
            )
            .unwrap()
            .with_output_policy(output);
            assert!(problem.pc_placement_dependency_eligible());
            assert!(!problem.pc_placement_dependency_requested());
            let execute = || {
                with_product_verifier_counts(|| {
                    WasmCpuSearchBackend::execute_with_control(
                        &problem,
                        &ExecutionControl::default(),
                    )
                    .unwrap()
                })
            };
            let (reference, (reference_graph, reference_dependency)) =
                with_pc_placement_dependency_reference(execute);
            let (product, (product_graph, product_dependency)) = execute();
            assert!(reference_graph > 0);
            assert_eq!(reference_dependency, 0);
            assert_eq!(product_graph, 0);
            assert!(product_dependency > 0);
            assert_consumer_parity(&reference, &product);
            assert_eq!(
                product.bool_field("pc_placement_dependency_selected"),
                Some(true),
            );
            assert_eq!(
                reference.bool_field("pc_placement_dependency_selected"),
                Some(false),
            );
        }
    }
}

fn compare_complete_language(run: impl Fn() -> CoreExecutionResult) {
    let (reference, (concrete, bypass)) =
        with_pc_placement_dependency_reference(|| with_product_verifier_counts(&run));
    let (product, (graph, language)) = with_product_verifier_counts(run);
    assert!(concrete > 0 && bypass == 0);
    assert!(graph == 0 && language > 0);
    assert_eq!(product.usize_field("total_build_order_nodes"), Some(0));
    assert_product_result_parity(&reference, &product);
}

fn assert_product_result_parity(reference: &CoreExecutionResult, product: &CoreExecutionResult) {
    assert_eq!(product.solution_found(), reference.solution_found());
    assert_eq!(product.path_steps(), reference.path_steps());
    assert_eq!(
        product.coverage_pattern_words(),
        reference.coverage_pattern_words()
    );
    assert_eq!(product.solution_coverages(), reference.solution_coverages());
    assert_eq!(
        product.normalized_solution_coverages(),
        reference.normalized_solution_coverages()
    );
    assert_eq!(
        product.solution_probabilities(),
        reference.solution_probabilities()
    );
    assert_eq!(
        product.normalized_solution_identities(),
        reference.normalized_solution_identities()
    );
    for name in [
        "normalized_solution_set_hash",
        "unique_solution_count",
        "build_variant_count",
        "build_variant_count_exact",
        "count_complete",
        "coverage_pattern_count",
        "covered_pattern_count",
        "coverage_probability",
        "probability_complete",
        "queue_knowledge",
        "resource_truncated",
        "observation_policy_states",
        "observation_policy_action_checks",
        "build_final_board_mask",
        "representative_pattern_id",
    ] {
        assert_eq!(product.field(name), reference.field(name), "{name}");
    }
}

fn compare_fixed_trace(
    base: u64,
    pieces: Vec<PieceKind>,
    depth: usize,
    hold: bool,
    held: Option<PieceKind>,
    count: PcCountPolicy,
) -> CoreExecutionResult {
    let draws = pieces.len();
    let problem = ProblemCompiler::compile_scenario_pc(
        &PcScenarioQuery::new(
            PcScenarioBoard::standard_10(2, base),
            PcQueueInput::fixed_sequence(FixedSequence::new(pieces)),
            PieceWindow::new(depth),
        )
        .with_rule(srs_plus())
        .with_allow_hold(hold)
        .with_hold_piece(held)
        .with_exact_pieces(Some(depth))
        .with_supply_window_size(SupplyWindowSize::new(draws))
        .with_count_policy(count)
        .with_solution_probability_policy(if count == PcCountPolicy::CountAll {
            PcSolutionProbabilityPolicy::Include
        } else {
            PcSolutionProbabilityPolicy::Omit
        })
        .with_retained_trace_limit(1)
        .with_execution_policy(
            PcExecutionPolicy::mvp_default()
                .with_requested_backend(RequestedSearchBackend::Cpu)
                .with_allow_backend_fallback(false)
                .with_workers(1)
                .with_tablebase_requested(false)
                .with_precompute_build_dependencies(false),
        ),
    )
    .unwrap()
    .with_output_policy(SearchOutputPolicy::Trace);
    assert_eq!(problem.count_policy(), count);
    let execute = || {
        WasmCpuSearchBackend::execute_with_control(&problem, &ExecutionControl::default()).unwrap()
    };
    let reference = with_pc_placement_dependency_reference(execute);
    let product = execute();
    assert_product_result_parity(&reference, &product);
    assert!(product.solution_found());
    assert_eq!(product.path_steps().len(), depth);
    assert_eq!(product.coverage_pattern_words(), [1]);
    assert_eq!(product.usize_field("representative_pattern_id"), Some(0));
    assert_eq!(product.bool_field("count_complete"), Some(true));
    assert_eq!(product.bool_field("probability_complete"), Some(true));
    assert_eq!(product.bool_field("resource_truncated"), Some(false));
    product
}

#[test]
fn count_all_weights_rotations_across_clears_and_identical_hold_branches() {
    let _guard = product_test_guard();
    use PieceKind::I;
    // Both I pieces clear one row. Each has multiple legal final rotations.
    // With a held I the current/swap histories merge after *each* lock.
    let variants = |hold: bool| {
        let result = compare_fixed_trace(
            0xfc3f0,
            vec![I, I],
            2,
            hold,
            hold.then_some(I),
            PcCountPolicy::CountAll,
        );
        assert_eq!(result.bool_field("build_variant_count_exact"), Some(true));
        assert!(result
            .path_steps()
            .iter()
            .all(|step| step.piece() == I && step.cleared_lines() == 1));
        result.usize_field("build_variant_count").unwrap()
    };
    let direct = variants(false);
    assert!(direct > 1);
    assert_eq!(variants(true), direct * 2 * 2);
}

#[test]
fn fixed_unique_preserves_single_pattern_coverage_and_first_witness_with_and_without_hold() {
    let _guard = product_test_guard();
    use PieceKind::{I, O};
    for hold in [false, true] {
        let result = compare_fixed_trace(
            0,
            vec![I, I, O, O, O],
            5,
            hold,
            None,
            PcCountPolicy::CountUnique,
        );
        let solutions = result
            .usize_field("normalized_unique_solution_count")
            .unwrap();
        assert!(solutions > 1);
        for key in ["coverage_row_count", "pattern_verified_execution_count"] {
            assert_eq!(result.usize_field(key), Some(solutions), "{key}");
        }
    }
    // Only storing I and playing the next O can fill this cavity.
    let stored = compare_fixed_trace(
        O_CAVITY,
        vec![I, O],
        1,
        true,
        None,
        PcCountPolicy::CountUnique,
    );
    assert_eq!(stored.path_steps()[0].piece(), O);
}

#[test]
fn complete_language_preserves_build_targets_hold_and_cleared_gaps() {
    use super::build_probability::{BuildProbabilityAdvance, WasmBuildProbabilitySession};
    use clearra_problem::{
        BuildProbabilityAggregation, BuildProbabilityField, BuildProbabilityFinesseRequest,
    };
    use clearra_rules::profile::builtin_rules;
    let _guard = product_test_guard();
    for rule in [
        builtin_rules::srs(),
        builtin_rules::srs_plus(),
        builtin_rules::srs_x(),
        builtin_rules::jstris_180(),
        builtin_rules::no_kick(),
    ] {
        for (base, target, source, depth) in [
            // Partial field, one completed row, and an O split by a prior I clear.
            (0, 0xc03 | 0xc030, "OO;II;IO", 2),
            (0x803f0, 15, "I;O", 1),
            ((0x3f0 << 10) | 4, (15 << 10) | 3 | (3 << 20), "IO;OI;OO", 2),
            (0, 0xfffff, "IIOOO;OOOII;OOOOO;TTTTT", 5),
        ] {
            for hold in [false, true] {
                let problem = ProblemCompiler::compile_scenario_pc(
                    &PcScenarioQuery::new(
                        PcScenarioBoard::standard_10(4, base),
                        PcQueueInput::pattern_expression(
                            QueuePatternExpression::parse(source, 0).unwrap(),
                        ),
                        PieceWindow::new(depth),
                    )
                    .with_rule(rule)
                    .with_exact_pieces(Some(depth))
                    .with_allow_hold(hold)
                    .with_count_policy(PcCountPolicy::CountUnique)
                    .with_solution_probability_policy(PcSolutionProbabilityPolicy::Include)
                    .with_execution_policy(PcExecutionPolicy::mvp_default().with_workers(1)),
                )
                .unwrap();
                let field = BuildProbabilityField::from_words_preserving_height(
                    4,
                    [base, 0, 0, 0],
                    [target, 0, 0, 0],
                )
                .unwrap();
                compare_complete_language(|| {
                    let mut session = WasmBuildProbabilitySession::new(
                        &problem,
                        field,
                        BuildProbabilityAggregation::Buildability,
                        BuildProbabilityFinesseRequest::Off,
                    )
                    .unwrap();
                    loop {
                        match session.advance(1024, &ExecutionControl::default()).unwrap() {
                            BuildProbabilityAdvance::Pending => {}
                            BuildProbabilityAdvance::Completed(result) => break result,
                            BuildProbabilityAdvance::Cancelled => panic!("unexpected cancellation"),
                        }
                    }
                });
            }
        }
    }
}

#[test]
fn complete_language_pins_visible_seven_roots_and_preserves_minimum_rows() {
    use clearra_objectives::policy::objective_policy::ObjectivePolicy;
    use clearra_supply::QueueObservationPolicy;
    let _guard = product_test_guard();
    for observed in [false, true] {
        let query = PcScenarioQuery::new(
            PcScenarioBoard::standard_10(2, 0),
            PcQueueInput::pattern_expression(
                QueuePatternExpression::parse("IIOOO;OOOII;OOOOO;TTTTT", 0).unwrap(),
            ),
            PieceWindow::new(5),
        )
        .with_allow_hold(true)
        .with_exact_pieces(Some(5))
        .with_count_policy(PcCountPolicy::CountUnique)
        .with_objective(ObjectivePolicy::unique())
        .with_execution_policy(PcExecutionPolicy::mvp_default().with_workers(1));
        let problem = if observed {
            ProblemCompiler::compile_scenario_percent(
                &query.with_queue_observation_policy(QueueObservationPolicy::VisibleSeven),
            )
            .unwrap()
            .with_pc_chance_probability_v2_evidence()
        } else {
            ProblemCompiler::compile_scenario_pc(&query)
                .unwrap()
                .with_pc_minimum_cover_v2_evidence()
        };
        compare_complete_language(|| {
            let result =
                WasmCpuSearchBackend::execute_with_control(&problem, &ExecutionControl::default())
                    .unwrap();
            assert!(result.usize_field("covered_pattern_count").unwrap() > 0);
            result
        });
    }
}
