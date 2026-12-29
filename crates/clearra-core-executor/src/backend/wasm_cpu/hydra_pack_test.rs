//! A bounded 6L positive-parent join with both hits and misses. Adding
//! two full bottom rows translates the floor and the lock ceiling by two.
//! This checks a single transition within that slice. Neither snapshot
//! claims that the lifted prefix is a complete 6L reachability layer.
use super::*;

fn lift(board: u64) -> u64 {
    (board << 20) | low(2)
}

fn write_ranks(job: &Job, id: Cell, mut ranks: Vec<usize>) -> usize {
    ranks.sort_unstable();
    ranks.dedup();
    assert!(ranks.last().is_some_and(|&i| i < job.space(id).len()));
    job.compute(id, |w| {
        let start = ranks.partition_point(|&i| i < w.first);
        let end = ranks.partition_point(|&i| i < w.end);
        for &i in &ranks[start..end] {
            w.mark(i);
        }
    });
    ranks.len()
}

// A no-clear predecessor of a live 4L seventh-ply field has a suffix.
// If it can also be reached from this parent subset, the corresponding
// 4L board has a prefix and must be in the sixth-ply control. Conversely,
// every no-clear sixth-ply control has a no-clear fifth-ply parent.
fn queries(job: &Job, id: Cell, seventh: &[u64], expected: &[u64]) -> Vec<usize> {
    let rank = job.space(id);
    let mut ranks: Vec<_> = expected
        .iter()
        .map(|&key| rank.index(key >> 20).unwrap())
        .collect();
    let cursor = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let mut tasks = Vec::new();
        for _ in 0..job.workers {
            tasks.push(scope.spawn(|| {
                let mut local = Vec::new();
                loop {
                    let start = cursor.fetch_add(128, Ordering::Relaxed);
                    if start >= seventh.len() {
                        break;
                    }
                    for &key in &seventh[start..seventh.len().min(start + 128)] {
                        job.g.predecessors_for(
                            lift(key),
                            |old| old == 2,
                            |parent, _, lock| {
                                if !compact_rows(parent) {
                                    return false;
                                }
                                let Some(i) = rank.index(parent >> 20) else {
                                    return false;
                                };
                                if lock.reachable(&job.g, parent) {
                                    local.push(i);
                                }
                                false
                            },
                        );
                    }
                }
                local.sort_unstable();
                local.dedup();
                local
            }));
        }
        for task in tasks {
            ranks.append(&mut task.join().unwrap());
        }
    });
    ranks
}

#[test]
#[ignore = "supervised disposable 6L parent membership comparison on lifted 4L witnesses"]
fn hydra_measure_six_join() {
    let (workers, base) = membership::config();
    let tmp = disposable(&base);
    let bits = std::env::var("CLEARRA_HYDRA_JOIN_BITS").map_or(27, |s| s.parse::<u32>().unwrap());
    assert!(matches!(bits, 26 | 27));
    let limit = 1usize << bits;
    // Each pair uses identical physical keys and the same parent index
    // budget. The optional dense run shows the cost without paging.
    let plans = match std::env::var("CLEARRA_HYDRA_JOIN_RUN").as_deref() {
        Ok("repeat") => vec![(limit, false), (limit, true), (limit, true), (limit, false)],
        Ok("cross") => vec![
            (WINDOW, false),
            (1 << 27, true),
            (1 << 27, false),
            (1 << 26, true),
            (1 << 26, false),
        ],
        Ok("compact") => vec![(1 << 26, true), (1 << 27, true)],
        Err(_) => vec![(limit, false), (limit, true)],
        _ => panic!("unknown join comparison"),
    };
    let start = Instant::now();
    let mut layers = projection::project(&Graph::new(4, true), workers);
    let mut source = |k: usize| {
        let mut keys = std::mem::take(&mut layers[k]);
        keys.retain(|&b| cleared(b) == 0);
        keys
    };
    let mut fifth = source(5);
    let mut expected = source(6);
    let seventh = source(7);
    drop(layers);
    fifth.sort_unstable();
    expected.sort_unstable();
    assert!(fifth.windows(2).all(|w| w[0] < w[1]));
    assert!(expected.windows(2).all(|w| w[0] < w[1]));
    for key in &mut expected {
        *key = lift(*key);
    }
    let projection_ms = start.elapsed().as_millis();
    let job = Job::planned(6, workers, tmp.0.clone(), 1 << 27, Plan::ALL);
    let domain_ms = job.clock.elapsed().as_millis();
    let prev = Cell {
        k: 10,
        c: 2,
        kind: SNAPSHOT,
    };
    let id = Cell {
        k: 11,
        c: 2,
        kind: SNAPSHOT,
    };
    let back = Cell::back(id.k, id.c);
    let parents = job.space(prev);
    let parent_count = fifth.len();
    // Ranks contain only active rows. Job::store restores the 20 ones.
    let ranks = fifth
        .into_iter()
        .map(|b| parents.index(b).unwrap())
        .collect();
    assert_eq!(write_ranks(&job, prev, ranks), parent_count);
    let candidates = write_ranks(&job, back, queries(&job, back, &seventh, &expected));
    assert!(candidates > expected.len());
    eprintln!(
        "SIX_JOIN_INPUT workers={workers} parent_ranks={} child_ranks={} parents={parent_count} candidates={candidates} expected={} negatives={} projection_ms={projection_ms} domain_ms={domain_ms} setup_ms={}",
        parents.len(), job.space(id).len(), expected.len(), candidates - expected.len(),
        start.elapsed().as_millis()
    );
    for (sample, &(limit, packed)) in plans.iter().enumerate() {
        assert!(!job.root(id).exists());
        for counter in [
            &job.read_bytes,
            &job.link_visits,
            &job.parent_visits,
            &job.parent_bytes,
        ] {
            counter.store(0, Ordering::Relaxed);
        }
        let run = Instant::now();
        let route = job.join_sources(id, limit, &[prev], false, packed);
        if packed {
            assert_eq!(route, "packed", "insufficient budget hit the fallback");
        }
        let elapsed = run.elapsed();
        let bytes = job.read_bytes.load(Ordering::Relaxed);
        let parent_bytes = job.parent_bytes.load(Ordering::Relaxed);
        let child_reads = job.link_visits.load(Ordering::Relaxed);
        let parent_reads = job.parent_visits.load(Ordering::Relaxed);
        let audit = Instant::now();
        let mut actual = Vec::with_capacity(expected.len());
        job.scan(id, |d| actual.extend(d.boards()));
        actual.sort_unstable();
        assert_eq!(actual.len(), expected.len());
        assert!(
            actual == expected,
            "wrong 6L membership set packed={packed}"
        );
        eprintln!(
            "SIX_JOIN sample={sample} route={route} workers={workers} parent_bits={limit} total_ms={} child_reads={child_reads} parent_reads={parent_reads} parent_bytes={parent_bytes} dag_read_bytes={bytes} verified={} audit_ms={}",
            elapsed.as_millis(), actual.len(), audit.elapsed().as_millis()
        );
        fs::rename(job.root(id), tmp.0.join(format!("verified-{sample}"))).unwrap();
    }
}
