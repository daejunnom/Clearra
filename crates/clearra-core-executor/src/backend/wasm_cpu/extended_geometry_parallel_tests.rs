use super::super::{checked_compiler_completion_future_bytes, ExtendedFamilyCompiler};
use super::*;
use crate::backend::wasm_cpu::{extended_geometry::ExtendedGeometryAdvance, piece_index};
use clearra_core_domain::{board::standard_pc_board::Board256Mask, piece::piece_kind::PieceKind};
use clearra_pc_graph::request::{
    PcCountPolicy, PcExecutionPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow,
};
use clearra_problem::{BuildProbabilityField, ProblemCompiler, SearchProblem};
use clearra_supply::queue::fixed_sequence::FixedSequence;

fn fixture(
    height: u8,
) -> (
    SearchProblem,
    ExtendedInverseCatalog,
    ExtendedGeometrySearch,
) {
    let (problem, catalog, mut geometry) = uncompiled_fixture(height);
    for _ in 0..100_000 {
        if !geometry.is_compiling() {
            break;
        }
        assert!(matches!(
            geometry.advance(&catalog),
            ExtendedGeometryAdvance::Pending
        ));
    }
    assert!(
        !geometry.is_compiling(),
        "the two-solution fixture is bounded, not a large empty-height run"
    );
    (problem, catalog, geometry)
}

fn uncompiled_fixture(
    height: u8,
) -> (
    SearchProblem,
    ExtendedInverseCatalog,
    ExtendedGeometrySearch,
) {
    let mut holes = Board256Mask::EMPTY;
    for y in 0..4 {
        for x in 0..4 {
            holes = holes.union(Board256Mask::singleton(y * 10 + x).unwrap());
        }
    }
    let tail_start = if height == 7 { 3 } else { 4 };
    for y in tail_start..u16::from(height) {
        let column = 5 + (y - tail_start) / 4;
        holes = holes.union(Board256Mask::singleton(y * 10 + column).unwrap());
    }
    fixed_fixture(height, holes, 0)
}

fn fixed_fixture(
    height: u8,
    holes: Board256Mask,
    o_count: usize,
) -> (
    SearchProblem,
    ExtendedInverseCatalog,
    ExtendedGeometrySearch,
) {
    let pieces = holes.count_ones() as usize / 4;
    let initial = Board256Mask::all_cells(u16::from(height) * 10)
        .unwrap()
        .without(holes);
    let mut queue = vec![PieceKind::I; pieces];
    queue[..o_count].fill(PieceKind::O);
    let query = PcScenarioQuery::new(
        PcScenarioBoard::standard_10_from_words(u16::from(height), initial.words()).unwrap(),
        PcQueueInput::fixed_sequence(FixedSequence::new(queue)),
        PieceWindow::new(pieces),
    )
    .with_rule(clearra_rules::profile::builtin_rules::srs_plus())
    .with_exact_pieces(Some(pieces))
    .with_allow_hold(false)
    .with_min_remaining_queue(0)
    .with_count_policy(PcCountPolicy::CountUnique)
    .with_execution_policy(PcExecutionPolicy::default().with_workers(1));
    let problem = ProblemCompiler::compile_scenario_pc_tiling(&query).unwrap();
    let field =
        BuildProbabilityField::from_words_preserving_height(height, initial.words(), holes.words())
            .unwrap();
    let catalog = ExtendedInverseCatalog::compile_bounded(field, 100_000).unwrap();
    let universe = problem.piece_source().materialized_universe().unwrap();
    let family = universe.packing_multiset_family_for_execution(
        pieces,
        problem.initial_hold(),
        false,
        crate::backend::wasm_cpu::packing_hold_projection(&problem),
    );
    let geometry = ExtendedGeometrySearch::new(universe, &family, &catalog).unwrap();
    (problem, catalog, geometry)
}

fn replay(source: &ExtendedFamilyEnumerator) -> ExtendedFamilyEnumerator {
    ExtendedFamilyEnumerator {
        targets: Arc::clone(&source.targets),
        family: Arc::clone(&source.family),
        tasks: source.tasks.clone(),
        rows: source.rows,
        target_depth: source.target_depth,
        prefix: Some(Default::default()),
        task_memory_limit: None,
        refused_task_bytes: None,
    }
}

fn rows(
    mut enumerator: ExtendedFamilyEnumerator,
    catalog: &ExtendedInverseCatalog,
) -> Vec<Vec<u32>> {
    let mut rows = Vec::new();
    while let Some(candidate) = enumerator.next_candidate(catalog).unwrap() {
        rows.push(candidate.row_ids().to_vec());
    }
    rows
}

#[test]
fn extended_bounded_geometry_constructor_and_step_refuse_before_dag_or_memo_growth() {
    let (problem, catalog, _) = fixture(24);
    let universe = problem.piece_source().materialized_universe().unwrap();
    let family = universe.packing_multiset_family_for_execution(
        catalog.required_cells().count_ones() as usize / 4,
        problem.initial_hold(),
        false,
        crate::backend::wasm_cpu::packing_hold_projection(&problem),
    );
    let bound = ExecutionMemoryBound::unbounded_for_problem(&problem).unwrap();
    let tiny = bound.with_cap(1).unwrap();
    assert!(matches!(
        ExtendedGeometrySearch::new_bounded(universe, &family, &catalog, tiny, 0),
        Err(WasmExactSearchError::ResourceAdmission(_))
    ));
    let mut geometry = ExtendedGeometrySearch::new(universe, &family, &catalog).unwrap();
    let before = geometry.retained_bytes();
    assert!(matches!(
        geometry.advance_bounded(&catalog, None, tiny, 0),
        Err(WasmExactSearchError::ResourceAdmission(_))
    ));
    assert_eq!(geometry.expanded_nodes(), 0);
    assert_eq!(geometry.candidate_count(), 0);
    assert_eq!(geometry.retained_bytes(), before);
}

#[test]
fn extended_bounded_geometry_refuses_final_count_table_before_owner_transition() {
    let (problem, catalog, mut geometry) = fixture(24);
    let enumerator = geometry.enumerator.take().unwrap();
    let root = enumerator.tasks[0].family;
    let mut compiler =
        ExtendedFamilyCompiler::new(catalog.required_cells(), enumerator.targets.to_vec());
    compiler.stack.clear();
    compiler.root_family = root;
    compiler.family = Arc::try_unwrap(enumerator.family).unwrap();
    let future = checked_compiler_completion_future_bytes(
        compiler.family.node_count(),
        compiler.targets.len(),
    )
    .unwrap();
    geometry.compiler = Some(compiler);
    geometry.candidate_family_count = None;
    let before = geometry.retained_bytes();
    let cap = (before as u128).checked_add(future).unwrap() - 1;
    let bound = ExecutionMemoryBound::unbounded_for_problem(&problem)
        .unwrap()
        .with_cap(cap)
        .unwrap();
    assert!(matches!(
        geometry.advance_bounded(&catalog, None, bound, 0),
        Err(WasmExactSearchError::ResourceAdmission(_))
    ));
    assert!(geometry.compiler.is_some());
    assert!(geometry.enumerator.is_none());
    assert!(geometry.candidate_family_count.is_none());
    assert_eq!(geometry.retained_bytes(), before);
}

#[test]
fn extended_bounded_geometry_matches_the_exact_unbounded_family() {
    let (problem, catalog, baseline) = fixture(24);
    let expected = rows(baseline.enumerator.unwrap(), &catalog);
    let universe = problem.piece_source().materialized_universe().unwrap();
    let family = universe.packing_multiset_family_for_execution(
        catalog.required_cells().count_ones() as usize / 4,
        problem.initial_hold(),
        false,
        crate::backend::wasm_cpu::packing_hold_projection(&problem),
    );
    let bound = ExecutionMemoryBound::unbounded_for_problem(&problem)
        .unwrap()
        .with_cap(64 * 1024 * 1024)
        .unwrap();
    let mut geometry =
        ExtendedGeometrySearch::new_bounded(universe, &family, &catalog, bound, 0).unwrap();
    let mut actual = Vec::new();
    let mut complete = false;
    for _ in 0..100_000 {
        match geometry.advance_bounded(&catalog, None, bound, 0).unwrap() {
            ExtendedGeometryAdvance::Pending => {}
            ExtendedGeometryAdvance::Candidate(candidate) => {
                actual.push(candidate.row_ids().to_vec())
            }
            ExtendedGeometryAdvance::Complete => {
                complete = true;
                break;
            }
            ExtendedGeometryAdvance::ResourceIncomplete(reason) => {
                panic!("bounded exact family incomplete: {reason}")
            }
        }
    }
    assert!(complete);
    assert_eq!(actual, expected);
}

#[test]
fn extended_parallel_real_family_preserves_disjoint_ordered_intervals_and_shared_owners() {
    for height in [7, 8, 12, 24] {
        for partitions in [1, 2, 11] {
            let (problem, catalog, mut geometry) = fixture(height);
            let enumerator = geometry.enumerator.as_ref().unwrap();
            let serial = rows(replay(enumerator), &catalog);
            assert_eq!(serial.len(), 2);
            let bound = ExecutionMemoryBound::unbounded_for_problem(&problem).unwrap();
            let live = geometry.retained_bytes() as u128 + catalog.retained_bytes() as u128;
            let mut plan = geometry
                .take_parallel_plan(partitions, bound, live)
                .unwrap()
                .unwrap();
            assert_eq!(plan.branches.len(), partitions.min(2));
            let shared_bytes = plan.shared_retained_bytes();
            let mut actual = Vec::new();
            let mut ordinal = 0_u128;
            for branch in &mut plan.branches {
                assert!(Arc::ptr_eq(&branch.enumerator.family, &plan.family));
                assert!(Arc::ptr_eq(&branch.enumerator.targets, &plan.targets));
                assert_eq!(branch.first_ordinal, ordinal);
                let before = actual.len();
                while let Some(candidate) = branch.next_candidate(&catalog, bound, 0).unwrap() {
                    actual.push(candidate.row_ids().to_vec());
                }
                assert_eq!((actual.len() - before) as u128, branch.candidate_count);
                ordinal += branch.candidate_count;
            }
            assert_eq!(actual, serial);
            assert_eq!(plan.shared_retained_bytes(), shared_bytes);
            geometry
                .complete_parallel_enumeration(actual.len())
                .unwrap();
            assert_eq!(geometry.candidate_count(), 2);
        }
    }
}

fn sixty_row_product_fixture() -> (
    SearchProblem,
    ExtendedInverseCatalog,
    ExtendedGeometrySearch,
    u32,
) {
    let (problem, catalog, mut geometry) = fixture(24);
    let mut target = geometry.enumerator.as_ref().unwrap().targets[0].clone();
    target.counts = [0; 7];
    target.counts[piece_index(PieceKind::I)] = 60;
    let ids = catalog
        .skeletons()
        .iter()
        .enumerate()
        .filter(|(_, row)| row.piece == PieceKind::I)
        .take(2)
        .map(|(id, _)| id as u32)
        .collect::<Vec<_>>();
    // This is a traversal-capacity oracle, not a claim that repeated catalog
    // rows constitute a legal PC. Physical exact-cover parity is tested above.
    let mut family = GeometrySolutionFamily::new();
    let a = family.append(ids[0], FAMILY_EMPTY).unwrap();
    let a = family.append(ids[0], a).unwrap();
    let b = family.append(ids[1], FAMILY_EMPTY).unwrap();
    let b = family.append(ids[1], b).unwrap();
    let union = family.union(a, b).unwrap();
    let pair = family.product(union, union).unwrap();
    let mut root = family.product(pair, pair).unwrap();
    for _ in 0..52 {
        root = family.append(ids[0], root).unwrap();
    }
    geometry.enumerator = Some(ExtendedFamilyEnumerator::new(
        vec![target],
        family,
        root,
        60,
    ));
    geometry.candidate_family_count = Some(16);
    (problem, catalog, geometry, ids[0])
}

#[test]
fn extended_parallel_product_splits_preserve_sixty_row_prefix_and_continuations() {
    let (problem, catalog, mut geometry, prefix_id) = sixty_row_product_fixture();
    let enumerator = geometry.enumerator.as_ref().unwrap();
    let serial = rows(replay(enumerator), &catalog);
    assert_eq!(serial.len(), 16);
    let bound = ExecutionMemoryBound::unbounded_for_problem(&problem).unwrap();
    let mut plan = geometry.take_parallel_plan(11, bound, 0).unwrap().unwrap();
    assert_eq!(plan.branches.len(), 11);
    let mut actual = Vec::new();
    let mut ordinal = 0_u128;
    for branch in &mut plan.branches {
        assert_eq!(branch.first_ordinal, ordinal);
        let before = actual.len();
        while let Some(candidate) = branch.next_candidate(&catalog, bound, 0).unwrap() {
            assert_eq!(candidate.row_ids().len(), 60);
            assert_eq!(&candidate.row_ids()[..52], &[prefix_id; 52]);
            actual.push(candidate.row_ids().to_vec());
        }
        assert_eq!((actual.len() - before) as u128, branch.candidate_count);
        ordinal += branch.candidate_count;
    }
    assert_eq!(ordinal, 16);
    assert_eq!(actual, serial);
}

#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
#[test]
fn extended_parallel_cooperative_preparation_budgets_real_and_sixty_row_ordinal_splits() {
    use super::cooperative::{Preparation, PreparationStatus};
    use clearra_core_domain::execution_cancellation::ExecutionControl;

    for (problem, catalog, baseline, unconsumed, partitions, minimum_yields) in [
        {
            let (problem, catalog, baseline) = fixture(24);
            let (_, _, unconsumed) = uncompiled_fixture(24);
            (problem, catalog, baseline, unconsumed, 2, 10)
        },
        {
            let (problem, catalog, baseline, _) = sixty_row_product_fixture();
            let (_, _, unconsumed, _) = sixty_row_product_fixture();
            (problem, catalog, baseline, unconsumed, 11, 60)
        },
    ] {
        let serial = rows(baseline.enumerator.unwrap(), &catalog);
        let bound = ExecutionMemoryBound::unbounded_for_problem(&problem).unwrap();
        let outside = catalog.retained_bytes() as u128;
        let control = ExecutionControl::default();
        let catalog = Arc::new(catalog);
        let mut prep = Preparation::new(unconsumed, Arc::clone(&catalog), partitions).unwrap();
        assert_eq!(
            prep.advance(None, bound, outside, 0, &control).unwrap(),
            (PreparationStatus::Pending, 0)
        );
        let mut yields = 0;
        let finished = (0..10_000).any(|_| {
            let (status, used) = prep.advance(None, bound, outside, 1, &control).unwrap();
            assert_eq!(used, 1, "every nonterminal call spends only its own credit");
            match status {
                PreparationStatus::Ready => true,
                PreparationStatus::Pending => {
                    yields += 1;
                    false
                }
                other => panic!("unexpected parallel preparation outcome: {other:?}"),
            }
        });
        assert!(finished && yields > minimum_yields);
        let (mut geometry, plan) = prep.into_result().unwrap();
        let mut plan = plan.expect("nonempty family plan");
        assert_eq!(plan.branches.len(), partitions);
        assert_eq!(plan.candidate_count, serial.len() as u128);
        let mut actual = Vec::new();
        let mut ordinal = 0;
        for branch in &mut plan.branches {
            assert!(Arc::ptr_eq(&branch.enumerator.family, &plan.family));
            assert!(Arc::ptr_eq(&branch.enumerator.targets, &plan.targets));
            assert_eq!(branch.first_ordinal, ordinal);
            let before = actual.len();
            while let Some(candidate) = branch.next_candidate(&catalog, bound, 0).unwrap() {
                actual.push(candidate.row_ids().to_vec());
            }
            assert_eq!((actual.len() - before) as u128, branch.candidate_count);
            ordinal += branch.candidate_count;
        }
        assert_eq!(actual, serial);
        geometry
            .complete_parallel_enumeration(actual.len())
            .unwrap();
    }
}

#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
#[test]
fn extended_parallel_cooperative_preparation_withholds_plan_on_cancellation_or_refusal() {
    use super::cooperative::{Preparation, PreparationStatus};
    use clearra_core_domain::execution_cancellation::{
        ExecutionCancellationToken, ExecutionControl,
    };

    let (problem, catalog, geometry, _) = sixty_row_product_fixture();
    let bound = ExecutionMemoryBound::unbounded_for_problem(&problem).unwrap();
    let token = ExecutionCancellationToken::new();
    let handle = token.handle();
    let control = ExecutionControl::new(token);
    let outside = catalog.retained_bytes() as u128;
    let catalog = Arc::new(catalog);
    let mut prep = Preparation::new(geometry, Arc::clone(&catalog), 11).unwrap();
    assert_eq!(
        prep.advance(None, bound, outside, 5, &control).unwrap(),
        (PreparationStatus::Pending, 5)
    );
    handle.cancel();
    assert_eq!(
        prep.advance(None, bound, outside, 1, &control).unwrap(),
        (PreparationStatus::Cancelled, 0)
    );
    assert!(prep.into_result().is_err());

    let (_, _, geometry, _) = sixty_row_product_fixture();
    let mut prep = Preparation::new(geometry, catalog, 11).unwrap();
    let control = ExecutionControl::default();
    assert!(matches!(
        prep.advance(None, bound.with_cap(1).unwrap(), outside, 1, &control),
        Err(WasmExactSearchError::ResourceAdmission(_))
    ));
    assert!(prep.into_result().is_err());
}

#[test]
fn extended_parallel_plan_refuses_memory_before_transfer_and_preserves_serial_state() {
    let (problem, catalog, mut geometry) = fixture(8);
    let bound = ExecutionMemoryBound::unbounded_for_problem(&problem)
        .unwrap()
        .with_cap(1)
        .unwrap();
    assert!(matches!(
        geometry.take_parallel_plan(11, bound, 0),
        Err(WasmExactSearchError::ResourceAdmission(_))
    ));
    assert!(geometry.enumerator.is_some());
    assert_eq!(geometry.candidate_count(), 0);
    let mut count = 0;
    loop {
        match geometry.advance(&catalog) {
            ExtendedGeometryAdvance::Candidate(_) => count += 1,
            ExtendedGeometryAdvance::Complete => break,
            _ => panic!("the completed exact family remains serially consumable after refusal"),
        }
    }
    assert_eq!(count, 2);
}

#[test]
fn extended_parallel_plan_refuses_a_consumed_root_and_private_traversal_overcommit() {
    let (problem, catalog, mut geometry) = fixture(8);
    assert!(matches!(
        geometry.advance(&catalog),
        ExtendedGeometryAdvance::Candidate(_)
    ));
    let bound = ExecutionMemoryBound::unbounded_for_problem(&problem).unwrap();
    assert!(geometry.take_parallel_plan(2, bound, 0).is_err());
    let (_, _, mut unconsumed) = fixture(8);
    let mut plan = unconsumed.take_parallel_plan(1, bound, 0).unwrap().unwrap();
    let tiny = bound.with_cap(1).unwrap();
    assert!(matches!(
        plan.branches[0].next_candidate(&catalog, tiny, 0),
        Err(WasmExactSearchError::ResourceAdmission(_))
    ));
}

#[test]
fn split_prefix_stalls_match_leaf_closure_and_sorted_digest() {
    use crate::backend::wasm_cpu::{
        extended_buildup::ExtendedTilingKey, prefix_dependency::selected_full_height_prefix_stalls,
    };
    // Two O pieces have three pairings of four rows. The isolated column
    // has 35 partitions into two I pieces, including interleaved cycles.
    let mut holes = Board256Mask::EMPTY;
    for y in 0..8 {
        holes = holes.union(Board256Mask::singleton(y * 10 + 8).unwrap());
        if y < 4 {
            for x in 1..=2 {
                holes = holes.union(Board256Mask::singleton(y * 10 + x).unwrap());
            }
        }
    }
    let (problem, catalog, mut geometry) = fixed_fixture(8, holes, 2);
    while geometry.is_compiling() {
        assert!(matches!(
            geometry.advance(&catalog),
            ExtendedGeometryAdvance::Pending
        ));
    }
    let bound = ExecutionMemoryBound::unbounded_for_problem(&problem).unwrap();
    let plan = geometry.take_parallel_plan(11, bound, 0).unwrap().unwrap();
    let mut accepted = 0;
    let mut count = 0;
    for mut branch in plan.branches {
        let mut expected = Vec::new();
        let mut projected = replay(&branch.enumerator);
        branch.enumerator.prefix = Some(Default::default());
        while let Some(candidate) = branch.next_candidate(&catalog, bound, 0).unwrap() {
            let stalled = selected_full_height_prefix_stalls(&catalog, candidate.row_ids());
            assert_eq!(candidate.dependency_stall, Some(stalled));
            if !stalled {
                expected.push(candidate.row_ids().to_vec());
                accepted += 1;
            }
            let key = ExtendedTilingKey::from_candidate(&catalog, &candidate);
            assert_eq!(
                ExtendedTilingKey::discarded_digest(&catalog, candidate),
                key.digest()
            );
            count += 1;
        }
        let mut actual = Vec::new();
        while let Some(candidate) = projected.traverse::<true>(&catalog, |_| Ok(())).unwrap() {
            actual.push(candidate.row_ids().to_vec());
        }
        assert_eq!(actual, expected);
    }
    assert_eq!(count, 105);
    assert!(accepted > 0 && accepted < count);
}

// Kept out of normal test builds. Run the optimized test executable under
// benchmark-search. This projection intentionally has no raw digest or
// probability reducer. With only I and Hold off every live graph satisfies
// the fixed supply. Its live count is not a general-purpose PC result.
#[cfg(feature = "local-search-ab")]
#[test]
#[ignore = "supervised physical projection benchmark"]
fn extended_all_i_physical_projection() {
    use crate::backend::wasm_cpu::extended_buildup::{
        build_extended_order_graph, ExtendedBuildOrderResult, ExtendedBuildOrderWorkspace,
    };
    use clearra_core_domain::execution_cancellation::ExecutionControl;
    use std::time::{Duration, Instant};
    let start = Instant::now();
    for (pieces, raw, expected, expected_live) in [
        (14_u16, 1401_u128, 773, 130),
        (15, 55_569_886, 2478, 152),
        (16, 2_252_420_384_901, 11491, 349),
    ] {
        let height = pieces.div_ceil(2);
        let mut holes = Board256Mask::EMPTY;
        for y in 0..height {
            for x in 2..10 {
                if pieces != 15 || y != height - 1 || x >= 6 {
                    holes = holes.union(Board256Mask::singleton(y * 10 + x).unwrap());
                }
            }
        }
        let begin = Instant::now();
        let (problem, catalog, mut search) = fixed_fixture(height as u8, holes, 0);
        while search.is_compiling() {
            assert!(start.elapsed() < Duration::from_secs(90));
            assert!(matches!(
                search.advance(&catalog),
                ExtendedGeometryAdvance::Pending
            ));
        }
        assert_eq!(search.candidate_family_count(), Some(raw));
        let mut enumerator = search.enumerator.take().unwrap();
        assert!(enumerator.prefix.is_some());
        let mut workspace =
            ExtendedBuildOrderWorkspace::new(10, height as u8, problem.kick_profile().profile_id());
        let control = ExecutionControl::default();
        let (mut survivors, mut live, mut nodes, mut visited) = (0, 0, 0, 0);
        let mut build = Duration::ZERO;
        while let Some(candidate) = enumerator.traverse::<true>(&catalog, |_| Ok(())).unwrap() {
            assert!(start.elapsed() < Duration::from_secs(90));
            assert_eq!(candidate.dependency_stall, Some(false));
            survivors += 1;
            let before = Instant::now();
            let ExtendedBuildOrderResult::Complete {
                graph,
                searched_nodes,
                reachability_states,
                ..
            } = build_extended_order_graph(&catalog, &candidate, &mut workspace, 0, None, &control)
                .unwrap()
            else {
                panic!("incomplete graph")
            };
            live += usize::from(graph.is_live());
            nodes += searched_nodes;
            visited += reachability_states;
            drop(graph);
            build += before.elapsed();
        }
        let all = begin.elapsed();
        eprintln!("I{pieces} raw={raw} survivors={survivors} live={live} nodes={nodes} visited={visited} graph={build:?} rest={:?} total={all:?}", all-build);
        assert_eq!(survivors, expected);
        assert_eq!(live, expected_live);
    }
}
