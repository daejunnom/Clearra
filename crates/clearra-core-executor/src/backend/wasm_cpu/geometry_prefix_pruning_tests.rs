use clearra_core_domain::piece::piece_kind::PieceKind;
use clearra_pc_graph::request::{
    PcCountPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow, SupplyWindowSize,
};
use clearra_problem::ProblemCompiler;

use super::super::realization_feasibility::RealizationFeasibilityWorkspace;
use super::*;

type Record = (usize, u32, StandardBoard64TilingIdentity, Vec<u32>);

fn mixed_fixture(initial: u64, mode: PhysicalPrefixMode) -> (GeometryCatalog, GeometrySearch) {
    geometry_fixture(
        4,
        initial,
        clearra_rules::profile::builtin_rules::srs_plus(),
        mode,
    )
}

fn geometry_fixture(
    height: u16,
    initial: u64,
    rule: clearra_rules::profile::rule_profile::RuleProfile,
    mode: PhysicalPrefixMode,
) -> (GeometryCatalog, GeometrySearch) {
    let locks = (10 * u32::from(height) - initial.count_ones()) as usize / 4;
    let query = PcScenarioQuery::new(
        PcScenarioBoard::standard_10(height, initial),
        PcQueueInput::standard_7_bag(),
        PieceWindow::new(locks),
    )
    .with_rule(rule)
    .with_allow_hold(true)
    .with_exact_pieces(Some(locks))
    .with_supply_window_size(SupplyWindowSize::new(7))
    .with_count_policy(PcCountPolicy::CountUnique);
    let problem = ProblemCompiler::compile_scenario_pc(&query).unwrap();
    let catalog = GeometryCatalog::compile(&problem).unwrap();
    let universe = problem.piece_source().materialized_universe().unwrap();
    let family = universe.packing_multiset_family_for_execution(
        locks,
        problem.initial_hold(),
        true,
        super::super::packing_hold_projection(&problem),
    );
    let mut search =
        GeometrySearch::new(universe, &family, catalog.required_cells(), false).unwrap();
    search.enable_physical_prefix_pruning(mode);
    (catalog, search)
}

fn record(ordinal: usize, candidate: &GeometryCandidate) -> Record {
    (
        ordinal,
        candidate.target_index,
        candidate.identity,
        candidate.row_ids().to_vec(),
    )
}

fn collect(search: &mut GeometrySearch, catalog: &GeometryCatalog) -> Vec<(Record, bool)> {
    let mut output = Vec::new();
    for _ in 0..10_000_000 {
        match search.advance(catalog) {
            GeometryAdvance::Pending => {}
            GeometryAdvance::Candidate(candidate) => {
                let ordinal = search
                    .last_original_candidate_ordinal()
                    .unwrap_or(output.len());
                output.push((
                    record(ordinal, &candidate),
                    candidate.physical_prefix_impossible(),
                ));
            }
            GeometryAdvance::Complete => return output,
            GeometryAdvance::ResourceIncomplete(reason) => {
                panic!("finite geometry fixture: {reason}")
            }
        }
    }
    panic!("finite geometry fixture must complete");
}

#[test]
fn single_inventory_without_node_index_preserves_raw_weight_and_candidate_set() {
    use clearra_supply::queue::fixed_sequence::FixedSequence;
    let queue = FixedSequence::new(vec![PieceKind::O; 10]);
    let problem = ProblemCompiler::compile_scenario_pc(
        &PcScenarioQuery::new(
            PcScenarioBoard::standard_10(4, 0),
            PcQueueInput::fixed_sequence(queue),
            PieceWindow::new(10),
        )
        .with_allow_hold(false)
        .with_exact_pieces(Some(10))
        .with_count_policy(PcCountPolicy::CountUnique),
    )
    .unwrap();
    let catalog = GeometryCatalog::compile(&problem).unwrap();
    let universe = problem.piece_source().materialized_universe().unwrap();
    let family = universe.packing_multiset_family_for_execution(
        10,
        problem.initial_hold(),
        false,
        super::super::packing_hold_projection(&problem),
    );
    // Checking the sorted output alone would miss a changed root, a
    // duplicated component or a different node order after partitioning.
    let compile = |small_only: bool| {
        let (targets, _) = compile_target_groups(universe, &family, false).unwrap();
        let mut compiler = FamilyCompiler::new(catalog.required_cells(), targets.into());
        if small_only {
            compiler.family.index_only_components();
        }
        loop {
            match compiler.advance(&catalog) {
                CompileAdvance::Pending => {}
                CompileAdvance::Complete => break,
                CompileAdvance::ResourceIncomplete => panic!("small fixture refused"),
            }
        }
        (compiler.root_family, compiler.family)
    };
    let (root, full) = compile(false);
    let (other, compact) = compile(true);
    assert_eq!(root, other);
    assert_eq!(full.node_count(), compact.node_count());
    assert!(compact.indexed_nodes() < full.indexed_nodes());
    for id in 2..full.node_count() + 2 {
        assert_eq!(full.node(id), compact.node(id));
    }

    let run = |omit| {
        let mut search =
            GeometrySearch::new(universe, &family, catalog.required_cells(), false).unwrap();
        search.enable_physical_prefix_pruning(PhysicalPrefixMode::SkipSubtrees);
        if omit {
            search.omit_redundant_node_index();
        }
        let mut rows: Vec<_> = collect(&mut search, &catalog)
            .into_iter()
            .map(|(record, _)| record.3)
            .collect();
        rows.sort_unstable();
        (search.candidate_family_count(), rows)
    };
    let reference = run(false);
    assert_eq!(reference.0, Some(3_u128.pow(5)));
    assert!(!reference.1.is_empty());
    assert_eq!(run(true), reference);
}

fn full_negative(catalog: &GeometryCatalog, record: &Record) -> bool {
    let candidate = GeometryCandidate::from_rows(catalog, record.1, &record.3).unwrap();
    RealizationFeasibilityWorkspace::reference_relaxed_ilc_order_is_impossible(catalog, &candidate)
        || prefix_pruning::selected_first_clear_stalls(catalog, candidate.row_ids())
}

#[test]
fn physical_prefix_modes_preserve_raw_order_digest_and_original_ordinals() {
    let mut total_negatives = 0;
    for initial in [0x3c0f_03c0f, 0x90_747d_83e5] {
        let (catalog, mut raw) = mixed_fixture(initial, PhysicalPrefixMode::Disabled);
        let (_, mut marked) = mixed_fixture(initial, PhysicalPrefixMode::MarkCandidates);
        let (_, mut skipped) = mixed_fixture(initial, PhysicalPrefixMode::SkipSubtrees);
        let raw_rows = collect(&mut raw, &catalog);
        let marked_rows = collect(&mut marked, &catalog);
        let skipped_rows = collect(&mut skipped, &catalog);
        assert!(!raw_rows.is_empty());
        assert_eq!(
            raw_rows.iter().map(|(row, _)| row).collect::<Vec<_>>(),
            marked_rows.iter().map(|(row, _)| row).collect::<Vec<_>>()
        );
        let digest = |rows: &[(Record, bool)]| {
            rows.iter().fold(0, |digest, (row, _)| {
                mix_digest(digest, row.2.bucket_hash())
            })
        };
        assert_eq!(digest(&raw_rows), digest(&marked_rows));
        let expected = raw_rows
            .iter()
            .filter(|(row, _)| !full_negative(&catalog, row))
            .cloned()
            .collect::<Vec<_>>();
        assert!(!expected.is_empty());
        assert_eq!(skipped_rows, expected);
        for (row, impossible) in &marked_rows {
            assert_eq!(*impossible, full_negative(&catalog, row));
        }
        let negatives = raw_rows.len() - expected.len();
        total_negatives += negatives;
        assert_eq!(
            marked.physical_prefix_stats().certified_candidates,
            negatives
        );
        assert_eq!(
            marked.physical_prefix_stats().emitted_candidates,
            raw_rows.len()
        );
        assert_eq!(
            skipped.physical_prefix_stats().skipped_candidates,
            negatives
        );
        assert_eq!(
            skipped.physical_prefix_stats().emitted_candidates,
            expected.len()
        );
        assert_eq!(marked.raw_candidate_progress(), Some(raw_rows.len()));
        assert_eq!(skipped.raw_candidate_progress(), Some(raw_rows.len()));
        assert_eq!(raw.candidate_family_count(), Some(raw_rows.len() as u128));
        assert_eq!(
            skipped.candidate_family_count(),
            raw.candidate_family_count()
        );
        assert!(marked.enumerator.is_none() && skipped.enumerator.is_none());
        // Compare against the preexisting complete-candidate closure. This
        // checks the subset relaxation mathematically, not a successful
        // physical witness (covered by separate product-result tests).
        for (row, _) in &raw_rows {
            let candidate = GeometryCandidate::from_rows(&catalog, row.1, &row.3).unwrap();
            let full_stalls =
                RealizationFeasibilityWorkspace::reference_relaxed_ilc_order_is_impossible(
                    &catalog, &candidate,
                );
            assert_eq!(
                RealizationFeasibilityWorkspace::relaxed_ilc_order_is_impossible(
                    &catalog, &candidate
                ),
                full_stalls,
            );
            for subset in 1..1_usize << row.3.len() {
                let selected = row
                    .3
                    .iter()
                    .copied()
                    .enumerate()
                    .filter(|(index, _)| subset & (1 << index) != 0)
                    .map(|(_, row)| row)
                    .collect::<Vec<_>>();
                if prefix_pruning::selected_prefix_stalls(&catalog, &selected) {
                    assert!(
                        full_stalls,
                        "selected dependency reject must survive full completion"
                    );
                }
            }
        }
    }
    assert!(
        total_negatives > 0,
        "fixtures must exercise actual rejection"
    );
}

#[test]
fn physical_prefix_first_clear_keeps_grounded_o_witness_and_unknown_inputs() {
    let catalog =
        GeometryCatalog::compile_for_required_cells_on_dimensions(4, 4, 0, 0xffff).unwrap();
    let rows =
        [0x33, 0xcc, 0x3300, 0xcc00].map(|cells| catalog.skeleton_id(PieceKind::O, cells).unwrap());
    for subset in 0..1_usize << rows.len() {
        let selected = rows
            .iter()
            .copied()
            .enumerate()
            .filter(|(index, _)| subset & (1 << index) != 0)
            .map(|(_, row)| row)
            .collect::<Vec<_>>();
        assert!(!prefix_pruning::selected_prefix_stalls(&catalog, &selected));
        assert!(!prefix_pruning::selected_first_clear_stalls(
            &catalog, &selected
        ));
    }
    assert!(!prefix_pruning::selected_prefix_stalls(
        &catalog,
        &[u32::MAX]
    ));
    for selected in [
        vec![],
        vec![u32::MAX],
        vec![rows[0], rows[0]],
        vec![rows[0]; MAX_BOARD64_PIECES + 1],
    ] {
        assert!(!prefix_pruning::selected_first_clear_stalls(
            &catalog, &selected
        ));
    }
}

#[test]
fn incompatible_union_left_skips_the_pending_product_before_a_stack_push() {
    check_incompatible_union(true);
}

#[test]
fn physical_prefix_digest_marks_dead_product_before_the_live_sibling() {
    check_incompatible_union(false);
}

fn check_incompatible_union(skip: bool) {
    let catalog =
        GeometryCatalog::compile_for_required_cells_on_dimensions(4, 4, 0, 0xffff).unwrap();
    let mut family = GeometrySolutionFamily::new();
    let mut pair = |piece, first, second| {
        let a = catalog.skeleton_id(piece, first).unwrap();
        let b = catalog.skeleton_id(piece, second).unwrap();
        let suffix = family.append(b, FAMILY_EMPTY).unwrap();
        family.append(a, suffix).unwrap()
    };
    // The first two O's need rows 1 and 2 cleared strictly before
    // each other. The two remaining choices multiply this dead range.
    let dead = pair(PieceKind::O, 0x0303, 0x3030);
    let live = pair(PieceKind::O, 0x0033, 0x3300);
    let squares = pair(PieceKind::O, 0x00cc, 0xcc00);
    let columns = pair(PieceKind::I, 0x4444, 0x8888);
    let head = family.union(dead, live).unwrap();
    let tail = family.union(squares, columns).unwrap();
    let root = family.product(head, tail).unwrap();
    let mut counts = None;
    let (mut walk, weight) =
        FamilyEnumerator::from_completed_family(Arc::from([]), family, root, 4, Some(&mut counts));
    assert_eq!(weight, Some(4));
    walk.prefix.mode = if skip {
        PhysicalPrefixMode::SkipSubtrees
    } else {
        PhysicalPrefixMode::MarkCandidates
    };
    walk.prepare_order_pruning(&catalog);
    if !skip {
        assert!(matches!(
            walk.next_candidate_impl::<true, false, true>(&catalog, 2, None),
            Ok(FamilyEnumerationAdvance::Pending)
        ));
        let active = walk.active_task.unwrap();
        assert_eq!(active.family, dead);
        assert_ne!(active.physical_prefix_state & PREFIX_IMPOSSIBLE, 0);
        let sibling = walk.tasks.last().unwrap();
        assert_eq!(sibling.family, live);
        assert_eq!(sibling.physical_prefix_state & PREFIX_IMPOSSIBLE, 0);
        assert_eq!(walk.prefix.raw_candidates, 0);
        assert_eq!(walk.prefix.stats.skipped_candidates, 0);
        return;
    }
    walk.prefix_counts = counts.map(Arc::new);
    assert!(matches!(
        walk.next_candidate_impl::<true, true, true>(&catalog, 2, None),
        Ok(FamilyEnumerationAdvance::Pending)
    ));
    assert!(walk.tasks.is_empty());
    assert_eq!(walk.active_task.unwrap().family, live);
    assert_eq!(walk.prefix.raw_candidates, 2);
    assert_eq!(walk.prefix.stats.negative_prefixes, 1);
    let mut visits = 0;
    loop {
        let item = walk
            .next_candidate_impl::<true, true, true>(
                &catalog,
                1,
                Some(&mut |_| {
                    visits += 1;
                    true
                }),
            )
            .unwrap();
        if matches!(item, FamilyEnumerationAdvance::Complete) {
            break;
        }
    }
    assert_eq!(visits, 2);
    assert_eq!(walk.prefix.raw_candidates, 4);
}

#[test]
fn physical_prefix_exact_weight_counts_all_product_continuations_and_overflow() {
    let mut family = GeometrySolutionFamily::new();
    let a = family.append(1, FAMILY_EMPTY).unwrap();
    let b = family.append(2, FAMILY_EMPTY).unwrap();
    let two = family.union(a, b).unwrap();
    let four = family.product(two, two).unwrap();
    let mut high = four;
    for _ in 0..4 {
        high = family.product(high, high).unwrap();
    }
    let counts = family.compact_path_counts().unwrap();
    assert!(matches!(counts, PathCounts::Compact(_)));
    let mut task = TraversalTask {
        family: two,
        continuations: [FAMILY_INVALID; MAX_BOARD64_PIECES - 1],
        orders: 0,
        depth: 0,
        continuation_count: 2,
        physical_prefix_state: PREFIX_IMPOSSIBLE,
    };
    task.continuations[..2].copy_from_slice(&[four, two]);
    assert_eq!(exact_traversal_weight(task, &counts), Some(16));
    task.family = FAMILY_EMPTY;
    assert_eq!(exact_traversal_weight(task, &counts), Some(8));
    // Individual factors fit in u64 but their product needs u128.
    task.continuations[..2].copy_from_slice(&[high, high]);
    assert_eq!(exact_traversal_weight(task, &counts), Some(1_u128 << 64));
    let wide = family.product(high, high).unwrap();
    let counts = family.compact_path_counts().unwrap();
    assert!(matches!(counts, PathCounts::Wide(_)));
    assert_eq!(counts.get(wide as usize), Some(1_u128 << 64));
    task.continuations[..2].copy_from_slice(&[wide, wide]);
    assert_eq!(exact_traversal_weight(task, &counts), None);
    family.product(wide, wide).unwrap();
    assert!(family.compact_path_counts().is_none());
    let prior_task_bytes = (core::mem::size_of::<u32>() * (MAX_BOARD64_PIECES + 1) + 2 + 3) & !3;
    assert_eq!(
        core::mem::size_of::<TraversalTask>(),
        prior_task_bytes,
        "certificate reuses padding"
    );
}

#[test]
fn physical_prefix_single_node_yields_preserve_siblings_and_exact_counts() {
    let (catalog, mut search) = mixed_fixture(0x3c0f_03c0f, PhysicalPrefixMode::SkipSubtrees);
    let (_, mut reference) = mixed_fixture(0x3c0f_03c0f, PhysicalPrefixMode::SkipSubtrees);
    let expected = collect(&mut reference, &catalog);
    while search.enumerator.is_none() {
        assert!(matches!(search.advance(&catalog), GeometryAdvance::Pending));
    }
    let mut enumerator = search.enumerator.take().unwrap();
    assert!(
        enumerator.prefix_counts.is_some(),
        "reuse compiler count table"
    );
    let mut actual = Vec::new();
    let mut pending = 0;
    loop {
        match enumerator
            .next_candidate_impl::<true, true, true>(&catalog, 1, None)
            .unwrap()
        {
            FamilyEnumerationAdvance::Pending => pending += 1,
            FamilyEnumerationAdvance::Candidate(candidate) => actual.push((
                record(enumerator.prefix.last_original_ordinal.unwrap(), &candidate),
                candidate.physical_prefix_impossible(),
            )),
            FamilyEnumerationAdvance::Complete => break,
        }
    }
    assert!(pending > 0);
    assert_eq!(actual, expected);
    assert_eq!(
        enumerator.prefix.raw_candidates,
        reference.raw_candidate_progress().unwrap()
    );
    assert_eq!(
        enumerator.prefix.stats.skipped_candidates,
        reference.physical_prefix_stats().skipped_candidates
    );
}

#[test]
fn screened_leaves_preserve_sorted_masks_and_original_ordinals_across_yields() {
    let (catalog, mut search) = mixed_fixture(0x3c0f_03c0f, PhysicalPrefixMode::SkipSubtrees);
    let (_, mut reference) = mixed_fixture(0x3c0f_03c0f, PhysicalPrefixMode::SkipSubtrees);
    let expected = collect(&mut reference, &catalog);
    while search.enumerator.is_none() {
        assert!(matches!(search.advance(&catalog), GeometryAdvance::Pending));
    }
    let mut enumerator = search.enumerator.take().unwrap();
    let mut checked = 0usize;
    let mut kept = 0usize;
    loop {
        let next = enumerator
            .next_candidate_impl::<true, true, true>(
                &catalog,
                1,
                Some(&mut |rows| {
                    assert_eq!(rows, expected[checked].0 .3);
                    checked += 1;
                    !checked.is_multiple_of(3)
                }),
            )
            .unwrap();
        match next {
            FamilyEnumerationAdvance::Pending => {}
            FamilyEnumerationAdvance::Candidate(c) => {
                kept += 1;
                assert_eq!(checked, 3 * kept);
                assert_eq!(
                    record(enumerator.prefix.last_original_ordinal.unwrap(), &c),
                    expected[checked - 1].0
                );
            }
            FamilyEnumerationAdvance::Complete => break,
        }
    }
    assert!(kept > 0);
    assert_eq!(checked, expected.len());
    assert_eq!(kept, checked / 3);
    let prefix = enumerator.prefix;
    assert_eq!(
        prefix.raw_candidates,
        reference.raw_candidate_progress().unwrap()
    );
    assert_eq!(prefix.stats.emitted_candidates, kept);
    assert_eq!(
        prefix.stats.skipped_candidates,
        prefix.raw_candidates - kept
    );
}

#[cfg(feature = "parallel")]
#[test]
fn physical_prefix_parallel_seeds_preserve_ordinals_and_release_shared_counts() {
    let (catalog, raw) = mixed_fixture(0x3c0f_03c0f, PhysicalPrefixMode::Disabled);
    let (_, marked) = mixed_fixture(0x3c0f_03c0f, PhysicalPrefixMode::MarkCandidates);
    let (_, skipped) = mixed_fixture(0x3c0f_03c0f, PhysicalPrefixMode::SkipSubtrees);
    let prepare = |search: GeometrySearch| match search
        .prepare_parallel(&catalog, &ExecutionControl::default(), 2, |_, _| 2)
        .unwrap()
    {
        ParallelGeometryPreparation::Ready { plan, .. } => plan,
        ParallelGeometryPreparation::Serial { .. } => panic!("fixture must split"),
    };
    let mut raw = prepare(raw);
    let mut marked = prepare(marked);
    let mut skipped = prepare(skipped);
    assert_eq!(raw.searches.len(), marked.searches.len());
    assert_eq!(raw.searches.len(), skipped.searches.len());
    let counts = skipped.searches[0]
        .enumerator
        .as_ref()
        .unwrap()
        .prefix_counts
        .as_ref()
        .unwrap();
    let weak_counts = Arc::downgrade(counts);
    assert_eq!(
        skipped.shared_family_bytes - marked.shared_family_bytes,
        prefix_count_owner_bytes(counts)
    );
    for search in &skipped.searches {
        assert!(Arc::ptr_eq(
            counts,
            search
                .enumerator
                .as_ref()
                .unwrap()
                .prefix_counts
                .as_ref()
                .unwrap()
        ));
    }
    for index in 0..raw.searches.len() {
        let all = collect(&mut raw.searches[index], &catalog);
        let marked_rows = collect(&mut marked.searches[index], &catalog);
        let retained = collect(&mut skipped.searches[index], &catalog);
        assert_eq!(
            all.iter().map(|(row, _)| row).collect::<Vec<_>>(),
            marked_rows.iter().map(|(row, _)| row).collect::<Vec<_>>()
        );
        assert_eq!(
            retained,
            all.iter()
                .filter(|(row, _)| !full_negative(&catalog, row))
                .cloned()
                .collect::<Vec<_>>()
        );
        assert_eq!(
            skipped.searches[index].raw_candidate_progress(),
            Some(all.len())
        );
        assert_eq!(
            raw.searches[index].candidate_family_count(),
            Some(all.len() as u128)
        );
    }
    assert!(
        weak_counts.upgrade().is_none(),
        "last completed branch releases exact-count owner"
    );
    let merged = GeometrySearch::from_parallel_searches(
        &skipped.searches,
        skipped.group_pattern_index_bytes,
        skipped.shared_family_bytes,
    );
    assert_eq!(
        merged.retained_bytes(),
        0,
        "completed merge owns no family/count-table payload"
    );
    assert_eq!(
        merged.parallel_family_dispatch_bytes(),
        skipped.shared_family_bytes
    );
    assert!(
        merged.parallel_family_dispatch_bytes() > 0,
        "historical dispatch estimate remains available separately"
    );
    assert_eq!(
        merged.candidate_family_count(),
        raw.searches.iter().try_fold(0_u128, |total, search| total
            .checked_add(search.candidate_family_count()?))
    );
}

pub(in super::super) fn p1p7p7_problem() -> clearra_problem::SearchProblem {
    full_bag_problem("P1P7P7")
}

fn full_bag_query(expression: &str) -> PcScenarioQuery {
    use clearra_pc_graph::request::PcSolutionProbabilityPolicy;
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
    let queue = QueuePatternExpression::parse(expression, 7 * 5040 * 5040).unwrap();
    PcScenarioQuery::new(
        PcScenarioBoard::standard_10(6, 0),
        PcQueueInput::pattern_expression(queue),
        PieceWindow::new(15),
    )
    .with_rule(clearra_rules::profile::builtin_rules::jstris_180())
    .with_allow_hold(true)
    .with_exact_pieces(Some(15))
    .with_count_policy(PcCountPolicy::CountUnique)
    .with_solution_probability_policy(PcSolutionProbabilityPolicy::Omit)
}

fn full_bag_problem(expression: &str) -> clearra_problem::SearchProblem {
    use clearra_pc_graph::request::{PcExecutionPolicy, RequestedSearchBackend};
    let query = full_bag_query(expression).with_execution_policy(
        PcExecutionPolicy::mvp_default()
            .with_requested_backend(RequestedSearchBackend::Cpu)
            .with_precompute_build_dependencies(false),
    );
    ProblemCompiler::compile_scenario_pc(&query)
        .unwrap()
        .with_output_policy(clearra_problem::SearchOutputPolicy::Summary)
}

#[cfg(feature = "local-search-ab")]
fn seal_completed_children(compiler: &mut FamilyCompiler, catalog: &GeometryCatalog) -> u32 {
    // Fold only returned branches. Do not advance support/component cursors,
    // memoize partial suffixes, or publish a completed-root telemetry event.
    while compiler.stack.len() > 1 {
        let suffix = compiler.finalize_union(compiler.stack.len() - 1).unwrap();
        assert!(matches!(
            compiler.finish_top(catalog, suffix, false),
            CompileAdvance::Pending
        ));
    }
    if compiler.stack.is_empty() {
        compiler.root_family
    } else {
        compiler.finalize_union(0).unwrap()
    }
}

/// Opt-in geometry diagnostic. Run this test alone with --ignored --nocapture.
/// Only completed children of the stopped DFS are included. Their union is a
/// local sample, never a result or an estimate of the remaining search.
#[cfg(feature = "local-search-ab")]
#[test]
#[ignore = "bounded full-height P1P7P7 geometry diagnostic"]
fn p1p7p7_completed_subtree_diagnostic() {
    use std::time::Instant;

    let setting = |name: &str, default: usize| {
        std::env::var(name).map_or(default, |value| {
            value
                .parse::<usize>()
                .unwrap_or_else(|_| panic!("invalid {name}"))
        })
    };
    let budget = setting("CLEARRA_P1P7P7_EXPANDED_NODES", 200_000);
    let compare_limit = setting("CLEARRA_P1P7P7_COMPARE_LEAVES", 1_000_000);
    let compile_only = budget == 0;
    let start = Instant::now();
    use super::super::{
        buildup::{verify_candidate, BuildUpWorkspace, CandidateWitnessMode},
        coverage_product::CoverageProductEvaluator,
        grounded_cut::{decide, Decision},
        packing_hold_projection,
        supply_cut::SupplyCut,
    };
    let verify = setting("CLEARRA_P1P7P7_VERIFY", 0);
    let cut_budget = setting("CLEARRA_P1P7P7_CUT_BUDGET", 128);
    let fixed = setting("CLEARRA_P1P7P7_FIXED_O", 0) != 0;
    let problem = if fixed {
        full_bag_problem("OP7P7")
    } else {
        p1p7p7_problem()
    };
    let catalog = GeometryCatalog::compile(&problem).unwrap();
    let universe = problem.piece_source().materialized_universe().unwrap();
    let family = universe.packing_multiset_family_for_execution(
        15,
        problem.initial_hold(),
        true,
        packing_hold_projection(&problem),
    );
    let cross_check = setting("CLEARRA_P1P7P7_CHECK_REFERENCE", 0) != 0;
    let (targets, bytes) = compile_target_groups(
        universe,
        &family,
        cross_check
            || !super::super::standard_bag_coverage::StandardBagCoverage::supports(
                universe,
                problem.initial_hold(),
            ),
    )
    .unwrap();
    assert_eq!(targets.len(), if fixed { 1 } else { 7 });
    let mut compiler = FamilyCompiler::new(catalog.required_cells(), targets.into());
    compiler.select_node_index(&catalog);
    let depth = compiler.target_depth;
    assert_eq!(depth, 15);
    let setup = start.elapsed();
    let compiling = Instant::now();
    let mut next_log = 1_000_000;
    while compile_only || compiler.expanded_nodes < budget {
        if compile_only && compiler.expanded_nodes >= next_log {
            eprintln!("geometry progress expanded={} family={} memo={} retained={} target_bytes={} elapsed_ms={}",
                compiler.expanded_nodes, compiler.family.node_count(), compiler.residual_memo.entry_count,
                compiler.retained_bytes(), bytes, compiling.elapsed().as_millis());
            next_log += 1_000_000;
        }
        match compiler.advance(&catalog) {
            CompileAdvance::Pending => {}
            CompileAdvance::Complete => break,
            CompileAdvance::ResourceIncomplete => panic!("geometry resource refusal"),
        }
    }
    let compile = compiling.elapsed();
    if compile_only {
        // Outside the compile timer, include every node and both child links.
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        for id in 2..compiler.family.node_count() + 2 {
            let n = compiler.family.node(id).unwrap();
            digest.update([n.kind as u8]);
            digest.update(n.left.to_le_bytes());
            digest.update(n.right.to_le_bytes());
            digest.update(n.row_id.to_le_bytes());
        }
        eprintln!(
            "DAG root={} sha={:x} indexed={}",
            compiler.root_family,
            digest.finalize(),
            compiler.family.indexed_nodes()
        );
    }
    let open_frames = compiler.stack.len();
    let sealing = Instant::now();
    let root = seal_completed_children(&mut compiler, &catalog);
    if compile_only {
        assert_eq!(open_frames, 0);
        let expanded = compiler.expanded_nodes;
        let nodes = compiler.family.node_count();
        let retained = compiler.retained_bytes();
        let targets = compiler.targets;
        let family = compiler.family;
        drop(compiler.residual_memo);
        let (_, weight) =
            FamilyEnumerator::from_completed_family(targets, family, root, depth, None);
        eprintln!("geometry complete expanded={expanded} family={nodes} retained={retained} target_bytes={bytes} compile_ms={} raw={:?}",compile.as_millis(), weight);
        assert!(weight.is_some());
        return;
    }
    let mut counts = None;
    let (mut marked, weight) = FamilyEnumerator::from_completed_family(
        compiler.targets,
        compiler.family,
        root,
        depth,
        Some(&mut counts),
    );
    let raw = usize::try_from(weight.expect("exact sample subtree weight")).unwrap();
    let compare = if compare_limit == 0 {
        raw
    } else {
        raw.min(compare_limit)
    };
    marked.prefix.mode = PhysicalPrefixMode::MarkCandidates;
    let mut skipped = FamilyEnumerator {
        targets: Arc::clone(&marked.targets),
        family: Arc::clone(&marked.family),
        tasks: marked.tasks.clone(),
        active_task: None,
        rows: marked.rows,
        target_depth: depth,
        retained_limit_bytes: None,
        prefix: PhysicalPrefixSummary {
            mode: PhysicalPrefixMode::SkipSubtrees,
            ..Default::default()
        },
        grounding: prefix_pruning::Grounding::default(),
        prefix_counts: Some(Arc::new(counts.unwrap())),
        candidate_window: None,
        #[cfg(feature = "parallel")]
        candidate_count: weight,
    };
    let seal = sealing.elapsed();
    let mut workspace = BuildUpWorkspace::default();
    let mut evaluator = CoverageProductEvaluator::default();
    // Model one worker's cache sharing without introducing scheduling
    // noise into the fixed candidate comparison.
    let workers = setting("CLEARRA_P1P7P7_WORKERS", 1).max(1);
    if workers > 1 {
        workspace
            .set_shared_standard_bag_request(Arc::new(
                super::super::standard_bag_coverage::SharedStandardBagRequest::default(),
            ))
            .unwrap();
    }
    let control = ExecutionControl::default().with_parallelism(workers);
    let mut verification = std::time::Duration::ZERO;
    let mut checked = 0;
    let mut found = 0;
    let mut graph_nodes = 0;
    let mut product_words = 0;
    let checking = Instant::now();
    let mut rejects = [0_usize; 2];
    let mut rejected_leaves = [0_usize; 2];
    let mut largest_rejection = [0_usize; 2];
    let mut compared_survivors = 0;
    let cut = SupplyCut::for_problem(&problem).unwrap();
    let mut cut_time = std::time::Duration::ZERO;
    let mut cut_rejected = 0;
    let mut cut_unknown = 0;
    let mut checked_rejected = 0;
    let mut symbolic_rows = 0;
    let mut validation_time = std::time::Duration::ZERO;
    let mut union_time = std::time::Duration::ZERO;
    let mut reference_time = std::time::Duration::ZERO;
    let mut reference_graph_nodes = 0;
    let mut reference_words = 0;
    let mut reference_workspace = BuildUpWorkspace::default();
    let mut reference_evaluator = CoverageProductEvaluator::default();
    let mut lazy_checked = 0_usize;
    let mut lazy_time = std::time::Duration::ZERO;
    let mut lazy_work = super::super::symbolic_prefix_orders::SymbolicPrefixWork::default();
    #[cfg(feature = "placement-dependency-pc")]
    let check_lazy = setting("CLEARRA_P1P7P7_CHECK_LAZY", usize::from(cross_check)) != 0;
    #[cfg(feature = "placement-dependency-pc")]
    let mut lazy_workspace = super::super::reachability::ReachabilityWorkspace::default();
    loop {
        // A single task step exposes exactly which production check rejected
        // the current subtree and how many original leaves it represented.
        let before = skipped.prefix.stats;
        let step = skipped
            .next_candidate_impl::<true, true, true>(&catalog, 1, None)
            .unwrap();
        let after = skipped.prefix.stats;
        let rejected = after.skipped_candidates - before.skipped_candidates;
        if rejected != 0 {
            assert_eq!(after.negative_prefixes, before.negative_prefixes + 1);
            let reason = usize::from(after.first_clear_checks != before.first_clear_checks);
            rejects[reason] += 1;
            rejected_leaves[reason] += rejected;
            largest_rejection[reason] = largest_rejection[reason].max(rejected);
        }
        if let FamilyEnumerationAdvance::Candidate(candidate) = &step {
            let timer = Instant::now();
            let (decision, _inventory) = decide(&catalog, candidate, cut, false, cut_budget);
            cut_time += timer.elapsed();
            cut_rejected += usize::from(decision == Decision::Impossible);
            cut_unknown += usize::from(decision == Decision::Unknown);
            if checked < verify {
                let timer = Instant::now();
                let target = &marked.targets[candidate.target_index as usize];
                let result = verify_candidate(
                    &problem,
                    &catalog,
                    candidate,
                    target,
                    &mut workspace,
                    &mut evaluator,
                    CandidateWitnessMode::Disabled,
                    false,
                    0,
                    &control,
                )
                .unwrap();
                verification += timer.elapsed();
                #[cfg(feature = "placement-dependency-pc")]
                if check_lazy {
                    use super::super::symbolic_prefix_orders::{
                        SourcePrefixConstraint, SymbolicPrefixOrders,
                    };
                    let timer = Instant::now();
                    let source =
                        SourcePrefixConstraint::for_candidate(&problem, _inventory).unwrap();
                    let exists = SymbolicPrefixOrders::certified_sparse_membership(
                        &catalog,
                        candidate,
                        problem.kick_profile().profile_id(),
                        &control,
                        &mut lazy_workspace,
                        &mut lazy_work,
                        source,
                    )
                    .unwrap()
                    .expect("complete P1P7P7 source and lazy membership enabled");
                    lazy_time += timer.elapsed();
                    lazy_checked += 1;
                    assert_eq!(
                        exists, result.buildable,
                        "membership disagreement on candidate {checked}"
                    );
                }
                if decision == Decision::Impossible {
                    assert!(!result.buildable);
                    checked_rejected += 1;
                }
                if cross_check {
                    // Compare to the legacy concrete graph and bitmap on the
                    // same rows, including the same inventory optimization.
                    assert!(candidate.ilc_dependency_checked());
                    let original = *candidate;
                    let timer = Instant::now();
                    let baseline = super::super::with_pc_placement_dependency_reference(|| {
                        use super::super::standard_bag_coverage::StandardBagCoverage;
                        StandardBagCoverage::with_concrete_factorized_reference(|| {
                            verify_candidate(
                                &problem,
                                &catalog,
                                &original,
                                target,
                                &mut reference_workspace,
                                &mut reference_evaluator,
                                CandidateWitnessMode::Disabled,
                                false,
                                0,
                                &control,
                            )
                            .unwrap()
                        })
                    });
                    reference_time += timer.elapsed();
                    let validation = Instant::now();
                    reference_graph_nodes += baseline.graph_nodes;
                    reference_words += baseline.coverage_product_words;
                    assert_eq!(result.buildable, baseline.buildable);
                    assert_eq!(result.witness_pattern_id, baseline.witness_pattern_id);
                    assert_eq!(result.count_complete, baseline.count_complete);
                    let symbolic = result
                        .symbolic_coverage_root
                        .map(|root| workspace.materialize_standard_bag_root(root).unwrap());
                    assert!(symbolic.is_none() || result.covered_patterns.is_none());
                    assert!(baseline.symbolic_coverage_root.is_none());
                    assert!(
                        symbolic.as_ref().or(result.covered_patterns.as_ref())
                            == baseline.covered_patterns.as_ref(),
                        "queue disagreement on candidate {checked}"
                    );
                    validation_time += validation.elapsed();
                }
                if let Some(root) = result.symbolic_coverage_root {
                    symbolic_rows += 1;
                    let union = Instant::now();
                    workspace.merge_standard_bag_coverage(root).unwrap();
                    union_time += union.elapsed();
                }
                checked += 1;
                found += usize::from(result.buildable);
                graph_nodes += result.graph_nodes;
                product_words += result.coverage_product_words;
            }
        }
        // Compare the same raw ordinal window, including a possible partial
        // final rejected subtree. Keep neither a leaf vector nor a digest.
        while marked.prefix.raw_candidates < skipped.prefix.raw_candidates.min(compare) {
            let FamilyEnumerationAdvance::Candidate(left) =
                marked.next_physical_candidate(&catalog).unwrap()
            else {
                panic!("MarkCandidates ended before the sampled ordinal")
            };
            if let FamilyEnumerationAdvance::Candidate(right) = &step {
                assert!(!left.physical_prefix_impossible());
                assert!(!right.physical_prefix_impossible());
                assert_eq!(
                    marked.prefix.last_original_ordinal,
                    skipped.prefix.last_original_ordinal
                );
                assert_eq!(left.target_index, right.target_index);
                assert_eq!(left.identity, right.identity);
                assert_eq!(left.row_ids(), right.row_ids());
                compared_survivors += 1;
            } else {
                assert!(left.physical_prefix_impossible());
            }
        }
        if matches!(step, FamilyEnumerationAdvance::Complete) {
            break;
        }
    }
    let check = checking.elapsed()
        - verification
        - lazy_time
        - reference_time
        - cut_time
        - validation_time
        - union_time;
    let terminal = Instant::now();
    let final_coverage = workspace.materialize_standard_bag_coverage().unwrap();
    let final_count = final_coverage.as_ref().map(|c| c.count_ones());
    let terminal = terminal.elapsed();
    let queue_digest = final_coverage.as_ref().map(|c| {
        use sha2::{Digest, Sha256};
        let mut sha = Sha256::new();
        for w in c.words() {
            sha.update(w.to_le_bytes());
        }
        format!("{:x}", sha.finalize())
    });
    let stats = skipped.prefix.stats;
    assert_eq!(skipped.prefix.raw_candidates, raw);
    assert_eq!(stats.skipped_candidates + stats.emitted_candidates, raw);
    assert_eq!(rejects.iter().sum::<usize>(), stats.negative_prefixes);
    assert_eq!(
        rejected_leaves.iter().sum::<usize>(),
        stats.skipped_candidates
    );
    assert_eq!(marked.prefix.raw_candidates, compare);
    assert_eq!(
        compared_survivors + marked.prefix.stats.certified_candidates,
        compare
    );
    if compare == raw {
        assert_eq!(compared_survivors, stats.emitted_candidates);
        assert!(matches!(
            marked.next_physical_candidate(&catalog).unwrap(),
            FamilyEnumerationAdvance::Complete
        ));
    }
    eprintln!(
        "p1p7p7_completed_subtree_diagnostic {}",
        serde_json::json!({
            "expanded_node_budget": budget,
            "expanded_nodes": compiler.expanded_nodes,
            "open_frames_at_stop": open_frames,
            "compiler_complete": open_frames == 0,
            "family_nodes": marked.family.node_count(),
            "memo_entries": compiler.residual_memo.entry_count,
            "component_compositions": compiler.component_compositions,
            "setup_ms": setup.as_secs_f64() * 1000.0,
            "compile_ms": compile.as_secs_f64() * 1000.0,
            "seal_and_count_ms": seal.as_secs_f64() * 1000.0,
            "instrumented_stream_check_ms": check.as_secs_f64() * 1000.0,
            "target_nested_bytes": bytes,
            "sample_raw_leaves": raw,
            "grounded_cut": {
                "budget":cut_budget, "candidates":stats.emitted_candidates, "rejected":cut_rejected,
                "unknown":cut_unknown, "rejected_in_verified_sample":checked_rejected,
                "elapsed_ms":cut_time.as_secs_f64()*1000.0
            },
            "lazy_membership": {
                "checked":lazy_checked, "elapsed_ms":lazy_time.as_secs_f64()*1000.0,
                "prefixes":lazy_work.represented_prefixes, "reverse_queries":lazy_work.target_operations,
                "projected_locks":lazy_work.projected_locks, "reverse_calls":lazy_work.pose.attempted_relations
            },
            "reference": {
                "enabled":cross_check, "elapsed_ms":reference_time.as_secs_f64()*1000.0,
                "graph_nodes":reference_graph_nodes, "coverage_product_words":reference_words
            },
            "verification": {
                "symbolic_rows":symbolic_rows, "symbolic_union_ms":union_time.as_secs_f64()*1000.0,
                "terminal_ms":terminal.as_secs_f64()*1000.0, "terminal_covered":final_count, "terminal_sha256":queue_digest, "cache_workers":workers,
                "first_survivors":checked, "buildable":found, "elapsed_ms":verification.as_secs_f64()*1000.0,
                "graph_nodes":graph_nodes,"coverage_product_words":product_words
            },
            "dependency": {
                "checks": stats.dependency_checks, "rejected_subtrees": rejects[0],
                "rejected_leaves": rejected_leaves[0], "largest_weight": largest_rejection[0]
            },
            "first_clear_after_dependency": {
                "checks": stats.first_clear_checks, "rejected_subtrees": rejects[1],
                "rejected_leaves": rejected_leaves[1], "largest_weight": largest_rejection[1]
            },
            "surviving_leaves": stats.emitted_candidates,
            "compared_raw_leaves": compare,
            "ordered_survivors_compared": compared_survivors
        })
    );
}

#[cfg(feature = "placement-dependency-pc")]
#[test]
fn complete_geometry_keeps_a_t_kick_unlocked_by_placing_o_first() {
    use super::super::{
        grounded_cut::{decide, Decision},
        supply_cut::SupplyCut,
        symbolic_prefix_orders::SymbolicPrefixOrders,
    };
    use crate::reachability_reference::reference_spawn_lock_anchors;
    use clearra_rules::{kicks::KickTableProfileId, profile::builtin_rules::srs};
    use PieceKind::{L, O, T};

    // O supplies (1,1), blocking Right -> Zero's first kick. (4,1) blocks
    // the second. The third lands T at (2,0), clearing row zero before L.
    let initial = 0x3e0f_c3e3;
    let o_cells = 0x0030_0c00;
    let profile = KickTableProfileId::Srs90;
    for (board, reachable) in [(initial, false), (initial | o_cells, true)] {
        let anchors = reference_spawn_lock_anchors(10, 3, board, T, profile).unwrap();
        assert_eq!(anchors[0] & (1 << 2) != 0, reachable);
    }
    let (catalog, mut search) =
        geometry_fixture(3, initial, srs(), PhysicalPrefixMode::SkipSubtrees);
    let mut expected = [(O, o_cells), (T, 0x201c), (L, 0x01c0_1000)]
        .map(|(piece, mask)| catalog.skeleton_id(piece, mask).unwrap());
    expected.sort_unstable();
    let control = ExecutionControl::default();
    let mut found = 0;
    loop {
        let candidate = match search.advance(&catalog) {
            GeometryAdvance::Pending => continue,
            GeometryAdvance::Candidate(c) if c.row_ids() == expected => c,
            GeometryAdvance::Candidate(_) => continue,
            GeometryAdvance::Complete => break,
            GeometryAdvance::ResourceIncomplete(reason) => panic!("{reason}"),
        };
        assert!(!candidate.physical_prefix_impossible());
        // Exercise the same relaxation at a miniature bag boundary.
        // Both a small budget and a feasible relaxed order must admit
        // this candidate to exact kick verification.
        let cut = SupplyCut::distinct(2);
        assert_eq!(
            decide(&catalog, &candidate, cut, true, 1).0,
            Decision::Unknown
        );
        assert_eq!(
            decide(&catalog, &candidate, cut, true, 128).0,
            Decision::Possible
        );
        let orders = SymbolicPrefixOrders::compile_product_with_workspace(
            &catalog,
            &candidate,
            profile,
            &control,
            &mut Default::default(),
            &mut Default::default(),
            0,
        )
        .unwrap();
        assert!(!orders.live_operations_after(0).any(|(_, p)| p == T));
        let mut prefix = 0;
        for piece in [O, T, L] {
            let (op, _) = orders
                .live_operations_after(prefix)
                .find(|&(_, p)| p == piece)
                .unwrap();
            prefix |= 1 << op;
        }
        assert_eq!(prefix, orders.terminal_prefix());
        found += 1;
    }
    assert_eq!(found, 1);
}

#[cfg(all(
    feature = "local-search-ab",
    feature = "parallel",
    feature = "placement-dependency-pc",
    target_pointer_width = "64",
    not(target_family = "wasm")
))]
#[path = "geometry_membership_probe.rs"]
mod probe;

#[cfg(all(
    feature = "local-search-ab",
    feature = "parallel",
    feature = "placement-dependency-pc",
    feature = "wasm-stage-profiling",
    target_pointer_width = "64",
    not(target_family = "wasm")
))]
#[path = "geometry_parallel_probe.rs"]
mod parallel_probe;

#[test]
fn stream_geometry_preserves_authorized_raw_ordinals_and_bounded_cache() {
    for initial in [0x3c0f_03c0f, 0x90_747d_83e5] {
        let (catalog, raw) = mixed_fixture(initial, PhysicalPrefixMode::Disabled);
        let targets = raw.compiler.as_ref().unwrap().targets.clone();
        let run = |stream: bool| {
            let compiler =
                FamilyCompiler::try_new(catalog.required_cells(), targets.clone()).unwrap();
            let budget =
                ResidualMemo::bucket_count(compiler.target_depth) * core::mem::size_of::<u32>();
            let mut search = GeometrySearch {
                compiler: Some(compiler),
                resource_authoritative: true,
                ..GeometrySearch::empty()
            };
            let mut rows = Vec::new();
            let mut steps = 0;
            loop {
                steps += 1;
                let advance = if stream {
                    search.advance_stream(&catalog)
                } else {
                    search.advance(&catalog)
                };
                if steps == 1 {
                    let compiler = search.compiler.as_ref().unwrap();
                    assert_eq!(!compiler.residual_memo.direct.is_empty(), stream);
                    assert!(
                        compiler.residual_memo.retained_bytes()
                            + compiler.next_piece_masks.capacity()
                            <= budget
                    );
                }
                match advance {
                    GeometryAdvance::Pending => {}
                    GeometryAdvance::Candidate(candidate) => {
                        rows.push(record(
                            search.candidate_ordinal(rows.len()).unwrap(),
                            &candidate,
                        ));
                    }
                    GeometryAdvance::Complete => break,
                    GeometryAdvance::ResourceIncomplete(reason) => panic!("{reason}"),
                }
            }
            (rows, steps, search.expanded_nodes())
        };
        let (rows, steps, nodes) = run(false);
        let (other, fast_steps, fast_nodes) = run(true);
        assert!(!rows.is_empty());
        assert_eq!(rows, other);
        assert!(fast_steps < steps);
        assert!(fast_nodes <= nodes);
    }
}
