//! The supply consumer receives an exact language here; this test does not
//! enumerate or solve a geometry family. It checks the full-to-scalar boundary.

use super::*;
use clearra_objectives::policy::objective_policy::ObjectivePolicy;
use clearra_pc_graph::request::{
    PcExecutionPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery, PcSolutionProbabilityPolicy,
    PieceWindow, RequestedSearchBackend, SupplyWindowSize,
};
use clearra_problem::{ProblemCompiler, SearchOutputPolicy};
use clearra_supply::pattern_universe::PieceMultisetKey;

pub(super) fn problem(probabilities: PcSolutionProbabilityPolicy) -> SearchProblem {
    ProblemCompiler::compile_scenario_pc(
        &PcScenarioQuery::new(
            PcScenarioBoard::standard_10(4, 63 | (63 << 10)),
            PcQueueInput::standard_7_bag(),
            PieceWindow::new(7),
        )
        .with_allow_hold(true)
        .with_exact_pieces(Some(7))
        .with_supply_window_size(SupplyWindowSize::new(7))
        .with_count_policy(PcCountPolicy::CountUnique)
        .with_objective(ObjectivePolicy::unique())
        .with_solution_probability_policy(probabilities)
        .with_execution_policy(
            PcExecutionPolicy::mvp_default()
                .with_requested_backend(RequestedSearchBackend::Cpu)
                .with_workers(1),
        ),
    )
    .unwrap()
    .with_output_policy(SearchOutputPolicy::Summary)
}

pub(super) fn all_one_bag_words() -> BuildOrderGraph {
    all_orders(PieceKind::STANDARD_TETROMINOES)
}

fn all_orders(pieces: [PieceKind; 7]) -> BuildOrderGraph {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for subset in 0_usize..128 {
        let first = edges.len();
        for (operation, piece) in pieces.into_iter().enumerate() {
            if subset & (1 << operation) == 0 {
                edges.push(BuildOrderGraph::edge(
                    (subset | (1 << operation)) as u32,
                    operation as u8,
                    piece,
                    RotationState::Zero,
                    0,
                    0,
                    0,
                ));
            }
        }
        nodes.push(BuildOrderNodeSpec {
            edge_start: first as u32,
            edge_count: (edges.len() - first) as u32,
            depth: subset.count_ones() as u8,
            accepting: subset == 127,
        });
    }
    BuildOrderGraph::from_topological_parts(nodes, edges, 0, 0, true).unwrap()
}

#[cfg(feature = "parallel")]
#[test]
fn shared_canonical_bag_splits_cache_allowance_and_keeps_the_exact_union() {
    let problem = problem(PcSolutionProbabilityPolicy::Omit);
    let control = ExecutionControl::default().with_parallelism(4);
    let request = Arc::new(SharedStandardBagRequest::default());
    let graph = all_one_bag_words();
    for shared in [false, true] {
        let mut worker = BuildUpWorkspace::default();
        if shared {
            worker
                .set_shared_standard_bag_request(Arc::clone(&request))
                .unwrap();
        }
        let language = worker.piece_order_languages.canonicalize(&graph).unwrap();
        let answer = worker
            .cover_standard_bag_language(&problem, language, None, &control)
            .unwrap()
            .unwrap();
        assert_eq!(worker.shared_symbolic_workers, if shared { 4 } else { 1 });
        // Force the safe-boundary eviction with a small one-bag fixture.
        worker.shared_symbolic_workers = SYMBOLIC_CACHE_LIVE_LIMIT;
        worker.merge_standard_bag_coverage(answer.root).unwrap();
        assert_eq!(worker.piece_order_languages.node_count(), 0);
        assert_eq!(
            worker.materialize_standard_bag_coverage().unwrap().unwrap(),
            PatternBitSet::all(5_040)
        );
    }
}

#[test]
fn product_membership_requires_full_original_coverage_and_no_retained_rows() {
    let problem = problem(PcSolutionProbabilityPolicy::Omit);
    assert!(problem.pc_placement_dependency_eligible());
    let universe = problem.piece_source().materialized_universe().unwrap();
    assert_eq!(universe.pattern_count(), 5_040);
    assert!(StandardBagCoverage::supports(
        universe,
        problem.initial_hold()
    ));
    let target = TargetGroup {
        key: PieceMultisetKey::from_pieces(PieceKind::STANDARD_TETROMINOES),
        pattern_index_id: 0,
        membership_owner: 0,
        possible_patterns: Arc::new(PatternBitSet::all(5_040)),
        pattern_index: None,
    };
    // Force recycling at the next safe boundary without a large fixture.
    // An impossible supply has no root to merge. A successful supply must
    // keep its root alive until the merge consumes it.
    // Bind the one-bag owner before forcing the test limit. Normal lazy
    // initialization uses one share for an isolated canonical bag owner.
    let mut tiny = BuildUpWorkspace {
        standard_bag_coverage: StandardBagCoverage::for_universe(
            universe,
            problem.initial_hold(),
            problem.supply().hold_enabled(),
            problem.supply().projects_unplaced_lookahead(),
        )
        .unwrap(),
        standard_bag_coverage_initialized: true,
        shared_symbolic_workers: SYMBOLIC_CACHE_LIVE_LIMIT,
        ..Default::default()
    };
    for pieces in [[PieceKind::I; 7], PieceKind::STANDARD_TETROMINOES] {
        let root = tiny
            .piece_order_languages
            .canonicalize(&all_orders(pieces))
            .unwrap();
        let group = TargetGroup {
            key: PieceMultisetKey::from_pieces(pieces),
            ..target.clone()
        };
        let answer = tiny
            .cover_piece_language(
                &problem,
                &group,
                root,
                CandidateWitnessMode::Disabled,
                false,
                &mut CoverageProductEvaluator::default(),
                &ExecutionControl::default(),
            )
            .unwrap();
        assert_eq!(answer.buildable, pieces == PieceKind::STANDARD_TETROMINOES);
        if let Some(root) = answer.symbolic_coverage_root {
            assert!(tiny.piece_order_languages.node_count() > 0);
            tiny.merge_standard_bag_coverage(root).unwrap();
        }
        assert_eq!(tiny.piece_order_languages.node_count(), 0);
    }
    assert!(tiny.standard_bag_coverage_complete());

    let forbidden = || panic!("ineligible membership must not scan global coverage");
    let mut workspace = BuildUpWorkspace::default();
    assert_eq!(
        CandidateWitnessMode::for_candidate(&problem, &target, forbidden, false, false),
        CandidateWitnessMode::Disabled,
    );
    let root = workspace
        .piece_order_languages
        .canonicalize(&all_one_bag_words())
        .unwrap();
    let control = ExecutionControl::default();
    let mut evaluator = CoverageProductEvaluator::default();
    let full = workspace
        .cover_piece_language(
            &problem,
            &target,
            root,
            CandidateWitnessMode::Disabled,
            false,
            &mut evaluator,
            &control,
        )
        .unwrap();
    assert_eq!(full.symbolic_covered_pattern_count, 5_040);
    workspace
        .standard_bag_coverage
        .as_mut()
        .unwrap()
        .set_boolean_membership_enabled_for_test(true);
    assert!(!workspace.can_use_first_pattern_witness());
    workspace
        .merge_standard_bag_coverage(full.symbolic_coverage_root.unwrap())
        .unwrap();
    assert!(workspace.can_use_first_pattern_witness());
    let original_words = workspace
        .materialize_standard_bag_coverage()
        .unwrap()
        .unwrap()
        .to_owned_words();

    // Capture rows and explicit per-solution probabilities still need their
    // exact full coverage. Typed probability evidence is an independent owner.
    assert_eq!(
        CandidateWitnessMode::for_candidate(&problem, &target, forbidden, true, true),
        CandidateWitnessMode::Disabled,
    );
    let included = self::problem(PcSolutionProbabilityPolicy::Include);
    assert_eq!(
        CandidateWitnessMode::for_candidate(&included, &target, forbidden, false, true),
        CandidateWitnessMode::Disabled,
    );
    let probability = problem
        .clone()
        .with_pc_chance_probability_v2_evidence()
        .with_output_policy(SearchOutputPolicy::CoverageSummary);
    assert!(probability.pc_placement_dependency_eligible());
    assert_eq!(
        CandidateWitnessMode::for_candidate(&probability, &target, forbidden, false, true),
        CandidateWitnessMode::Disabled,
    );

    let mode = CandidateWitnessMode::for_candidate(&problem, &target, || true, false, true);
    assert_eq!(mode, CandidateWitnessMode::MembershipOnly);
    let scalar = workspace
        .cover_piece_language(
            &problem,
            &target,
            root,
            mode,
            true,
            &mut evaluator,
            &control,
        )
        .unwrap();
    assert!(scalar.buildable);
    assert_eq!(scalar.witness_pattern_id, Some(0));
    assert!(scalar.covered_patterns.is_none());
    assert!(scalar.symbolic_coverage_root.is_none());
    assert_eq!(scalar.symbolic_covered_pattern_count, 0);
    assert!(scalar.coverage_product_states > 0);
    assert!(scalar.coverage_product_edge_checks > 0);
    let accounting = workspace
        .standard_bag_coverage
        .as_ref()
        .unwrap()
        .memo_accounting();
    assert_eq!(accounting.first_witness_calls, 1);
    assert_eq!(accounting.first_witness_mode_transitions, 1);
    assert_eq!(
        workspace
            .materialize_standard_bag_coverage()
            .unwrap()
            .unwrap()
            .to_owned_words(),
        original_words,
    );

    let boolean = workspace
        .cover_piece_language(
            &problem,
            &target,
            root,
            mode,
            false,
            &mut evaluator,
            &control,
        )
        .unwrap();
    assert!(boolean.buildable);
    assert_eq!(boolean.witness_pattern_id, None);
    assert!(boolean.covered_patterns.is_none());
    assert!(boolean.symbolic_coverage_root.is_none());
    assert_eq!(boolean.symbolic_covered_pattern_count, 0);
    assert!(boolean.coverage_product_states > 0);
    assert!(boolean.coverage_product_edge_checks > 0);
    let accounting = workspace
        .standard_bag_coverage
        .as_ref()
        .unwrap()
        .memo_accounting();
    assert_eq!(accounting.boolean_membership_calls, 1);
    assert_eq!(accounting.boolean_membership_mode_transitions, 1);
    assert_eq!(accounting.boolean_certified_membership_calls, 0);
    assert_eq!(accounting.product_entries, 0);
    assert_eq!(accounting.product_capacity, 0);
    assert_eq!(accounting.union_capacity, 0);
    assert_eq!(accounting.boolean_negative_roots, 0);

    // The caller's positive source proof is only consumed by bulk work.
    // This fixture independently proved every original queue above; no
    // certificate result is used as the Boolean visitor's oracle.
    let certified = workspace
        .accept_certified_membership(&problem, mode, false, &control, || true)
        .unwrap()
        .unwrap();
    assert!(workspace
        .accept_certified_membership(&problem, mode, false, &control, || false)
        .unwrap()
        .is_none());
    assert!(workspace
        .accept_certified_membership(&problem, mode, true, &control, forbidden)
        .unwrap()
        .is_none());
    assert!(certified.buildable);
    assert_eq!(certified.witness_pattern_id, None);
    assert_eq!(certified.coverage_product_states, 0);
    assert_eq!(certified.coverage_product_edge_checks, 0);
    assert_eq!(
        workspace
            .standard_bag_coverage
            .as_ref()
            .unwrap()
            .memo_accounting()
            .boolean_certified_membership_calls,
        1
    );

    let trace = problem
        .clone()
        .with_output_policy(SearchOutputPolicy::Trace);
    assert!(workspace
        .accept_certified_membership(&trace, mode, true, &control, forbidden)
        .unwrap()
        .is_none());
    let proof = workspace
        .accept_certified_membership(&trace, mode, false, &control, || true)
        .unwrap()
        .unwrap();
    assert!(proof.buildable);
    assert_eq!(proof.witness_pattern_id, None);
    let trace_result = workspace
        .cover_piece_language(&trace, &target, root, mode, false, &mut evaluator, &control)
        .unwrap();
    assert!(trace_result.buildable);
    assert_eq!(trace_result.witness_pattern_id, None);
    // An earlier ordinal may arrive after a bulk candidate. A local owner
    // can switch back to exact minimum-ordinal membership for that trace.
    let representative = workspace
        .cover_piece_language(&trace, &target, root, mode, true, &mut evaluator, &control)
        .unwrap();
    assert_eq!(representative.witness_pattern_id, Some(0));
    assert_eq!(
        workspace
            .standard_bag_coverage
            .as_ref()
            .unwrap()
            .memo_accounting()
            .boolean_certified_membership_calls,
        2
    );

    workspace
        .standard_bag_coverage
        .as_mut()
        .unwrap()
        .set_boolean_membership_enabled_for_test(false);
    assert!(workspace
        .accept_certified_membership(&trace, mode, false, &control, forbidden)
        .unwrap()
        .is_none());
    let ablated = workspace
        .cover_piece_language(&trace, &target, root, mode, false, &mut evaluator, &control)
        .unwrap();
    assert_eq!(ablated.witness_pattern_id, Some(0));
    assert!(ablated.buildable);
    assert_eq!(
        workspace
            .standard_bag_coverage
            .as_ref()
            .unwrap()
            .memo_accounting()
            .boolean_certified_membership_calls,
        2
    );
    assert_eq!(
        workspace
            .materialize_standard_bag_coverage()
            .unwrap()
            .unwrap()
            .to_owned_words(),
        original_words,
    );
}

#[test]
fn graph_and_dependency_share_only_the_same_indexed_ordinals() {
    let problem = problem(PcSolutionProbabilityPolicy::Omit);
    let universe = problem.piece_source().materialized_universe().unwrap();
    let graph = all_one_bag_words();
    let mut workspace = BuildUpWorkspace::default();
    let root = workspace
        .piece_order_languages
        .canonicalize(&graph)
        .unwrap();
    let mut evaluator = CoverageProductEvaluator::default();
    let control = ExecutionControl::default();
    for (pattern_index_id, ids) in [(0, vec![3, 5000]), (1, vec![7])] {
        let count = universe.pattern_count();
        let patterns = PatternBitSet::from_pattern_indices(count, ids).unwrap();
        let index =
            PatternPiecePositionIndex::compile_subset_before(universe, &patterns, count).unwrap();
        let target = TargetGroup {
            key: PieceMultisetKey::from_pieces(PieceKind::STANDARD_TETROMINOES),
            pattern_index_id,
            membership_owner: pattern_index_id,
            possible_patterns: Arc::new(patterns),
            pattern_index: Some(Arc::new(index)),
        };
        for (source, expected_words) in [
            (IndexedCoverageSource::Graph(&graph), 1),
            (IndexedCoverageSource::Dependency, 1),
            (IndexedCoverageSource::Graph(&graph), 0),
        ] {
            let result = BuildUpWorkspace::cover_indexed_language(
                &mut workspace.piece_order_languages,
                &problem,
                &target,
                root,
                source,
                &mut evaluator,
                &control,
            )
            .unwrap();
            assert_eq!(&result.coverage_bits, target.possible_patterns.as_ref());
            assert_eq!(result.processed_words, expected_words);
        }
    }
    assert_eq!(workspace.piece_language_coverage_hits(), 2);
    let before = workspace.piece_order_languages.retained_bytes();
    workspace.piece_order_languages.clear_coverage_caches();
    assert_eq!(
        before - workspace.piece_order_languages.retained_bytes(),
        2 * core::mem::size_of::<u64>()
    );
}

#[test]
fn pc_root_snapshot_preserves_tail_bits_and_requires_a_real_local_union() {
    let problem = problem(PcSolutionProbabilityPolicy::Omit);
    let mut worker = BuildUpWorkspace::default();
    worker.pc_coverage_hint();
    assert!(!worker.pc_union_hint);
    let language = worker
        .piece_order_languages
        .canonicalize(&all_one_bag_words())
        .unwrap();
    let answer = worker
        .cover_standard_bag_language(&problem, language, None, &ExecutionControl::default())
        .unwrap()
        .unwrap();
    worker.merge_standard_bag_coverage(answer.root).unwrap();
    let wire = worker.pc_coverage_snapshot(&problem).unwrap().unwrap();
    assert_eq!(&wire[..4], &5040u32.to_le_bytes());
    assert_eq!(wire.len(), 4 + 5040usize.div_ceil(32) * 4);
    assert!(wire[4..634].iter().all(|&b| b == 255));
    assert_eq!(&wire[634..], &[0, 0]);
    worker.pc_coverage_hint();
    assert!(worker.pc_union_hint);
    assert!(worker.pc_coverage_snapshot(&problem).unwrap().is_none());
    assert_eq!(
        worker.materialize_standard_bag_coverage().unwrap().unwrap(),
        PatternBitSet::all(5040)
    );
}

#[test]
fn pc_root_peer_union_defers_only_certified_non_representatives() {
    let problem = problem(PcSolutionProbabilityPolicy::Omit);
    let mut worker = BuildUpWorkspace::default();
    let universe = problem.piece_source().materialized_universe().unwrap();
    let owner = StandardBagCoverage::for_universe(
        universe,
        problem.initial_hold(),
        problem.supply().hold_enabled(),
        problem.supply().projects_unplaced_lookahead(),
    )
    .unwrap()
    .unwrap();
    assert!(!owner.global_is_complete());
    worker.standard_bag_coverage = Some(owner);
    // The local owner has not saturated. Simulate a dispatched snapshot
    // and a notification from the remaining peers.
    worker.pc_snapshot_after = 128;
    worker.pc_coverage_hint();
    let control = ExecutionControl::default();
    let mut verify = |trace, proof| {
        worker
            .accept_certified_membership(
                &problem,
                CandidateWitnessMode::Disabled,
                trace,
                &control,
                || proof,
            )
            .unwrap()
            .is_some()
    };
    assert!(!verify(true, true));
    assert!(!verify(false, false));
    assert!(verify(false, true));
    assert_eq!(worker.pc_deferred_memberships, 1);
    assert!(!worker.standard_bag_coverage_complete());
}
