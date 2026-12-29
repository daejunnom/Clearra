//! Occupancy projection of the raw ILC catalog. A vertex forgets the
//! placement history; only the occupied cells and clear count survive.
use super::boundary::{compact_rows, Choices, SupportTable};
use super::*;
use std::sync::atomic::AtomicU64;
pub(super) struct Rows {
    pub(super) physical: Vec<u32>,
    pub(super) remaining: Vec<u64>,
    paired: usize,
}
impl Rows {
    pub(super) fn compile(catalog: &GeometryCatalog) -> Self {
        let mut parts = std::collections::BTreeSet::new();
        let mut owners = vec![0u8; catalog.skeleton_count()];
        for id in 0..catalog.skeleton_count() as u32 {
            let full = catalog.skeleton(id).cells;
            let mut m = full;
            while m != 0 {
                parts.insert(full ^ m.isolate_lowest_one());
                m &= m - 1;
            }
        }
        let mut ids = Vec::new();
        for part in parts {
            for &id in catalog.apdp_index().parent_rows(part) {
                owners[id as usize] += 1;
                if owners[id as usize] == 2 {
                    ids.push(id);
                }
            }
        }
        let paired = ids.len();
        // Gaps may break an arm. They do not invalidate an ILC row.
        ids.extend(
            (0..catalog.skeleton_count() as u32)
                .filter(|&id| catalog.apdp_index().row_support_flags(id) == 0),
        );
        assert_eq!(ids.len(), owners.len());
        let remaining = ids.iter().map(|&id| catalog.skeleton(id).cells).collect();
        ids.retain(|&id| catalog.instantiations(id, 0).next().is_some());
        Self {
            physical: ids,
            remaining,
            paired,
        }
    }
}

use super::strips::{Domain, Space};
struct Plane<'a> {
    rank: Space<'a>,
    bits: Vec<AtomicU64>,
}
impl Plane<'_> {
    #[inline(always)]
    fn index(&self, board: u64) -> Option<usize> {
        self.rank.index(board)
    }
    #[inline(always)]
    fn has(&self, i: usize) -> bool {
        self.bits[i >> 6].load(Ordering::Relaxed) & (1 << (i & 63)) != 0
    }
    #[inline(always)]
    fn claim(&self, i: usize) -> bool {
        let mask = 1 << (i & 63);
        self.bits[i >> 6].fetch_or(mask, Ordering::Relaxed) & mask == 0
    }
}
fn planes(domain: &Domain, k: usize) -> Vec<Plane<'_>> {
    (0..=k * 4 / 10)
        .map(|c| {
            let rank = domain.space(k, c);
            let bits = (0..rank.len().div_ceil(64))
                .map(|_| AtomicU64::new(0))
                .collect();
            Plane { rank, bits }
        })
        .collect()
}
#[derive(Default)]
struct Batch {
    out: Vec<u64>,
    trials: u64,
    projected: u64,
    physics: u64,
    claimed: u64,
    seen: u64,
    work: usize,
}
fn gather<T>(
    layer: &[u64],
    workers: usize,
    scratch: impl Fn() -> T + Sync,
    eval: impl Fn(&mut Batch, &mut T, u64) + Sync,
) -> Batch {
    let pos = AtomicUsize::new(0);
    let mut total = Batch::default();
    std::thread::scope(|s| {
        let mut jobs = vec![];
        for _ in 0..workers.min(layer.len().div_ceil(32)) {
            jobs.push(s.spawn(|| {
                let mut table = scratch();
                let mut local = Batch::default();
                loop {
                    let start = pos.fetch_add(64, Ordering::Relaxed);
                    if start >= layer.len() {
                        break;
                    }
                    for &key in &layer[start..layer.len().min(start + 64)] {
                        eval(&mut local, &mut table, key);
                        local.work += 1;
                    }
                }
                local
            }));
        }
        for j in jobs {
            let mut v = j.join().unwrap();
            total.out.append(&mut v.out);
            total.trials += v.trials;
            total.projected += v.projected;
            total.physics += v.physics;
            total.claimed += v.claimed;
            total.seen += v.seen;
            total.work += usize::from(v.work != 0);
        }
    });
    total
}

// A field preceding its first clear still contains all four cells of
// each placed tile. Every occupied cell has an orthogonal neighbour.
// This is not a valid rejection test after a row has split a tile.
#[inline(always)]
pub(super) fn isolated(b: u64) -> bool {
    super::boundary::isolated_cells(b) != 0
}

// Keep the initiating thread out of the computation, including the
// small tail. Dispatch the largest slices first.
pub(super) fn sort_layers(layers: &mut [Vec<u64>], workers: usize) {
    let mut tasks = layers
        .iter_mut()
        .filter(|v| v.len() > 1)
        .collect::<Vec<_>>();
    tasks.sort_unstable_by_key(|t| t.len());
    let n = workers.min(tasks.len());
    let queue = std::sync::Mutex::new(tasks);
    std::thread::scope(|scope| {
        for _ in 0..n {
            scope.spawn(|| loop {
                let task = queue.lock().unwrap().pop();
                let Some(v) = task else {
                    break;
                };
                v.sort_unstable();
            });
        }
    });
}
pub(super) fn project(g: &Graph, workers: usize) -> Vec<Vec<u64>> {
    project_plan::<false>(g, workers)
}
pub(super) fn project_plan<const FILTER: bool>(g: &Graph, workers: usize) -> Vec<Vec<u64>> {
    assert!(matches!(g.height, 2 | 4) && workers > 0);
    let start = Instant::now();
    let domain = if FILTER {
        Domain::filtered(g, workers)
    } else {
        Domain::new(g, workers)
    };
    let choices = Choices::new(g);
    let top = usize::from(g.height) * 10 / 4;
    let mut layers = vec![Vec::new(); top + 1];
    layers[top].push(low(g.height));
    eprintln!(
        "DOMAIN paired={} total={} heights={:?} ms={}",
        g.projected.paired,
        g.projected.remaining.len(),
        (0..=g.height as usize)
            .map(|i| domain.counts(i).iter().sum::<usize>())
            .collect::<Vec<_>>(),
        start.elapsed().as_millis()
    );
    for k in (0..top).rev() {
        let t = Instant::now();
        let planes = planes(&domain, k);
        let mut pass = gather(
            &layers[k + 1],
            workers,
            SupportTable::new,
            |local, memo, b| {
                g.predecessors(b, |parent, old, lock| {
                    let Some(plane) = planes.get(old as usize) else {
                        return false;
                    };
                    local.trials += 1;
                    if old == 0 && isolated(parent) {
                        return false;
                    }
                    let active = parent >> (10 * old);
                    let index = if FILTER && old == 1 {
                        plane.rank.first_clear_index(active)
                    } else {
                        plane.index(active)
                    };
                    let Some(id) = index else {
                        return false;
                    };
                    local.projected += 1;
                    if plane.has(id) {
                        local.seen += 1;
                        return false;
                    }
                    if old > 0 && !compact_rows(parent) {
                        return false;
                    }
                    local.physics += u64::from(lock.obstructed);
                    // Individual edges can be blocked. Claim a projected
                    // state only when one actual edge has been certified.
                    if lock.reachable(g, parent) && plane.claim(id) {
                        local.claimed += 1;
                        if old != 0
                            || if FILTER {
                                memo.solve_cut(&choices, parent)
                            } else {
                                memo.solve(&choices, parent, parent)
                            }
                        {
                            local.out.push(parent);
                        }
                    }
                    false
                });
            },
        );
        if g.first && k != 0 && k % 5 == 0 {
            pass.out.push(low((k / 5 * 2) as u8));
        }
        let bytes: usize = planes.iter().map(|p| p.bits.len() * 8).sum();
        eprintln!(
            "BACK k={k} work={} in={} trials={} projected={} duplicates={} locks={} unique={} out={} mib={} ms={}",
            pass.work, layers[k+1].len(), pass.trials, pass.projected, pass.seen, pass.physics,
            pass.claimed, pass.out.len(), bytes >> 20, t.elapsed().as_millis()
        );
        layers[k] = pass.out;
    }
    // Zero-clear states have an exact prefix certificate already. For
    // states after a clear, propagate reachability only from the previous
    // certified layer. A legal suffix from a reachable parent is live.
    for k in 1..=top {
        let t = Instant::now();
        let planes = planes(&domain, k - 1);
        let mark = |chunk: &[u64]| {
            for &key in chunk {
                let c = cleared(key) as usize;
                let plane = &planes[c];
                let id = plane.index(key >> (10 * c)).unwrap();
                assert!(plane.claim(id));
            }
        };
        let previous = &layers[k - 1];
        std::thread::scope(|scope| {
            for chunk in previous.chunks(previous.len().div_ceil(workers).max(16384)) {
                scope.spawn(move || mark(chunk));
            }
        });
        let pass = gather(
            &layers[k],
            workers,
            || (),
            |local, _, b| {
                if cleared(b) == 0
                    || g.predecessors(b, |prev, old, lock| {
                        planes.get(old as usize).is_some_and(|p| {
                            p.index(prev >> (10 * old)).is_some_and(|id| p.has(id))
                        }) && lock.reachable(g, prev)
                    })
                {
                    local.out.push(b)
                }
            },
        );
        eprintln!(
            "LINK k={k} n={} live={} ms={}",
            layers[k].len(),
            pass.out.len(),
            t.elapsed().as_millis()
        );
        layers[k] = pass.out;
    }
    layers
}

#[test]
#[ignore = "supervised geometry projection to 4L Hydra, optionally persist the native DAG"]
fn geometry_hydra_projection() {
    let (capacity, base) = super::membership::config();
    let workers = std::env::var("CLEARRA_PROJECT_WORKERS")
        .map(|s| s.parse::<usize>().unwrap())
        .unwrap_or(capacity);
    assert!(workers > 0 && workers <= capacity);
    let first = std::env::var_os("CLEARRA_PROJECT_FIRST").is_some();
    let start = Instant::now();
    let g = Graph::new(4, first);
    let mut layers = project(&g, workers);
    let compute = start.elapsed();
    sort_layers(&mut layers, workers);
    let sorted = start.elapsed();
    if std::env::var_os("CLEARRA_PROJECT_WRITE_LAYERS").is_some() {
        // Same intermediate live-layer representation as the independent
        // comparison. Never consume these files during generation.
        let dir = base.join(if first {
            "project-first4"
        } else {
            "project-all4"
        });
        std::fs::create_dir_all(&dir).unwrap();
        for (k, l) in layers.iter().enumerate() {
            use std::io::Write;
            let mut out = std::io::BufWriter::with_capacity(
                1 << 20,
                std::fs::File::create(dir.join(format!("live-{k}.u64"))).unwrap(),
            );
            for &b in l {
                out.write_all(&b.to_le_bytes()).unwrap();
            }
            out.flush().unwrap();
        }
        eprintln!("PERSIST ms={}", start.elapsed().as_millis());
    }
    let mut size = 0;
    for (k, keys) in layers.iter().enumerate() {
        let mut sha = Sha256::new();
        for &key in keys {
            sha.update(key.to_le_bytes());
        }
        size += keys.len();
        assert!(keys.windows(2).all(|v| v[0] < v[1]));
        eprintln!("RESULT k={k} live={} sha={:x}", keys.len(), sha.finalize());
    }
    eprintln!(
        "GRAPH workers={workers} first={first} live={size} compute_ms={} sorted_ms={} audit_ms={}",
        compute.as_millis(),
        sorted.as_millis(),
        start.elapsed().as_millis()
    );
    assert_eq!(size, 15_185_706);
    if std::env::var_os("CLEARRA_PROJECT_SAVE").is_some() {
        let t = Instant::now();
        let keys = layers.into_iter().flatten().collect::<Vec<_>>();
        let dag = super::super::hydra_muse::encode_four(&keys, first);
        let path = base.join(if first { "first4.dag" } else { "all4.dag" });
        if path.exists() {
            assert!(std::fs::read(&path).unwrap() == dag)
        } else {
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, &dag).unwrap();
            std::fs::rename(tmp, path).unwrap();
        }
        eprintln!(
            "DAG bytes={} sha={:x} ms={}",
            dag.len(),
            Sha256::digest(&dag),
            t.elapsed().as_millis()
        );
    }
}
#[test]
fn two_row_projection_equals_literal_graph() {
    for first in [false, true] {
        let g = Graph::new(2, first);
        let mut actual = project(&g, 2).into_iter().flatten().collect::<Vec<_>>();
        let mut expected = g.suffix(0, 1);
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual, expected);
        let mut filtered = project_plan::<true>(&g, 2)
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        filtered.sort_unstable();
        assert_eq!(filtered, expected);
    }
}

#[test]
fn projection_preserves_every_catalog_mask_and_physical_site() {
    for h in [2, 4, 6] {
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, h, 0, low(h)).unwrap();
        let g = Graph::new(h, true);
        let mut expected = Vec::new();
        let mut sites = Vec::new();
        for id in 0..catalog.skeleton_count() as u32 {
            expected.push(catalog.skeleton(id).cells);
            if catalog.instantiations(id, 0).next().is_some() {
                sites.push(id);
            }
        }
        let mut actual = g.projected.remaining;
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual, expected);
        let mut physical = g.projected.physical;
        physical.sort_unstable();
        assert_eq!(physical, sites);
    }
}

#[test]
#[ignore = "measure the 6L occupancy domain before allocating a rank window"]
fn hydra_measure_domain() {
    let (workers, _) = super::membership::config();
    let time = Instant::now();
    let g = Graph::new(6, true);
    let domain = Domain::new(&g, workers);
    for c in 0..=6 {
        let mut rows = Vec::new();
        for k in (10usize * c).div_ceil(4)..=15 {
            let space = domain.space(k, c);
            let n = space.len();
            if n > 0 {
                for i in (0..n).step_by((n / 8192).max(1)).chain([n - 1]) {
                    let b = space.board(i);
                    assert_eq!(b.count_ones() as usize, k * 4 - 10 * c);
                    assert_eq!(space.index(b), Some(i));
                }
            }
            rows.push((k, n));
        }
        eprintln!(
            "PLAN c={c} half={} counts={rows:?}",
            domain.counts(c).iter().sum::<usize>()
        );
    }
    eprintln!("DOMAIN workers={workers} ms={}", time.elapsed().as_millis());
}
