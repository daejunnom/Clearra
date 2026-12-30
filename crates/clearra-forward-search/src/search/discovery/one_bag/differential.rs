use super::*;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

// The reference traverses actual hold, lock and clear events. It never
// restores a row, assigns tiles to pieces or reuses a lock order.
fn reaches(
    plan: Plan,
    engine: &mut Engine,
    control: &ExecutionControl,
    bits: u128,
    input: &str,
) -> bool {
    let board = ForwardBoard::from_words([bits as u64, (bits >> 64) as u64, 0, 0]);
    let target = Target::new(plan.orientations(board), plan.config, 7, false);
    let queue = input
        .chars()
        .map(|c| PieceKind::from_ascii(c).unwrap())
        .collect();
    let mut walk = Walk::default();
    walk.start(queue, Some(&target), plan, engine, control)
        .unwrap();
    loop {
        match walk.step(plan, Some(&target), engine, control).unwrap() {
            Step::Pending => {}
            Step::End => return false,
            Step::Found(_) => return true,
        }
    }
}

fn rows(bottom_up: &[u16]) -> u128 {
    bottom_up
        .iter()
        .rev()
        .fold(0, |b, &r| (b << 10) | u128::from(r))
}

#[test]
#[cfg_attr(debug_assertions, ignore = "run the concrete P7 walks in release mode")]
fn reverse_tilings_agree_with_concrete_hold_walks() {
    let control = ExecutionControl::default();
    let source = ForwardPieceSource::pattern(QueuePatternExpression::parse("P7", 5040).unwrap());
    let query = ForwardSearchQuery::new_with_source(
        Board256Mask::from_words([0; 4]),
        crate::FORWARD_BOARD_HEIGHT,
        source,
        true,
        RuleProfileId::SrsPlus,
        SpinProfileId::AllMiniPlus,
        None,
        None,
        ForwardSearchMode::MaximumDamage,
    )
    .with_guarantee(ForwardGuarantee {
        kind: Kind::Build,
        all_locks: false,
    });
    // This low-level comparison also exercises the historical prefix
    // language. Public Build requests always require the final lock.
    let mut plan = Plan::new(&query, &control).unwrap();
    assert!(plan.condition.all_locks);
    plan.condition.all_locks = false;
    assert!(plan.mirror);
    let bag = OneBag::compile(
        plan,
        query.piece_source(),
        &mut FirstLocks::default(),
        &control,
    )
    .unwrap()
    .unwrap();
    let mut engine = Engine::new(plan).unwrap();
    let mut solver = tiling::Solver::new();
    let mut reach =
        ReachabilityWorkspace::new(plan.config.height, plan.config.rule_profile).unwrap();

    // Low and tall positive fixtures for each size. For the counterexamples
    // I is horizontal (single) or vertical (no clear), with J and L at the
    // two edges. S and Z can stand on those supports but neither can go first.
    for (size, positives, negative) in [
        (
            14,
            [0xbdff_u128, 0x0040_1004_1104_43ea],
            rows(&[513, 513, 771, 258, 3, 3]),
        ),
        (
            18,
            [0x0007_feff, 0x0e02_0080_2008_0209_c1ab],
            rows(&[513, 513, 771, 258, 899, 259]),
        ),
        (
            24,
            [0x07f3_ffef, 0x0409_06e1_284b_9be2],
            rows(&[919, 529, 529, 787, 258, 3, 3]),
        ),
        (
            28,
            [0x0001_cffd_dffd, 0x0e02_0080_6090_3d0d_fb36],
            rows(&[919, 529, 529, 787, 258, 899, 259]),
        ),
    ] {
        for field in positives {
            assert_eq!(field.count_ones(), size);
            // Exercise the fallback filter even on targets which fit the
            // packed solver. Include six-lock stops and both orientations.
            let pair = plan.orientations(tiling::board(field));
            let target = Target::new(pair, plan.config, 7, false);
            let frames = target.one_clear_frames(plan.config.height);
            if size == 14 || size == 18 {
                assert!(opening::single_cut_possible(
                    plan.config.board,
                    frames.unwrap()
                ));
                // A restored top row would lose part of the target.
                assert!(target
                    .one_clear_frames(pair[0].occupied_height_10())
                    .is_none());
            } else {
                assert!(frames.is_none());
            }
            for input in ["IJLSZOT", "SZIOJLT", "TOJZILS", "LZSIJOT"] {
                assert!(
                    reaches(plan, &mut engine, &control, field, input),
                    "walk {field:020x} {input}"
                );
            }
            assert!(
                solver.accepts(&bag, &mut reach, field, &control).unwrap(),
                "tiling {field:020x}"
            );
        }
        assert_eq!(negative.count_ones(), size);
        assert!(
            reaches(plan, &mut engine, &control, negative, "IJLSZOT"),
            "witness {size}"
        );
        assert!(
            !reaches(plan, &mut engine, &control, negative, "SZIOJLT"),
            "refutation {size}"
        );
        assert!(
            !solver
                .accepts(&bag, &mut reach, negative, &control)
                .unwrap(),
            "tiling {negative:020x}"
        );
    }
}

// A ten-row result of the unrestricted five-lock sample (prefix 1254).
// The reference plays each of the 5,040 inputs with actual holds, without
// pair folding, suffix pruning, shared supply masks or a tiling solver.
#[test]
#[cfg_attr(debug_assertions, ignore = "run all concrete P7 walks in release mode")]
fn tall_build_covers_every_concrete_queue() {
    let control = ExecutionControl::default();
    let source = ForwardPieceSource::pattern(QueuePatternExpression::parse("P7", 5040).unwrap());
    let query = ForwardSearchQuery::new_with_source(
        Board256Mask::EMPTY,
        crate::FORWARD_BOARD_HEIGHT,
        source,
        true,
        RuleProfileId::SrsPlus,
        SpinProfileId::AllMiniPlus,
        None,
        None,
        ForwardSearchMode::MaximumDamage,
    )
    .with_guarantee(ForwardGuarantee {
        kind: Kind::Build,
        all_locks: true,
    });
    let plan = Plan::new(&query, &control).unwrap();
    let mut engine = Engine::new(plan).unwrap();
    let field = 0x2008_0601_0040_1004_131f_7f9d;
    assert_eq!(tiling::board(field).occupied_height_10(), 10);
    assert!(opening::possible(field));
    let bag = OneBag::compile(
        plan,
        query.piece_source(),
        &mut FirstLocks::default(),
        &control,
    )
    .unwrap()
    .unwrap();
    assert!(tiling::Solver::new()
        .accepts(&bag, &mut engine.reach, field, &control)
        .unwrap());
    assert_eq!(plan.total, 5040);
    for i in 0..plan.total {
        let input: String = query
            .piece_source()
            .sequence_at(i)
            .iter()
            .map(|p| p.as_ascii())
            .collect();
        assert!(
            reaches(plan, &mut engine, &control, field, &input),
            "{input}"
        );
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore = "run the concrete P7 walks in release mode")]
fn prefilled_tilings_match_physical_locks_before_and_after_clears() {
    use ForwardLineClearPolicy::{Any, PreserveBackToBack as Save};
    let control = ExecutionControl::default();
    // ctk3_w0kCQBhw_OGBAwS4_Q. I lies on the left tower, then O and T on I.
    let base = 0x40381e1fc7_u128;
    let raised = base | (rows(&[15, 31, 11]) << 30);
    // I clears rows 0 and 2. O must then span original rows 1 and 3.
    let split = rows(&[0x3fe, 0x300, 0x3fe, 0x380]);
    let compacted = rows(&[0x33f, 0x397]);
    let mut solver = tiling::Solver::new();
    for (initial, field, policy, input, expected) in [
        (base, raised, Any, "IOTJLSZ", true),
        (base, raised, Any, "JSZLOIT", false),
        (split, compacted, Any, "IOTJLSZ", true),
        (split, compacted, Save, "IOTJLSZ", false),
        (rows(&[0x3fe; 4]), rows(&[31, 11]), Save, "IOTJLSZ", true),
        // A nonempty target after six cuts. The I drops through the
        // two wide openings, then O clears and T survives on the floor.
        (
            rows(&[1022, 1022, 1022, 1022, 1020, 1020]),
            rows(&[7, 2]),
            Any,
            "IOTJLSZ",
            true,
        ),
        (
            rows(&[1022, 1022, 1022, 1022, 1020, 1020]),
            rows(&[7, 2]),
            Any,
            "LJSZIOT",
            false,
        ),
    ] {
        let query = ForwardSearchQuery::new_with_source(
            Board256Mask::from_words([initial as u64, 0, 0, 0]),
            crate::FORWARD_BOARD_HEIGHT,
            ForwardPieceSource::pattern(QueuePatternExpression::parse("P7", 5040).unwrap()),
            true,
            RuleProfileId::SrsPlus,
            SpinProfileId::Disabled,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        )
        .with_line_clear_policy(policy)
        .with_guarantee(ForwardGuarantee {
            kind: Kind::Build,
            all_locks: false,
        });
        // This low-level comparison also exercises the historical prefix
        // language. Public Build requests always require the final lock.
        let mut plan = Plan::new(&query, &control).unwrap();
        assert!(plan.condition.all_locks);
        plan.condition.all_locks = false;
        assert!(!plan.mirror);
        let mut engine = Engine::new(plan).unwrap();
        assert_eq!(reaches(plan, &mut engine, &control, field, input), expected);
        let bag = OneBag::compile(
            plan,
            query.piece_source(),
            &mut FirstLocks::default(),
            &control,
        )
        .unwrap()
        .unwrap();
        let queue: Vec<_> = input
            .chars()
            .map(|c| PieceKind::from_ascii(c).unwrap())
            .collect();
        assert_eq!(
            bag.frame(tiling::board(field), field.count_ones() as usize),
            Some(field)
        );
        assert_eq!(
            solver
                .accepts_input(&bag, &mut engine.reach, field, &queue, &control)
                .unwrap(),
            expected,
            "{initial:x} -> {field:x} {policy:?} {input}"
        );
    }
}

// By comparing the compact inverse executor to the independent physical
// tiling verifier, exercise the five-row branch in both directions.
#[test]
fn full_bag_inverse_coverage_matches_sparse_tiling_with_and_without_b2b() {
    let ctl = ExecutionControl::default().with_parallelism(1);
    let initial = [0xc0383f3fc7, 0, 0, 0];
    for (preserve, expected) in [(None, true), (Some(SpinProfileId::AllMiniPlus), false)] {
        let mut bag = super::tests::compile("P7", true).unwrap();
        bag.initial = ForwardBoard::from_words(initial);
        bag.start_cells = 22;
        bag.reflected = false;
        bag.preserve = preserve;
        assert_eq!(bag.frame(ForwardBoard::EMPTY, 0), Some(0));
        let mut reach = ReachabilityWorkspace::new(24, RuleProfileId::SrsPlus).unwrap();
        let sparse = tiling::Solver::new()
            .accepts(&bag, &mut reach, 0, &ctl)
            .unwrap();
        assert_eq!(sparse, expected);
        let verdict = clearra_core_executor::prove_compact_pc(
            initial,
            &QueuePatternExpression::parse("P7", 0).unwrap(),
            true,
            RuleProfileId::SrsPlus,
            preserve,
            &ctl,
        );
        assert_eq!(
            verdict.map(|v| v.0),
            Some(sparse),
            "{preserve:?} {verdict:?}"
        );
    }
}

fn build_on(mask: u64, pattern: &str, hold: bool) -> ForwardSearchQuery {
    ForwardSearchQuery::new_with_source(
        Board256Mask::from_words([mask, 0, 0, 0]),
        crate::FORWARD_BOARD_HEIGHT,
        ForwardPieceSource::pattern(QueuePatternExpression::parse(pattern, 0).unwrap()),
        hold,
        RuleProfileId::SrsPlus,
        SpinProfileId::AllMiniPlus,
        None,
        None,
        ForwardSearchMode::MaximumDamage,
    )
    .with_guarantee(ForwardGuarantee {
        kind: Kind::Build,
        all_locks: false, // Legacy callers must also consume the entire queue.
    })
}

#[test]
fn partial_permutation_supply_reaches_the_compact_executor() {
    let ctl = ExecutionControl::default().with_parallelism(1);
    // A literal subset of the successful seven-piece universe above.
    let query = build_on(0xc0383f3fc7, "[IOTSLJ]!Z", true);
    let plan = Plan::new(&query, &ctl).unwrap();
    let mut metrics = Metrics::default();
    assert_eq!(plan.total, 720);
    assert_eq!(
        plan.inverse_pc(query.piece_source(), &mut metrics, &ctl)
            .unwrap(),
        Some(true)
    );
    assert!(metrics.visited > 0);
}

#[test]
fn pc_gate_accounts_for_inventory_and_actual_first_choices() {
    let ctl = ExecutionControl::default();
    let low = rows(&[1020, 1020]) as u64;
    let tall = rows(&[990, 1022, 1022, 798]) as u64;
    for (initial, source, hold, expected) in [
        (0, "P7", true, None),
        (low, "O", false, Some(2)),
        (low, "OI", true, None),
        (low, "OOOOOO", true, Some(4)),
        // L cannot enter the four-row frame first. Hold lets both start with I.
        (tall, "[IL]!", false, None),
        (tall, "[IL]!", true, Some(4)),
        (0, "P7P7I", true, Some(6)),
    ] {
        let q = build_on(initial, source, hold);
        let plan = Plan::new(&q, &ctl).unwrap();
        let mut e = Engine::new(plan).unwrap();
        let proof = compile_proof(plan, q.piece_source(), &ctl, &mut e.reach).unwrap();
        assert_eq!(proof.pc_lines, expected, "{source} hold={hold}");
    }
}

#[test]
fn every_ol_permutation_continues_after_the_double_pc() {
    // ctk3_w0kCIBgw_uAR7w. The two holes form O and L without a hold.
    let q = build_on(rows(&[0x3e3, 0x383]) as u64, "OL[^OL]!", true);
    let ctl = ExecutionControl::default();
    let plan = Plan::new(&q, &ctl).unwrap();
    let mut engine = Engine::new(plan).unwrap();
    let proof = compile_proof(plan, q.piece_source(), &ctl, &mut engine.reach).unwrap();
    assert_eq!(plan.total, 120);
    assert!(plan.condition.all_locks && proof.bag.is_none());
    assert_eq!(proof.pc_lines, Some(4));
    // Give each remaining piece a private two-column lane. Vertical I
    // leaves one column empty, so the five pieces can never clear a row.
    let mut masks = [0u128; 7];
    masks[piece_index(PieceKind::O)] = rows(&[12, 12]);
    masks[piece_index(PieceKind::L)] = rows(&[16, 112]);
    let mut final_field = 0;
    for (lane, c) in "ITSZJ".chars().enumerate() {
        let index = piece_index(PieceKind::from_ascii(c).unwrap());
        let pose = tiling::catalog()[index]
            .iter()
            .find(|pose| pose.cells & !(3 * tiling::COLUMN) == 0)
            .unwrap();
        masks[index] = pose.cells << (2 * lane);
        final_field |= masks[index];
    }
    assert_eq!(final_field.count_ones(), 20);
    let goal = tiling::board(final_field);
    let target = Target::new(plan.orientations(goal), plan.config, 7, false);
    let mut walk = Walk::default();
    for filter in [None, Some(&target)] {
        for rank in 0..plan.total {
            let queue = q.piece_source().sequence_at(rank);
            walk.start(queue, filter, plan, &mut engine, &ctl).unwrap();
            for i in 0..7 {
                let expected = tiling::board(masks[piece_index(walk.queue[i])]);
                let actions = walk.stack.last_mut().unwrap();
                let choice = actions
                    .iter()
                    .position(|a| match a {
                        ExpandedAction::Child { step, .. }
                        | ExpandedAction::DamageTerminal { step, .. } => {
                            step.hold_decision() == "none"
                                && step.placement_mask() == expected.words()
                        }
                        _ => false,
                    })
                    .expect("the ordinary expansion must include each physical lock");
                let last = actions.len() - 1;
                actions.swap(choice, last);
                if filter.is_none() && rank == plan.seed_index && i == 6 {
                    // Let discovery process the last physical lock. The
                    // ordinary order table can account for all 120 ranks
                    // immediately, while the report keeps all seven locks.
                    let mut job = Discovery::new(&q, &ctl).unwrap();
                    job.seed = std::mem::take(&mut walk);
                    assert!(!job.tick(&q, &ctl).unwrap());
                    assert!(job.check.is_none() && job.probe.queue.is_empty());
                    let path = job.fields.get(&goal).unwrap().path();
                    assert_eq!(path.len(), 7);
                    assert_eq!(orders::constrained_order(plan.condition, path).len(), 2);
                    let table = job.proof.orders.as_ref().unwrap();
                    let mut missing = Vec::new();
                    table.reset(&mut missing);
                    table.prove(
                        &mut missing,
                        path.iter().map(ForwardPathStep::piece),
                        &mut Vec::new(),
                    );
                    let uncovered: u32 = missing.iter().map(|w| w.count_ones()).sum();
                    assert_eq!(uncovered, 120 - 16);
                    assert!(job.uncovered.is_empty());
                    break;
                }
                let result = walk.step(plan, filter, &mut engine, &ctl).unwrap();
                if i == 1 {
                    assert_eq!(walk.path[1].board_after(), [0; 4]);
                    assert_eq!(walk.path[1].cleared_lines(), 2);
                }
                if i < 6 {
                    assert!(matches!(result, Step::Pending));
                } else {
                    assert!(matches!(result, Step::Found(b) if b == goal));
                }
            }
        }
    }
}

#[test]
#[ignore = "enumerate 120 physical seven-lock PC probes under the search supervisor"]
fn final_pc_coverage_excludes_the_ol_prefix() {
    let q = build_on(0xe0fe3, "OL[^OL]!", true);
    let ctl = ExecutionControl::default().with_parallelism(1);
    let plan = Plan::new(&q, &ctl).unwrap();
    let mut engine = Engine::new(plan).unwrap();
    let covered = (0..plan.total)
        .filter(|&rank| {
            let word: String = q
                .piece_source()
                .sequence_at(rank)
                .iter()
                .map(|p| p.as_ascii())
                .collect();
            reaches(plan, &mut engine, &ctl, 0, &word)
        })
        .count();
    assert_eq!(covered, 39);
    assert_eq!(
        plan.inverse_pc(q.piece_source(), &mut engine.metrics, &ctl)
            .unwrap(),
        Some(false)
    );
}
