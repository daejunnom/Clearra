//! Exhaustive first-PC differential check. Neither run's ranks, window
//! boundaries nor iteration order define the key space of this comparison.
use super::super::super::{
    compact_exact_u64_map::{ExactU64MemoMap, ExactU64MemoStorage},
    grounded_cut::full_rows_10,
    hydra_muse::encode_four,
};
use super::*;
use crate::reachability_reference::reference_spawn_lock_anchors;
use clearra_core_domain::piece::piece_kind::PieceKind;
use clearra_rules::kicks::KickTableProfileId;

const PIECES: [PieceKind; 7] = [
    PieceKind::I,
    PieceKind::J,
    PieceKind::L,
    PieceKind::O,
    PieceKind::S,
    PieceKind::T,
    PieceKind::Z,
];
const FIRST_FOUR: &str = "fd73c4088b8a51742bd1a1653336bec994a504bd673be921a86068785bf512fd";
const VERTICES: usize = 15_185_706;

fn read_layer(job: &Job, k: usize) -> Vec<u64> {
    let mut layer = Vec::new();
    for c in 0..=4 * k / 10 {
        job.scan(Cell::live(k, c), |dag| {
            let start = layer.len();
            for key in dag.boards() {
                assert_eq!(key >> 40, 0);
                assert_eq!(key.count_ones() as usize, 4 * k);
                assert_eq!(full_rows_10(key), (1 << c) - 1, "k={k} c={c} {key:#x}");
                layer.push(key);
            }
            assert_eq!((layer.len() - start) as u64, dag.fields());
        });
    }
    layer.sort_unstable();
    assert!(layer.windows(2).all(|w| w[0] < w[1]), "duplicate at k={k}");
    layer
}

// A separate normalization from Graph::children/add: collect every
// surviving row in order above the full rows, even on simultaneous clears.
fn sink(filled: u64) -> u64 {
    let mut packed = 0;
    let mut full = 0;
    for y in (0..4).rev() {
        let row = (filled >> (10 * y)) & FLOOR;
        if row == FLOOR {
            full += 1;
        } else {
            packed = (packed << 10) | row;
        }
    }
    (packed << (10 * full)) | low(full)
}

// Keep all orientation aliases until after line deletion. The independent
// scalar BFS also allows pieces above the target, so clip its final locks.
fn replay(g: &Graph, key: u64, p: usize, sample: bool, out: &mut Vec<u64>) {
    out.clear();
    if g.first && key != 0 && empty(key) {
        return;
    }
    let masks = g.moves.masks(p);
    let locks = g.moves.locks(key, p);
    if sample {
        let mut oracle =
            reference_spawn_lock_anchors(10, 4, key, PIECES[p], KickTableProfileId::Jstris180)
                .unwrap();
        for (bits, mask) in oracle.iter_mut().zip(masks) {
            *bits &= (1u64 << (40 - mask.ilog2())) - 1;
        }
        assert_eq!(locks, oracle, "lock disagreement {key:#x} piece={p}");
    }
    for (mut sites, mask) in locks.into_iter().zip(masks) {
        while sites != 0 {
            let tile = mask << sites.trailing_zeros();
            sites &= sites - 1;
            assert_eq!(tile & key, 0);
            assert_eq!(tile >> 40, 0);
            out.push(sink(key | tile));
        }
    }
}

// The target layer has already been compared key for key. Share its
// exact index, and require every nonroot vertex to have an incoming edge.
fn compare_edges(
    a: &Graph,
    b: &Graph,
    workers: usize,
    parents: &[u64],
    targets: &[u64],
) -> ([u64; 7], usize) {
    let mut index = ExactU64MemoMap::new(ExactU64MemoStorage::Compact);
    index.try_reserve(targets.len()).unwrap();
    for (id, &key) in targets.iter().enumerate() {
        assert!(index.insert(key, u32::try_from(id).unwrap()).is_none());
    }
    let incoming: Vec<_> = (0..targets.len().div_ceil(64))
        .map(|_| AtomicU64::new(0))
        .collect();
    let cursor = AtomicUsize::new(0);
    let mut total = [0u64; 7];
    let mut samples = 0;
    std::thread::scope(|s| {
        let mut joins = Vec::new();
        for _ in 0..workers.min(parents.len().div_ceil(256)) {
            joins.push(s.spawn(|| {
                let mut expected = Vec::with_capacity(128);
                let mut actual = Vec::with_capacity(128);
                let mut counts = [0u64; 7];
                let mut checked = 0usize;
                loop {
                    let start = cursor.fetch_add(256, Ordering::Relaxed);
                    if start >= parents.len() {
                        break;
                    }
                    let batch = &parents[start..parents.len().min(start + 256)];
                    for (j, &key) in batch.iter().enumerate() {
                        let terminal = key == low(4) || (a.first && key != 0 && empty(key));
                        let sample = !terminal && (start + j).is_multiple_of(4096);
                        checked += usize::from(sample);
                        let mut outgoing = false;
                        for (p, count) in counts.iter_mut().enumerate() {
                            expected.clear();
                            a.children(key, p, &mut expected);
                            if terminal {
                                assert!(expected.is_empty(), "edge after PC {key:#x}");
                            }
                            replay(b, key, p, sample, &mut actual);
                            for list in [&mut expected, &mut actual] {
                                list.retain(|child| index.get(child).is_some());
                                list.sort_unstable();
                                list.dedup();
                            }
                            assert_eq!(expected, actual, "edge disagreement {key:#x} piece={p}");
                            *count += actual.len() as u64;
                            outgoing |= !actual.is_empty();
                            for child in &actual {
                                let id = *index.get(child).unwrap() as usize;
                                incoming[id >> 6].fetch_or(1 << (id & 63), Ordering::Relaxed);
                            }
                        }
                        assert_eq!(outgoing, !terminal, "invalid sink {key:#x}");
                    }
                }
                (counts, checked)
            }));
        }
        for j in joins {
            let (counts, checked) = j.join().unwrap();
            samples += checked;
            for (sum, n) in total.iter_mut().zip(counts) {
                *sum += n;
            }
        }
    });
    let reached: usize = incoming
        .iter()
        .map(|bits| bits.load(Ordering::Relaxed).count_ones() as usize)
        .sum();
    assert_eq!(reached, targets.len(), "unreachable target(s)");
    (total, samples)
}

// In-memory projection has no window scheduling or intermediate I/O.
// Keep this control separate so the effect of geometry alone is visible.
// The all-PC policy has a different outgoing relation at the 5th ply.
#[test]
#[ignore = "supervised comparison of both four-row PC policies"]
fn hydra_compare_projection() {
    let (workers, _) = membership::config();
    for first in [true, false] {
        let project = |filtered: bool| {
            let start = Instant::now();
            let g = Graph::new(4, first);
            let mut layers = if filtered {
                projection::project_plan::<true>(&g, workers)
            } else {
                projection::project(&g, workers)
            };
            let compute = start.elapsed();
            projection::sort_layers(&mut layers, workers);
            let count = layers.iter().map(Vec::len).sum::<usize>();
            assert_eq!(count, VERTICES);
            eprintln!(
                "MEMORY first={first} filtered={filtered} compute_ms={} sorted_ms={}",
                compute.as_millis(),
                start.elapsed().as_millis()
            );
            (g, layers)
        };
        let (a, layers) = project(!first);
        let (b, other) = project(first);
        assert_eq!(layers.len(), other.len());
        for (k, (u, v)) in layers.iter().zip(&other).enumerate() {
            assert!(u == v, "layer mismatch k={k}");
            assert!(u.windows(2).all(|w| w[0] < w[1]));
        }
        let mut edges = 0;
        let mut samples = 0;
        for (k, layer) in layers.iter().enumerate() {
            let next = other.get(k + 1).map_or(&[][..], Vec::as_slice);
            let (counts, n) = compare_edges(&a, &b, workers, layer, next);
            edges += counts.iter().sum::<u64>();
            samples += n;
        }
        eprintln!("QUALIFIED first={first} memory={VERTICES} edges={edges} bfs_boards={samples}");
    }
}

pub(super) fn verify_four(job: &Job) {
    let start = Instant::now();
    let mut keys = Vec::with_capacity(VERTICES);
    for k in 0..=10 {
        keys.extend(read_layer(job, k));
    }
    assert_eq!(keys.len(), VERTICES);
    let bytes = encode_four(&keys, true);
    assert_eq!(digest(&bytes), FIRST_FOUR);
    let mut d = Dag::decode(&bytes);
    assert_eq!(d.fields(), VERTICES as u64);
    d.accelerate();
    assert!(keys.iter().all(|&b| d.contains(b)));
    eprintln!(
        "VERIFIED vertices={} plan={} encode_audit_ms={}",
        keys.len(),
        job.plan.0,
        start.elapsed().as_millis()
    );
}

pub(super) fn compare_four(a: &Job, b: &Job) {
    assert_ne!(a.out.canonicalize().unwrap(), b.out.canonicalize().unwrap());
    for job in [a, b] {
        assert_eq!((job.g.height, job.g.first), (4, true));
    }
    let start = Instant::now();
    let mut keys = Vec::with_capacity(VERTICES);
    let mut offsets = vec![0];
    for k in 0..=10 {
        let baseline = read_layer(a, k);
        let filtered = read_layer(b, k);
        assert_eq!(baseline.len(), filtered.len(), "k={k}");
        if let Some(i) = baseline.iter().zip(&filtered).position(|(x, y)| x != y) {
            panic!(
                "k={k} i={i} baseline={:#x} filtered={:#x}",
                baseline[i], filtered[i]
            );
        }
        keys.extend(baseline);
        offsets.push(keys.len());
    }
    assert_eq!(keys.len(), VERTICES);
    assert_eq!(&keys[..offsets[1]], &[0]);
    assert_eq!(&keys[offsets[10]..], &[low(4)]);
    // Recreate the canonical bytes used by check_four, so two versions
    // sharing the same omission cannot silently certify one another.
    assert_eq!(digest(&encode_four(&keys, true)), FIRST_FOUR);
    offsets.push(keys.len());
    let mut edges = 0u64;
    let mut sampled = 0usize;
    for (k, range) in offsets.windows(3).enumerate() {
        let parents = &keys[range[0]..range[1]];
        let targets = &keys[range[1]..range[2]];
        let (counts, n) = compare_edges(&a.g, &b.g, b.workers, parents, targets);
        let layer_edges = counts.iter().sum::<u64>();
        edges += layer_edges;
        sampled += n;
        eprintln!(
            "COMPARE k={k} live={} edges={layer_edges} ijlostz={counts:?} bfs_boards={n}",
            parents.len()
        );
    }
    eprintln!(
        "QUALIFIED first4 live={} edges={edges} bfs_boards={sampled} sha={FIRST_FOUR} ms={}",
        keys.len(),
        start.elapsed().as_millis()
    );
}
