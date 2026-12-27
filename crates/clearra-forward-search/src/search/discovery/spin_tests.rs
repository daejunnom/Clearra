use super::*;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

fn build(
    pattern: &str,
    base: u64,
    hold: bool,
    save: bool,
    profile: SpinProfileId,
    seq: &str,
) -> ForwardSearchQuery {
    ForwardSearchQuery::new_with_source(
        Board256Mask::from_words([base, 0, 0, 0]),
        8,
        ForwardPieceSource::pattern(QueuePatternExpression::parse(pattern, 5040).unwrap()),
        hold,
        RuleProfileId::SrsPlus,
        profile,
        None,
        None,
        ForwardSearchMode::MaximumDamage,
    )
    .with_guarantee(ForwardGuarantee {
        kind: Kind::Build,
        all_locks: false,
    })
    .with_line_clear_policy(if save {
        ForwardLineClearPolicy::PreserveBackToBack
    } else {
        ForwardLineClearPolicy::Any
    })
    .with_spin_sequence_option(Some(seq))
    .unwrap()
}

// Check every legal path, without merging states, pruning on a spin
// preimage, proving a projected order, or skipping any input.
fn contains(path: &[ForwardPathStep], query: &ForwardSearchQuery) -> bool {
    use crate::ForwardSpinKind::*;
    let mut events = path
        .iter()
        .filter_map(|s| s.spin().map(|(p, m)| (p, m, s.cleared_lines())));
    query.spin_sequence().iter().all(|goal| {
        events.any(|(p, mini, lines)| {
            let class = match goal.target().category() {
                ForwardSpinCategory::T => p == 'T',
                ForwardSpinCategory::Other => p != 'T',
                ForwardSpinCategory::Any => true,
            };
            let kind = match goal.kind() {
                Full => !mini,
                Mini => mini,
                Any => true,
            };
            kind && class && goal.target().matches_lines(lines)
        })
    })
}

fn compare(query: ForwardSearchQuery) -> usize {
    let ctl = ExecutionControl::default().with_parallelism(3);
    let plan = Plan::new(&query, &ctl).unwrap();
    let mut engine = Engine::new(plan).unwrap();
    let mut walk = Walk::default();
    let expected = (0..plan.total)
        .map(|i| {
            let mut fields = HashSet::new();
            walk.start(
                query.piece_source().sequence_at(i),
                None,
                plan,
                &mut engine,
                &ctl,
            )
            .unwrap();
            loop {
                walk.seen.clear();
                match walk.step(plan, None, &mut engine, &ctl).unwrap() {
                    Step::Found(b) if contains(&walk.path, &query) => {
                        fields.insert(plan.orientations(b)[0]);
                    }
                    Step::End => break fields,
                    _ => {}
                }
            }
        })
        .reduce(|a, b| &a & &b)
        .unwrap();
    let serial = ForwardSearchSession::new(query.clone())
        .unwrap()
        .run_to_completion(&ctl)
        .unwrap();
    let parallel = discover_guaranteed_fields(query.clone(), &ctl).unwrap();
    assert_eq!(serial.outcomes(), parallel.outcomes());
    assert!(serial.outcomes().iter().all(|o| contains(o.path(), &query)));
    let actual = serial
        .outcomes()
        .iter()
        .map(|o| plan.orientations(ForwardBoard::from_words(o.final_board()))[0])
        .collect::<HashSet<_>>();
    assert_eq!(actual, expected, "{query:?}");
    actual.len()
}

#[test]
fn ordered_build_witnesses_agree_with_unpruned_paths() {
    use SpinProfileId::*;
    let single = 0xf7 | (1 << 10) | (7 << 20) | (4 << 30);
    for hold in [false, true] {
        for save in [false, true] {
            let check = |p, b, profile, s| compare(build(p, b, hold, save, profile, s));
            let n = check("OT;TO", single, AllMiniPlus, "full:1:t");
            if hold {
                assert!(n > 0);
            }
            assert_eq!(check("OT;TO", single, AllMiniPlus, "full:1+:t"), n);
            assert_eq!(
                check("OT;TO", single, AllMiniPlus, "full:1:t,any:any:any"),
                0
            );
            assert!(check("TT", 0x3f8, TSpinSimple, "full:1:t,full:0:t") > 0);
            assert_eq!(check("TT", 0x3f8, TSpinSimple, "mini:any:t"), 0);
            for (goal, expected) in [
                ("mini:0:t", 79),
                ("full:0:any", 69),
                ("any:any:any", 148),
                ("mini:1+:other", 0),
            ] {
                assert_eq!(check("TT", 0x100005, AllMiniPlus, goal), expected);
            }
            // Two independent pockets with different access. Changing
            // only the order changes the set of legal final fields.
            assert_eq!(check("TT", 0x21000a5, AllMiniPlus, "mini:0:t,full:0:t"), 8);
            assert_eq!(check("TT", 0x21000a5, AllMiniPlus, "full:0:t,mini:0:t"), 10);
            check("ST;TS", 0x300c0f03e1f8f, AllSpin, "full:any:other");
            check("OTI;TOI;OIT", single, TSpinsPlus, "any:1:t");
        }
    }
}

#[test]
fn p7_refutes_impossible_order_or_supply_before_lock_generation() {
    for (hold, seq) in [
        (false, "full:1:t"),
        (true, "full:1:t,any:0:t"),
        (true, "any:3+:any"),
        (true, "full:1:other"),
    ] {
        let q = build("P7", 0, hold, true, SpinProfileId::AllMiniPlus, seq);
        let ctl = ExecutionControl::default().with_parallelism(9);
        let report = discover_guaranteed_fields(q, &ctl).unwrap();
        assert_eq!(report.guarantee().unwrap().total_patterns, 5040);
        assert!(report.outcomes().is_empty());
        assert_eq!(report.generated_locks(), 0);
    }
}

#[test]
fn one_bag_requires_the_matching_arrival_on_every_proof() {
    let ctl = ExecutionControl::default();
    for (profile, goal, expected) in [
        (SpinProfileId::TSpinSimple, "full:0:t", true),
        (SpinProfileId::TSpinSimple, "full:0:t,full:0:t", false),
        (SpinProfileId::TSpins, "full:0:t", false),
        (SpinProfileId::AllMiniPlus, "any:1+:any", false),
    ] {
        let q = build("P7", 0, true, true, profile, goal);
        let mut d = Discovery::prepare(&q, &ctl).unwrap();
        let bag = d.proof.bag.as_ref().unwrap();
        let mut solver = one_bag::tiling::Solver::new();
        let hit = solver
            .accepts(bag, &mut d.engine.reach, 0x0001_cffd_dffd, &ctl)
            .unwrap();
        assert_eq!(hit, expected, "{profile:?}, {goal}");
    }
}

#[test]
#[ignore = "supervised release A/B, same queue, predicates and scoring"]
fn compare_spin_preimage_cost() {
    for (queue, base, hold) in [("IJLOT", 0, false), ("IJOT", 0x100005, true)] {
        let q = build(
            queue,
            base,
            hold,
            false,
            SpinProfileId::AllMiniPlus,
            "full:1:t",
        );
        let ctl = ExecutionControl::default();
        let mut reference = None;
        for bypass in [true, false, false, true] {
            let mut d = Discovery::prepare(&q, &ctl).unwrap();
            d.engine.skip_spin_bounds = bypass;
            let start = std::time::Instant::now();
            d.seed
                .start(
                    q.piece_source().sequence_at(0),
                    None,
                    d.plan,
                    &mut d.engine,
                    &ctl,
                )
                .unwrap();
            while !d.tick(&q, &ctl).unwrap() {}
            eprintln!(
                "{queue} skip={bypass} {:?} visited={} locks={} fields={}",
                start.elapsed(),
                d.engine.metrics.visited,
                d.engine.metrics.locks,
                d.fields.len()
            );
            if let Some(r) = &reference {
                assert_eq!(r, &d.fields);
            } else {
                reference = Some(d.fields);
            }
        }
    }
}
