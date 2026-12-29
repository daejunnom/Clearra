//! Exact support decomposition before the first clear. The residual
//! problem is independent of the assignment outside its lower boundary.
//! This permits reuse even when the target fields differ.
use super::super::hydra_muse::{encode, Dag};
use super::*;
use std::fs;

const COL: u64 = ((1u64 << 60) - 1) / FLOOR;
const LEFT: u64 = 31 * COL;
const CUT: u64 = COL << 4;

#[inline]
pub(super) fn isolated_cells(b: u64) -> u64 {
    let adjacent = (b << 10) | (b >> 10) | ((b >> 1) & !(COL << 9)) | ((b << 1) & !COL);
    b & !adjacent
}

// b contains active rows only. Each singleton must have lost a vertical
// neighbour in the one deletion. In compact row r this requires y in
// {r, r+1}, hence the extreme singleton rows must be at most one apart.
#[inline]
pub(super) fn first_clear_rows(b: u64) -> usize {
    let singles = isolated_cells(b);
    if singles == 0 {
        return 63;
    }
    let lo = singles.trailing_zeros() / 10;
    let hi = (63 - singles.leading_zeros()) / 10;
    (3 << lo) & (3 << hi)
}

// A leaf shares a tile with its sole neighbour. In the absence of
// leaves the highest rightmost cell only touches left and below.
pub(super) struct Choices {
    local: Vec<[Vec<(u64, u64)>; 5]>,
    // Physical tiles indexed by their sole cut contact and left size.
    crossing: Vec<[Vec<(u64, u64)>; 3]>,
}
impl Choices {
    pub(super) fn new(g: &Graph) -> Self {
        let mut crossing = Vec::with_capacity(usize::from(g.height));
        for y in 0..usize::from(g.height) {
            let cell = 10 * y + 4;
            let mut row = std::array::from_fn(|_| Vec::new());
            for &(tile, support) in &g.by_cell[cell] {
                if tile & (tile >> 1) & CUT == 1 << cell {
                    row[(tile & LEFT).count_ones() as usize - 1].push((tile, support));
                }
            }
            crossing.push(row);
        }
        Self {
            crossing,
            local: g
                .by_cell
                .iter()
                .enumerate()
                .map(|(cell, tiles)| {
                    let bit = 1u64 << cell;
                    let neighbours = [
                        bit >> 10,
                        (bit & !COL) >> 1,
                        (bit & !(COL << 9)) << 1,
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
        }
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
    // Only for a board before its first clear. Each crossing tetromino
    // consumes a distinct contact pair. With at most one contact the
    // residue fixes the size of the crossing tile's left part (0 if none).
    #[inline]
    pub(super) fn solve_cut(&mut self, g: &Choices, b: u64) -> bool {
        let contacts = b & (b >> 1) & CUT;
        if contacts & contacts.wrapping_sub(1) != 0 {
            return self.solve(g, b, b);
        }
        let left = b & LEFT;
        let q = (left.count_ones() & 3) as usize;
        if q == 0 {
            return self.solve(g, b, left) && self.solve(g, b, b ^ left);
        }
        if contacts == 0 {
            return false;
        }
        let row = contacts.trailing_zeros() as usize / 10;
        g.crossing[row][q - 1].iter().any(|&(tile, support)| {
            // The crossing tile no longer needs covering, but may support
            // a residual tile on either side. Keep b intact in both solves.
            tile & b == tile
                && support & b != 0
                && self.solve(g, b, left & !tile)
                && self.solve(g, b, (b ^ left) & !tile)
        })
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
        let u = (left & !COL) >> 1;
        let v = (left & !(COL << 9)) << 1;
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
            g.local[cell][dir].iter().any(|&(tile, support)| {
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
fn one_clear_singletons_require_a_common_lost_row() {
    // Two upright T pieces on the ground and a horizontal I in between.
    let t = 7 | (1 << 11);
    let active = add(t | (t << 7), 15 << 3) >> 10;
    assert_eq!(isolated_cells(active), (1 << 1) | (1 << 8));
    assert_eq!(first_clear_rows(active), 3);
    assert_eq!(first_clear_rows(0), 63);
    assert_eq!(first_clear_rows((1 << 20) | (1 << 39)), 1 << 3);
    assert_eq!(first_clear_rows((1 << 9) | (1 << 20)), 0);
    // Adjacent linear bits at the two side walls are not neighbours.
    assert_eq!(isolated_cells(3 << 9), 3 << 9);
    assert_eq!(first_clear_rows((3 << 9) | (1 << 24)), 0);
}

#[test]
fn cut_matches_literal_support_with_and_without_crossing_tiles() {
    let g = Graph::new(6, true);
    let choices = Choices::new(&g);
    let mut table = SupportTable::new();
    // Every 4x3 field straddling the cut, including multiple contacts.
    for bits in 0..4096u64 {
        let b = ((bits & 15) << 3) | ((bits & 240) << 9) | ((bits & 3840) << 15);
        assert_eq!(table.solve_cut(&choices, b), g.cover(b, b), "{b:x}");
    }
    // One contact with no crossing, then all three splits of an I.
    assert!(table.solve_cut(&choices, 255 << 1));
    for x in 2..=4 {
        let tile = 15 << x;
        assert!(table.solve_cut(&choices, tile));
        assert!(!table.solve_cut(&choices, tile << 10));
    }
    // Two vertical I pieces supported only by the removed crossing tile.
    let pillars = ((low(5) / FLOOR) & !1) * ((1 << 3) | (1 << 5));
    assert!(!table.solve_cut(&choices, pillars));
    assert!(table.solve_cut(&choices, pillars | (15 << 2)));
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
