use clearra_core_domain::piece::piece_kind::PieceKind::{self, I, O, T};
use clearra_pc_graph::request::{PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow};
use clearra_problem::ProblemCompiler;
use clearra_rules::profile::builtin_rules;
use clearra_supply::queue::fixed_sequence::FixedSequence;

use super::super::{place_and_clear, BuildOrderGraph, CandidateMovementProofs};
use super::*;

fn profile_problem(rule: clearra_rules::profile::rule_profile::RuleProfile) -> SearchProblem {
    let query = PcScenarioQuery::new(
        PcScenarioBoard::standard_10(2, 0x0f_ffff & !(0xc03 | 0x300c)),
        PcQueueInput::fixed_sequence(FixedSequence::new(vec![O, O])),
        PieceWindow::new(2),
    )
    .with_exact_pieces(Some(2))
    .with_allow_hold(false)
    .with_rule(rule);
    ProblemCompiler::compile_scenario_pc(&query).unwrap()
}

fn fixture(
    base: u64,
    placements: &[(PieceKind, u64)],
) -> (GeometryCatalog, GeometryCandidate, BuildCompletion) {
    let target = placements.iter().fold(0, |mask, (_, cells)| mask | cells);
    let catalog = GeometryCatalog::compile_build_stage(4, base, target).unwrap();
    let rows: Vec<_> = placements
        .iter()
        .map(|&(piece, cells)| catalog.skeleton_id(piece, cells).unwrap())
        .collect();
    let candidate = GeometryCandidate::from_rows(&catalog, 0, &rows).unwrap();
    let final_board = place_and_clear(10, 4, base | target).0;
    let completion = if final_board == 0 {
        BuildCompletion::ClearToEmpty
    } else {
        BuildCompletion::ExactBoardAfterLineClears(final_board)
    };
    (catalog, candidate, completion)
}

#[test]
fn pose_masks_match_every_concrete_edge_in_bfs_order_before_and_after_closure() {
    // Include a kick-only T pocket, an initially floating O, an I roof
    // that can leave a dead prefix, and an O split by a prior line clear.
    let cases = [
        (0x27f8, vec![(T, 0x807)]),
        (0, vec![(O, 0xc03), (O, 0xc03 << 20)]),
        (0x10, vec![(I, 15), (I, 30 << 10)]),
        (0xfc004, vec![(O, 3 | (3 << 20)), (I, 15 << 10)]),
        (
            0,
            vec![
                (O, 0xc03),
                (O, 0x300c),
                (O, 0xc030),
                (O, 0x300c0),
                (O, 0xc0300),
            ],
        ),
    ];
    let mut dead = 0;
    let mut extra_rotations = 0;
    let mut cleared = 0;
    for rule in [
        builtin_rules::srs(),
        builtin_rules::srs_plus(),
        builtin_rules::srs_x(),
        builtin_rules::jstris_180(),
        builtin_rules::no_kick(),
    ] {
        let problem = profile_problem(rule);
        for (base, placements) in &cases {
            let (catalog, candidate, completion) = fixture(*base, placements);
            for mode in [
                BuildReachabilityMode::GeometryOnly,
                BuildReachabilityMode::GroundedGeometryOnly,
                BuildReachabilityMode::Existing,
            ] {
                let mut old = BuildUpWorkspace::default();
                let mut next = BuildUpWorkspace::default();
                for workspace in [&mut old, &mut next] {
                    workspace.reachability.configure(placements.len());
                    workspace
                        .reachability
                        .configure_kick_profile(problem.kick_profile().profile_id(), false);
                }
                let mut original =
                    CandidateProjection::compile(&catalog, &candidate, &mut old, completion)
                        .unwrap();
                let mut projection =
                    CandidateProjection::compile(&catalog, &candidate, &mut next, completion)
                        .unwrap();
                let graph = BuildOrderGraph::build(
                    &problem,
                    &catalog,
                    &candidate,
                    &mut original,
                    &mut old,
                    false,
                    completion,
                    None,
                    mode,
                    &CandidateMovementProofs::default(),
                )
                .unwrap();
                let deps = PoseDependencies::compile(
                    &problem,
                    &catalog,
                    &candidate,
                    &mut projection,
                    &mut next,
                    completion,
                    mode,
                    None,
                    None,
                    &ExecutionControl::default(),
                )
                .unwrap();
                let queue = &next.graph_subset_queue;
                let ids = &next.graph_subset_node_ids;
                assert_eq!(deps.len(), graph.nodes.len());
                assert_eq!(queue.len(), graph.nodes.len());
                for (index, node) in graph.nodes.iter().enumerate() {
                    assert_eq!(index, ids[usize::from(queue[index])] as usize);
                    assert_eq!(deps.live(index), node.live);
                    assert_eq!(deps.accepting(index), node.accepting());
                    assert_eq!(u32::from(node.depth), queue[index].count_ones());
                    let all: Vec<_> = deps
                        .edges(index, &catalog, &candidate, &projection, queue, ids, false)
                        .collect();
                    assert_eq!(all, graph.edges(index));
                    let live: Vec<_> = deps
                        .edges(index, &catalog, &candidate, &projection, queue, ids, true)
                        .collect();
                    let expected: Vec<_> = graph
                        .edges(index)
                        .iter()
                        .copied()
                        .filter(|edge| graph.nodes[edge.to as usize].live)
                        .collect();
                    assert_eq!(live, expected);
                    for edge in live {
                        assert_eq!(
                            queue[edge.to as usize],
                            queue[index] | (1_u16 << edge.operation_index)
                        );
                        cleared += usize::from(edge.cleared_lines > 0);
                    }
                    dead += usize::from(!node.live);
                    extra_rotations += all
                        .windows(2)
                        .filter(|pair| pair[0].to == pair[1].to)
                        .count();
                }
                assert!(
                    next.graph_nodes.is_empty()
                        && next.graph_edges.is_empty()
                        && next.graph_piece_edges.is_empty()
                );
            }
        }
    }
    assert!(dead > 0 && extra_rotations > 0 && cleared > 0);
}

#[test]
fn pose_restrictions_prune_only_the_requested_rotations_and_their_dead_prefixes() {
    let problem = profile_problem(builtin_rules::srs_plus());
    let (catalog, candidate, completion) = fixture(0, &[(O, 0xc03), (O, 0x300c)]);
    let mut workspace = BuildUpWorkspace::default();
    let mut projection =
        CandidateProjection::compile(&catalog, &candidate, &mut workspace, completion).unwrap();
    let mut deps = PoseDependencies::compile(
        &problem,
        &catalog,
        &candidate,
        &mut projection,
        &mut workspace,
        completion,
        BuildReachabilityMode::GroundedGeometryOnly,
        None,
        None,
        &ExecutionControl::default(),
    )
    .unwrap();
    let queue = &workspace.graph_subset_queue;
    let ids = &workspace.graph_subset_node_ids;
    assert_eq!(queue, &[0, 1, 2, 3]);
    assert_eq!(deps.poses(0), 0xff);
    deps.restrict(1, 0);
    deps.restrict(2, 1 << 3);
    deps.refresh_liveness(queue, ids);
    assert_eq!(deps.poses(0), 0xff);
    assert_eq!(deps.live_poses(0), 0xf0);
    assert!(!deps.live(1));
    let edges: Vec<_> = deps
        .edges(2, &catalog, &candidate, &projection, queue, ids, true)
        .collect();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].to, 3);
    assert_eq!(edges[0].rotation, RotationState::Left);
    deps.restrict(2, 0);
    deps.refresh_liveness(queue, ids);
    assert!(!deps.live(0));
    assert!(deps.accepting(3));
}

#[test]
fn all_fifteen_operations_keep_their_rotations_when_rows_drop_away() {
    // Five independent stacks of three Os. Each stack admits four prefix
    // heights, and each of its three possible advances has four lock poses.
    let problem = profile_problem(builtin_rules::no_kick());
    let catalog = GeometryCatalog::compile_build_stage(6, 0, (1_u64 << 60) - 1).unwrap();
    let rows: Vec<_> = (0..15)
        .map(|op| {
            let mask = 0xc03_u64 << (20 * (op / 5) + 2 * (op % 5));
            catalog.skeleton_id(O, mask).unwrap()
        })
        .collect();
    let candidate = GeometryCandidate::from_rows(&catalog, 0, &rows).unwrap();
    let mut workspace = BuildUpWorkspace::default();
    let completion = BuildCompletion::ClearToEmpty;
    let mut projection =
        CandidateProjection::compile(&catalog, &candidate, &mut workspace, completion).unwrap();
    let control = ExecutionControl::default();
    let deps = PoseDependencies::compile(
        &problem,
        &catalog,
        &candidate,
        &mut projection,
        &mut workspace,
        completion,
        BuildReachabilityMode::GroundedGeometryOnly,
        None,
        None,
        &control,
    )
    .unwrap();
    assert_eq!(deps.len(), 4_usize.pow(5));
    assert_eq!(
        (0..deps.len())
            .map(|n| deps.live_poses(n))
            .fold(0, |bits, p| bits | p),
        (1_u64 << 60) - 1
    );
    assert_eq!(
        (0..deps.len())
            .map(|n| deps.live_poses(n).count_ones())
            .sum::<u32>(),
        5 * 3 * 4_u32.pow(4) * 4
    );
    assert!(deps.retained_bytes() < projection.state_count() * core::mem::size_of::<PoseMasks>());
    control.cancellation.handle().cancel();
    assert!(matches!(
        PoseDependencies::compile(
            &problem,
            &catalog,
            &candidate,
            &mut projection,
            &mut workspace,
            completion,
            BuildReachabilityMode::GroundedGeometryOnly,
            None,
            None,
            &control
        ),
        Err(WasmExactSearchError::Cancelled)
    ));
}
