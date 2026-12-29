//! Bounded suffix comparison from the 6L terminal. Clears cannot decrease,
//! so constructing all positive-clear cells needs no zero-clear children.
//! Except for the terminal these are provisional, not certified live sets.
use super::*;

fn read_suffix(job: &Job, id: Cell) -> Vec<u64> {
    let mut keys = Vec::new();
    job.scan(id, |d| {
        let start = keys.len();
        keys.extend(d.boards());
        assert_eq!((keys.len() - start) as u64, d.fields());
    });
    keys.sort_unstable();
    assert!(keys.windows(2).all(|w| w[0] < w[1]));
    for &b in &keys {
        assert_eq!(b >> 60, 0);
        assert_eq!(cleared(b) as usize, id.c);
        assert_eq!(b.count_ones() as usize, 4 * id.k);
    }
    keys
}

fn check_last_move(g: &Graph, mut keys: Vec<u64>) {
    // Every direct parent of the full terminal has already cleared at
    // least two rows. Compare the entire physical preimage without ranks.
    let mut direct = Vec::new();
    g.parents(low(6), |b| {
        assert!(cleared(b) >= 2);
        direct.push(b);
        false
    });
    direct.sort_unstable();
    direct.dedup();
    keys.sort_unstable();
    assert_eq!(keys, direct);
    let mut children = Vec::new();
    for b in keys {
        children.clear();
        for piece in 0..7 {
            g.children(b, piece, &mut children);
        }
        assert!(children.contains(&low(6)), "no forward lock from {b:#x}");
    }
    eprintln!("SIX_LAST direct={} forward_verified=true", direct.len());
}

fn compare_suffix(job: &Job, id: Cell, original: &[u64], filtered: &[u64]) {
    // Compare physical keys, not the changed mixed-radix addresses.
    let mut removed = 0usize;
    let mut checks = 0;
    if id.c == 1 {
        let mut next = filtered.iter().copied().peekable();
        let rank = job.space(id);
        let mut indirect = 0;
        let mut memo = SupportTable::new();
        for &key in original {
            if next.next_if_eq(&key).is_some() {
                continue;
            }
            // A direct first clear contradicts removal, including losses
            // inherited from a later, already eliminated suffix.
            assert!(
                !job.zero_parent(key, &mut memo),
                "lost first clear {key:#x}"
            );
            if rank.first_clear_index(key >> 10).is_some() {
                indirect += 1;
            }
            checks += 1;
            removed += 1;
        }
        assert!(next.next().is_none(), "new suffix at k={} c=1", id.k);
        eprintln!(
            "SIX_REASON k={} immediate={} downstream={indirect}",
            id.k,
            removed - indirect
        );
    } else {
        assert!(
            original == filtered,
            "suffix mismatch k={} c={}",
            id.k,
            id.c
        );
    }
    eprintln!(
        "SIX_DIFF k={} c={} baseline={} filtered={} removed={removed} first_clear_checks={checks}",
        id.k,
        id.c,
        original.len(),
        filtered.len()
    );
}

// Build a fixed sample from real suffixes without pretending the input
// is a sealed layer. The unfiltered plan supplies *both* runs' seed keys.
// In each stratum use equally spaced positions in sorted physical order.
fn sample(keys: &[u64]) -> Vec<u64> {
    let take = keys.len().min(8192);
    (0..take).map(|i| keys[i * keys.len() / take]).collect()
}
fn middle(job: &Job, k: usize, c: usize, seeds: &[u64]) -> Vec<u64> {
    let space = job.domain.space(k, c);
    let next = AtomicUsize::new(0);
    let mut output = Vec::new();
    std::thread::scope(|s| {
        let mut threads = Vec::new();
        for _ in 0..job.workers {
            threads.push(s.spawn(|| {
                let mut keys = Vec::new();
                loop {
                    let start = next.fetch_add(32, Ordering::Relaxed);
                    if start >= seeds.len() {
                        break;
                    }
                    for &b in &seeds[start..seeds.len().min(start + 32)] {
                        job.g.predecessors_for(
                            b,
                            |old| old as usize == c,
                            |p, _, lock| {
                                if compact_rows(p) {
                                    let active = p >> (10 * c);
                                    let address = if c == 1 && job.plan.has(Plan::HISTORY) {
                                        space.first_clear_index(active)
                                    } else {
                                        space.index(active)
                                    };
                                    if address.is_some() && lock.reachable(&job.g, p) {
                                        keys.push(p)
                                    }
                                }
                                false
                            },
                        );
                    }
                }
                keys
            }));
        }
        for t in threads {
            output.extend(t.join().unwrap());
        }
    });
    output.sort_unstable();
    output.dedup();
    output
}
#[test]
#[ignore = "supervised disposable six-row positive-clear suffix from ply 15 through 12"]
fn hydra_measure_six_suffix() {
    let (workers, base) = membership::config();
    let tmp = disposable(&base);
    let dir = tmp.0.clone();
    let cells = || {
        (12..=15)
            .rev()
            .flat_map(|k| (1..=4 * k / 10).map(move |c| Cell::back(k, c)))
    };
    // Retain only the sorted keys for comparison. Strip domains never
    // coexist, and no plan can import another plan's sealed shards.
    let mut control = Vec::new();
    let mut cases = Vec::new();
    for name in ["baseline", "all", "smart"] {
        let job = Job::planned(6, workers, dir.join(name), 1 << 30, Plan::read(name));
        let prepare = job.clock.elapsed();
        for k in 8..=12 {
            for c in 0..=2 {
                let space = job.domain.space(k, c);
                let ranks = space.len();
                eprintln!(
                    "SIX_SPACE plan={name} k={k} c={c} ranks={ranks} production_windows={} grouped={}",
                    ranks.div_ceil(WINDOW),space.grouped()
                );
            }
        }
        for k in 12..=15 {
            let ranks = (1..=4 * k / 10)
                .map(|c| job.domain.space(k, c).len())
                .sum::<usize>();
            assert!(
                ranks <= 1 << 30,
                "suffix benchmark exceeds budget k={k} ranks={ranks}"
            );
        }
        let start = Instant::now();
        for id in cells() {
            job.back(id.k, id.c);
        }
        let run = start.elapsed();
        let bytes = job.read_bytes.load(Ordering::Relaxed);
        let audit = Instant::now();
        let mut last = Vec::new();
        let mut provisional = 0;
        for (i, id) in cells().enumerate() {
            let keys = read_suffix(&job, id);
            if id.k == 15 {
                if id.c == 6 {
                    assert_eq!(keys, [low(6)]);
                } else {
                    assert!(keys.is_empty());
                }
            } else {
                provisional += keys.len();
                if id.k == 14 {
                    last.extend_from_slice(&keys);
                }
            }
            if name == "baseline" {
                control.push(keys);
            } else {
                // At a plain one-clear layer with only plain subsequent
                // one-clear layers, the entire provisional set must match.
                if id.c == 1 && (id.k..=15).all(|k| !job.domain.space(k, 1).grouped()) {
                    assert!(keys == control[i], "plain layer mismatch k={}", id.k);
                }
                compare_suffix(&job, id, &control[i], &keys);
            }
        }
        check_last_move(&job.g, last);
        eprintln!(
            "SIX_SUFFIX plan={name} workers={workers} prep_ms={} run_ms={} audit_ms={} provisional={provisional} dag_read_bytes={bytes}",
            prepare.as_millis(), run.as_millis(), audit.elapsed().as_millis()
        );
        if name == "baseline" {
            let mut seeds = Vec::new();
            for (id, keys) in cells().zip(&control) {
                if id.k == 12 && id.c <= 2 {
                    seeds.extend(sample(keys));
                }
            }
            for k in (8..=11).rev() {
                let start = Instant::now();
                let one = middle(&job, k, 1, &seeds);
                let elapsed = start.elapsed();
                assert!(!one.is_empty());
                let mut next = sample(&one);
                if k > 8 {
                    next.extend(sample(&middle(&job, k, 2, &seeds)));
                }
                cases.push((k, seeds, one, elapsed));
                seeds = next;
            }
        } else {
            for (k, seeds, original, old) in &cases {
                let start = Instant::now();
                let filtered = middle(&job, *k, 1, seeds);
                let time = start.elapsed();
                let rank = job.domain.space(*k, 1);
                // On identical children, the only allowable difference
                // is failure of the shared original-row condition.
                assert!(original
                    .iter()
                    .copied()
                    .filter(|&p| rank.first_clear_index(p >> 10).is_some())
                    .eq(filtered.iter().copied()));
                eprintln!("SIX_MIDDLE k={k} children={} baseline={} filtered={} base_us={} filtered_us={} plan={name}",seeds.len(),original.len(),filtered.len(),old.as_micros(),time.as_micros());
            }
        }
    }
}
