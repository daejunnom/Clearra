//! Compare the compact score reduction with visiting every execution in DFS order.
use clearra_core_domain::{
    piece::{
        piece_kind::PieceKind::{I, J, L, O, S, T, Z},
        rotation::RotationState,
    },
    solution::normalized_tiling_solution::PiecePlacementMask,
};
use clearra_geometry::layout::board64_layout::Board64Layout;
use clearra_objectives::policy::score_objective_policy::{
    ScoreProfileSelection, SpinProfileSelection,
};
use clearra_replay::{RotationRequest, ScoringExecutionNode, ScoringLockEvidence};

use super::super::score_cell_traversal::{
    visit_score_cell_paths as exhaustive_paths, ScoreCellPhysicalProjection,
    ScoreCellTraversalError,
};
use super::*;

// Deliberately keep the default, path-observing projection. The reference must
// visit both orders of a diamond and every equivalent rotation/hold decision.
struct EveryPath;
impl ScoreCellPhysicalProjection for EveryPath {
    type State = ();
    fn advance(&self, _: (), _: ScoringExecutionEdge) -> Result<(), ScoreCellTraversalError> {
        Ok(())
    }
    fn validate_terminal(&self, _: ()) -> Result<(), ScoreCellTraversalError> {
        Ok(())
    }
}

fn compare(
    batch: &ExactScoringExecutionBatch,
    policy: ScoreObjectivePolicy,
) -> Vec<Vec<(u64, u32)>> {
    compare_ranges(batch, policy, &[])
}

fn compare_ranges(
    batch: &ExactScoringExecutionBatch,
    policy: ScoreObjectivePolicy,
    ranges: &[std::ops::Range<usize>],
) -> Vec<Vec<(u64, u32)>> {
    let control = ExecutionControl::default();
    let (profile, memory) = crate::score_profile_with_memory_guard(policy, 0, 1024 * 1024).unwrap();
    let mut all = Vec::new();
    let mut expected = Vec::new();
    for (graph_id, graph) in batch.graphs().iter().enumerate() {
        let limit = graph.node_count();
        assert!(limit > 0);
        for (pattern_id, sequence) in batch.patterns().iter().enumerate() {
            let mut terminals = Vec::new();
            let mut best = None;
            let complete = exhaustive_paths(
                batch,
                graph,
                sequence,
                SupplyState {
                    node: graph.root(),
                    cursor: batch.initial_cursor(),
                    hold: batch.initial_hold(),
                },
                (),
                &EveryPath,
                &mut Vec::with_capacity(limit),
                &mut Vec::with_capacity(limit),
                limit,
                &profile,
                ScoreModelEvaluator::initial_state(ScoreEvaluationPolicy::tetrio_pc(
                    policy.initial_b2b(),
                )),
                &mut |_, _, state| {
                    terminals.push((state.score(), state.attack()));
                    if best.is_none_or(|score: ScoreState| state.score() > score.score()) {
                        best = Some(state);
                    }
                    Ok(())
                },
                &control,
            )
            .unwrap();
            assert!(complete);
            if let Some(state) = best {
                expected.push(ExactScoredExecution {
                    source_ordinal: graph_id * batch.patterns().len() + pattern_id,
                    candidate_identity: graph.identity(),
                    pattern_id,
                    trace_identity: compact_score_cell_trace_identity(
                        graph.candidate_id(),
                        pattern_id,
                    )
                    .unwrap(),
                    score: state.score(),
                    attack: state.attack(),
                });
            }
            all.push(terminals);
        }
    }
    let (result, _) = ExactScoringExecutionMaterializer::materialize_score_cells_with_memory_limit(
        batch,
        policy,
        &control,
        0,
        u128::MAX,
    )
    .unwrap();
    assert!(result.complete());
    assert_eq!(result.scored_executions(), expected, "{policy:?}");
    let parallel = ExecutionControl::default().with_parallelism(2);
    for range in ranges {
        let (part, _) = ExactScoringExecutionMaterializer::materialize_score_cell_range_with_profile_and_memory_limit(
            batch, range.clone(), policy, &profile, memory.retained_bytes,
            &parallel, 0, u128::MAX,
        ).unwrap();
        let sparse: Vec<_> = expected
            .iter()
            .filter(|cell| range.contains(&cell.source_ordinal()))
            .cloned()
            .collect();
        assert!(part.complete());
        assert_eq!(part.scored_executions(), sparse, "{policy:?} {range:?}");
    }
    all
}

// Synthetic execution graphs exercise the score/supply contract in isolation.
// Geometry is opaque to this consumer. Each operation gets a disjoint ID mask.
fn fixture(
    operations: &[PieceKind],
    outgoing: Vec<Vec<ScoringExecutionEdge>>,
    patterns: Vec<Vec<PieceKind>>,
    hold: bool,
) -> ExactScoringExecutionBatch {
    ExactScoringExecutionBatch::new(
        Board64Layout::standard_10_by_lines(4).unwrap(),
        0,
        patterns,
        0,
        None,
        hold,
        hold,
        false,
        1,
        1,
        vec![fixture_graph(1, operations, outgoing)],
        true,
    )
}

fn fixture_graph(
    id: u64,
    operations: &[PieceKind],
    outgoing: Vec<Vec<ScoringExecutionEdge>>,
) -> ExactScoringExecutionGraph {
    let identity = StandardBoard64TilingIdentity::from_placements(
        0,
        operations
            .iter()
            .enumerate()
            .map(|(i, &piece)| PiecePlacementMask::new(piece, 0xf << (4 * i))),
    )
    .unwrap();
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for row in outgoing {
        nodes.push(ScoringExecutionNode::new(
            edges.len() as u32,
            row.len() as u32,
            false,
        ));
        edges.extend(row);
    }
    nodes.push(ScoringExecutionNode::new(edges.len() as u32, 0, true));
    ExactScoringExecutionGraph::new(id, identity, 0, nodes, edges)
}

#[derive(Clone, Copy)]
enum Action {
    Plain,
    Mini,
    FifthKick,
    Immobile,
}
use Action::*;

fn lock(to: u32, op: u8, piece: PieceKind, lines: u8, action: Action) -> ScoringExecutionEdge {
    let evidence = match action {
        Plain => ScoringLockEvidence::no_rotation(RotationState::Zero),
        _ => ScoringLockEvidence::rotation(
            RotationState::Left,
            RotationRequest::Clockwise,
            if matches!(action, FifthKick) { 4 } else { 0 },
            0,
            0,
            0,
            0,
        )
        .with_immobile_before_clear(matches!(action, Immobile)),
    };
    let (corners, front) = if matches!(action, Mini | FifthKick) {
        (3, 1)
    } else {
        (0, 0)
    };
    ScoringExecutionEdge::new(
        to,
        op,
        piece,
        RotationState::Zero,
        0,
        0,
        lines,
        corners,
        front,
        evidence,
    )
}

#[test]
fn compact_score_matches_every_rotation_kick_and_hold_for_all_profiles() {
    let operations = [J, S, Z, T, I, I, O];
    let rows = vec![
        vec![lock(1, 0, J, 0, Plain)],
        vec![lock(2, 1, S, 0, Plain)],
        vec![lock(3, 2, Z, 0, Plain)],
        [Plain, Immobile, Mini, FifthKick]
            .map(|a| lock(4, 3, T, 1, a))
            .to_vec(),
        [Plain, Immobile].map(|a| lock(5, 4, I, 1, a)).to_vec(),
        vec![lock(6, 5, I, 0, Plain)],
        RotationState::ALL
            .map(|r| {
                ScoringExecutionEdge::new(
                    7,
                    6,
                    O,
                    r,
                    0,
                    0,
                    2,
                    0,
                    0,
                    ScoringLockEvidence::no_rotation(r),
                )
                .with_perfect_clear(true)
            })
            .to_vec(),
    ];
    let batch = fixture(
        &operations,
        rows,
        vec![
            operations.to_vec(),
            vec![J, S, Z, I, T, I, O],
            vec![J, S, Z, I, T, O, I],
            vec![J, S, Z, O, O, O, O],
        ],
        true,
    );
    for model in [
        ScoreProfileSelection::Guideline,
        ScoreProfileSelection::JstrisUltra,
        ScoreProfileSelection::Tetrio,
    ] {
        for spin in [
            SpinProfileSelection::TSpins,
            SpinProfileSelection::TSpinsPlus,
            SpinProfileSelection::AllSpin,
            SpinProfileSelection::AllSpinPlus,
            SpinProfileSelection::AllMini,
            SpinProfileSelection::AllMiniPlus,
        ] {
            for initial in [0, 3] {
                let policy = ScoreObjectivePolicy::summary()
                    .with_profile(model)
                    .with_spin_profile(spin)
                    .with_initial_b2b(initial);
                let paths = compare(&batch, policy);
                // Pattern 1 can play the second I via Current or SwapHeld.
                // Both reach the same supply state. The terminal O is held.
                assert_eq!(paths[0].len(), 64);
                assert_eq!(paths[1].len(), 64);
                assert_eq!(paths[2].len(), 32);
                assert!(paths[3].is_empty());
            }
        }
    }
}

// Two equal-length paths reach the very same nonterminal node with identical
// supply. The last lock therefore exposes any state lost at the join.
fn diamond(
    first: &[(Action, u8)],
    second: &[(Action, u8)],
    suffix: (Action, u8),
) -> Vec<(u64, u32)> {
    let (pieces, rows) = diamond_rows(first, second, suffix);
    let batch = fixture(&pieces, rows, vec![pieces.clone()], false);
    compare(&batch, ScoreObjectivePolicy::summary())
        .pop()
        .unwrap()
}

fn diamond_rows(
    first: &[(Action, u8)],
    second: &[(Action, u8)],
    suffix: (Action, u8),
) -> (Vec<PieceKind>, Vec<Vec<ScoringExecutionEdge>>) {
    assert_eq!(first.len(), second.len());
    let n = first.len().max(4);
    let join = 2 * n - 1;
    let mut rows = vec![Vec::new(); join + 1];
    for (arm, path) in [first, second].into_iter().enumerate() {
        let mut node = 0;
        let prefix = std::iter::repeat_n((Plain, 0), n - path.len());
        for (step, (action, lines)) in prefix.chain(path.iter().copied()).enumerate() {
            let next = if step + 1 == n {
                join
            } else {
                2 * step + 1 + arm
            };
            rows[node].push(lock(next as u32, step as u8, T, lines, action));
            node = next;
        }
    }
    rows[join].push(lock((join + 1) as u32, n as u8, T, suffix.1, suffix.0));
    (vec![T; n + 1], rows)
}

#[test]
fn convergent_prefixes_preserve_score_combo_and_back_to_back() {
    let empty = (Plain, 0);
    let single = (Plain, 1);
    let mini = (Mini, 1);
    // Only accumulated score differs at the join.
    assert_eq!(
        diamond(&[empty, single], &[(Mini, 0), single], single),
        [(250, 1), (350, 1)]
    );
    // Only combo differs. The single after the join must earn its bonus.
    assert_eq!(
        diamond(&[single, empty], &[empty, single], single),
        [(200, 0), (250, 1)]
    );
    // Only the B2B chain differs. Both prefixes score 350 with combo 2.
    assert_eq!(
        diamond(&[mini, single], &[single, mini], (FifthKick, 1)),
        [(1250, 3), (1650, 4)]
    );
}

#[test]
fn equal_scores_keep_first_attack_in_both_traversal_orders() {
    let single = (Plain, 1);
    let mini = (Mini, 1);
    // The fourth lock resets B2B. Both paths now have score 750 and combo 1.
    // The second mini earned one more attack, which must never break a tie.
    let low = [single, single, (FifthKick, 0), single];
    let high = [mini, mini, (Mini, 0), single];
    assert_eq!(diamond(&low, &high, (Plain, 0)), [(750, 1), (750, 2)]);
    assert_eq!(diamond(&high, &low, (Plain, 0)), [(750, 2), (750, 1)]);
}

#[test]
fn sparse_score_ranges_match_exhaustive_paths_across_words_graphs_and_supply_modes() {
    let operations = [I, O, T, S, Z, L];
    let rows = vec![
        vec![lock(1, 0, I, 0, Plain)],
        vec![lock(2, 1, O, 0, Plain)],
        [Plain, Mini, FifthKick]
            .map(|a| lock(3, 2, T, 1, a))
            .to_vec(),
        vec![lock(4, 3, S, 0, Plain)],
        vec![lock(5, 4, Z, 1, Immobile)],
        vec![lock(6, 5, L, 2, Plain).with_perfect_clear(true)],
    ];
    let single = (Plain, 1);
    let mini = (Mini, 1);
    let (pieces, diamond) = diamond_rows(
        &[single, single, (FifthKick, 0), single],
        &[mini, mini, (Mini, 0), single],
        (Plain, 0),
    );
    let graphs = vec![
        fixture_graph(17, &operations, rows),
        fixture_graph(29, &pieces, diamond),
    ];

    // The 11-pattern cycle shifts across word boundaries. Both graphs end
    // with a partial word, and identical queues keep distinct source IDs.
    let patterns: Vec<_> = [
        operations.to_vec(),
        vec![I, O, T, S, Z, J], // store J and infer L from a standard bag
        vec![L, I, O, T, S, Z], // release L or swap with the inferred J
        vec![I, O, T, S, Z, T], // a duplicate prevents seventh-piece inference
        vec![I, O, T, S, Z, L, J],
        vec![T; 5],
        vec![T; 6],
        vec![I, O, T, S, Z],
        vec![],
        vec![I, T, O, S, Z, L],
        vec![I, O, T, S, L, Z],
    ]
    .into_iter()
    .cycle()
    .take(133)
    .collect();
    for (hold, projected, standard, cursor, held) in [
        (false, false, false, 0, None),
        (true, false, false, 0, None),
        (true, true, false, 0, None),
        (true, true, true, 0, None),
        (true, true, true, 1, Some(I)),
    ] {
        let batch = ExactScoringExecutionBatch::new(
            Board64Layout::standard_10_by_lines(4).unwrap(),
            0,
            patterns.clone(),
            cursor,
            held,
            hold,
            projected,
            standard,
            1,
            1,
            graphs.clone(),
            true,
        );
        let policy = if standard {
            ScoreObjectivePolicy::summary()
                .with_profile(ScoreProfileSelection::Tetrio)
                .with_spin_profile(SpinProfileSelection::AllSpinPlus)
                .with_initial_b2b(3)
        } else {
            ScoreObjectivePolicy::summary()
        };
        let paths = compare_ranges(&batch, policy, &[1..66, 62..132, 127..205, 198..266]);
        assert!(!paths[0].is_empty());
        if cursor == 0 {
            assert_eq!(!paths[1].is_empty(), standard);
            assert_eq!(!paths[2].is_empty(), projected);
            assert!(paths[3].is_empty());
            assert_eq!(paths[4].is_empty(), projected);
        }
        if !hold {
            assert_eq!(paths[patterns.len() + 5], [(750, 1), (750, 2)]);
        }
    }
}

#[test]
fn canonical_trace_keeps_weighted_spin_count_across_rotations_and_equal_swaps() {
    let spin = lock(1, 0, T, 1, FifthKick);
    assert!(SpinDetector::is_exact_t_spin_single_edge(spin));
    let mut rows = vec![vec![spin]];
    for i in 1..4_u8 {
        rows.push(
            RotationState::ALL
                .into_iter()
                .map(|r| {
                    ScoringExecutionEdge::new(
                        u32::from(i) + 1,
                        i,
                        O,
                        r,
                        2 * i as i8,
                        0,
                        0,
                        0,
                        0,
                        ScoringLockEvidence::no_rotation(r),
                    )
                })
                .collect(),
        );
    }
    let batch = fixture(&[T, O, O, O], rows, vec![vec![T, O, O, O]], true);
    let policy = ScoreObjectivePolicy::summary();
    let control = ExecutionControl::default();
    let profile = crate::score_profile_selection::score_profile(policy);
    let mut accepted = Vec::new();
    assert!(exhaustive_paths(
        &batch,
        &batch.graphs()[0],
        &batch.patterns()[0],
        SupplyState {
            node: 0,
            cursor: 0,
            hold: None
        },
        (),
        &EveryPath,
        &mut Vec::with_capacity(4),
        &mut Vec::with_capacity(4),
        4,
        &profile,
        ScoreModelEvaluator::initial_state(ScoreEvaluationPolicy::tetrio_pc(policy.initial_b2b())),
        &mut |path, holds, score| {
            let key = TraceCanonicalKey::from_scoring_path_with_initial_supply(
                batch.layout(),
                path,
                holds,
                0,
                None,
            )
            .unwrap();
            accepted.push((
                std::cmp::Reverse(score.score()),
                key.stable_key(),
                score.attack(),
            ));
            Ok(())
        },
        &control
    )
    .unwrap());
    assert_eq!(accepted.len(), 256);
    let reduced =
        ExactScoringExecutionMaterializer::materialize_score_cells(&batch, policy, &control)
            .unwrap();
    assert!(reduced.complete());
    assert_eq!(
        reduced.t_spin_single_execution_count(),
        accepted.len() as u128
    );
    let cell = &reduced.scored_executions()[0];
    assert_eq!(
        (
            std::cmp::Reverse(cell.score()),
            cell.trace_identity().to_owned(),
            cell.attack()
        ),
        accepted.into_iter().min().unwrap()
    );
}
