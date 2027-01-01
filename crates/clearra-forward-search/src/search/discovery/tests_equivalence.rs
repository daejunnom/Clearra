use super::*;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

fn query(patterns: &str, base: u64, height: u8, kind: Kind, all_locks: bool) -> ForwardSearchQuery {
    let mode = match kind {
        Kind::Build => ForwardSearchMode::MaximumDamage,
        Kind::Damage => ForwardSearchMode::DamageAtLeast(2),
        Kind::Spin => {
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::new(Some(1), ForwardSpinCategory::T))
        }
    };
    ForwardSearchQuery::new_with_source(
        Board256Mask::from_words([base, 0, 0, 0]),
        height,
        ForwardPieceSource::pattern(QueuePatternExpression::parse(patterns, 16).unwrap()),
        true,
        RuleProfileId::SrsPlus,
        SpinProfileId::AllMiniPlus,
        None,
        None,
        mode,
    )
    .with_guarantee(ForwardGuarantee { kind, all_locks })
}

// Every queue is its own seed. No target filters, projected order skips or
// shared refutations may participate in this reference intersection.
fn compare(q: ForwardSearchQuery, mirror: bool) -> HashSet<ForwardBoard> {
    let control = ExecutionControl::default().with_parallelism(2);
    let plan = Plan::new(&q, &control).unwrap();
    assert_eq!(plan.mirror, mirror);
    if plan.condition.kind == Kind::Build {
        assert!(plan.condition.all_locks);
    }
    let locks = q.piece_source().sequence_len();
    let mut engine = Engine::new(plan).unwrap();
    let mut walk = Walk::default();
    let expected = (0..q.piece_source().pattern_count())
        .map(|i| {
            let mut fields = HashSet::new();
            let queue = q.piece_source().sequence_at(i);
            walk.start(queue, None, plan, &mut engine, &control)
                .unwrap();
            loop {
                match walk.step(plan, None, &mut engine, &control).unwrap() {
                    Step::Pending => {}
                    Step::Found(b) => {
                        if plan.condition.kind == Kind::Build {
                            assert_eq!(walk.path.len(), locks);
                        }
                        fields.insert(plan.orientations(b)[0]);
                    }
                    Step::End => break fields,
                }
            }
        })
        .reduce(|mut common, next| {
            common.retain(|field| next.contains(field));
            common
        })
        .unwrap();
    let serial = ForwardSearchSession::new(q.clone())
        .unwrap()
        .run_to_completion(&control)
        .unwrap();
    let parallel = discover_guaranteed_fields(q, &control).unwrap();
    assert!(serial.complete() && parallel.complete());
    assert_eq!(serial.outcomes(), parallel.outcomes());
    if plan.condition.kind == Kind::Build {
        assert!(serial.outcomes().iter().all(|o| o.path().len() == locks));
    }
    let report = serial.guarantee().unwrap();
    assert_eq!(report.total_patterns, plan.total);
    assert_eq!(report.covered_fields, expected.len());
    let actual: HashSet<_> = serial
        .outcomes()
        .iter()
        .map(|out| plan.orientations(ForwardBoard::from_words(out.final_board()))[0])
        .collect();
    assert_eq!(actual, expected);
    actual
}

fn column(x: u16, height: u16) -> ForwardBoard {
    let mut board = ForwardBoard::EMPTY;
    for y in 0..height {
        board.insert(10 * y + x);
    }
    board
}

#[test]
fn a_single_i_can_extend_a_twenty_row_wall_to_the_board_ceiling() {
    let base = column(0, 20);
    let q = ForwardSearchQuery::new(
        Board256Mask::from_words(base.words()),
        24,
        vec![PieceKind::I],
        false,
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
    // Ten vertical and seven horizontal drops. Only the two touching
    // column zero rest on the wall. All other drops land on the floor.
    let mut expected = HashSet::from([column(0, 24)]);
    for x in 1..10 {
        expected.insert(base.union(column(x, 4)));
    }
    for x in 0..=6 {
        let mut board = base;
        let y = if x == 0 { 20 } else { 0 };
        for dx in 0..4 {
            board.insert(10 * y + x + dx);
        }
        expected.insert(board);
    }
    assert_eq!(compare(q, false), expected);
}

#[test]
fn repeated_i_builds_reach_twelve_rows_even_with_an_eight_row_input() {
    let q = query("III", 0, 8, Kind::Build, false);
    assert_eq!(q.height(), 24);
    let fields = compare(q, true);
    // A full stack is unique up to reflection. The first two locks
    // are still expanded, but their intermediate stacks are not results.
    for x in 0..5 {
        assert_ne!(
            fields.contains(&column(x, 12)),
            fields.contains(&column(9 - x, 12))
        );
    }
    for x in 0..10 {
        assert!(!fields.contains(&column(x, 4)));
        assert!(!fields.contains(&column(x, 8)));
    }
}

#[test]
fn full_hold_orders_include_repeated_t_and_alternative_inputs() {
    let base = 15 | (15 << 10);
    // Every queue can play a horizontal I at x=4, a T above the
    // original wall at x=0, then O or T on the I at x=4.
    for (patterns, second, third) in [("TIO;ITO;IOT", 0x3f, 0x37), ("ITT;TIT", 0x7f, 0x27)] {
        let fields = compare(query(patterns, base, 2, Kind::Build, false), false);
        let complete = 0xff | (second << 10) | (third << 20) | (2 << 30);
        assert!(fields.contains(&ForwardBoard::from_words([complete, 0, 0, 0])));
        assert!(!fields.contains(&ForwardBoard::from_words([base | 240, 0, 0, 0])));
    }
}

#[test]
fn mirrored_no_t_inputs_share_final_fields_after_every_lock_is_used() {
    let fields = compare(query("JL;LJ", 0, 2, Kind::Build, true), true);
    assert!(!fields.is_empty());
    assert!(fields.iter().all(|&field| cells(field) == 8));
}

#[test]
fn preservation_excludes_a_single_but_keeps_a_two_row_perfect_clear() {
    let hole = 0b1111001111;
    let single = query("OI;IO", hole, 2, Kind::Build, false);
    // O clears one row and leaves two cells. A horizontal I to their
    // left completes the six-cell result, requiring a non-spin single.
    let complete = ForwardBoard::from_words([0b111111, 0, 0, 0]);
    let fields = compare(single.clone(), true);
    assert!(fields.contains(&complete));
    assert!(!fields.contains(&ForwardBoard::from_words([0b110000, 0, 0, 0])));
    let preserve = ForwardLineClearPolicy::PreserveBackToBack;
    assert!(!compare(single.with_line_clear_policy(preserve), true).contains(&complete));
    let double = query("OI;IO", hole | (hole << 10), 2, Kind::Damage, false);
    assert!(compare(double.with_line_clear_policy(preserve), true).contains(&ForwardBoard::EMPTY));
}

#[test]
fn intermediate_pc_keeps_the_continuation_but_only_full_builds_are_reported() {
    let base = 0x3fcu64 | (0x3fc << 10);
    let one = query("O", base, 8, Kind::Build, false);
    assert!(compare(one, false).contains(&ForwardBoard::EMPTY));
    for all_locks in [false, true] {
        // The same PC still works after O for either input. With I left,
        // 16 + 4*2 = 24 forces a nonempty final field.
        let q = query("[IO]!", base, 8, Kind::Build, all_locks);
        let fields = compare(q, false);
        assert!(!fields.contains(&ForwardBoard::EMPTY));
        assert!(fields.contains(&column(0, 4)));
        assert!(fields.contains(&ForwardBoard::from_words([15, 0, 0, 0])));
    }
}

#[test]
fn a_t_single_matches_both_damage_and_spin_targets() {
    // I J L already locked. O fills the right side, then T clears the bottom.
    let base = 0xf7 | (1 << 10) | (7 << 20) | (4 << 30);
    let end = ForwardBoard::from_words([0x31d | (7 << 10) | (4 << 20), 0, 0, 0]);
    for kind in [Kind::Damage, Kind::Spin] {
        let q = query("OT;TO", base, 8, kind, true);
        assert!(compare(q, false).contains(&end));
    }

    // Exercise the empty-board T reservation for this same witness without
    // enumerating every five-piece seed field in a unit test.
    let q = query("TIJLO;ITJLO;IJLOT", 0, 8, Kind::Damage, true);
    let control = ExecutionControl::default();
    let plan = Plan::new(&q, &control).unwrap();
    let target = Target::new([end; 2], plan.config, 5, true);
    let mut engine = Engine::new(plan).unwrap();
    for i in 0..plan.total {
        let queue = q.piece_source().sequence_at(i);
        let mut walk = Walk::default();
        walk.start(queue, Some(&target), plan, &mut engine, &control)
            .unwrap();
        loop {
            match walk
                .step(plan, Some(&target), &mut engine, &control)
                .unwrap()
            {
                Step::Pending => {}
                Step::Found(b) => {
                    assert_eq!(b, end);
                    break;
                }
                Step::End => panic!("lost the IJLOT witness for input {i}"),
            }
        }
    }
}

#[test]
fn reordered_hold_intervals_preserve_the_earliest_witness_across_roots() {
    // A bounded physical fixture, including separated placements, stacks
    // and ordinary clears. Only three rows are open above the floor.
    let mut floor = ForwardBoard::EMPTY;
    for y in 0..21 {
        for x in 1..9 {
            floor.insert(10 * y + x);
        }
    }
    let ctl = ExecutionControl::default().with_parallelism(3);
    for policy in [
        ForwardLineClearPolicy::Any,
        ForwardLineClearPolicy::PreserveBackToBack,
    ] {
        for all_locks in [false, true] {
            let q = ForwardSearchQuery::new(
                Board256Mask::from_words(floor.words()),
                24,
                vec![
                    PieceKind::O,
                    PieceKind::T,
                    PieceKind::O,
                    PieceKind::O,
                    PieceKind::O,
                ],
                true,
                RuleProfileId::SrsPlus,
                SpinProfileId::AllMiniPlus,
                None,
                None,
                ForwardSearchMode::MaximumDamage,
            )
            .with_guarantee(ForwardGuarantee {
                kind: Kind::Build,
                all_locks,
            })
            .with_line_clear_policy(policy);
            let mut reference = Discovery::new(&q, &ctl).unwrap();
            reference.seed.commute_hold = false;
            while !reference.tick(&q, &ctl).unwrap() {}
            let fields = std::mem::take(&mut reference.fields);
            let report = reference.report(1, fields.into_values());
            let parallel = discover_guaranteed_fields(q, &ctl).unwrap();
            assert_eq!(report.outcomes(), parallel.outcomes());
            assert_eq!(report.guarantee(), parallel.guarantee());
        }
    }
}

#[test]
fn six_deleted_rows_match_unfiltered_queue_intersection() {
    // A vertical I and an O can clear all six rows in two locks.
    let base = [1022u64, 1022, 1022, 1022, 1020, 1020]
        .into_iter()
        .rev()
        .fold(0, |b, row| (b << 10) | row);
    for all_locks in [false, true] {
        let q = query("[IO]!", base, 8, Kind::Build, all_locks);
        assert!(compare(q.clone(), false).contains(&ForwardBoard::EMPTY));
        let keep = q.with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
        compare(keep, false);
    }
}

#[test]
fn low_board_packets_preserve_the_full_serial_hold_witness() {
    let ctl = ExecutionControl::default().with_parallelism(3);
    for policy in [
        ForwardLineClearPolicy::Any,
        ForwardLineClearPolicy::PreserveBackToBack,
    ] {
        // Identical first and last pieces allow different hold histories
        // to reach the same two-lock board within the compact key domain.
        let q = query("IOI;IIO;OII", 0x3c0ff, 8, Kind::Build, true)
            .with_line_clear_policy(policy);
        let mut reference = Discovery::new(&q, &ctl).unwrap();
        reference.seed.commute_hold = false;
        while !reference.tick(&q, &ctl).unwrap() {}
        let fields = std::mem::take(&mut reference.fields);
        let report = reference.report(1, fields.into_values());
        let parallel = discover_guaranteed_fields(q, &ctl).unwrap();
        assert!(!report.outcomes().is_empty());
        assert_eq!(report.outcomes(), parallel.outcomes());
        assert_eq!(report.guarantee(), parallel.guarantee());
    }
}

#[test]
fn seed_suffixes_preserve_packet_priority_and_the_unread_draw() {
    let mut known = SeedSuffixes::default();
    let mut key = StateKey {
        board: column(0, 4),
        cursor: 3,
        active: PieceKind::I,
        hold: None,
        combo: None,
        back_to_back: None,
    };
    known.partition(Some(2));
    assert_eq!(known.insert(key, 1), None);
    assert_eq!(known.insert(key, 2), Some(true));
    // Active I with next O, or active O and held I.
    key.active = PieceKind::O;
    key.hold = Some(PieceKind::I);
    key.cursor = 4;
    known.partition(Some(7));
    assert_eq!(known.insert(key, 2), Some(false));
    assert_eq!(known.insert(key, 3), Some(true));
    key.hold = Some(PieceKind::T);
    assert_eq!(known.insert(key, 2), Some(true));
    known.partition(Some(3));
    assert_eq!(known.insert(key, 2), Some(true));
    key.board = column(0, 24);
    assert_eq!(known.insert(key, 2), None);
}
