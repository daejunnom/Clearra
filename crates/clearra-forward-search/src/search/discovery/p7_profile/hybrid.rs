//! Opt-in reproductions. Use the same source in both comparison builds.
use super::*;

// Timed discovery of one target. Never run with the normal test suite.
#[test]
#[ignore = "measure the same seed interval and proof under the search supervisor"]
fn timed_build_target() {
    let query = query_on(RuleProfileId::SrsPlus, 0xc0383f3fc7);
    let control = ExecutionControl::default().with_parallelism(1);
    let start = Instant::now();
    let mut d = Discovery::new(&query, &control).unwrap();
    let zero = ForwardBoard::from_words([0; 4]);
    loop {
        if d.check.is_none() {
            let depth = d.seed.stack.len();
            let next = match d.seed.stack.last().and_then(|a| a.last()) {
                Some(ExpandedAction::Child { key, .. }) => Some(key.board),
                Some(ExpandedAction::DamageTerminal { board, .. }) => Some(*board),
                Some(_) => panic!("unsupported action"),
                None => None,
            };
            if let Some(b) = next {
                // Skip unrelated targets and prefixes with more nonempty rows than deletions.
                if !b.is_empty() {
                    let left = d.seed.queue.len() - depth;
                    if (0u8..24).filter(|&i| b.row_10(i) != 0).count() > (cells(b) + 4 * left) / 10
                    {
                        d.seed.stack.last_mut().unwrap().pop();
                        d.seed.pending -= 1;
                    } else {
                        d.seed.step(d.plan, None, &mut d.engine, &control).unwrap();
                    }
                    continue;
                }
                eprintln!(
                    "seed t={:?} visited={} locks={}",
                    start.elapsed(),
                    d.engine.metrics.visited,
                    d.engine.metrics.locks
                );
            }
        }
        let end = d.tick(&query, &control).unwrap();
        if end || d.failed.contains(&zero) || d.fields.contains_key(&zero) {
            eprintln!(
                "verdict={} visited={} locks={} time={:?}",
                d.fields.contains_key(&zero),
                d.engine.metrics.visited,
                d.engine.metrics.locks,
                start.elapsed()
            );
            assert!(d.fields.contains_key(&zero));
            eprintln!(
                "witness {:?}",
                d.seed
                    .path
                    .iter()
                    .map(|s| (s.piece(), s.placement_mask()[0], s.cleared_lines()))
                    .collect::<Vec<_>>()
            );
            break;
        }
    }
}
#[test]
#[ignore = "fixed-work comparison under the search supervisor"]
fn mixed_field_windows() {
    for (mask, save) in [
        (0, false),
        (0x40381e1fc7, false),
        (0x40381e1fc7, true),
        (0xc0383f3fc7, false),
        (0xc0383f3fc7, true),
    ] {
        let mut q = query_on(RuleProfileId::SrsPlus, mask);
        if save {
            q = q.with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
        }
        eprintln!("mask={mask:x} b2b={save}");
        discovery_prefix::<4000>(q);
    }
}
#[test]
#[ignore = "complete smaller inputs under the search supervisor"]
fn whole_product_inputs() {
    for (s, hold) in [
        ("[IOS]!", true),
        ("[IOS]!", false),
        ("I[IO]!", true),
        ("[IO]!T", true),
    ] {
        let q = ForwardSearchQuery::new_with_source(
            Board256Mask::from_words([0xc0383f3fc7, 0, 0, 0]),
            crate::FORWARD_BOARD_HEIGHT,
            ForwardPieceSource::pattern(QueuePatternExpression::parse(s, 0).unwrap()),
            hold,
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
        let mut reference = None;
        for workers in [1, 9] {
            let start = Instant::now();
            let out = discover_guaranteed_fields(
                q.clone(),
                &ExecutionControl::default().with_parallelism(workers),
            )
            .unwrap();
            let elapsed = start.elapsed();
            let mut hash = 0u64;
            for o in out.outcomes() {
                for x in o.final_board() {
                    hash = hash.wrapping_mul(0x100000001b3) ^ x;
                }
            }
            eprintln!("{s} hold={hold} workers={workers} fields={} hash={hash:x} visited={} locks={} t={elapsed:?}",out.outcomes().len(),out.visited_states(),out.generated_locks());
            if let Some(expected) = &reference {
                assert_eq!(out.outcomes(), expected);
            } else {
                reference = Some(out.outcomes().to_vec());
            }
        }
    }
}
