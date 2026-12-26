//! Fixed work prefix for timing the real discovery and verification loops.
//! Start and finish with no pending probes, even on the fallback path.
use super::*;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
use std::time::Instant;

#[test]
#[ignore = "time under the search benchmark supervisor in release mode"]
fn empty_p7_discovery_prefix() {
    const STEPS: usize = 2_000;
    let query = ForwardSearchQuery::new_with_source(
        Board256Mask::from_words([0; 4]),
        8,
        ForwardPieceSource::pattern(QueuePatternExpression::parse("P7", 5040).unwrap()),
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
