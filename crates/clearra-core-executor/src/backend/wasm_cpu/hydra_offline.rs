//! Free-supply PC graphs, offline only. A cleared row is a full bottom
//! row. A vertex needs both a prefix from the root and a suffix to a PC.
//! Build suffixes backwards and certify each parent independently.
use super::{catalog::GeometryCatalog, hydra_moves::Moves, hydra_writer::write_graph};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};
const FLOOR: u64 = 1023;
fn low(rows: u8) -> u64 {
    (1u64 << (10 * rows)) - 1
}
fn cleared(b: u64) -> u8 {
    (b.trailing_ones() / 10) as u8
}
fn empty(b: u64) -> bool {
    b == low(cleared(b))
}
fn add(b: u64, t: u64) -> u64 {
    let mut board = b | t;
    let mut check = t;
    while check != 0 {
        let row = check.trailing_zeros() / 10 * 10;
        let mask = FLOOR << row;
        if board & mask == mask {
            let below = (1u64 << row) - 1;
            board = (board & !(below | mask)) | ((board & below) << 10) | FLOOR;
        }
        check &= !mask;
    }
    board
}
struct Tile {
    piece: usize,
    aliases: u8,
    mask: u64,
    offsets: [u32; 4],
    sites: u64,
}
struct Lock<'a> {
    shape: &'a Tile,
    anchor: u32,
    obstructed: bool,
}
impl Lock<'_> {
    #[inline(always)]
    fn reachable(&self, g: &Graph, parent: u64) -> bool {
        if !self.obstructed {
            return true;
        }
        let locks = g.moves.locks(parent, self.shape.piece);
        (0..4).any(|r| self.shape.aliases & (1 << r) != 0 && locks[r] & (1 << self.anchor) != 0)
    }
}
struct Restore {
    old: u8,
    rows: u64,
    mapping: [u64; 5],
    tiles: Vec<(usize, u64)>,
}
impl Restore {
    #[inline(always)]
    fn fill(&self, b: u64) -> u64 {
        let mut filled = self.rows;
        for (n, &mask) in self.mapping.iter().enumerate() {
            filled |= (b & mask) >> (10 * n);
        }

        filled
    }
}
impl Tile {
    #[inline(always)]
    fn contained(&self, anchors: u64, filled: u64) -> u64 {
        let [w, x, y, z] = self.offsets;
        anchors & (filled >> w) & (filled >> x) & (filled >> y) & (filled >> z)
    }
}
struct Graph {
    height: u8,
    first: bool,
    moves: Moves,
    shapes: Vec<Tile>,
    undo: Vec<Vec<Restore>>,
    by_cell: Vec<Vec<(u64, u64)>>,
    projected: projection::Rows,
}
impl Graph {
    fn new(h: u8, first: bool) -> Self {
        let moves = Moves::new(h);
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, h, 0, low(h)).unwrap();
        let mut by_cell = vec![Vec::new(); usize::from(h) * 10];
        let mut shapes: Vec<Tile> = Vec::new();
        for piece in 0..7 {
            for (r, mask) in moves.masks(piece).into_iter().enumerate() {
                if let Some(t) = shapes
                    .iter_mut()
                    .find(|t| t.piece == piece && t.mask == mask)
                {
                    t.aliases |= 1 << r;
                    continue;
                }
                let mut m = mask;
                let offsets = std::array::from_fn(|_| {
                    let j = m.trailing_zeros();
                    m &= m - 1;
                    j
                });
                shapes.push(Tile {
                    piece,
                    aliases: 1 << r,
                    mask,
                    offsets,
                    sites: 0,
                });
            }
        }
        // Recover the physical candidates through APDP, retaining the
        // gapped ILC rows separately for residual-domain projection.
        let projected = projection::Rows::compile(&catalog);
        let mut lookup = Vec::new();
        for &id in &projected.physical {
            let cells = catalog.skeleton(id).cells;
            let y = cells.trailing_zeros() / 10;
            let mut cols = cells;
            cols |= cols >> 10;
            cols |= cols >> 20;
            cols |= cols >> 40;
            let start = y * 10 + (cols & FLOOR).trailing_zeros();
            let shape = shapes
                .iter_mut()
                .find(|t| t.mask == cells >> start)
                .unwrap();
            shape.sites |= 1u64 << start;
            let support = if cells & FLOOR != 0 {
                u64::MAX
            } else {
                (cells >> 10) & !cells
            };
            lookup.push((!catalog.apdp_row_is_static_exact(id), cells, support));
        }
        lookup.sort_unstable();
        for (_, cells, support) in lookup {
            let mut c = cells;
            while c != 0 {
                by_cell[c.trailing_zeros() as usize].push((cells, support));
                c &= c - 1;
            }
        }
        let undo = (0..=h)
            .map(|c| {
                let mut patterns = Vec::new();
                for old in c.saturating_sub(4)..=c {
                    for deleted in 0u32..(1 << h) {
                        if deleted.count_ones() != u32::from(c - old)
                            || deleted & ((1 << old) - 1) != 0
                        {
                            continue;
                        }
                        let mut rows = low(old);
                        let mut mapping = [0; 5];
                        let mut j = c;
                        for y in old..h {
                            if deleted & (1 << y) != 0 {
                                rows |= FLOOR << (10 * y);
                            } else {
                                mapping[usize::from(j - y)] |= FLOOR << (10 * j);
                                j += 1;
                            }
                        }
                        let mut tiles = Vec::new();
                        for (i, t) in shapes.iter().enumerate() {
                            let mut possible = t.sites & !low(old);
                            let mut sites = 0;
                            while possible != 0 {
                                let p = possible.trailing_zeros();
                                let tile = t.mask << p;
                                if (old..h).all(|y| {
                                    deleted & (1 << y) == 0 || tile & (FLOOR << (10 * y)) != 0
                                }) {
                                    sites |= 1u64 << p;
                                }
                                possible &= possible - 1;
                            }
                            if sites != 0 {
                                tiles.push((i, sites));
                            }
                        }
                        if !tiles.is_empty() {
                            patterns.push(Restore {
                                old,
                                rows,
                                mapping,
                                tiles,
                            });
                        }
                    }
                }
                patterns
            })
            .collect();
        Self {
            height: h,
            first,
            moves,
            shapes,
            undo,
            by_cell,
            projected,
        }
    }
    fn children(&self, b: u64, p: usize, out: &mut Vec<u64>) {
        if self.first && b != 0 && empty(b) {
            return;
        }
        let mut locks = self.moves.locks(b, p);
        let masks = self.moves.masks(p);
        for r in 0..4 {
            for j in 0..r {
                if masks[r] == masks[j] {
                    locks[r] &= !locks[j];
                }
            }
            let mut sites = locks[r];
            while sites != 0 {
                out.push(add(b, masks[r] << sites.trailing_zeros()));
                sites &= sites - 1;
            }
        }
    }
    // Undo simultaneous deletion. Each restored full row must contain
    // a tile cell. The other rows retain their relative order.
    fn parents(&self, b: u64, mut take: impl FnMut(u64) -> bool) -> bool {
        self.predecessors(b, |p, _, lock| lock.reachable(self, p) && take(p))
    }
    // The caller can reject absent, redundant or out-of-scope fields
    // before paying for ordered rotation kicks.
    #[inline]
    fn predecessors(&self, b: u64, take: impl FnMut(u64, u8, Lock<'_>) -> bool) -> bool {
        self.predecessors_for(b, |_| true, take)
    }
    #[inline]
    fn predecessors_for(
        &self,
        b: u64,
        accepts: impl Fn(u8) -> bool,
        mut take: impl FnMut(u64, u8, Lock<'_>) -> bool,
    ) -> bool {
        for recipe in &self.undo[usize::from(cleared(b))] {
            if !accepts(recipe.old) {
                continue;
            }
            if self.undo_tiles(b, recipe, &recipe.tiles, &mut take) {
                return true;
            }
        }
        false
    }
    #[inline]
    fn undo_tiles(
        &self,
        b: u64,
        recipe: &Restore,
        tiles: &[(usize, u64)],
        mut take: impl FnMut(u64, u8, Lock<'_>) -> bool,
    ) -> bool {
        let filled = recipe.fill(b);
        let above = super::reachability::vertical_shadow(filled, 10) >> 10;
        for &(kind, anchors) in tiles {
            let t = &self.shapes[kind];
            let mut sites = t.contained(anchors, filled);
            while sites != 0 {
                let i = sites.trailing_zeros();
                sites &= sites - 1;
                let tile = t.mask << i;
                let parent = filled ^ tile;
                if tile & FLOOR == 0 && (tile >> 10) & parent == 0 {
                    continue;
                }
                if self.first && parent != 0 && empty(parent) {
                    continue;
                }
                // The highest cell of a tile in each column has no
                // tile cell above it. Its shadow query is therefore
                // identical on filled and on the restored parent.
                let roof = tile & !(tile >> 10);
                debug_assert_eq!(
                    above & roof != 0,
                    super::reachability::vertical_shadow(parent, 10) & tile != 0
                );
                debug_assert_eq!(add(parent, tile), b);
                if take(
                    parent,
                    recipe.old,
                    Lock {
                        shape: t,
                        anchor: i,
                        obstructed: above & roof != 0,
                    },
                ) {
                    return true;
                }
            }
        }
        false
    }
    // No clear: all tiles remain supported. Conversely overlapping
    // column intervals have a consistent vertical order. In a shortest
    // cycle the tile with the leftmost right endpoint and both neighbours
    // share that endpoint, giving a shortcut or a contradiction. Any
    // topological order gives supported drops.
    fn cover(&self, b: u64, left: u64) -> bool {
        if left == 0 {
            return true;
        }
        let x = left << 10;
        let y = left >> 10;
        let edge = low(6) / FLOOR;
        let u = (left & !edge) >> 1;
        let v = (left & !(edge << 9)) << 1;
        let thin = left & !((x & y) | (u & v) | ((x | y) & (u | v)));
        let cell = if thin != 0 { thin } else { left }.trailing_zeros() as usize;
        for &(tile, support) in &self.by_cell[cell] {
            if left & tile == tile && support & b != 0 && self.cover(b, left ^ tile) {
                return true;
            }
        }
        false
    }
    fn reachable(&self, b: u64, memo: &mut [u64]) -> bool {
        if b == 0 {
            return true;
        }
        let slot = (b.wrapping_mul(0x9e3779b97f4a7c15) >> 44) as usize;
        let seen = memo[slot];
        if seen >> 1 == b {
            return seen & 1 != 0;
        }
        let answer = if cleared(b) == 0 {
            let left = low(6) / FLOOR;
            let mut linked = b & FLOOR;
            loop {
                let more = linked
                    | (b & ((linked << 10)
                        | (linked >> 10)
                        | ((linked & !left) >> 1)
                        | ((linked & !(left << 9)) << 1)));
                if linked == more {
                    break;
                }
                linked = more;
            }
            linked == b && self.cover(b, b)
        } else {
            // Every occupied row requires an occupied row directly below
            // it. Placement is connected and supported. Deletion only
            // removes rows and shifts the remaining ones together.
            let mut rows = b;
            rows |= rows >> 1;
            rows |= rows >> 2;
            rows |= rows >> 4;
            rows |= rows >> 2;
            let filled = (rows & (low(6) / FLOOR)) * FLOOR;
            filled & (filled + 1) == 0 && self.parents(b, |p| self.reachable(p, memo))
        };
        memo[slot] = (b << 1) | u64::from(answer);
        answer
    }
    fn previous(&self, layer: &[u64], workers: usize) -> Vec<u64> {
        let cursor = AtomicUsize::new(0);
        let mut all = std::thread::scope(|s| {
            let mut jobs = Vec::new();
            for _ in 0..workers {
                jobs.push(s.spawn(|| {
                    let mut memo = vec![0u64; 1 << 20];
                    let mut keys = Vec::new();
                    loop {
                        let i = cursor.fetch_add(64, Ordering::Relaxed);
                        if i >= layer.len() {
                            break;
                        }
                        for &b in &layer[i..(i + 64).min(layer.len())] {
                            self.parents(b, |p| {
                                if self.reachable(p, &mut memo) {
                                    keys.push(p);
                                }
                                false
                            });
                        }
                    }
                    keys.sort_unstable();
                    keys.dedup();
                    keys
                }));
            }
            let mut all = Vec::new();
            for j in jobs {
                all.append(&mut j.join().unwrap());
            }
            all
        });
        all.sort_unstable();
        all.dedup();
        all
    }
    fn suffix(&self, min: usize, workers: usize) -> Vec<u64> {
        let top = usize::from(self.height) * 10 / 4;
        let mut layer = vec![low(self.height)];
        let mut keys = layer.clone();
        let time = Instant::now();
        for k in (min..top).rev() {
            layer = self.previous(&layer, workers);
            if self.first && k != 0 && k % 5 == 0 {
                layer.push(low((k / 5 * 2) as u8));
                layer.sort_unstable();
                layer.dedup();
            }
            let mut digest = Sha256::new();
            for &b in &layer {
                digest.update(b.to_le_bytes());
            }
            eprintln!(
                "h={} k={k} live={} sha={:x} t={:?}",
                self.height,
                layer.len(),
                digest.finalize(),
                time.elapsed()
            );
            keys.extend_from_slice(&layer);
        }
        keys
    }
}

#[test]
#[ignore = "supervised offline generator, see the graph projection research"]
fn generate_hydra() {
    assert_eq!(
        std::env::var("CLEARRA_RUNTIME_SUPERVISED").as_deref(),
        Ok("1")
    );
    assert_eq!(
        std::env::var("CLEARRA_RUNTIME_PROFILE").as_deref(),
        Ok("benchmark-search")
    );
    let workers = clearra_core_domain::runtime_cpu_capacity::CpuCapacity::current().hard_limit();
    let task = std::env::var("CLEARRA_GRAPH").unwrap();
    let (height, first, max) = match task.as_str() {
        "all2" => (2, true, 5),
        "all4" => (4, false, 10),
        "first4" => (4, true, 10),
        "partial6" => (6, true, 15),
        _ => panic!("unknown graph"),
    };
    let g = Graph::new(height, first);
    let start = Instant::now();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../_local/artifacts/hydra-clearra");
    std::fs::create_dir_all(&base).unwrap();
    let path = base.join(format!("{task}.bin"));
    let keys = if height == 6 {
        g.partial_six(&base)
    } else {
        projection::project(&g, workers)
            .into_iter()
            .flatten()
            .collect()
    };
    let n = keys.len();
    eprintln!(
        "task={task} workers={workers} vertices={n} time={:?}",
        start.elapsed()
    );
    let edges = write_graph(&path, height, keys, workers, |b, p, out| {
        if b.count_ones() / 4 < max {
            g.children(b, p, out);
        }
    });
    assert_eq!(super::hydra_writer::audit(&path, height, first, n), edges);
    let mut file = std::fs::File::open(&path).unwrap();
    let mut digest = Sha256::new();
    let len = std::io::copy(&mut file, &mut digest).unwrap();
    eprintln!(
        "task={task} vertices={n} edges={edges} bytes={len} sha={:x} time={:?}",
        digest.finalize(),
        start.elapsed()
    );
}

// Reuse a completed four-row graph as a set of physical witnesses, never
// as an edge list. Its IDs are unusable in a larger induced subgraph.
fn base4(path: &Path) -> Vec<u64> {
    use std::io::{BufReader, Read};
    let mut f = BufReader::new(std::fs::File::open(path).unwrap());
    let mut keys = Vec::new();
    let mut row = [0; 765];
    let mut bytes = [0; 8];
    while f.read(&mut bytes[3..4]).unwrap() != 0 {
        f.read_exact(&mut bytes[4..]).unwrap();
        let k = u64::from_be_bytes(bytes);
        let mut b = 0;
        for shift in [0, 10, 20, 30] {
            b |= (((k >> shift) & FLOOR).reverse_bits() >> 54) << shift;
        }
        keys.push(b);
        for _ in 0..7 {
            f.read_exact(&mut row[..1]).unwrap();
            let len = 3 * usize::from(row[0]);
            f.read_exact(&mut row[..len]).unwrap();
        }
    }
    keys
}
impl Graph {
    // A two-line PC can be bypassed. Leave one pair of columns open
    // outside the next piece, place it on the other four O's, then
    // complete the bottom two rows. The result is the shifted first
    // piece, without an intermediate PC. The same bridge can be lifted.
    fn partial_six(&self, base: &Path) -> Vec<u64> {
        let mut keys = base4(&base.join("all4.bin"));
        super::hydra_writer::audit(&base.join("all4.bin"), 4, false, keys.len());

        // Lift only states backed by a four-row witness. Some of the
        // new bridges below already use the full height of the target.
        let orig = keys.len();
        let mut first = Vec::new();
        for p in 0..7 {
            self.children(0, p, &mut first);
        }
        for b in first.into_iter().filter(|b| *b >> 40 == 0) {
            let well = (0..5)
                .map(|x| 3u64 << (2 * x))
                .find(|&pair| (b & (pair * (low(6) / FLOOR))) == 0)
                .unwrap();
            let mut floor = 0;
            for pair in (0..5).map(|x| 3u64 << (2 * x)).filter(|&v| v != well) {
                floor |= pair | (pair << 10);
                keys.push(floor);
            }
            let bridge = floor | (b << 20);
            keys.push(bridge);
        }
        for i in 0..orig {
            if keys[i] >> 40 == 0 {
                keys.push((keys[i] << 20) | low(2));
            }
        }
        let mut dest = Vec::new();
        let mut traces = 0;
        for name in ["received-check.csv", "final-check.csv"] {
            let data = std::fs::read_to_string(base.join(name)).unwrap();
            let mut previous = 0;
            for (i, line) in data.lines().skip(1).enumerate() {
                let mut fields = line.split(',');
                let k = fields.nth(1).unwrap().parse::<usize>().unwrap();
                let code = fields.next().unwrap().as_bytes()[0];
                let p = b"IJLOSTZ".iter().position(|&a| a == code).unwrap();
                let mut field = || {
                    u64::from_str_radix(fields.next().unwrap().strip_prefix("0x").unwrap(), 16)
                        .unwrap()
                };
                let parent = field();
                let child = field();
                assert_eq!(k, i % 15 + 1);
                if k == 1 {
                    previous = 0;
                }
                assert_eq!(parent, previous);
                dest.clear();
                self.children(parent, p, &mut dest);
                assert!(dest.contains(&child), "{name} row {i}");
                if k == 15 {
                    assert_eq!(child, low(6));
                    traces += 1;
                }
                keys.push(child);
                previous = child;
            }
            assert_eq!(previous, low(6));
        }
        eprintln!("validated {traces} complete six-line traces");
        keys.sort_unstable();
        keys.dedup();
        keys
    }
}

#[path = "hydra_membership.rs"]
mod membership;

#[path = "hydra_boundary.rs"]
mod boundary;

#[path = "hydra_one_clear.rs"]
mod one_clear;

#[path = "hydra_projection.rs"]
mod projection;

#[path = "hydra_strips.rs"]
mod strips;

#[path = "hydra_stream.rs"]
mod stream;
