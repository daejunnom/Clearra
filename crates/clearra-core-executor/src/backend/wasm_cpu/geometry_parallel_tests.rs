use clearra_core_domain::{
    execution_cancellation::{ExecutionCancellationToken, ExecutionControl},
    pc::pc_target::PcTarget,
};
use clearra_objectives::policy::objective_policy::ObjectivePolicy;
use clearra_pc_graph::request::{OpeningPcSearchQuery, PcHoldPolicy, PcQueueInput};
use clearra_problem::{ProblemCompiler, SearchProblem};

use super::{
    catalog::GeometryCatalog,
    geometry::{GeometryAdvance, GeometrySearch, ParallelGeometryPreparation},
};

#[test]
fn split_family_traversal_matches_serial_geometry_on_small_search() {
    assert_serial_and_partitioned_geometry_match(
        problem_for(
            PcTarget::two_lines(),
            PcQueueInput::default(),
            PcHoldPolicy::Disabled,
        ),
        4,
    );
}

#[test]
#[ignore = "full P7P4 geometry traversal equivalence"]
fn split_family_traversal_matches_serial_p7p4_geometry_exactly() {
    let problem = empty_four_line_p7p4_problem();
    assert_serial_and_partitioned_geometry_match(problem, 4);
}

fn assert_serial_and_partitioned_geometry_match(problem: SearchProblem, workers: usize) {
    let catalog = GeometryCatalog::compile(&problem).expect("geometry catalog");
    let control = ExecutionControl::new(ExecutionCancellationToken::new());

    let mut serial = geometry_for(&problem, &catalog);
    let mut expected = Vec::new();
    collect_identities(&mut serial, &catalog, &mut expected);
    expected.sort_unstable();
    expected.dedup();
    let serial_count = serial
        .candidate_family_count()
        .expect("serial family path count");
    drop(serial);

    let prepared = geometry_for(&problem, &catalog)
        .prepare_parallel(&catalog, &control, workers, |count, requested| {
            assert_eq!(count, serial_count);
            requested.min(count.min(usize::MAX as u128) as usize)
        })
        .expect("partitioned family compile");
    let ParallelGeometryPreparation::Ready {
        plan,
        balanced_workers,
    } = prepared
    else {
        panic!("family has independent traversal partitions");
    };
    assert_eq!(
        balanced_workers,
        workers.min(serial_count.min(usize::MAX as u128) as usize)
    );
    let partition_count = plan
        .searches
        .iter()
        .map(|search| {
            search
                .candidate_family_count()
                .expect("partition path count")
        })
        .sum::<u128>();
    assert_eq!(partition_count, serial_count);
    let mut actual = Vec::with_capacity(expected.len());
    for mut search in plan.searches {
        collect_identities(&mut search, &catalog, &mut actual);
    }
    // Only the serial reference is a set. Sorting the actual traversal
    // without deduplication still exposes duplicate partition emissions.
    actual.sort_unstable();
    assert_eq!(actual.len(), expected.len(), "partition candidate count");
    for (index, (a, b)) in actual.iter().zip(&expected).enumerate() {
        assert_eq!(a, b, "different normalized identity at index {index}");
    }
}

fn empty_four_line_p7p4_problem() -> SearchProblem {
    problem_for(
        PcTarget::four_lines(),
        PcQueueInput::standard_7_bag(),
        PcHoldPolicy::EnabledEmpty,
    )
}

fn problem_for(target: PcTarget, queue: PcQueueInput, hold_policy: PcHoldPolicy) -> SearchProblem {
    let query = OpeningPcSearchQuery::new(target)
        .with_queue(queue)
        .with_hold_policy(hold_policy)
        .with_objective(ObjectivePolicy::unique());
    ProblemCompiler::compile_opening_pc(&query).expect("four-line problem")
}

fn geometry_for(problem: &SearchProblem, catalog: &GeometryCatalog) -> GeometrySearch {
    let universe = problem
        .piece_source()
        .materialized_universe()
        .expect("materialized standard-bag universe");
    let target_piece_count = catalog.required_cells().count_ones() as usize / 4;
    let hold_enabled = problem.supply().hold_enabled();
    let family = universe.packing_multiset_family_for_execution(
        target_piece_count,
        problem.initial_hold(),
        hold_enabled,
        super::packing_hold_projection(problem),
    );
    if target_piece_count == 10 {
        assert_eq!(family.groups().len(), if hold_enabled { 140 } else { 35 });
        assert!(family.groups().iter().all(|group| {
            let counts = group.key().counts();
            group.key().total_count() == 10 && counts.iter().all(|count| *count <= 2)
        }));
    }
    GeometrySearch::new(universe, &family, catalog.required_cells(), false)
        .expect("geometry search")
}

// Both fixtures share a fixed initial board within each comparison. A
// skeleton number identifies (piece, cells) exactly in this one catalog.
// Pack up to ten normalized placements in 120 bits plus a length prefix.
// No hash or traversal-specific candidate ordinal participates in equality.
fn collect_identities(
    search: &mut GeometrySearch,
    catalog: &GeometryCatalog,
    identities: &mut Vec<u128>,
) {
    assert!(catalog.skeleton_count() <= 1 << 12);
    loop {
        match search.advance(catalog) {
            GeometryAdvance::Pending => {}
            GeometryAdvance::Candidate(candidate) => {
                let id = candidate.identity;
                assert_eq!(id.initial_board_mask(), catalog.initial_board());
                let n = id.placement_count();
                assert!(n <= 10);
                let mut key = n as u128;
                for i in 0..n {
                    let p = id.placement(i).expect("normalized placement");
                    let row = catalog
                        .skeleton_id(p.piece(), p.cells_mask())
                        .expect("catalog row");
                    key = (key << 12) | u128::from(row);
                }
                identities.push(key);
            }
            GeometryAdvance::Complete => return,
            GeometryAdvance::ResourceIncomplete(reason) => {
                panic!("geometry traversal incomplete: {reason}")
            }
        }
    }
}
