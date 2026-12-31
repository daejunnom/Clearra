//! Fixed work prefix for timing the real discovery and verification loops.
//! Start and finish with no pending probes, even on the fallback path.
use super::*;
mod hybrid;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
use std::time::Instant;

// Bound seed work, never the verifier. A new pruning rule in the
// last two locks must not change the measured fifth-lock interval.
#[derive(Clone, Copy)]
pub(super) struct Window {
    pub(super) count: usize,
    pub(super) stride: usize,
    fifth: usize,
}

impl Window {
    pub(super) fn finish(
        self,
        job: &mut Discovery,
        query: &ForwardSearchQuery,
        control: &ExecutionControl,
    ) -> Result<(), ForwardSearchError> {
        let mut left = self.fifth;
        loop {
            if job.check.is_none()
                && job.seed.stack.len() == 5
                && job.seed.stack.last().is_some_and(|s| !s.is_empty())
            {
                if left == 0 {
                    job.seed.free.append(&mut job.seed.stack);
                    job.seed.path.clear();
                    job.seed.seen.clear();
                    return Ok(());
                }
                left -= 1;
            }
            if job.tick(query, control)? {
                return Ok(());
            }
        }
    }
}

#[test]
#[ignore = "fixed native P7 windows under the search supervisor"]
fn empty_p7_native_windows() {
    let control = ExecutionControl::default().with_parallelism(9);
    let near = Window {
        count: 9,
        stride: 1,
        fifth: 1600,
    };
    let spread = Window {
        count: 18,
        stride: 72,
        fifth: 1200,
    };
    for (window, save, counts) in [
        (near, false, [128, 681, 3514]),
        (spread, false, [1, 461, 6992]),
        (spread, true, [0, 0, 6992]),
    ] {
        let mut q = query_for(RuleProfileId::SrsPlus).with_guarantee(ForwardGuarantee {
            kind: Kind::Build,
            all_locks: true,
        });
        if save {
            q = q.with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
        }
        let start = Instant::now();
        let r = dispatch_fields(q, &control, Some(window)).unwrap();
        let elapsed = start.elapsed();
        let mut groups = [0usize; 3];
        for f in r.outcomes() {
            assert_eq!(f.path().len(), 7);
            let n = cells(ForwardBoard::from_words(f.final_board()));
            assert!(matches!(n, 8 | 18 | 28));
            groups[n / 10] += 1;
        }
        eprintln!(
            "packets={} b2b={save} wall={elapsed:?} visits={} locks={} groups={groups:?}",
            window.count,
            r.visited_states(),
            r.generated_locks()
        );
        assert_eq!(groups, counts);
    }
}

fn query() -> ForwardSearchQuery {
    query_for(RuleProfileId::SrsPlus)
}

fn query_for(rule: RuleProfileId) -> ForwardSearchQuery {
    query_on(rule, 0)
}

fn query_on(rule: RuleProfileId, initial: u64) -> ForwardSearchQuery {
    ForwardSearchQuery::new_with_source(
        Board256Mask::from_words([initial, 0, 0, 0]),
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
    discovery_prefix::<2000>(query());
}

#[test]
#[ignore = "time under the search benchmark supervisor in release mode"]
fn prefilled_p7_discovery_prefix() {
    discovery_prefix::<2400>(ctk_query());
}

fn discovery_prefix<const STEPS: usize>(query: ForwardSearchQuery) {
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
            if query.line_clear_policy() == ForwardLineClearPolicy::Any {
                assert_eq!(roots.len(), 26);
            } else {
                assert!(!roots.is_empty());
            }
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
                        // A bounded walk does not own all earlier continuations.
                        job.seed.commute_hold = false;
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
    // This sample deliberately omits earlier branches. Cross-branch
    // dominance is valid only when those branches are also traversed.
    job.seed.commute_hold = false;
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
        if cnt == 24 {
            // Six locks are an intermediate state on a full seven-bag.
            assert!(fast.fields.keys().all(|&k| cells(k) != cnt));
        } else {
            assert!(fast.fields.keys().any(|&k| cells(k) == cnt), "{id}");
        }
        assert!(fast.fields.values().all(|out| out.path().len() == 7));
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
#[cfg_attr(
    debug_assertions,
    ignore = "release comparison with unfiltered suffixes"
)]
fn prefilled_suffix_matches_unfiltered_witnesses() {
    let ctl = ExecutionControl::default();
    for initial in [0x30, 0x100005, 0x40381e1fc7] {
        for save in [false, true] {
            let mut q = query_on(RuleProfileId::SrsPlus, initial);
            if save {
                q = q.with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
            }
            let mut fast = Discovery::new(&q, &ctl).unwrap();
            let mut reference = Discovery::empty(fast.plan, Arc::clone(&fast.proof)).unwrap();
            assert!(reference.engine.suffix.take().is_some());
            for id in [7, 33, 1000, 1023, 1254] {
                let a = suffix(&mut fast, &q, &ctl, id, 24).unwrap();
                let b = suffix(&mut reference, &q, &ctl, id, 24).unwrap();
                assert_eq!(a.is_some(), b.is_some());
                assert_eq!(
                    fast.fields, reference.fields,
                    "{initial:x} save={save} prefix {id}"
                );
            }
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

// ctk3_w0kCQBhw_OGBAwS4_Q
fn ctk_query() -> ForwardSearchQuery {
    query_on(RuleProfileId::SrsPlus, 0x40381e1fc7)
}

// Exercise all first/second locks, select a deterministic continuation
// at each of locks 3..5, then exhaust 6..7. Never interrupt a proof.
#[test]
#[ignore = "time under the search benchmark supervisor in release mode"]
fn ctk_tail() {
    sampled_ctk::<5>(ctk_query(), &[false, true, true, false], false);
}

#[test]
#[ignore = "replay the sampled common fields with the forward verifier in release mode"]
fn ctk_forward_replay() {
    sampled_ctk::<5>(ctk_query(), &[true], true);
}

#[test]
#[ignore = "benchmark with B2B preservation under the search supervisor"]
fn ctk_b2b() {
    let query = ctk_query().with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
    // Leave the entire suffix from lock five onward unrestricted.
    sampled_ctk::<4>(query, &[true], false);
}

#[test]
#[ignore = "replay B2B-preserving fields with the forward verifier"]
fn ctk_preserving_replay() {
    let query = ctk_query().with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
    sampled_ctk::<5>(query, &[true], true);
}

fn sampled_ctk<const SAMPLE_THROUGH: usize>(
    query: ForwardSearchQuery,
    schedules: &[bool],
    recheck: bool,
) {
    let save = query.line_clear_policy() == ForwardLineClearPolicy::PreserveBackToBack;
    let control = ExecutionControl::default().with_parallelism(9);
    let mut expected = None;
    for &split in schedules {
        let mut d = Discovery::new(&query, &control).unwrap();
        let tasks: Vec<_> =
            distributed::field_tasks(d.seed.stack.pop().unwrap(), 7, if split { 9 } else { 1 })
                .into_iter()
                .map(|a| Mutex::new(Some(a)))
                .collect();
        // Second locks, all sampled steps after lock one, busy time, last claim, witnesses.
        let stats = Mutex::new((
            0,
            0,
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
            Fields::new(),
        ));
        let start = Instant::now();
        try_for_each_chunk(
            &control,
            tasks.len(),
            1,
            || Discovery::empty(d.plan, Arc::clone(&d.proof)),
            |job, range| {
                for rank in range {
                    let ts = Instant::now();
                    let task = tasks[rank].lock().unwrap().take().unwrap();
                    job.seed.queue.clone_from(&d.seed.queue);
                    // Earlier permutations can lie outside the sampled prefix.
                    job.seed.commute_hold = false;
                    job.failed.clear();
                    job.start_root(&query, task, &control)?;
                    if !split {
                        job.tick(&query, &control)?;
                    }
                    let mut steps = 0usize;
                    let mut second_locks = 0usize;
                    loop {
                        if job.check.is_none() {
                            let depth = job.seed.stack.len();
                            if let Some(actions) =
                                job.seed.stack.last_mut().filter(|a| !a.is_empty())
                            {
                                if depth == 2 {
                                    job.seed.seen.clear();
                                    job.failed.clear();
                                    second_locks += 1;
                                } else if (3..=SAMPLE_THROUGH).contains(&depth) {
                                    job.seed.pending -= actions.len() - 1;
                                    let mid = actions.swap_remove(actions.len() / 2);
                                    actions.clear();
                                    actions.push(mid);
                                }
                                steps += 1;
                            }
                        }
                        if job.tick(&query, &control)? {
                            break;
                        }
                    }
                    let mut stats = stats.lock().unwrap();
                    stats.0 += second_locks;
                    stats.1 += steps;
                    stats.2 += ts.elapsed();
                    stats.3 = stats.3.max(ts.duration_since(start));
                    for (key, outcome) in std::mem::take(&mut job.fields) {
                        distributed::merge_field(&mut stats.4, rank as u64, key, outcome);
                    }
                }
                Ok::<_, ForwardSearchError>(())
            },
        )
        .unwrap();
        let wall = start.elapsed();
        let (second_locks, steps, busy, last, fields) = stats.into_inner().unwrap();
        eprintln!("tasks {} second_locks {second_locks} steps {steps} fields {} wall {wall:?} tail {:?} utilization {:.1}%",tasks.len(),fields.len(),wall-last,100.*busy.as_secs_f64()/9./wall.as_secs_f64());
        if recheck {
            forward_recheck(&query, &d, fields.keys().copied().collect(), &control);
            eprintln!("rechecked {}", fields.len());
        }
        let counts = match (save, SAMPLE_THROUGH) {
            (false, 5) => (1268, 489),
            (true, 5) => (1189, 135),
            (true, 4) => (1189, 7323),
            _ => unreachable!(),
        };
        assert_eq!((second_locks, fields.len()), counts);
        let result = (
            second_locks,
            steps,
            d.report(9, fields.into_values()).outcomes().to_vec(),
        );
        if let Some(before) = &expected {
            assert_eq!(&result, before);
        } else {
            expected = Some(result);
        }
    }
}

// Independent confirmation against forward walks. Reuse only the order
// of an actual witness to discharge queues with the same playable order.
fn forward_recheck(
    query: &ForwardSearchQuery,
    d: &Discovery,
    keys: Vec<ForwardBoard>,
    control: &ExecutionControl,
) {
    try_for_each_chunk(
        control,
        keys.len(),
        1,
        || Discovery::empty(d.plan, Arc::clone(&d.proof)),
        |job, range| {
            for index in range {
                let key = keys[index];
                let bag = job.proof.bag.as_ref().unwrap();
                let target = Target::new(job.plan.orientations(key), job.plan.config, 7, false);
                let mut missing = OneBag::missing();
                while let Some(i) = bag.next(&missing) {
                    job.probe.start(
                        query.piece_source().sequence_at(i),
                        Some(&target),
                        job.plan,
                        &mut job.engine,
                        control,
                    )?;
                    loop {
                        match job
                            .probe
                            .step(job.plan, Some(&target), &mut job.engine, control)?
                        {
                            Step::Found(_) => {
                                bag.prove(&mut missing, &job.probe.path);
                                break;
                            }
                            Step::Pending => {}
                            Step::End => panic!("unproved board {:?} queue {i}", key.words()),
                        }
                    }
                }
            }
            Ok::<_, ForwardSearchError>(())
        },
    )
    .unwrap();
}

// ctk3_w0kCMBigf7tgAgOp
#[test]
#[ignore = "full prefilled P7 under the benchmark supervisor"]
fn prefilled_p7_two_plus() {
    let q = query_on(RuleProfileId::SrsPlus, 0x260bb7fa)
        .with_build_lines(ForwardSpinLineRequirement::AtLeast(2))
        .with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
    let control = ExecutionControl::default().with_parallelism(9);
    let t = Instant::now();
    let r = discover_guaranteed_fields(q, &control).unwrap();
    assert_eq!(r.outcomes().len(), 16);
    let mut hash = 0u64;
    for field in r.outcomes() {
        assert_eq!(field.path().len(), 7);
        assert!(field.path().iter().map(|s| s.cleared_lines()).sum::<u8>() >= 2);
        assert!(cells(ForwardBoard::from_words(field.final_board())) <= 26);
        for word in field.final_board() {
            hash = hash.wrapping_mul(0x100000001b3) ^ word;
        }
    }
    assert_eq!(hash, 0xf41af7ecbce64100);
    eprintln!(
        "elapsed={:?} fields={} hash={hash:x} states={} locks={}",
        t.elapsed(),
        r.outcomes().len(),
        r.visited_states(),
        r.generated_locks()
    );
}

#[test]
#[ignore = "fixed full-supply prefixes under the search supervisor"]
fn prefilled_line_windows() {
    use ForwardSpinLineRequirement::{Any, AtLeast, Exact};
    let control = ExecutionControl::default().with_parallelism(9);
    for (initial, save, lines, expected) in [
        (0x260bb7fa, true, Any, (545, 0x624ded33a82a076)),
        (0x260bb7fa, true, Exact(0), (545, 0x624ded33a82a076)),
        (0x260bb7fa, true, AtLeast(1), (0, 0)),
        (0x260bb7fa, false, Any, (1003, 0x48e4088efb5722e1)),
        (0x40381e1fc7, true, Any, (1725, 0x409db11b7c4ff869)),
        (0, false, Any, (20550, 0xee91d494d0147c24)),
    ] {
        let mut q = query_on(RuleProfileId::SrsPlus, initial).with_build_lines(lines);
        if save {
            q = q.with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
        }
        let t = Instant::now();
        let r = dispatch_fields(
            q,
            &control,
            Some(Window {
                count: 36,
                stride: 35,
                fifth: 1200,
            }),
        )
        .unwrap();
        let elapsed = t.elapsed();
        let mut hash = 0u64;
        for o in r.outcomes() {
            for step in o.path() {
                for w in step.placement_mask() {
                    hash = hash.wrapping_mul(0x100000001b3) ^ w;
                }
            }
            for w in o.final_board() {
                hash = hash.wrapping_mul(0x100000001b3) ^ w;
            }
        }
        assert_eq!((r.outcomes().len(), hash), expected);
        eprintln!("base={initial:x} save={save} lines={lines:?} time={elapsed:?} fields={} hash={hash:x} states={} locks={}",r.outcomes().len(),r.visited_states(),r.generated_locks());
    }
}
