//! On-demand adjacency in a positive snapshot. A miss only has
//! authority inside the induced graph, never in the full graph.
use super::super::hydra_muse::{encode, Dag};
use super::*;
use std::fs;
const CELLS: usize = 16 * 7;
fn slot(b: u64) -> usize {
    (b.count_ones() / 4 * 7 + b.trailing_ones() / 10) as usize
}
fn member(i: usize) -> String {
    format!("k{:02}-c{}.dag", i / 7, i % 7)
}
struct Snapshot(Vec<Option<Dag>>);
impl Snapshot {
    fn load(dir: &Path) -> Self {
        Self(
            (0..CELLS)
                .map(|i| {
                    let path = dir.join(member(i));
                    if !path.try_exists().unwrap() {
                        return None;
                    }
                    let mut dag = Dag::decode(&fs::read(path).unwrap());
                    assert!(dag.first_pc());
                    assert_eq!(
                        (dag.height(), dag.kind(), dag.plies()),
                        (6, 3, 1 << (i / 7))
                    );
                    if std::env::var_os("CLEARRA_MUSE_SCALAR").is_none() {
                        dag.accelerate();
                    }
                    Some(dag)
                })
                .collect(),
        )
    }
    fn includes(&self, b: u64) -> bool {
        b >> 60 == 0
            && b.count_ones().is_multiple_of(4)
            && self.0[slot(b)].as_ref().is_some_and(|d| d.contains(b))
    }
    fn adjacent(&self, g: &Graph, b: u64, piece: usize, out: &mut Vec<u64>) {
        g.adjacent(b, piece, out, |v| self.includes(v))
    }
}
impl Graph {
    fn adjacent(&self, b: u64, piece: usize, out: &mut Vec<u64>, includes: impl Fn(u64) -> bool) {
        assert!(includes(b));
        out.clear();
        self.children(b, piece, out);
        out.retain(|&child| includes(child));
        out.sort_unstable();
        out.dedup();
    }
}
pub(super) fn config() -> (usize, std::path::PathBuf) {
    assert_eq!(
        std::env::var("CLEARRA_RUNTIME_SUPERVISED").as_deref(),
        Ok("1")
    );
    assert_eq!(
        std::env::var("CLEARRA_RUNTIME_PROFILE").as_deref(),
        Ok("benchmark-search")
    );
    let workers = clearra_core_domain::runtime_cpu_capacity::CpuCapacity::current().hard_limit();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../_local/artifacts/hydra-clearra");
    (workers, base)
}
#[test]
#[ignore = "encode muse918 shards from four-row witnesses and six-row traces"]
fn export_muse_snapshot() {
    let (workers, base) = config();
    let dir = base.join("snapshot");
    fs::create_dir_all(&dir).unwrap();
    let start = Instant::now();
    let keys = Graph::new(6, true).partial_six(&base);
    let count = keys.len();
    let mut buckets: Vec<Vec<u64>> = (0..CELLS).map(|_| Vec::new()).collect();
    for key in keys {
        buckets[slot(key)].push(key);
    }
    let mut jobs: Vec<_> = buckets
        .iter()
        .enumerate()
        .filter(|(_, v)| !v.is_empty())
        .collect();
    jobs.sort_unstable_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    let cursor = AtomicUsize::new(0);
    let prepare = start.elapsed();
    let bytes = std::thread::scope(|s| {
        let mut joins = vec![];
        for _ in 0..workers.min(jobs.len()) {
            joins.push(s.spawn(|| {
                let mut total = 0;
                while let Some(&(i, keys)) = jobs.get(cursor.fetch_add(1, Ordering::Relaxed)) {
                    let path = dir.join(member(i));
                    let data = encode(keys, false);
                    if path.try_exists().unwrap() {
                        assert!(fs::read(&path).unwrap() == data);
                    } else {
                        let tmp = path.with_extension("part");
                        fs::write(&tmp, &data).unwrap();
                        let mut check = Dag::decode(&fs::read(&tmp).unwrap());
                        assert_eq!(check.plies(), 1 << (i / 7));
                        assert!(!check.is_complete(i / 7));
                        check.accelerate();
                        assert!(keys.iter().all(|&b| check.contains(b)));
                        fs::rename(tmp, &path).unwrap();
                    }
                    let mut sha = Sha256::new();
                    for key in keys {
                        sha.update(key.to_le_bytes());
                    }
                    eprintln!(
                        "MUSE k={} c={} n={} bytes={} keys={:x} dag={:x}",
                        i / 7,
                        i % 7,
                        keys.len(),
                        data.len(),
                        sha.finalize(),
                        Sha256::digest(&data)
                    );
                    total += data.len();
                }
                total
            }));
        }
        joins.into_iter().map(|j| j.join().unwrap()).sum::<usize>()
    });
    eprintln!(
        "SNAPSHOT vertices={count} shards={} bytes={bytes} prepare_ms={} total_ms={}",
        jobs.len(),
        prepare.as_millis(),
        start.elapsed().as_millis()
    );
}
// Compare physical endpoints against serialized records in external
// order. The reference maps sorted 32-bit IDs back to internal fields.
#[test]
#[ignore = "verify on-demand six-row edges against an explicit Hydra graph"]
fn replay_muse_snapshot() {
    use std::io::{BufReader, Read};
    let (workers, base) = config();
    let start = Instant::now();
    let graph = Graph::new(6, true);
    let snapshot = Snapshot::load(&base.join("snapshot"));
    let load = start.elapsed();
    let mut f =
        BufReader::with_capacity(1 << 20, fs::File::open(base.join("partial6.bin")).unwrap());
    let mut keys = Vec::<u64>::new();
    let mut examples = Vec::new();
    let mut histogram = [0usize; CELLS];
    let mut bytes = [0; 8];
    let mut buf = [0; 255 * 4];
    while f.read(&mut bytes[..1]).unwrap() != 0 {
        f.read_exact(&mut bytes[1..]).unwrap();
        assert_eq!(bytes[0] >> 4, 0);
        let key = super::super::hydra_writer::external(u64::from_be_bytes(bytes));
        let bucket = &mut histogram[slot(key)];
        let take = *bucket < 64 || (*bucket).is_multiple_of(257);
        *bucket += 1;
        keys.push(key);
        for piece in 0..7 {
            f.read_exact(&mut buf[..1]).unwrap();
            let len = usize::from(buf[0]) * 4;
            f.read_exact(&mut buf[..len]).unwrap();
            if take {
                let expected = buf[..len]
                    .chunks_exact(4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                    .collect::<Vec<_>>();
                examples.push((key, piece, expected));
            }
        }
    }
    assert_eq!(keys.len(), 30_411_123);
    let queries = examples.len();
    let pos = AtomicUsize::new(0);
    let begin = Instant::now();
    let edges = std::thread::scope(|s| {
        let mut joins = vec![];
        for _ in 0..workers {
            joins.push(s.spawn(|| {
                let mut out = Vec::new();
                let mut reference = Vec::new();
                let mut total = 0;
                loop {
                    let i = pos.fetch_add(256, Ordering::Relaxed);
                    if i >= queries {
                        break;
                    }
                    for (parent, piece, expected) in &examples[i..(i + 256).min(queries)] {
                        snapshot.adjacent(&graph, *parent, *piece, &mut out);
                        reference.clear();
                        reference.extend(expected.iter().map(|&j| keys[j as usize]));
                        reference.sort_unstable();
                        assert_eq!(out, reference, "field={parent:x},piece={piece}");
                        total += out.len();
                    }
                }
                total
            }));
        }
        joins.into_iter().map(|j| j.join().unwrap()).sum::<usize>()
    });
    eprintln!(
        "REPLAY queries={queries} edges={edges} load_ms={} query_ms={} total_ms={}",
        load.as_millis(),
        begin.elapsed().as_millis(),
        start.elapsed().as_millis()
    );
}

#[test]
fn corrected_i_half_turn_restores_exact_successor() {
    let mut children = Vec::new();
    Graph::new(6, true).children(0xfe1ff7fdff7dff, 0, &mut children);
    assert!(children.contains(&0xfe3f7fffffffff));
}

#[test]
#[ignore = "look up one hexadecimal board and one piece in a four-row live DAG or six-row positive snapshot"]
fn hydra_neighbors() {
    let (_, base) = config();
    let word = std::env::var("CLEARRA_HYDRA_BOARD").unwrap();
    let b = u64::from_str_radix(word.trim_start_matches("0x"), 16).unwrap();
    assert!(b >> 60 == 0 && b.count_ones().is_multiple_of(4));
    let piece = std::env::var("CLEARRA_HYDRA_PIECE").unwrap();
    assert_eq!(piece.len(), 1);
    let index = "IJLOSTZ".find(&piece).unwrap();
    if let Some(path) = std::env::var_os("CLEARRA_HYDRA_DAG") {
        let mut dag = Dag::decode(&fs::read(path).unwrap());
        assert_eq!((dag.height(), dag.kind(), dag.plies()), (4, 0, 0x7ff));
        assert!(b >> 40 == 0);
        dag.accelerate();
        if !dag.contains(b) {
            eprintln!("ABSENT board={b:010x}");
            return;
        }
        let mut out = Vec::new();
        let g = Graph::new(dag.height(), dag.first_pc());
        g.adjacent(b, index, &mut out, |v| dag.contains(v));
        eprintln!("LIVE board={b:010x} piece={piece} children={out:010x?}");
        return;
    }
    let dir = std::env::var_os("CLEARRA_HYDRA_SNAPSHOT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| base.join("snapshot"));
    assert!(dir.is_dir());
    let snapshot = Snapshot::load(&dir);
    assert!(snapshot.includes(0));
    if !snapshot.includes(b) {
        eprintln!("UNKNOWN board={b:015x}");
        return;
    }
    let mut out = Vec::new();
    snapshot.adjacent(&Graph::new(6, true), b, index, &mut out);
    eprintln!("SNAPSHOT board={b:015x} piece={piece} children={out:015x?}");
}
