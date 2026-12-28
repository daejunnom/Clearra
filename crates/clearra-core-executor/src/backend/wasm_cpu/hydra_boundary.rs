//! Exact support decomposition before the first clear. The residual
//! problem is independent of the assignment outside its lower boundary.
//! This permits reuse even when the target fields differ.
use super::super::hydra_muse::{encode, Dag};
use super::*;
use std::fs;
// A leaf shares a tile with its sole neighbour. In the absence of
// leaves the highest rightmost cell only touches left and below.
pub(super) struct Choices(Vec<[Vec<(u64, u64)>; 5]>);
impl Choices {
    pub(super) fn new(g: &Graph) -> Self {
        Self(
            g.by_cell
                .iter()
                .enumerate()
                .map(|(cell, tiles)| {
                    let bit = 1u64 << cell;
                    let edge = low(6) / FLOOR;
                    let neighbours = [
                        bit >> 10,
                        (bit & !edge) >> 1,
                        (bit & !(edge << 9)) << 1,
                        bit << 10,
                    ];
                    let all = neighbours.iter().fold(0, |x, y| x | y);
                    std::array::from_fn(|dir| {
                        let allowed = if dir == 4 {
                            neighbours[0] | neighbours[1]
                        } else {
                            neighbours[dir]
                        };
                        tiles
                            .iter()
                            .copied()
                            .filter(|(tile, _)| tile & all & !allowed == 0)
                            .collect()
                    })
                })
                .collect(),
        )
    }
}
pub(super) struct SupportTable {
    // Store full keys. Replacement only loses reuse, never precision.
    data: Vec<(u64, u64)>,
    probes: u64,
    hits: u64,
}
impl SupportTable {
    pub(super) fn new() -> Self {
        Self {
            data: vec![(0, 0); 1 << 17],
            probes: 0,
            hits: 0,
        }
    }
    pub(super) fn solve(&mut self, g: &Choices, board: u64, left: u64) -> bool {
        if left == 0 {
            return true;
        }
        // A tile drawn from left sees occupied support either inside
        // left or one cell directly below it. The rest of board is
        // immaterial. The supported-cover theorem in Graph::cover
        // turns a successful partition into an actual drop order.
        let boundary = (left >> 10) & !left & board;
        let hash = left ^ boundary.rotate_left(23);
        let i = (hash.wrapping_mul(0x9e3779b97f4a7c15) >> (64 - 17)) as usize;
        self.probes += 1;
        let (key, answer) = self.data[i];
        if key == left && answer >> 1 == boundary {
            self.hits += 1;
            return answer & 1 != 0;
        }
        let x = left << 10;
        let y = left >> 10;
        let edge = low(6) / FLOOR;
        let u = (left & !edge) >> 1;
        let v = (left & !(edge << 9)) << 1;
        let thin = left & !((x & y) | (u & v) | ((x | y) & (u | v)));
        let ok = if thin & !(x | y | u | v) != 0 {
            false
        } else {
            let selected = if thin == 0 { left } else { thin };
            let cell = 63 - selected.leading_zeros() as usize;
            let bit = 1u64 << cell;
            let dir = if thin == 0 {
                4
            } else if bit & x != 0 {
                0
            } else if bit & v != 0 {
                1
            } else if bit & u != 0 {
                2
            } else {
                3
            };
            g.0[cell][dir].iter().any(|&(tile, support)| {
                (left & tile) == tile && support & board != 0 && self.solve(g, board, left ^ tile)
            })
        };
        self.data[i] = (left, (boundary << 1) | u64::from(ok));
        ok
    }
}

fn grounded(g: &Graph, seeds: &[u64], workers: usize) -> Vec<u64> {
    let choices = Choices::new(g);
    let cursor = AtomicUsize::new(0);
    let mut all = Vec::new();
    let mut probes = 0;
    let mut hits = 0;
    std::thread::scope(|s| {
        let mut jobs = Vec::new();
        for _ in 0..workers {
            jobs.push(s.spawn(|| {
                let mut table = SupportTable::new();
                let mut local = Vec::new();
                loop {
                    let i = cursor.fetch_add(64, Ordering::Relaxed);
                    if i >= seeds.len() {
                        break;
                    }
                    for &key in &seeds[i..seeds.len().min(i + 64)] {
                        assert_eq!(cleared(key), 0);
                        if table.solve(&choices, key, key) {
                            local.push(key);
                        }
                    }
                }
                (local, table.probes, table.hits)
            }));
        }
        for job in jobs {
            let (mut v, p, h) = job.join().unwrap();
            all.append(&mut v);
            probes += p;
            hits += h;
        }
    });
    all.sort_unstable();
    eprintln!(
        "COVER n={} live={} probes={probes} hits={hits}",
        seeds.len(),
        all.len()
    );
    all
}

fn save(dir: &Path, k: usize, c: usize, boards: &[u64]) {
    if boards.is_empty() {
        return;
    }
    assert!(boards
        .iter()
        .all(|&b| b.count_ones() as usize == 4 * k && cleared(b) as usize == c));
    let bytes = encode(boards, true);
    let mut dag = Dag::decode(&bytes);
    assert!(dag.is_complete(k));
    dag.accelerate();
    assert!(boards.iter().all(|&b| dag.contains(b)));
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(format!("k{k:02}-c{c}.dag"));
    if path.try_exists().unwrap() {
        assert!(fs::read(path).unwrap() == bytes);
    } else {
        let part = path.with_extension("part");
        fs::write(&part, &bytes).unwrap();
        fs::rename(part, path).unwrap();
    }
    let mut digest = Sha256::new();
    for &b in boards {
        digest.update(b.to_le_bytes());
    }
    eprintln!(
        "COMPLETE k={k} c={c} n={} bytes={} keys={:x} dag={:x}",
        boards.len(),
        bytes.len(),
        digest.finalize(),
        Sha256::digest(bytes)
    );
}

// Any zero-clear ancestor of a PC in a later ply has a physical
// suffix. Ignoring feasibility from the root during reverse generation
// is safe. For an intermediate parent with an empty row below a
// nonempty one, no supported placement sequence could have reached it.
fn reverse(g: &Graph, seeds: &[u64], workers: usize, zero_only: bool) -> Vec<u64> {
    let pos = AtomicUsize::new(0);
    let mut all = vec![];
    std::thread::scope(|s| {
        let mut jobs = vec![];
        for _ in 0..workers {
            jobs.push(s.spawn(|| {
                let mut local = vec![];
                loop {
                    let i = pos.fetch_add(8, Ordering::Relaxed);
                    if i >= seeds.len() {
                        break;
                    }
                    for &b in &seeds[i..(i + 8).min(seeds.len())] {
                        g.parents(b, |p| {
                            if (!zero_only || cleared(p) == 0) && compact_rows(p) {
                                local.push(p);
                            }
                            false
                        });
                    }
                }
                local.sort_unstable();
                local.dedup();
                local
            }));
        }
        for j in jobs {
            all.append(&mut j.join().unwrap());
        }
    });
    all.sort_unstable();
    all.dedup();
    all
}
pub(super) fn compact_rows(mut rows: u64) -> bool {
    rows |= rows >> 1;
    rows |= rows >> 2;
    rows |= rows >> 4;
    rows |= rows >> 2;
    let filled = (rows & (low(6) / FLOOR)) * FLOOR;
    filled & (filled + 1) == 0
}

#[test]
#[ignore = "generate exhaustive zero-clear shards and PC endpoints"]
fn generate_endpoints() {
    let (workers, base) = super::membership::config();
    let dir = base.join("complete");
    let start = Instant::now();
    let g = Graph::new(6, true);
    // Opening O pairs witness each terminal. To avoid an intermediate
    // PC, leave a two-column well for a last O in each lower band,
    // bridge across it with the next band and complete the well later.
    save(&dir, 0, 0, &[0]);
    save(&dir, 5, 2, &[low(2)]);
    save(&dir, 10, 4, &[low(4)]);
    save(&dir, 15, 6, &[low(6)]);
    let last = reverse(&g, &[low(6)], workers, false);
    let mut prior = reverse(&g, &last, workers, false);
    eprintln!(
        "REVERSE n14={} n13={} ms={}",
        last.len(),
        prior.len(),
        start.elapsed().as_millis()
    );
    let zero = prior
        .iter()
        .copied()
        .filter(|&b| cleared(b) == 0)
        .collect::<Vec<_>>();
    let approved = grounded(&g, &zero, workers);
    save(&dir, 13, 0, &approved);
    prior.retain(|&b| cleared(b) > 0 || approved.binary_search(&b).is_ok());
    let next = reverse(&g, &prior, workers, true);
    eprintln!(
        "REVERSE n12={} ms={}",
        next.len(),
        start.elapsed().as_millis()
    );
    let live = grounded(&g, &next, workers);
    save(&dir, 12, 0, &live);
    eprintln!("ENDPOINTS ms={}", start.elapsed().as_millis());
}

#[test]
fn supported_boundary_preserves_literal_covers() {
    let g = Graph::new(6, true);
    let mut table = SupportTable::new();
    let choices = Choices::new(&g);
    let mut b = 0x3242341230u64;
    for _ in 0..4096 {
        b ^= b << 13;
        b ^= b >> 7;
        b ^= b << 17;
        let board = b & low(6);
        if cleared(board) == 0 {
            assert_eq!(g.cover(board, board), table.solve(&choices, board, board));
        }
    }
    let mut children = vec![];
    for p in 0..7 {
        g.children(0, p, &mut children);
    }
    for b in children {
        for p in 0..7 {
            let mut next = vec![];
            g.children(b, p, &mut next);
            for q in next {
                assert_eq!(g.cover(q, q), table.solve(&choices, q, q));
            }
        }
    }
}
