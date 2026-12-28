//! Necessary cover for a prefix that has cleared exactly one line.
//! A failure proves impossibility. A successful cover can mix incompatible
//! placement times and must still be checked by the physical solver.
use super::*;
use std::collections::HashSet;

#[derive(Default)]
struct Lift {
    rows: Vec<Vec<u64>>,
    rejected: HashSet<u64>,
}
impl Lift {
    // In a real history each tile has support at its own placement time.
    // During a phase without a clear that support cannot disappear. The
    // board at the end of that phase is a subset of the respective mask.
    fn collect(&mut self, g: &Graph, occupied: u64, insert_below: Option<u64>) {
        for (cell, choices) in g.by_cell.iter().enumerate() {
            if occupied & (1 << cell) == 0 {
                continue;
            }
            for &(t, support) in choices {
                if t.trailing_zeros() as usize != cell
                    || t & occupied != t
                    || support & occupied == 0
                {
                    continue;
                }
                let mut covered = match insert_below {
                    None => t,
                    Some(lo) => (t & lo) | ((t & !lo) << 10),
                };
                let tile = covered;
                while covered != 0 {
                    self.rows[covered.trailing_zeros() as usize].push(tile);
                    covered &= covered - 1;
                }
            }
        }
    }
    fn cover(&mut self, left: u64) -> bool {
        if left == 0 {
            return true;
        }
        if self.rejected.contains(&left) {
            return false;
        }
        let mut best = usize::MAX;
        let mut pivot = 0;
        let mut cells = left;
        while cells != 0 {
            let i = cells.trailing_zeros() as usize;
            cells &= cells - 1;
            let n = self.rows[i]
                .iter()
                .filter(|&&t| left & t == t)
                .take(best)
                .count();
            if n == 0 {
                self.rejected.insert(left);
                return false;
            }
            if n < best {
                pivot = i;
                best = n;
            }
        }
        for j in 0..self.rows[pivot].len() {
            let t = self.rows[pivot][j];
            if t & left == t && self.cover(left ^ t) {
                return true;
            }
        }
        self.rejected.insert(left);
        false
    }
    fn may_reach(&mut self, g: &Graph, b: u64) -> bool {
        assert_eq!(cleared(b), 1);
        assert_eq!(b & !low(g.height), 0);
        self.rows.resize_with(usize::from(g.height) * 10, Vec::new);
        let after = b >> 10;
        // Undo one deletion at every possible original height. Earlier
        // placements are intact in the restored coordinates. Later
        // placements skip the inserted line. Together these placements
        // partition the restored field, including the ten deleted cells.
        for y in (0..g.height).rev() {
            let lo = low(y);
            let lifted = (after & lo) | ((after & !lo) << 10) | (FLOOR << (10 * y));
            self.rows.iter_mut().for_each(Vec::clear);
            self.rejected.clear();
            self.collect(g, lifted, None);
            self.collect(g, after, Some(lo));
            for v in &mut self.rows {
                v.sort_unstable();
                v.dedup();
            }
            if self.cover(lifted) {
                return true;
            }
        }
        false
    }
}

// Consume a muse918 suffix checkpoint without modifying its classification.
// Entries already proven live serve as independent positive controls. Unknown
// entries get a negative certificate only if every restored height fails.
#[test]
#[ignore = "screen single-clear rows in a six-row suffix checkpoint"]
fn screen_one_clear_prune() {
    use std::fs;
    let (workers, base) = super::membership::config();
    let input = std::path::PathBuf::from(std::env::var_os("CLEARRA_MUSE_SUFFIX").unwrap());
    let data = fs::read(input.with_extension("u64")).unwrap();
    let status = fs::read(input.with_extension("status")).unwrap();
    assert_eq!(data.len(), 8 * status.len());
    let g = Graph::new(6, true);
    let pos = AtomicUsize::new(0);
    let mut counts = [[0usize; 2]; 3];
    let mut excluded = Vec::new();
    let start = Instant::now();
    std::thread::scope(|s| {
        let mut jobs = vec![];
        for _ in 0..workers {
            jobs.push(s.spawn(|| {
                let mut local = Lift::default();
                let mut tally = [[0usize; 2]; 3];
                let mut negatives = vec![];
                loop {
                    let i = pos.fetch_add(1, Ordering::Relaxed);
                    if i >= status.len() {
                        break;
                    }
                    let key = u64::from_le_bytes(data[i * 8..i * 8 + 8].try_into().unwrap());
                    if cleared(key) != 1 {
                        continue;
                    }
                    let possible = local.may_reach(&g, key);
                    assert!(status[i] != 2 || possible, "lost a witness {key:x}");
                    tally[status[i] as usize][usize::from(possible)] += 1;
                    if !possible {
                        negatives.push(key)
                    }
                }
                (tally, negatives)
            }));
        }
        for job in jobs {
            let (tally, mut negatives) = job.join().unwrap();
            for (v, row) in tally.iter().enumerate() {
                for (p, &n) in row.iter().enumerate() {
                    counts[v][p] += n;
                }
            }
            excluded.append(&mut negatives);
        }
    });
    excluded.sort_unstable();
    let data = excluded
        .iter()
        .flat_map(|b| b.to_le_bytes())
        .collect::<Vec<_>>();
    let digest = Sha256::digest(&data);
    let path = base.join(format!("excluded-{digest:x}.u64"));
    if path.exists() {
        assert_eq!(fs::read(path).unwrap(), data)
    } else {
        fs::write(path, data).unwrap()
    }
    eprintln!(
        "LIFT [reject,pass] pending={:?} negative={:?} live={:?} ms={} sha={digest:x}",
        counts[0],
        counts[1],
        counts[2],
        start.elapsed().as_millis()
    );
}

#[test]
fn single_clear_preserves_reachable_children() {
    let g = Graph::new(6, true);
    let mut screen = Lift::default();
    assert!(!screen.may_reach(&g, 0x0ebf8feffbfeffff));
    let mut seed = 0;
    for x in [0, 2, 4, 6] {
        seed |= 3 << x;
        seed |= 3 << (10 + x);
    }
    let mut children = vec![];
    for p in 0..7 {
        g.children(seed, p, &mut children)
    }
    let mut count = 0;
    for b in children.into_iter().filter(|&b| cleared(b) == 1) {
        assert!(screen.may_reach(&g, b));
        let mut more = Vec::new();
        for p in 0..7 {
            g.children(b, p, &mut more)
        }
        for child in more.into_iter().filter(|&q| cleared(q) == 1) {
            assert!(screen.may_reach(&g, child));
            count += 1;
        }
    }
    assert!(count > 0);
}
