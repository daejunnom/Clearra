//! The external ordering is the numeric order of row-reversed keys, not
//! the placement order. Assign IDs once, then stream bounded work blocks.
//! A worker reopens and decodes its own output before the file is published.

use super::compact_exact_u64_map::{ExactU64MemoMap, ExactU64MemoStorage};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

const BLOCK: usize = 4096;

// A format conversion only. A reflected position keeps its own vertex.
#[inline]
pub(super) fn external(mut key: u64) -> u64 {
    let mut out = 0;
    for shift in [0, 10, 20, 30, 40, 50] {
        out |= ((key & 1023).reverse_bits() >> 54) << shift;
        key >>= 10;
    }
    out
}

struct Index {
    keys: Vec<u64>,
    ids: ExactU64MemoMap,
    key_bytes: usize,
    id_bytes: usize,
}

impl Index {
    fn new(height: u8, mut keys: Vec<u64>) -> Self {
        assert!(matches!(height, 2 | 4 | 6));
        assert!(keys.len() <= u32::MAX as usize);
        for key in &mut keys {
            assert_eq!(*key >> (height * 10), 0);
            assert!(key.count_ones().is_multiple_of(4));
            let live = *key >> (key.trailing_ones() / 10 * 10);
            let pair = live & (live >> 1);
            let four = pair & (pair >> 2);
            assert_eq!(
                four & (four >> 4) & (pair >> 8) & (((1u64 << 60) - 1) / 1023),
                0,
                "full row above active board"
            );
            *key = external(*key);
        }
        keys.sort_unstable();
        let mut ids = ExactU64MemoMap::new(ExactU64MemoStorage::Compact);
        ids.try_reserve(keys.len()).expect("Hydra index");
        for (id, key) in keys.iter_mut().enumerate() {
            *key = external(*key);
            assert!(ids.insert(*key, id as u32).is_none(), "duplicate vertex");
        }
        let id_bytes = if keys.len() <= 1 << 24 { 3 } else { 4 };
        Self {
            keys,
            ids,
            key_bytes: usize::from(height * 10).div_ceil(8),
            id_bytes,
        }
    }

    fn block(&self, at: usize) -> &[u64] {
        &self.keys[at..self.keys.len().min(at + BLOCK)]
    }

    fn encode(
        &self,
        at: usize,
        out: &mut Vec<u8>,
        successors: &impl Fn(u64, usize, &mut Vec<u64>),
    ) -> u64 {
        out.clear();
        let mut dest = Vec::<u32>::with_capacity(192);
        let mut keys = Vec::with_capacity(192);
        let mut count = 0;
        for &parent in self.block(at) {
            out.extend_from_slice(&external(parent).to_be_bytes()[8 - self.key_bytes..]);
            for piece in 0..7 {
                keys.clear();
                successors(parent, piece, &mut keys);
                dest.clear();
                for child in &keys {
                    if let Some(&id) = self.ids.get(child) {
                        dest.push(id);
                    }
                }
                dest.sort_unstable();
                dest.dedup();
                count += dest.len() as u64;
                out.push(u8::try_from(dest.len()).expect("Hydra degree"));
                for &id in &dest {
                    out.extend_from_slice(&id.to_le_bytes()[..self.id_bytes]);
                }
            }
        }
        count
    }

    fn verify(&self, at: usize, mut data: &[u8]) {
        for &parent in self.block(at) {
            let mut key = 0;
            for &byte in &data[..self.key_bytes] {
                key = (key << 8) | u64::from(byte);
            }
            assert_eq!(external(key), parent);
            data = &data[self.key_bytes..];
            for _ in 0..7 {
                let n = usize::from(data[0]);
                data = &data[1..];
                let mut previous = None;
                for _ in 0..n {
                    let mut id = 0;
                    for &byte in data[..self.id_bytes].iter().rev() {
                        id = (id << 8) | usize::from(byte);
                    }
                    assert!(previous.is_none_or(|p| p < id));
                    previous = Some(id);
                    let child = self.keys[id];
                    assert_eq!(child.count_ones(), parent.count_ones() + 4);
                    data = &data[self.id_bytes..];
                }
            }
        }
        assert!(data.is_empty());
    }
}

struct Block {
    at: usize,
    data: Vec<u8>,
    count: u64,
    worker: usize,
}

// If a worker fails before submitting its block, later workers must
// not wait indefinitely for that missing block's turn in the file.
struct BlockSender(mpsc::Sender<Option<Block>>);

impl Drop for BlockSender {
    fn drop(&mut self) {
        if thread::panicking() {
            let _ = self.0.send(None);
        }
    }
}

impl BlockSender {
    fn submit(&self, block: Block) {
        self.0.send(Some(block)).expect("Hydra output closed");
    }
}

/// The calling thread performs only ordered I/O and coordination. At most
/// three blocks per worker may be waiting for an earlier block or readback.
/// Neither hash order nor scheduling can affect the serialized relation.
pub(super) fn write_graph(
    path: &Path,
    height: u8,
    keys: Vec<u64>,
    workers: usize,
    successors: impl Fn(u64, usize, &mut Vec<u64>) + Sync,
) -> u64 {
    assert!(workers > 0 && !keys.is_empty());
    assert!(!path.try_exists().unwrap(), "output already exists");
    let mut name = path.as_os_str().to_os_string();
    name.push(".part");
    let temp = Path::new(&name);
    let mut file = File::create_new(temp).expect("create Hydra output");
    let index = &thread::scope(|s| s.spawn(move || Index::new(height, keys)).join().unwrap());
    let next = &AtomicUsize::new(0);
    let successors = &successors;
    let mut edges = 0;
    let mut offset = 0;
    thread::scope(|s| {
        let (send, receive) = mpsc::channel();
        let mut receipts = Vec::with_capacity(workers);
        for worker in 0..workers {
            // Only the coordinator owns senders for readback, so an I/O
            // failure disconnects every waiting worker before scope join.
            let (receipt, rx) = mpsc::channel::<(usize, u64, Vec<u8>)>();
            receipts.push(receipt);
            let send = BlockSender(send.clone());
            s.spawn(move || {
                let mut reader = File::open(temp).unwrap();
                let mut saved = Vec::new();
                let mut pending = 0;
                let mut verify = || {
                    let (at, offset, data) = rx.recv().unwrap();
                    saved.resize(data.len(), 0);
                    reader.seek(SeekFrom::Start(offset)).unwrap();
                    reader.read_exact(&mut saved).unwrap();
                    assert!(saved == data, "Hydra readback failed at record {at}");
                    index.verify(at, &saved);
                    data
                };
                loop {
                    let at = next.fetch_add(BLOCK, Ordering::Relaxed);
                    if at >= index.keys.len() {
                        break;
                    }
                    let mut data = if pending == 3 {
                        pending -= 1;
                        verify()
                    } else {
                        Vec::with_capacity(BLOCK * 48)
                    };
                    let count = index.encode(at, &mut data, successors);
                    send.submit(Block {
                        at,
                        data,
                        count,
                        worker,
                    });
                    pending += 1;
                }
                for _ in 0..pending {
                    verify();
                }
            });
        }
        drop(send);
        let mut waiting = BTreeMap::new();
        let mut at = 0;
        for item in receive {
            let item = item.expect("Hydra worker failed");
            waiting.insert(item.at, item);
            while let Some(block) = waiting.remove(&at) {
                file.write_all(&block.data).expect("write Hydra block");
                let len = block.data.len() as u64;
                edges += block.count;
                receipts[block.worker]
                    .send((at, offset, block.data))
                    .unwrap();
                offset += len;
                at += BLOCK;
            }
        }
        assert!(waiting.is_empty() && at >= index.keys.len());
    });
    assert_eq!(
        offset,
        (index.key_bytes + 7) as u64 * index.keys.len() as u64 + index.id_bytes as u64 * edges
    );
    assert_eq!(file.metadata().unwrap().len(), offset);
    file.sync_all().unwrap();
    drop(file);
    std::fs::rename(temp, path).unwrap();
    edges
}

#[test]
fn hydra_codec_keeps_ids_piece_order_and_collapses_repeated_locks() {
    let index = Index::new(4, vec![15, 0, 960]);
    let mut data = Vec::new();
    let edges = index.encode(0, &mut data, &|b, p, buf| {
        if b == 0 && p == 2 {
            buf.extend([15, 960, 15, 255]);
        }
    });
    assert_eq!(index.keys, [0, 960, 15]);
    assert_eq!(edges, 2);
    assert_eq!(&data[5..18], &[0, 0, 2, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0]);
    assert_eq!(&data[18..23], &[0, 0, 0, 0, 15]);
    assert_eq!(&data[30..35], &[0, 0, 0, 3, 192]);
    index.verify(0, &data);
}

/// Validate a published graph without the generator, its index or its
/// successor callback. The key order need not be topological. A reference
/// to an unread record constrains its depth and interval of clear counts.
/// When read, the interval collapses to the actual count. Two bytes per ID.
pub(super) fn audit(path: &Path, height: u8, first: bool, vertices: usize) -> u64 {
    use std::io::BufReader;
    assert!(matches!(height, 2 | 4 | 6) && vertices > 0 && vertices <= u32::MAX as usize);
    let key_bytes = usize::from(height * 10).div_ceil(8);
    let ptr_bytes = if vertices <= 1 << 24 { 3 } else { 4 };
    let mut input = BufReader::with_capacity(1 << 20, File::open(path).unwrap());
    let mut marks = vec![[0u8, 0xf0]; vertices];
    let layers = usize::from(height) * 10 / 4 + 1;
    let mut states = vec![0u64; layers];
    let mut edges = vec![0u64; layers];
    let mut pieces = [0u64; 7];
    let mut terminals = vec![0u64; layers];
    let mut previous = None;
    let mut payload = [0; 255 * 4];
    const INCOMING: u8 = 128;
    for id in 0..vertices {
        let mut bytes = [0; 8];
        input.read_exact(&mut bytes[8 - key_bytes..]).unwrap();
        let key = u64::from_be_bytes(bytes);
        assert!(previous.is_none_or(|last| last < key));
        previous = Some(key);
        assert_eq!(key == 0, id == 0);
        assert_eq!(key >> (height * 10), 0);
        assert!(key.count_ones().is_multiple_of(4));
        let ply = key.count_ones() as usize / 4;
        let cleared = (key.trailing_ones() / 10) as u8;
        let active = key >> (10 * cleared);
        for y in 0..height - cleared {
            assert_ne!((active >> (10 * y)) & 1023, 1023);
        }
        let [level, bounds] = marks[id];
        let depth = ply as u8 + 1;
        assert!(level == 0 || level & !INCOMING == depth);
        assert!((bounds & 15..=bounds >> 4).contains(&cleared));
        marks[id] = [depth | (level & INCOMING), cleared * 17];
        let terminal = key != 0 && active == 0 && (first || cleared == height);
        states[ply] += 1;
        terminals[ply] += u64::from(terminal);
        let mut outgoing = 0;
        // An empty board cannot clear a ten-cell row in a single move,
        // including the 2L checkpoint of the legacy four-row consumer.
        let max_c = if active == 0 {
            cleared
        } else {
            height.min(cleared + 4)
        };
        for count in &mut pieces {
            let mut degree = [0];
            input.read_exact(&mut degree).unwrap();
            let n = usize::from(degree[0]);
            *count += n as u64;
            outgoing += n as u64;
            let list = &mut payload[..n * ptr_bytes];
            input.read_exact(list).unwrap();
            let mut prev = None;
            for target in list.chunks_exact(ptr_bytes) {
                let mut raw = [0; 4];
                raw[..ptr_bytes].copy_from_slice(target);
                let child = u32::from_le_bytes(raw) as usize;
                assert!(child != 0 && child < vertices && prev.is_none_or(|x| x < child));
                prev = Some(child);
                let [level, bounds] = &mut marks[child];
                assert!(*level == 0 || *level & !INCOMING == depth + 1);
                *level = INCOMING | (depth + 1);
                let min = (*bounds & 15).max(cleared);
                let max = (*bounds >> 4).min(max_c);
                assert!(min <= max);
                *bounds = min | (max << 4);
            }
        }
        assert_eq!(outgoing == 0, terminal, "invalid PC policy at vertex {id}");
        edges[ply] += outgoing;
    }
    assert_eq!(input.read(&mut [0]).unwrap(), 0);
    // Depth increases on every edge. Following predecessors must reach
    // the sole root, and following successors must reach a permitted PC.
    assert!(marks[1..].iter().all(|m| m[0] & INCOMING != 0));
    let total: u64 = edges.iter().sum();
    assert_eq!(pieces.iter().sum::<u64>(), total);
    eprintln!(
        "HYDRA_AUDIT {}",
        serde_json::json!({
            "height":height, "first":first, "vertices":vertices, "edges":total,
            "vertices_by_ply":states, "edges_by_ply":edges, "terminals_by_ply":terminals,
            "edges_by_piece": {"I":pieces[0],"J":pieces[1],"L":pieces[2],"O":pieces[3],"S":pieces[4],"T":pieces[5],"Z":pieces[6]}
        })
    );
    total
}
