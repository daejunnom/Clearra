//! Exhaustive value certificate. Keep the public all-ties result untouched.
use super::*;
use clearra_core_domain::{
    board::standard_pc_board::Board256Mask, parallel_work::try_for_each_chunk,
};

struct Certificate {
    reach: ReachabilityWorkspace,
    replay: ReachabilityWorkspace,
    actions: [Vec<ExpandedAction>; 7],
    seen: SeenLockOutcomes,
    dead: HashSet<(StateKey, u32)>,
    trace: Vec<ForwardPathStep>,
    expanded: [u64; 5],
}
fn workspace() -> ReachabilityWorkspace {
    ReachabilityWorkspace::new(8, RuleProfileId::SrsPlus).unwrap()
}
impl Certificate {
    fn visit(
        &mut self,
        control: &ExecutionControl,
        queue: &[PieceKind],
        key: StateKey,
        state: TetrioDamageState,
        goal: u32,
    ) -> bool {
        let i = usize::from(key.cursor) - 1;
        let id = (key, state.total_damage());
        if self.dead.contains(&id) {
            return false;
        }
        let config = ForwardSearchConfig {
            board: ForwardBoard::EMPTY,
            height: 8,
            hold_enabled: false,
            rule_profile: RuleProfileId::SrsPlus,
            spin_profile: SpinProfileId::AllMiniPlus,
            initial_combo: None,
            initial_back_to_back: None,
            line_clear_policy: ForwardLineClearPolicy::Any,
            damage_floor: 0,
            mode: ForwardSearchMode::DamageAtLeast(goal),
        };
        let mut actions = std::mem::take(&mut self.actions[i]);
        self.expanded[goal as usize] += 1;
        expand_search_node(
            config,
            queue,
            key,
            state,
            control,
            &mut self.reach,
            &mut actions,
            &mut self.seen,
        )
        .unwrap();
        let found = actions.iter().any(|a| {
            let step = match a {
                ExpandedAction::Child {
                    key,
                    damage_state,
                    step,
                } => {
                    if damage_state.total_damage() < goal
                        && !self.visit(control, queue, *key, *damage_state, goal)
                    {
                        return false;
                    }
                    step
                }
                ExpandedAction::DamageTerminal { step, .. } => step,
                _ => unreachable!(),
            };
            self.trace.push(step.clone());
            true
        });
        self.actions[i] = actions;
        if !found {
            self.dead.insert(id);
        }
        found
    }

    // Independent scalar movement, without the projection tables or fused
    // expansion. Match the physical lock and replay its rotation evidence.
    fn verify(&mut self, queue: &[PieceKind], goal: u32) {
        let mut board = ForwardBoard::EMPTY;
        let mut state = TetrioDamageState::default();
        for (i, s) in self.trace.iter().enumerate() {
            let piece = queue[i];
            assert_eq!(piece, s.piece());
            let mut next = None;
            for lock in self.replay.reachable_locks(board, piece, true, true) {
                if (
                    lock.x,
                    lock.y,
                    lock.mask.words(),
                    canonical_result_rotation(piece, lock.rotation),
                ) != (s.x(), s.y(), s.placement_mask(), s.rotation())
                {
                    continue;
                }
                let (after, rows, lines) =
                    place_and_clear(10, 8, board.union_for_height(lock.mask, 8));
                assert_eq!(
                    (after.words(), rows, lines),
                    (s.board_after(), s.cleared_row_mask(), s.cleared_lines())
                );
                let (corners, front) =
                    t_corner_counts(board, 8, piece, lock.rotation, lock.x, lock.y);
                let pc = after.is_empty() && lines > 0;
                let edge = ScoringExecutionEdge::new(
                    0,
                    0,
                    piece,
                    lock.rotation,
                    lock.x,
                    lock.y,
                    lines,
                    corners,
                    front,
                    lock.evidence.scoring(lock.rotation, lock.immobile),
                )
                .with_perfect_clear(pc);
                let spin = SpinDetector::detect_scoring_edge_with_profile(
                    edge,
                    SpinProfile::builtin(SpinProfileId::AllMiniPlus),
                );
                if spin.map(|v| (v.piece(), v.is_mini())) != s.spin() {
                    continue;
                }
                let d = TetrioDamageProfile.evaluate(
                    state,
                    TetrioDamageAction::from_clear(lines, spin),
                    pc,
                );
                assert_eq!(
                    (d.damage(), d.state().total_damage()),
                    (s.damage(), s.total_damage())
                );
                next = Some((after, d.state()));
                break;
            }
            (board, state) = next.expect("witness must replay by scalar movement");
        }
        assert_eq!(state.total_damage(), goal);
    }

    fn certify(&mut self, control: &ExecutionControl, rank: usize, all_ties: bool) {
        let mut alphabet = Vec::from(*b"IJLOSTZ");
        let mut n = rank;
        let queue = [720, 120, 24, 6, 2, 1, 1].map(|f| {
            let d = n / f;
            n %= f;
            PieceKind::from_ascii(alphabet.remove(d) as char).unwrap()
        });
        let start = StateKey {
            board: ForwardBoard::EMPTY,
            active: queue[0],
            cursor: 1,
            hold: None,
            combo: None,
            back_to_back: None,
        };
        let name: String = queue.iter().map(|p| p.as_ascii()).collect();
        let t = name.find('T').unwrap() + 1;
        self.expanded = [0; 5];
        self.trace.clear();
        for goal in (0..=4).rev() {
            if goal == 4 && t < 6 || goal >= 2 && t < 3 {
                continue;
            }
            self.dead.clear();
            if self.visit(control, &queue, start, TetrioDamageState::default(), goal) {
                self.trace.reverse();
                assert_eq!(self.trace.last().unwrap().total_damage(), goal);
                self.verify(&queue, goal);
                if all_ties {
                    let query = ForwardSearchQuery::new(
                        Board256Mask::from_words([0; 4]),
                        8,
                        queue.to_vec(),
                        false,
                        RuleProfileId::SrsPlus,
                        SpinProfileId::AllMiniPlus,
                        None,
                        None,
                        ForwardSearchMode::MaximumDamage,
                    );
                    let report = ForwardSearchSession::new(query)
                        .unwrap()
                        .run_to_completion(control)
                        .unwrap();
                    assert!(report.complete());
                    assert_eq!(report.maximum_damage(), Some(goal), "{name}");
                    assert!(
                        report.outcomes().iter().all(|o| o.total_damage() == goal),
                        "{name}"
                    );
                    assert!(
                        report.outcomes().iter().any(|o| o.path() == self.trace),
                        "{name}"
                    );
                    println!(
                        "TIES {rank} {name} {goal} {} {} {} {}",
                        report.outcomes().len(),
                        report.visited_states(),
                        report.generated_locks(),
                        report.peak_frontier()
                    );
                    return;
                }
                let poses = self
                    .trace
                    .iter()
                    .map(|s| {
                        format!(
                            "{}{}{}{}",
                            s.piece().as_ascii(),
                            s.rotation() as u8,
                            s.x(),
                            s.y()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                println!("P7 {rank} {name} {goal} {:?} {poses}", self.expanded);
                return;
            }
        }
        unreachable!()
    }
}

#[test]
#[ignore = "release-only exhaustive P7 damage certificate"]
fn empty_bag_maxima() {
    exhaustive(false);
}

#[test]
#[ignore = "exhaustive P7 all-ties production frontier cross-check"]
fn empty_bag_frontier() {
    exhaustive(true);
}

fn exhaustive(all_ties: bool) {
    let count = 5040;
    let workers = std::env::var("CLEARRA_PROOF_WORKERS").map_or_else(
        |_| std::thread::available_parallelism().unwrap().get(),
        |v| v.parse::<usize>().unwrap(),
    );
    let scores: Vec<_> = (0..count)
        .map(|_| std::sync::atomic::AtomicU8::new(255))
        .collect();
    let control = ExecutionControl::default().with_parallelism(workers);
    try_for_each_chunk(
        &control,
        count,
        1,
        || {
            Ok::<_, ()>(Certificate {
                reach: workspace(),
                replay: workspace(),
                actions: Default::default(),
                seen: Default::default(),
                dead: HashSet::new(),
                trace: vec![],
                expanded: [0; 5],
            })
        },
        |s, range| {
            for i in range {
                // 197 is coprime to 5040. Mix easy and expensive
                // T positions without repeating or skipping any queue.
                let rank = (i * 197) % 5040;
                s.certify(&control, rank, all_ties);
                scores[rank].store(
                    s.trace.last().unwrap().total_damage() as u8,
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
            Ok(())
        },
    )
    .unwrap();
    let mut counts = [0; 5];
    for score in scores {
        counts[score.into_inner() as usize] += 1;
    }
    assert_eq!(counts, [0, 3080, 668, 262, 1030]);
}
