//! Fixed work prefix for timing the real discovery and verification loops.
//! Start and finish with no pending probes, even on the fallback path.
use super::*;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
use std::time::Instant;

fn query() -> ForwardSearchQuery {
    query_for(RuleProfileId::SrsPlus)
}

fn query_for(rule: RuleProfileId) -> ForwardSearchQuery {
    ForwardSearchQuery::new_with_source(
        Board256Mask::from_words([0; 4]),
        crate::FORWARD_BOARD_HEIGHT,
        ForwardPieceSource::pattern(QueuePatternExpression::parse("P7", 5040).unwrap()),
        true,
        rule,
        SpinProfileId::AllMiniPlus,
        None,
        None,
        ForwardSearchMode::MaximumDamage,
    )
    .with_guarantee(ForwardGuarantee {
        kind: Kind::Build,
        all_locks: false,
    })
}

#[test]
#[ignore = "time under the search benchmark supervisor in release mode"]
fn empty_p7_discovery_prefix() {
    const STEPS: usize = 2_000;
    let query = query();
    let control = ExecutionControl::default().with_parallelism(9);
    try_for_each_chunk(
        &control,
        1,
        1,
        || Ok(()),
        |_, _| {
            let mut d = Discovery::new(&query, &control)?;
            let roots: Vec<_> = d
                .seed
                .stack
                .pop()
                .unwrap()
                .into_iter()
                .rev()
                .map(|a| Mutex::new(Some(a)))
                .collect();
            assert_eq!(roots.len(), 26);
            let totals = Mutex::new((0_u64, 0_usize));
            let start = Instant::now();
            try_for_each_chunk(
                &control,
                roots.len(),
                1,
                || Discovery::empty(d.plan, Arc::clone(&d.proof)),
                |job, range| {
                    for i in range {
                        job.seed.queue.clone_from(&d.seed.queue);
                        job.seed.pending = 1;
                        job.seed
                            .stack
                            .push(vec![roots[i].lock().unwrap().take().unwrap()]);
                        // Each branch has the same cold caches, regardless of scheduling.
                        job.failed.clear();
                        let mut steps = 0;
                        let mut ticks = 0;
                        while steps < STEPS || job.check.is_some() {
                            steps += usize::from(job.check.is_none());
                            ticks += 1;
                            assert!(!job.tick(&query, &control)?);
                        }
                        let mut total = totals.lock().unwrap();
                        total.0 += ticks;
                        total.1 += job.fields.len();
                        drop(total);
                        job.fields.clear();
                        job.seed = Walk::default();
                        job.probe = Walk::default();
                    }
                    Ok(())
                },
            )
            .map_err(parallel_error)?;
            let (ticks, hits) = totals.into_inner().unwrap();
            eprintln!(
                "{} seed steps, {ticks} ticks, {hits} hits in {:?}",
                roots.len() * STEPS,
                start.elapsed()
            );
            Ok::<_, ForwardSearchError>(())
        },
    )
    .unwrap();
}

// Work is keyed by a five-lock prefix, not by tick count. After pruning
// one tick can skip a whole terminal layer. Limit only the prefix height.
fn suffix(
    job: &mut Discovery,
    query: &ForwardSearchQuery,
    control: &ExecutionControl,
    id: usize,
    cap: u8,
) -> Result<Option<u64>, ForwardSearchError> {
    job.seed.start(
        query.piece_source().sequence_at(job.plan.seed_index),
        None,
        job.plan,
        &mut job.engine,
        control,
    )?;
    job.failed.clear();
    job.fields.clear();
    let mut gen = (id as u64 + 19193).wrapping_mul(0x9e3779b97f4a7c15);
    for depth in 0..5 {
        let top = job.seed.stack.last_mut().unwrap();
        if depth != 0 {
            top.retain(|a| {
                matches!(a, ExpandedAction::Child { key, step, .. }
                    if step.cleared_lines() == 0 && key.board.occupied_height_10() <= cap)
            });
        }
        if top.is_empty() {
            return Ok(None);
        }
        gen = gen.wrapping_mul(6364136223846793005).wrapping_add(1);
        let i = if depth == 0 {
            id % top.len()
        } else {
            ((gen >> 32) as usize) % top.len()
        };
        let chosen = top.swap_remove(i);
        top.clear();
        top.push(chosen);
        job.seed.pending = 1;
        if depth < 4 {
            job.seed.step(job.plan, None, &mut job.engine, control)?;
        }
    }
    let mut ticks = 0;
    while !job.tick(query, control)? {
        ticks += 1
    }
    Ok(Some(ticks))
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "release comparison with unrestricted terminal generation"
)]
fn pruning_keeps_stops_clears_and_exact_witnesses() {
    let ctl = ExecutionControl::default();
    let q = query();
    let mut fast = Discovery::new(&q, &ctl).unwrap();
    let mut reference = Discovery::empty(fast.plan, Arc::clone(&fast.proof)).unwrap();
    assert!(reference.engine.suffix.take().is_some());
    let mut fewer = false;
    for (id, cap, cnt) in [
        (1000, 8, 28),
        (1015, 8, 24),
        (1023, 8, 18),
        (2537, 4, 8),
        (1254, 8, 28),
    ] {
        let a = suffix(&mut fast, &q, &ctl, id, cap).unwrap().unwrap();
        let b = suffix(&mut reference, &q, &ctl, id, cap).unwrap().unwrap();
        assert!(fast.fields.keys().any(|&k| cells(k) == cnt), "{id}");
        if id == 1254 {
            assert!(fast.fields.keys().any(|b| b.occupied_height_10() == 10));
        }
        assert_eq!(fast.fields, reference.fields, "prefix {id}");
        assert!(a <= b);
        fewer |= a < b;
    }
    assert!(fewer);
}

#[test]
fn other_kick_tables_and_preservation_keep_unfiltered_witnesses() {
    let ctl = ExecutionControl::default();
    for rule in [
        RuleProfileId::Srs,
        RuleProfileId::SrsX,
        RuleProfileId::Jstris180,
        RuleProfileId::NoKick,
    ] {
        let q = query_for(rule).with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
        let mut fast = Discovery::new(&q, &ctl).unwrap();
        let mut reference = Discovery::empty(fast.plan, Arc::clone(&fast.proof)).unwrap();
        assert!(reference.engine.suffix.take().is_some());
        for id in [1000, 1023] {
            suffix(&mut fast, &q, &ctl, id, 8).unwrap().unwrap();
            suffix(&mut reference, &q, &ctl, id, 8).unwrap().unwrap();
            assert_eq!(fast.fields, reference.fields, "{rule:?} prefix {id}");
        }
    }
}
#[test]
#[ignore = "complete sampled P7 suffixes, use a supervised release build"]
fn empty_p7_generation() {
    let ctl = ExecutionControl::default().with_parallelism(9);
    let q = query();
    try_for_each_chunk(
        &ctl,
        1,
        1,
        || Ok(()),
        |_, _| {
            let d = Discovery::new(&q, &ctl)?;
            let n = d.seed.stack[0].len() * 128;
            for cap in [8, 4] {
                let total = Mutex::new([0u64; 5]);
                let start = Instant::now();
                try_for_each_chunk(
                    &ctl,
                    n,
                    1,
                    || Discovery::empty(d.plan, Arc::clone(&d.proof)),
                    |job, range| {
                        for id in range {
                            if let Some(ticks) = suffix(job, &q, &ctl, id, cap)? {
                                let mut v = total.lock().unwrap();
                                v[0] += 1;
                                v[1] += ticks;
                                v[2] += job.fields.len() as u64;
                                for b in job.fields.keys() {
                                    v[3] += u64::from(b.occupied_height_10() > 8);
                                    v[4] = v[4].max(u64::from(b.occupied_height_10()));
                                }
                            }
                        }
                        Ok(())
                    },
                )
                .map_err(parallel_error)?;
                let [prefixes, ticks, hits, tall, max_height] = total.into_inner().unwrap();
                // Keep the historical low-field counts separate. The cap
                // applies to the sampled five locks, never to their suffix.
                let expected = if cap == 8 {
                    (3328, 9137, 86, 10)
                } else {
                    (3327, 40237, 539, 10)
                };
                assert_eq!((prefixes, hits - tall, tall, max_height), expected);
                eprintln!(
                    "cap={cap} prefixes={prefixes} ticks={ticks} hits={hits} tall={tall} max_height={max_height} elapsed={:?}",
                    start.elapsed()
                );
            }
            Ok::<_, ForwardSearchError>(())
        },
    )
    .unwrap();
}
