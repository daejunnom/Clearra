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
    compare_route(batch, policy, ranges, true)
}

fn compare_route(
    batch: &ExactScoringExecutionBatch,
    policy: ScoreObjectivePolicy,
    ranges: &[std::ops::Range<usize>],
    expect_compiled: bool,
) -> Vec<Vec<(u64, u32)>> {
    let control = ExecutionControl::default();
    let (profile, memory) = crate::score_profile_with_memory_guard(policy, 0, 1024 * 1024).unwrap();
    let mut all = Vec::new();
    let mut expected = Vec::new();
    for (graph_id, graph) in batch.graphs().iter().enumerate() {
        let limit = graph.node_count();
        assert!(limit > 0);
        let mut plan =
            score_combinations::Combinations::try_new(limit, batch.patterns().len()).unwrap();
        let initial = ScoreModelEvaluator::initial_state(ScoreEvaluationPolicy::tetrio_pc(
            policy.initial_b2b(),
        ));
        assert_eq!(
            plan.compile(batch, graph, &profile, initial, &control)
                .unwrap(),
            expect_compiled
        );
        let mut bands = vec![None; batch.patterns().len()];
        if expect_compiled {
            for (word, chunk) in bands.chunks_mut(64).enumerate() {
                let eligible = plan.eligible(batch, word * 64, chunk.len());
                let mut remaining = eligible;
                let mut previous = u64::MAX;
                plan.apply_bands(eligible, |mut lanes, score, attack| {
                    assert_ne!(lanes, 0);
                    assert_eq!(lanes & !remaining, 0);
                    assert!(score <= previous);
                    previous = score;
                    remaining &= !lanes;
                    while lanes != 0 {
                        chunk[lanes.trailing_zeros() as usize] = Some((score, attack));
                        lanes &= lanes - 1;
                    }
                });
            }
        }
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
            if expect_compiled {
                assert_eq!(bands[pattern_id], best.map(|s| (s.score(), s.attack())));
            }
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
    graph_from_rows(id, identity, outgoing)
}

fn graph_from_rows(
    id: u64,
    identity: StandardBoard64TilingIdentity,
    outgoing: Vec<Vec<ScoringExecutionEdge>>,
) -> ExactScoringExecutionGraph {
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
fn split_score_retains_combo_and_b2b_activity_at_the_six_lock_cut() {
    use crate::score_batch::ScoredPrefix;
    let edges = [
        lock(1, 0, J, 0, Plain),
        lock(2, 1, L, 0, Plain),
        lock(3, 2, Z, 0, Plain),
        lock(4, 3, S, 0, Plain),
        lock(5, 4, T, 1, FifthKick),
        lock(6, 5, I, 4, Plain),
        lock(7, 6, T, 1, Mini),
        lock(8, 7, O, 0, Plain),
        lock(9, 8, L, 1, Immobile),
        lock(10, 9, I, 1, Plain).with_perfect_clear(true),
    ];
    for model in [
        ScoreProfileSelection::Guideline,
        ScoreProfileSelection::JstrisUltra,
        ScoreProfileSelection::Tetrio,
    ] {
        let policy = ScoreObjectivePolicy::summary()
            .with_profile(model)
            .with_spin_profile(SpinProfileSelection::AllMiniPlus);
        let profile = crate::score_profile_selection::score_profile(policy);
        let mut prefix = ScoredPrefix::initial(7);
        let mut reference = ScoreState::default().with_b2b_chain(7);
        for (depth, edge) in edges.into_iter().enumerate() {
            if depth == 6 {
                assert!(reference.b2b_chain() > 1);
                prefix = prefix.split_suffix();
                reference = ScoreState::default()
                    .with_combo(reference.combo())
                    .with_b2b_active(reference.b2b_active());
                assert_eq!(
                    (prefix.score(), prefix.attack(), prefix.b2b_chain()),
                    (0, 0, 1)
                );
            }
            prefix = prefix.advance(&profile, depth, edge);
            reference = ScoreModelEvaluator::evaluate_classified_lock(
                &profile,
                reference,
                depth,
                edge.cleared_lines(),
                edge.perfect_clear(),
                SpinDetector::detect_scoring_edge_with_profile(edge, profile.spin_profile()),
            );
            assert_eq!(prefix.score(), reference.score());
            assert_eq!(prefix.attack(), reference.attack());
            assert_eq!(prefix.b2b_chain(), reference.b2b_chain());
            assert_eq!(
                prefix.split_key(),
                (reference.combo().combo(), reference.b2b_active())
            );
        }
    }
}

#[test]
fn expression_overflow_and_wide_sources_retain_every_winning_cell() {
    let wide = fixture(
        &[I],
        vec![vec![lock(1, 0, I, 1, Plain); 65]],
        vec![vec![I], vec![O]],
        false,
    );
    let policy = ScoreObjectivePolicy::summary();
    let paths = compare_route(&wide, policy, &[], false);
    assert_eq!(paths[0].len(), 65);
    assert!(paths[1].is_empty());

    // Distinct adjacent reward functions exhaust the shared term budget.
    // Even a partially compiled graph must restart from the original root.
    let rows = (0..8)
        .map(|i| {
            [Plain, FifthKick]
                .map(|a| lock(i + 1, i as u8, T, 1, a))
                .to_vec()
        })
        .collect();
    let dense = fixture(&[T; 8], rows, vec![vec![T; 8]; 2], false);
    let paths = compare_route(&dense, policy, &[0..1, 1..2], false);
    assert_eq!(paths[0].len(), 256);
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
fn lower_scoring_prefix_wins_after_two_more_clears_on_the_same_board() {
    use clearra_core_domain::board::standard_pc_board::Board256Mask;
    use clearra_replay::FullHeightReplayProjector;

    // L is a horizontal I in columns 0..3 and R in 6..9. Compare the
    // legal hard drops LLRLL and LRLLL. At the join, LLR leads 250 to
    // 200, but its combo is 0 instead of 1. Both remaining drops clear.
    let initial = 0xc_3f0f_c3f0;
    let identity = StandardBoard64TilingIdentity::from_placements(
        initial,
        [0, 10, 20, 30, 36].map(|bit| PiecePlacementMask::new(I, 0xf << bit)),
    )
    .unwrap();
    let drop_i = |board, to, op, x, y| {
        let rotation = RotationState::Zero;
        let step = FullHeightReplayProjector::project_lock(
            4,
            board,
            I,
            rotation,
            i32::from(x),
            i32::from(y),
        )
        .unwrap();
        let edge = ScoringExecutionEdge::new(
            to,
            op,
            I,
            rotation,
            x,
            y,
            step.cleared_lines(),
            0,
            0,
            ScoringLockEvidence::no_rotation(rotation),
        )
        .with_perfect_clear(step.perfect_clear());
        (edge, step.after_line_clear())
    };
    let (l, first) = drop_i(Board256Mask::from_words([initial, 0, 0, 0]), 1, 0, 0, 0);
    let (ll, left) = drop_i(first, 2, 1, 0, 0);
    let (lr, right) = drop_i(first, 3, 4, 6, 2);
    let (llr, join) = drop_i(left, 4, 4, 6, 1);
    let (lrl, other) = drop_i(right, 4, 1, 0, 0);
    assert_eq!(join, other);
    let (fourth, last) = drop_i(join, 5, 2, 0, 0);
    let (fifth, empty) = drop_i(last, 6, 3, 0, 0);
    assert!(empty.is_empty());
    for reversed in [false, true] {
        let choices = if reversed { vec![lr, ll] } else { vec![ll, lr] };
        let graph = graph_from_rows(
            1,
            identity,
            vec![
                vec![l],
                choices,
                vec![llr],
                vec![lrl],
                vec![fourth],
                vec![fifth],
            ],
        );
        let batch = ExactScoringExecutionBatch::new(
            Board64Layout::standard_10_by_lines(4).unwrap(),
            initial,
            vec![vec![I; 5]],
            0,
            None,
            false,
            false,
            false,
            1,
            1,
            vec![graph],
            true,
        );
        for (model, mut expected) in [
            (ScoreProfileSelection::Tetrio, [(3900, 2), (3950, 3)]),
            (ScoreProfileSelection::Guideline, [(1300, 0), (1350, 0)]),
            (ScoreProfileSelection::JstrisUltra, [(3500, 0), (3550, 0)]),
        ] {
            if reversed {
                expected.reverse();
            }
            let paths = compare(&batch, ScoreObjectivePolicy::summary().with_profile(model));
            assert_eq!(paths[0], expected);
        }
    }
}

#[test]
fn spins_available_in_opposite_orders_cannot_be_combined() {
    // Synthetic graph: only the first lock can spin in either order.
    // The two per-operation spin maxima never coexist on a single path.
    let batch = fixture(
        &[T, J, I],
        vec![
            vec![lock(1, 0, T, 2, FifthKick), lock(2, 1, J, 1, Immobile)],
            vec![lock(3, 1, J, 1, Plain)],
            vec![lock(3, 0, T, 2, Plain)],
            vec![lock(4, 2, I, 1, Plain).with_perfect_clear(true)],
        ],
        vec![vec![T, J, I], vec![J, T, I], vec![I, T, J]],
        false,
    );
    let paths = compare(
        &batch,
        ScoreObjectivePolicy::summary().with_spin_profile(SpinProfileSelection::AllSpin),
    );
    assert_eq!(paths[0], [(4950, 3)]);
    assert_eq!(paths[1], [(4750, 3)]);
    assert!(paths[2].is_empty());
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
        // Spanning both graphs needs at most one copy of each supply word.
        let whole = ExactScoringExecutionMaterializer::checked_score_cell_memory_projection_with_parallelism(&batch,0,2).unwrap();
        let spanning =
            ExactScoringExecutionMaterializer::checked_score_cell_range_memory_projection(
                &batch,
                1..265,
                0,
                2,
            )
            .unwrap();
        assert_eq!(spanning.path_scratch_bytes, whole.path_scratch_bytes);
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

#[test]
fn all_orders_of_a_repeated_piece_subset_match_physical_dfs_per_queue() {
    // Every permutation joins at the same subsets. Whether a given T can
    // spin depends on the source, even when both T operations look alike.
    let pieces = [T, I, T, J];
    let mut rows = Vec::new();
    for placed in 0u32..15 {
        let mut row = Vec::new();
        for (op, &piece) in pieces.iter().enumerate() {
            let child = placed | (1 << op);
            if child == placed {
                continue;
            }
            let lines = if child == 15 {
                2
            } else {
                (placed.count_ones() % 2) as u8
            };
            let action = match piece {
                T if placed & 2 != 0 => FifthKick,
                T if placed & 8 != 0 => Mini,
                J if placed & 1 != 0 => Immobile,
                _ => Plain,
            };
            let edge = |a| lock(child, op as u8, piece, lines, a).with_perfect_clear(child == 15);
            row.push(edge(action));
            if piece == T && placed & 2 != 0 {
                row.push(edge(Plain));
            }
        }
        rows.push(row);
    }
    let patterns: Vec<Vec<_>> = (0..81)
        .map(|n| (0..4).map(|i| [I, T, J][n / 3usize.pow(i) % 3]).collect())
        .collect();
    for hold in [false, true] {
        for reverse in [false, true] {
            let mut order = rows.clone();
            if reverse {
                for row in &mut order {
                    row.reverse();
                }
            }
            let batch = fixture(&pieces, order, patterns.clone(), hold);
            for initial in [0, u32::MAX] {
                let policy = ScoreObjectivePolicy::summary()
                    .with_spin_profile(SpinProfileSelection::AllSpinPlus)
                    .with_initial_b2b(initial);
                let paths = compare(&batch, policy);
                assert_eq!(paths.iter().filter(|p| !p.is_empty()).count(), 12);
            }
        }
    }
}

#[test]
fn p7p4_opening_and_terminal_filters_agree_with_all_suffix_orders() {
    let first = [I, T, O, L, J, S, Z];
    let mut patterns = Vec::new();
    for prefix in [first, [O, T, I, L, J, S, Z]] {
        for &a in &first {
            for &b in &first {
                for &c in &first {
                    for &d in &first {
                        if a == b || a == c || a == d || b == c || b == d || c == d {
                            continue;
                        }
                        let mut queue = prefix.to_vec();
                        queue.extend([a, b, c, d]);
                        patterns.push(queue);
                    }
                }
            }
        }
    }
    let chain = |id, pieces: &[PieceKind]| {
        let rows = pieces
            .iter()
            .enumerate()
            .map(|(i, &piece)| vec![lock(i as u32 + 1, i as u8, piece, 0, Plain)])
            .collect();
        fixture_graph(id, pieces, rows)
    };
    let graphs = vec![
        chain(1, &[I, T, O, L, J, S, Z, I, T, O]),
        chain(2, &[I, T, O, L, J, S, I, T, O, L]),
    ];
    let batch = ExactScoringExecutionBatch::new(
        Board64Layout::standard_10_by_lines(4).unwrap(),
        0,
        patterns,
        0,
        None,
        true,
        false,
        false,
        1,
        1,
        graphs,
        true,
    );
    let paths = compare_ranges(
        &batch,
        ScoreObjectivePolicy::summary(),
        &[61..136, 827..856, 1657..1743, 3293..3360],
    );
    assert_eq!(paths.len(), 3360);
    // In the second prefix the first two draws cannot supply I. In the
    // first, each of four suffix sets has 2 * 2 * 2 legal orders for graph
    // one. In graph two, Z consumes the spare slot so ITOL must be exact.
    let successes = paths
        .chunks_exact(840)
        .map(|chunk| chunk.iter().filter(|p| !p.is_empty()).count())
        .collect::<Vec<_>>();
    assert_eq!(successes, [32, 0, 1, 0]);
}

#[test]
fn supply_filter_does_not_join_demands_of_different_terminals() {
    let graph = ExactScoringExecutionGraph::new(
        1,
        fixture_graph(1, &[I], Vec::new()).identity(),
        0,
        vec![
            ScoringExecutionNode::new(0, 2, false),
            ScoringExecutionNode::new(2, 0, true),
            ScoringExecutionNode::new(2, 0, true),
        ],
        vec![lock(1, 0, I, 1, Plain), lock(2, 0, T, 1, FifthKick)],
    );
    let batch = ExactScoringExecutionBatch::new(
        Board64Layout::standard_10_by_lines(4).unwrap(),
        0,
        vec![vec![I], vec![T], vec![O]],
        0,
        None,
        false,
        false,
        false,
        1,
        1,
        vec![graph],
        true,
    );
    let paths = compare(&batch, ScoreObjectivePolicy::summary());
    assert_eq!(paths.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1, 0]);
}
