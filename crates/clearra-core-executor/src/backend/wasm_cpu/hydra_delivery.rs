//! Publish only complete live cells. The stream's rank intervals are
//! unrelated to the codec's word order. Union is on synchronous DAG edges,
//! never on bytes, local node numbers or an overlap of prefix ranges.
use super::super::super::{
    compact_exact_u64_map::{ExactU64MemoMap, ExactU64MemoStorage},
    hydra_muse::{encode, encode_dag, intern},
};
use super::*;
use std::io::{BufReader, BufWriter, Read, Write};

const ENDS: u16 = 0xf00f;
const BITS: usize = 60;

// One input or intermediate can have far more fields than it has states.
// Keep a fixed allowance for frontier tables on top of the strip domain.
// Fail closed on an unrepresentable or oversized merge. Original, sealed
// files are never consumed or removed.
const MAX_WIDTH: usize = 1 << 24;
const MAX_STATES: usize = 1 << 27;
const IN_MEMORY: usize = 1 << 22;

fn map() -> ExactU64MemoMap {
    ExactU64MemoMap::new(ExactU64MemoStorage::Compact)
}

// Each row is a pair of indices into the *next* frontier. These temporary
// indices need not be canonical. Store the larger levels on disk. Check
// the content before using the remapped indices for the output stream.
enum Links {
    Ram(Vec<[u32; 2]>),
    File(PathBuf, usize, [u8; 32]),
}
impl Links {
    fn stage(rows: Vec<[u32; 2]>, ram: &mut usize, path: PathBuf) -> Self {
        if rows.len() <= *ram {
            *ram -= rows.len();
            return Self::Ram(rows);
        }
        let mut file = BufWriter::new(fs::File::create_new(&path).unwrap());
        let mut sha = Sha256::new();
        for &[a, b] in &rows {
            let word = (u64::from(a) | (u64::from(b) << 32)).to_le_bytes();
            file.write_all(&word).unwrap();
            sha.update(word);
        }
        file.flush().unwrap();
        Self::File(path, rows.len(), sha.finalize().into())
    }
    fn reduce(self, ids: &mut Vec<u32>) -> ExactU64MemoMap {
        let mut level = map();
        let mut next = vec![0];
        let mut emit = |[a, b]: [u32; 2]| {
            next.push(intern(&mut level, ids[a as usize], ids[b as usize]));
        };
        match self {
            Self::Ram(rows) => rows.into_iter().for_each(emit),
            Self::File(path, n, expected) => {
                let mut sha = Sha256::new();
                let mut file = BufReader::new(fs::File::open(&path).unwrap());
                for _ in 0..n {
                    let mut bytes = [0; 8];
                    file.read_exact(&mut bytes).unwrap();
                    sha.update(bytes);
                    let word = u64::from_le_bytes(bytes);
                    emit([word as u32, (word >> 32) as u32]);
                }
                let hash: [u8; 32] = sha.finalize().into();
                assert_eq!(hash, expected);
                drop(file);
                fs::remove_file(path).unwrap();
            }
        }
        *ids = next;
        level
    }
}

fn check(dag: &Dag, order: &LayerOrder, plies: u16, fields: u64) {
    assert!(dag.first_pc() && dag.height() == 6 && dag.kind() == LIVE);
    assert_eq!((dag.plies(), dag.fields()), (plies, fields));
    assert!(order.matches(dag));
}

// Explore the reachable product of two automata. At depth d the pair
// (i,j) represents exactly the two residual languages for that prefix.
// Reaching two accepting leaves would duplicate a field across shards.
// Reverse reduction by the codec's own interner removes all equivalent
// pairs. The encoder receives only a single reduced level at a time.
fn union(a: Dag, b: Dag, order: &LayerOrder, k: usize, scratch: &Path, mut ram: usize) -> Vec<u8> {
    let mut counts = [0; 16];
    counts[k] = a.fields() + b.fields();
    for d in [&a, &b] {
        check(d, order, 1 << k, d.fields());
    }
    let mut pending = vec![[1u32, 1u32]];
    let mut links = Vec::with_capacity(BITS);
    let mut states = 0;
    for (depth, (x, y)) in a.levels.into_iter().zip(b.levels).enumerate() {
        let mut addresses = map();
        let mut next = Vec::new();
        states += pending.len();
        assert!(
            states <= MAX_STATES,
            "merge exceeds the external state budget"
        );
        // Overwrite the consumed frontier in place. Each nonempty new
        // pair is numbered in order of discovery.
        for pair in &mut pending {
            let px = x[pair[0] as usize];
            let py = y[pair[1] as usize];
            for side in 0..2 {
                let (i, j) = (px[side], py[side]);
                pair[side] = if i | j == 0 {
                    0
                } else if depth + 1 == BITS {
                    assert!(i == 0 || j == 0, "duplicate field across live shards");
                    1
                } else {
                    let id = intern(&mut addresses, i, j);
                    if id as usize > next.len() {
                        assert!(next.len() < MAX_WIDTH, "merge exceeds frontier budget");
                        next.push([i, j]);
                    }
                    id
                };
            }
        }
        drop(addresses);
        links.push(Links::stage(
            pending,
            &mut ram,
            scratch.join(format!("depth-{depth}")),
        ));
        pending = next;
    }
    assert_eq!(links.len(), BITS);
    let mut ids = vec![0, 1];
    let levels = links.into_iter().rev().map(|l| l.reduce(&mut ids));
    let bytes = encode_dag(&order.order, counts, true, LIVE, levels);
    assert_eq!(ids, [0, 1]);
    bytes
}

// Exhaustively verify inclusion by simultaneous transitions. Two paths
// reaching the same pair share the rest of the proof. Source blocks are
// small and disjoint. Their cardinality sum rules out any extras.
fn subset(source: &Dag, product: &Dag) {
    let mut active = vec![[1u32, 1u32]];
    for (a, b) in source.levels.iter().zip(&product.levels) {
        let mut next = Vec::new();
        for [i, j] in active {
            for (&x, &y) in a[i as usize].iter().zip(&b[j as usize]) {
                if x != 0 {
                    assert_ne!(y, 0, "lost a live prefix");
                    next.push([x, y]);
                }
            }
        }
        next.sort_unstable();
        next.dedup();
        active = next;
    }
    assert_eq!(active, [[1, 1]]);
}

// Binary carry keeps only a logarithmic number of reduced intermediate
// files. The smallest levels are normally consumed immediately.
struct Run {
    path: PathBuf,
    sha: String,
}
impl Run {
    fn take(self) -> Dag {
        let bytes = fs::read(&self.path).unwrap();
        assert_eq!(digest(&bytes), self.sha);
        let d = Dag::decode(&bytes);
        fs::remove_file(self.path).unwrap();
        d
    }
}

struct Member {
    name: String,
    mask: u16,
    clears: i32,
    fields: u64,
    bytes: u64,
    sha: String,
}

impl Member {
    fn save(dest: &Path, name: String, clears: i32, d: &Dag, data: Vec<u8>) -> Self {
        let path = dest.join(&name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        assert!(data.len() < 1usize << 33, "USTAR member exceeds 8 GiB");
        let sha = digest(&data);
        let bytes = data.len() as u64;
        publish(&path, &data);
        drop(data);
        let saved = fs::read(path).unwrap();
        assert_eq!(sha, digest(&saved));
        assert_eq!(saved.len() as u64, bytes);
        Self {
            name,
            mask: d.plies(),
            clears,
            fields: d.fields(),
            bytes,
            sha,
        }
    }
    fn row(&self) -> String {
        format!(
            "{},{},{},{},{},{}\n",
            self.name, self.mask, self.clears, self.fields, self.bytes, self.sha
        )
    }
}

impl Job {
    // Verify the index covers exactly the sealed windows in rank order.
    // A missing marker cannot be interpreted as an empty window.
    fn sealed(&self, id: Cell) -> (String, u64) {
        assert_eq!(id.kind, LIVE);
        let body = self.index(id);
        let mut rest = body.split_once('\n').unwrap().1;
        let mut n = 0;
        for (first, end) in self.range(id) {
            let marker =
                fs::read_to_string(self.root(id).join(format!("{first}-{end}.ok"))).unwrap();
            let (sig, rows) = marker.split_once('\n').unwrap();
            assert_eq!(
                sig,
                format!("{} {first} {end} {}", id.key(), digest(rows.as_bytes()))
            );
            rest = rest.strip_prefix(rows).expect("incomplete live index");
            for line in rows.lines() {
                let (lo, hi) = self.shard_bounds(id, line);
                assert!(first <= lo && hi <= end);
                let fields = line.split('\t').nth(1).unwrap().parse::<u64>().unwrap();
                assert!((1..=CHUNK as u64).contains(&fields));
                n += fields;
            }
        }
        assert!(rest.is_empty() && n <= self.space(id).len() as u64);
        (body, n)
    }

    fn export_cell(&self, id: Cell, dest: &Path, scratch: &Path) -> Option<Member> {
        let (body, n) = self.sealed(id);
        if n == 0 {
            return None;
        }
        let order = LayerOrder::new(6, id.c);
        let mut stack: Vec<Option<Run>> = Vec::new();
        let mut source = body.lines().skip(1).peekable();
        while let Some(line) = source.next() {
            let mut fields = line.split('\t');
            let file = fields.next().unwrap();
            assert!(file.ends_with(".dag") && !file.contains(['/', '\\']));
            let count = fields.next().unwrap().parse::<u64>().unwrap();
            let mut bytes = fs::read(self.root(id).join(file)).unwrap();
            assert_eq!(fields.next(), Some(digest(&bytes).as_str()));
            let mut slot = 0;
            let last = source.peek().is_none();
            while slot < stack.len() {
                if let Some(run) = stack[slot].take() {
                    let d = Dag::decode(&bytes);
                    if slot == 0 {
                        check(&d, &order, 1 << id.k, count);
                    }
                    drop(bytes);
                    bytes = union(run.take(), d, &order, id.k, scratch, IN_MEMORY);
                } else if !last {
                    break;
                }
                slot += 1;
            }
            if last {
                let output = Dag::decode(&bytes);
                check(&output, &order, 1 << id.k, n);
                for row in body.lines().skip(1) {
                    let d = self.checked(id, row);
                    assert!(order.matches(&d));
                    subset(&d, &output);
                }
                return Some(Member::save(
                    dest,
                    format!("k{}/live-{}.dag", id.k, id.c),
                    id.c as i32,
                    &output,
                    bytes,
                ));
            }
            if slot == stack.len() {
                stack.push(None);
            }
            let path = scratch.join(format!("run-{slot}.dag"));
            publish(&path, &bytes);
            stack[slot] = Some(Run {
                path,
                sha: digest(&bytes),
            });
        }
        unreachable!()
    }

    fn export_ends(&self, dest: &Path, cells: &[Cell]) -> Member {
        // The combined edge plies are the small mixed-ply special case.
        // Reorder physical keys globally, including the root and first-PC
        // endpoints. A partial layer must never gain the 0xf00f mask.
        let mut keys = Vec::new();
        for &id in cells {
            let (body, n) = self.sealed(id);
            assert!(
                keys.len() as u64 + n <= 1 << 24,
                "endpoint set exceeds key budget"
            );
            let order = LayerOrder::new(6, id.c);
            let before = keys.len();
            for line in body.lines().skip(1) {
                let d = self.checked(id, line);
                assert!(order.matches(&d));
                keys.extend(d.boards());
            }
            assert_eq!((keys.len() - before) as u64, n);
        }
        let bytes = encode(&keys, true);
        let d = Dag::decode(&bytes);
        let order = LayerOrder::new(6, 0);
        check(&d, &order, ENDS, keys.len() as u64);
        for key in &mut keys {
            *key = order.word(*key);
        }
        keys.sort_unstable();
        assert!(d.words().eq(keys));
        Member::save(dest, "live6b.dag".into(), -1, &d, bytes)
    }

    // Sealed members can be backed up independently. Never publish the
    // final inventory or tar while any represented scope remains unknown.
    pub(super) fn export_ready(&self, dest: &Path) -> bool {
        assert!(self.g.first && self.g.height == 6);
        let scratch = disposable(&self.out);
        let receipts = self.out.join("verified");
        fs::create_dir_all(&receipts).unwrap();
        let cells: Vec<_> = (0..=15)
            .flat_map(|k| (0..=4 * k / 10).map(move |c| Cell::live(k, c)))
            .collect();
        assert_eq!(cells.len(), 58);
        let ends: Vec<_> = cells
            .iter()
            .copied()
            .filter(|id| ENDS & (1 << id.k) != 0)
            .collect();
        let combined = ends.iter().all(|&id| self.done(id));
        let mut members = Vec::new();
        let mut complete = combined;
        if combined {
            let m = self.export_ends(dest, &ends);
            publish(&receipts.join("live6b.csv"), m.row().as_bytes());
            members.push(m);
        }
        let partial = self.out.join("partial-live");
        for &id in &cells {
            let end = ENDS & (1 << id.k) != 0;
            if end && combined {
                continue;
            }
            if !self.done(id) {
                complete = false;
                continue;
            }
            let root = if end { partial.as_path() } else { dest };
            let entry = self.export_cell(id, root, &scratch.0);
            match entry {
                Some(m) => {
                    let row = m.row();
                    publish(&receipts.join(format!("{}.csv", id.key())), row.as_bytes());
                    eprintln!("CHECKED {} {}", root.display(), row.trim());
                    if !end {
                        members.push(m);
                    }
                }
                None => {
                    // A zero is known here, but the standard bundle cannot
                    // express a zero-only middle partition as a DAG.
                    publish(&receipts.join(format!("{}.empty", id.key())), b"0\n");
                    if !end {
                        complete = false;
                    }
                }
            }
        }
        eprintln!(
            "EXPORT complete={complete} sealed={}/{} members={} destination={}",
            cells.iter().filter(|&&id| self.done(id)).count(),
            cells.len(),
            members.len(),
            dest.display()
        );
        if !complete {
            return false;
        }
        assert_eq!(members.len(), 1 + cells.len() - ends.len());
        let mut listing = String::from("path,ply_mask,cleared,fields,bytes,sha256\n");
        let mut sums = String::new();
        for m in &members {
            listing.push_str(&m.row());
            sums.push_str(&format!("{}  {}\n", m.sha, m.name));
        }
        publish(&dest.join("known.csv"), listing.as_bytes());
        publish(&dest.join("SHA256SUMS"), sums.as_bytes());
        if std::env::var("CLEARRA_HYDRA_TAR").as_deref() == Ok("1") {
            let mut files = vec![
                (
                    "known.csv",
                    listing.len() as u64,
                    digest(listing.as_bytes()),
                ),
                ("SHA256SUMS", sums.len() as u64, digest(sums.as_bytes())),
            ];
            files.extend(
                members
                    .iter()
                    .map(|m| (m.name.as_str(), m.bytes, m.sha.clone())),
            );
            archive(dest, &self.out.join("pc6-jstris-full.tar"), &files);
        }
        true
    }
}

// No PAX or long names. The bundled reader indexes short USTAR paths.
fn header(name: &str, size: u64) -> [u8; 512] {
    assert!(name.len() < 100 && name.is_ascii() && size < 1 << 33);
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..108].copy_from_slice(b"0000644\0");
    h[108..115].fill(b'0');
    h[116..123].fill(b'0');
    h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    h[136..147].fill(b'0');
    h[148..156].fill(b' ');
    h[156] = b'0';
    h[257..262].copy_from_slice(b"ustar");
    h[263..265].copy_from_slice(b"00");
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    h
}

fn archive(root: &Path, dest: &Path, files: &[(&str, u64, String)]) {
    let pad = |n: u64| n.next_multiple_of(512) - n;
    let zeros = [0u8; 512];
    let tmp = dest.with_extension("tar.part");
    let existing = dest.try_exists().unwrap();
    if !existing {
        let mut out = BufWriter::new(fs::File::create(&tmp).unwrap());
        for (name, size, _) in files {
            out.write_all(&header(name, *size)).unwrap();
            let mut input = fs::File::open(root.join(name)).unwrap();
            assert_eq!(std::io::copy(&mut input, &mut out).unwrap(), *size);
            out.write_all(&zeros[..pad(*size) as usize]).unwrap();
        }
        out.write_all(&[0; 1024]).unwrap();
        out.flush().unwrap();
        out.get_ref().sync_all().unwrap();
    }
    let mut stream = BufReader::new(fs::File::open(if existing { dest } else { &tmp }).unwrap());
    let mut buf = [0u8; 1024];
    for (name, size, expected) in files {
        stream.read_exact(&mut buf[..512]).unwrap();
        assert_eq!(buf[..512], header(name, *size));
        let mut sum = Sha256::new();
        std::io::copy(&mut stream.by_ref().take(*size), &mut sum).unwrap();
        assert_eq!(format!("{:x}", sum.finalize()), *expected);
        let n = pad(*size) as usize;
        stream.read_exact(&mut buf[..n]).unwrap();
        assert_eq!(buf[..n], zeros[..n]);
    }
    stream.read_exact(&mut buf[..1024]).unwrap();
    assert!(buf[..1024].iter().all(|&b| b == 0));
    assert_eq!(stream.read(&mut buf).unwrap(), 0);
    drop(stream);
    if !existing {
        fs::rename(tmp, dest).unwrap();
    }
}

#[test]
#[ignore = "supervised verification and publication of sealed 6L members"]
fn hydra_export_ready() {
    let (workers, base) = membership::config();
    let plan = std::env::var("CLEARRA_HYDRA_PLAN").unwrap_or_else(|_| "smart".into());
    let window = std::env::var("CLEARRA_HYDRA_WINDOW").map_or(WINDOW, |v| v.parse().unwrap());
    let job = Job::planned(6, workers, base.join("stream"), window, Plan::read(&plan));
    let complete = job.export_ready(&job.out.join("bundle"));
    if std::env::var("CLEARRA_HYDRA_REQUIRE_COMPLETE").as_deref() == Ok("1") {
        assert!(complete, "incomplete six-row graph");
    }
}

#[test]
fn hydra_union_reduces_disjoint_interleaved_shards() {
    let order = LayerOrder::new(6, 0);
    let encode_keys = |words: Vec<u64>| order.encode_sorted(2, true, LIVE, words);
    let mut all: Vec<_> = (0..1u64 << 15)
        .filter(|b| b.count_ones() == 8)
        .map(|b| order.word(b))
        .collect();
    all.sort_unstable();
    let a = encode_keys(all.iter().copied().step_by(2).collect());
    let b = encode_keys(all.iter().copied().skip(1).step_by(2).collect());
    let bytes = union(
        Dag::decode(&a),
        Dag::decode(&b),
        &order,
        2,
        Path::new("."),
        IN_MEMORY,
    );
    assert_eq!(bytes, encode_keys(all));
    let d = Dag::decode(&bytes);
    subset(&Dag::decode(&a), &d);
    subset(&Dag::decode(&b), &d);
}

#[test]
#[should_panic(expected = "duplicate field across live shards")]
fn hydra_union_rejects_duplicate_membership() {
    let order = LayerOrder::new(6, 0);
    let data = order.encode_sorted(1, true, LIVE, [order.word(15)]);
    union(
        Dag::decode(&data),
        Dag::decode(&data),
        &order,
        1,
        Path::new("."),
        IN_MEMORY,
    );
}
