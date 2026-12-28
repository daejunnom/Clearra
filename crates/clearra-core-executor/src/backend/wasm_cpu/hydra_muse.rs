//! Native muse918 codec-new/FORMAT.md membership DAG for 10×4 and 10×6 boards.
//! Internal words use bit 10*y+x with the bottom left at bit zero. Row
//! reversal belongs exclusively to Hydra's external keys. No edge IDs,
//! scores or traces are part of a ZPCDAG10 file.
//!
//! An incomplete partition is an approved positive snapshot (kind 3).
//! A missing word there says nothing about its physical feasibility.
//! Only a certified exhaustive partition may be marked live (kind 0).
//! For a split bundle use one nonempty input per (ply, cleared rows),
//! recording that scope outside the file, as in muse918's known.csv.
//! Unknown or empty slices cannot be represented by a positive DAG root.

use super::compact_exact_u64_map::{ExactU64MemoMap, ExactU64MemoStorage};

const BITS: usize = 60;
const MAGIC: &[u8; 8] = b"ZPCDAG10";
const LIVE: u8 = 0;
const SNAPSHOT: u8 = 3;

fn crc32(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut t = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut x = i as u32;
            let mut j = 0;
            while j < 8 {
                x = (x >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(x & 1));
                j += 1;
            }
            t[i] = x;
            i += 1;
        }
        t
    };
    !data.iter().fold(u32::MAX, |c, &b| {
        (c >> 8) ^ TABLE[usize::from((c as u8) ^ b)]
    })
}

// LSB-first, including unaligned LEB128 groups in the body.
#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    tail: u64,
    used: u32,
}

impl Writer {
    fn put(&mut self, mut x: u64, mut n: u32) {
        while n != 0 {
            let k = n.min(56);
            self.tail |= (x & ((1 << k) - 1)) << self.used;
            self.used += k;
            x >>= k;
            n -= k;
            while self.used >= 8 {
                self.bytes.push(self.tail as u8);
                self.tail >>= 8;
                self.used -= 8;
            }
        }
    }

    fn pad(&mut self) {
        self.put(0, (8 - self.used) & 7);
    }

    fn var(&mut self, mut x: u64) {
        while x >= 128 {
            self.put(x | 128, 8);
            x >>= 7;
        }
        self.put(x, 8);
    }

    // In a strictly sorted subset the middle value leaves room for
    // exactly m smaller and n-m-1 larger elements, hence H-L-n+1 choices.
    fn interpolative(&mut self, values: &[(u64, u32)], lo: u64, hi: u64) {
        let n = values.len() as u64;
        if n == 0 || hi - lo == n {
            return;
        }
        let m = values.len() / 2;
        let mid = values[m].0;
        let x = mid - lo - m as u64;
        let range = hi - lo - n + 1;
        let bits = range.ilog2();
        let split = (2u64 << bits) - range;
        if x < split {
            self.put(x, bits);
        } else {
            self.put((x + split) >> 1, bits);
            self.put((x + split) & 1, 1);
        }
        self.interpolative(&values[..m], lo, mid);
        self.interpolative(&values[m + 1..], mid + 1, hi);
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn get(&mut self, n: u32) -> u64 {
        assert!(
            self.pos + n as usize <= self.bytes.len() * 8,
            "truncated ZPCDAG10"
        );
        let data = &self.bytes[self.pos / 8..];
        let shift = self.pos % 8;
        self.pos += n as usize;
        if n <= 56 && data.len() >= 8 {
            return (u64::from_le_bytes(data[..8].try_into().unwrap()) >> shift) & ((1 << n) - 1);
        }
        let mut result = 0;
        for i in 0..n as usize {
            let at = shift + i;
            result |= u64::from((data[at / 8] >> (at % 8)) & 1) << i;
        }
        result
    }

    fn pad(&mut self) {
        assert_eq!(
            self.get(((8 - self.pos % 8) & 7) as u32),
            0,
            "nonzero padding"
        );
    }

    fn var(&mut self) -> u64 {
        let mut x = 0;
        for i in 0..9 {
            let b = self.get(8);
            x |= (b & 127) << (7 * i);
            if b < 128 {
                return x;
            }
        }
        panic!("invalid ZPCDAG10 varint");
    }

    fn interpolative(&mut self, n: u64, lo: u64, hi: u64, emit: &mut impl FnMut(u64)) {
        assert!(n <= hi - lo);
        if n == 0 {
            return;
        }
        if hi - lo == n {
            for v in lo..hi {
                emit(v);
            }
            return;
        }
        let range = hi - lo - n + 1;
        let bits = range.ilog2();
        let split = (2u64 << bits) - range;
        let bucket = self.get(bits);
        let x = if bucket < split {
            bucket
        } else {
            2 * bucket + self.get(1) - split
        };
        let m = n / 2;
        let v = lo + m + x;
        self.interpolative(m, lo, v, emit);
        emit(v);
        self.interpolative(n - m - 1, v + 1, hi, emit);
    }
}

fn order<const N: usize>(clears: usize) -> [u8; N] {
    let h = N / 10;
    // codec::domain_order(h,c). The forced prefix is checked by the
    // upstream bundle loader even though it carries no branching.
    std::array::from_fn(|j| {
        if j < clears * 10 {
            j as u8
        } else {
            let i = j - clears * 10;
            (10 * (clears + i % (h - clears)) + i / (h - clears)) as u8
        }
    })
}

type Shuffle = [[u64; 256]; 8];

fn shuffle_table(order: &[u8]) -> Shuffle {
    let mut lookup = [[0u64; 256]; 8];
    for (i, &bit) in order.iter().enumerate() {
        for (v, word) in lookup[(bit / 8) as usize].iter_mut().enumerate() {
            *word |= ((v as u64 >> (bit % 8)) & 1) << (order.len() - 1 - i);
        }
    }
    lookup
}

#[inline]
fn shuffle(b: u64, lookup: &Shuffle) -> u64 {
    b.to_le_bytes()
        .into_iter()
        .zip(lookup)
        .fold(0u64, |w, (x, t)| w | t[x as usize])
}

fn sorted_words(boards: &[u64], order: &[u8]) -> Vec<u64> {
    let lookup = shuffle_table(order);
    let mut words: Vec<_> = boards.iter().map(|&b| shuffle(b, &lookup)).collect();
    words.sort_unstable();
    words
}

fn intern(level: &mut ExactU64MemoMap, low: u32, high: u32) -> u32 {
    let pair = (u64::from(low) << 32) | u64::from(high);
    if let Some(&hit) = level.get(&pair) {
        return hit;
    }
    let id = u32::try_from(level.len() + 1).unwrap();
    assert!(id < 1 << 31);
    level.insert(pair, id);
    id
}

// With sorted words, crossing a boundary at bit d finishes all subtrees
// of height <=d on the old path. Each sibling waiting at d becomes the
// low child when its matching high branch closes. A common singleton
// suffix can be shared immediately instead of walking all its bits.
fn build<const N: usize>(words: &[u64]) -> Vec<ExactU64MemoMap> {
    let mut levels: Vec<_> = (0..N)
        .map(|_| ExactU64MemoMap::new(ExactU64MemoStorage::Compact))
        .collect();
    let shortcut = 16.min(words.len().ilog2() as usize);
    let mut cache = vec![0u32; 2 << shortcut];
    cache[1] = 1;
    let mut sibling = [0u32; BITS + 1];
    let mut previous = N;
    for (i, &word) in words.iter().enumerate() {
        let next = words.get(i + 1).copied().unwrap_or(1 << N);
        assert!(word < next, "duplicate membership word");
        let boundary = (word ^ next).ilog2() as usize;
        let single = previous.min(boundary).min(shortcut);
        let mut j = single;
        let cache_key = |n: usize| (1 << n) | (word as usize & ((1 << n) - 1));
        while cache[cache_key(j)] == 0 {
            j -= 1;
        }
        let mut node = cache[cache_key(j)];
        while j < boundary {
            let high = word >> j & 1 != 0;
            node = if high {
                intern(&mut levels[j], std::mem::take(&mut sibling[j]), node)
            } else {
                intern(&mut levels[j], node, 0)
            };
            j += 1;
            if j <= single {
                cache[cache_key(j)] = node;
            }
        }
        sibling[boundary] = node;
        previous = boundary;
    }
    assert_eq!(sibling[N], 1);
    levels
}

// Renumber *after* reduction. Canonical order depends only on the
// children and the weight residue, never hash table iteration order.
fn encode_levels(w: &mut Writer, levels: Vec<ExactU64MemoMap>) {
    let mut prev = vec![(0u32, 0usize), (1, 0)];
    let mut width = [1u64, 0, 0, 0];
    for level in levels {
        let mut next = vec![(0u32, 0usize); level.len() + 1];
        let mut groups: [Vec<(u64, u32)>; 12] = std::array::from_fn(|_| Vec::new());
        level
            .try_visit_entries::<()>(|key, id| {
                let (l, lr) = prev[(key >> 32) as usize];
                let (h, hr) = prev[key as u32 as usize];
                let r = if l != 0 { lr } else { (hr + 1) % 4 };
                let q = (r + 3) % 4;
                assert!(h == 0 || hr == q);
                let (class, value) = match (l, h) {
                    (0, _) => (1, u64::from(h - 1)),
                    (_, 0) => (0, u64::from(l - 1)),
                    _ => (2, u64::from(l - 1) * width[q] + u64::from(h - 1)),
                };
                groups[r * 3 + class].push((value, id));
                Ok(())
            })
            .unwrap();
        drop(level);
        let mut sizes = [0u64; 4];
        for r in 0..4 {
            let x = width[r];
            let y = width[(r + 3) % 4];
            for (class, cap) in [x, y, x * y].into_iter().enumerate() {
                let items = &mut groups[r * 3 + class];
                if cap == 0 {
                    assert!(items.is_empty());
                    continue;
                }
                w.put(u64::from(!items.is_empty()), 1);
                if items.is_empty() {
                    continue;
                }
                w.var(items.len() as u64 - 1);
                items.sort_unstable();
                for &(v, id) in items.iter() {
                    assert!(v < cap);
                    sizes[r] += 1;
                    next[id as usize] = (sizes[r] as u32, r);
                }
                w.interpolative(items, 0, cap);
            }
        }
        width = sizes;
        prev = next;
    }
    assert_eq!(width, [1, 0, 0, 0]);
}

pub(super) fn encode(boards: &[u64], complete: bool) -> Vec<u8> {
    encode_fields::<BITS>(boards, true, complete)
}

/// A complete four-row set may span multiple plies. Retain the graph's
/// actual early-PC policy so a reader can reproduce its edges.
pub(super) fn encode_four(boards: &[u64], first: bool) -> Vec<u8> {
    encode_fields::<40>(boards, first, true)
}

fn encode_fields<const N: usize>(boards: &[u64], first: bool, complete: bool) -> Vec<u8> {
    const {
        assert!(N == 40 || N == BITS);
    }
    assert!(!boards.is_empty());
    let mut counts = [0u64; 16];
    let mut layers = 0u16;
    let mut clears = boards[0].trailing_ones() / 10;
    for &b in boards {
        assert_eq!(b >> N, 0, "a field has {N} bits");
        let c = b.trailing_ones() / 10;
        if c != clears {
            clears = 0;
        }
        let filled = super::grounded_cut::full_rows_10(b);
        assert_eq!(u32::from(filled), (1 << c) - 1, "noncanonical cleared rows");
        let bits = b.count_ones();
        assert!(bits.is_multiple_of(4));
        let k = (bits / 4) as usize;
        counts[k] += 1;
        layers |= 1 << k;
    }
    let mut w = Writer::default();
    w.bytes.extend_from_slice(MAGIC);
    w.bytes.extend([
        (N / 10) as u8,
        0,
        u8::from(first),
        if complete { LIVE } else { SNAPSHOT },
    ]);
    w.bytes.extend(layers.to_le_bytes());
    for n in counts {
        w.var(n);
    }
    let order = order::<N>(clears as usize);
    for &bit in &order {
        w.put(u64::from(bit), 6);
    }
    w.pad();
    let levels = build::<N>(&sorted_words(boards, &order));
    encode_levels(&mut w, levels);
    w.pad();
    let crc = crc32(&w.bytes);
    w.bytes.extend(crc.to_le_bytes());
    w.bytes
}

pub(super) struct Dag {
    order: Box<[u8]>,
    first_pc: bool,
    levels: Vec<Vec<[u32; 2]>>,
    kind: u8,
    plies: u16,
    fields: u64,
    jump: Option<Box<Jump>>,
}

const JUMP_BUDGET: usize = 1_000_000;
struct Jump {
    fixed: u64,
    required: u64,
    shuffle: Shuffle,
    prefix: Box<[u32]>,
    first: usize,
    terminal: Box<[u64]>,
}

// Each suffix denotes a truth table whose bit number is the remaining
// input. Combining children puts the high branch immediately after the
// low one. The recursion depth is bounded by six.
fn suffix_table(levels: &[Vec<[u32; 2]>], id: u32) -> u64 {
    if id == 0 || levels.is_empty() {
        return u64::from(id);
    }
    let [a, b] = levels[0][id as usize];
    let rest = &levels[1..];
    suffix_table(rest, a) | (suffix_table(rest, b) << (1 << rest.len()))
}

impl Dag {
    // Offline readback for generated members. Reconstruct each group from
    // the coded runs and verify every per-ply total independently of the
    // encoder. Only the current and preceding count rows are live.
    pub(super) fn decode(bytes: &[u8]) -> Self {
        assert!(bytes.len() >= 34);
        let (input, checksum) = bytes.split_at(bytes.len() - 4);
        assert_eq!(
            checksum,
            &crc32(input).to_le_bytes(),
            "ZPCDAG10 CRC mismatch"
        );
        assert_eq!(&input[..8], MAGIC);
        assert!(matches!(input[8], 4 | 6) && input[9] == 0 && input[10] <= 1);
        let bits = usize::from(input[8]) * 10;
        assert!(matches!(input[11], LIVE | SNAPSHOT));
        let layers = u16::from_le_bytes([input[12], input[13]]);
        let mut rd = Reader {
            bytes: input,
            pos: 14 * 8,
        };
        let mut expected = [0u64; 16];
        for (k, v) in expected.iter_mut().enumerate() {
            *v = rd.var();
            assert!(*v <= 1 << bits && (*v == 0 || layers & (1 << k) != 0));
        }
        let total = expected.iter().sum::<u64>();
        assert!((1..=1 << bits).contains(&total));
        let order = (0..bits).map(|_| rd.get(6) as u8).collect::<Box<[_]>>();
        assert_eq!(
            order.iter().fold(0u64, |v, &b| v | (1 << b)),
            (1 << bits) - 1
        );
        rd.pad();
        let mut levels = Vec::with_capacity(bits);
        let mut width = [1u64, 0, 0, 0];
        let mut prev = vec![[0u64; 16]; 2];
        prev[1][0] = 1;
        for j in 1..=bits {
            let mut children = vec![[0u32; 2]];
            let mut offset = [0u64; 4];
            for t in 1..4 {
                offset[t] = offset[t - 1] + width[t - 1];
            }
            let mut sizes = [0u64; 4];
            for r in 0..4 {
                let q = (r + 3) % 4;
                let x = width[r];
                let y = width[q];
                for (class, cap) in [x, y, x * y].into_iter().enumerate() {
                    if cap == 0 || rd.get(1) == 0 {
                        continue;
                    }
                    let n = rd.var() + 1;
                    let end = children.len() as u64 + n;
                    assert!(
                        n <= cap && end < 1 << 31 && end - 1 <= total && end - 1 <= 1 << (bits - j)
                    );
                    sizes[r] += n;
                    let low = offset[r] + 1;
                    let high = offset[q] + 1;
                    rd.interpolative(n, 0, cap, &mut |v| {
                        let pair = match class {
                            0 => [(low + v) as u32, 0],
                            1 => [0, (high + v) as u32],
                            _ => [(low + v / y) as u32, (high + v % y) as u32],
                        };
                        children.push(pair);
                    });
                }
            }
            // The low child retains residue r, the high child has r-1.
            // Taking its one-edge increments floor(weight/4) only at r=0.
            let mut next = vec![[0u64; 16]; children.len()];
            let mut at = 1;
            for (r, size) in sizes.iter().enumerate() {
                let carry = usize::from(r == 0);
                for _ in 0..*size {
                    let [a, b] = children[at];
                    let (low, high) = (&prev[a as usize], &prev[b as usize]);
                    next[at][0] = low[0] + if carry == 0 { high[0] } else { 0 };
                    for k in 1..=j / 4 {
                        next[at][k] = low[k] + high[k - carry];
                    }
                    at += 1;
                }
            }
            prev = next;
            width = sizes;
            levels.push(children);
        }
        assert_eq!(width, [1, 0, 0, 0]);
        assert_eq!(prev[1], expected, "wrong ply counts");
        rd.pad();
        assert_eq!(rd.pos, input.len() * 8);
        levels.reverse();
        Self {
            order,
            levels,
            first_pc: input[10] != 0,
            kind: input[11],
            plies: layers,
            fields: total,
            jump: None,
        }
    }

    pub(super) fn first_pc(&self) -> bool {
        self.first_pc
    }
    pub(super) fn height(&self) -> u8 {
        (self.order.len() / 10) as u8
    }
    pub(super) fn kind(&self) -> u8 {
        self.kind
    }
    pub(super) fn plies(&self) -> u16 {
        self.plies
    }

    /// Scope includes the clear count supplied by the external manifest.
    pub(super) fn is_complete(&self, k: usize) -> bool {
        k < 16 && self.kind == LIVE && self.plies & (1 << k) != 0
    }

    /// Compile the forced leading bits to a single equality. Expand at
    /// most 17 further levels into a direct jump and the last six into
    /// truth tables. The tables are derived solely from decoded edges.
    pub(super) fn accelerate(&mut self) {
        if self.jump.is_some() || self.fields < 1024 {
            return;
        }
        let (mut fixed, mut required) = (0u64, 0u64);
        for (&bit, level) in self.order.iter().zip(&self.levels) {
            if level.len() != 2 {
                break;
            }
            match level[1] {
                [1, 0] => (),
                [0, 1] => required |= 1 << bit,
                _ => break,
            }
            fixed |= 1 << bit;
        }
        let skip = fixed.count_ones() as usize;
        // At least ten free bits are necessary for 1024 distinct fields.
        let n = (self.fields.ilog2() as usize)
            .min(17)
            .min(self.order.len() - skip - 6);
        let first = skip + n;
        let mut prefix = vec![0u32; 1 << n].into_boxed_slice();
        prefix[0] = 1;
        for (j, level) in self.levels[skip..first].iter().enumerate() {
            for i in (0..1usize << j).rev() {
                let [a, b] = level[prefix[i] as usize];
                prefix[2 * i] = a;
                prefix[2 * i + 1] = b;
            }
        }
        let rest = &self.levels[self.order.len() - 6..];
        let available = JUMP_BUDGET - std::mem::size_of::<Jump>() - std::mem::size_of_val(&*prefix);
        let terminal = if rest[0].len() <= available / 8 {
            (0..rest[0].len())
                .map(|i| suffix_table(rest, i as u32))
                .collect()
        } else {
            Box::<[u64]>::default()
        };
        self.jump = Some(Box::new(Jump {
            fixed,
            required,
            shuffle: shuffle_table(&self.order[skip..]),
            prefix,
            first,
            terminal,
        }));
    }

    pub(super) fn contains_scalar(&self, b: u64) -> bool {
        if b >> self.order.len() != 0 {
            return false;
        }
        let mut id = 1;
        for (&bit, level) in self.order.iter().zip(&self.levels) {
            id = level[id as usize][((b >> bit) & 1) as usize];
            if id == 0 {
                return false;
            }
        }
        id == 1
    }

    /// A positive result means the exact field was stored. Inferring a
    /// physical rejection from false also requires a complete partition
    /// for this ply and clear count in the caller's manifest.
    pub(super) fn contains(&self, b: u64) -> bool {
        let Some(j) = self.jump.as_ref() else {
            return self.contains_scalar(b);
        };
        if b >> self.order.len() != 0 || b & j.fixed != j.required {
            return false;
        }
        let occupied = b.count_ones();
        if !occupied.is_multiple_of(4) || self.plies & (1 << (occupied / 4)) == 0 {
            return false;
        }
        let word = shuffle(b, &j.shuffle);
        let mut id = j.prefix[(word >> (self.order.len() - j.first)) as usize];
        if id == 0 {
            return false;
        }
        let stop = if j.terminal.is_empty() {
            self.order.len()
        } else {
            self.order.len() - 6
        };
        let mut mask = 1u64 << (self.order.len() - 1 - j.first);
        for level in &self.levels[j.first..stop] {
            id = level[id as usize][usize::from(word & mask != 0)];
            if id == 0 {
                return false;
            }
            mask >>= 1;
        }
        if j.terminal.is_empty() {
            id == 1
        } else {
            j.terminal[id as usize] >> (word & 63) & 1 != 0
        }
    }
}

#[test]
fn muse_membership_preserves_internal_bits_and_plies() {
    assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    let mut words = vec![0, (1 << 20) - 1, (1 << 40) - 1, (1 << 60) - 1, 15 << 56];
    // Multiple nontrivial runs with the same population and both
    // canonical empty and nonempty physical boards.
    for b in 0u64..(1 << 15) {
        if b.count_ones() == 8 && b % 11 < 4 {
            words.push(b);
        }
    }
    let bytes = encode(&words, false);
    assert_eq!(&bytes[..12], b"ZPCDAG10\x06\x00\x01\x03");
    let mut dag = Dag::decode(&bytes);
    assert_eq!(dag.height(), 6);
    assert_eq!(dag.kind(), SNAPSHOT);
    assert!(!dag.is_complete(2));
    dag.accelerate();
    assert!(dag.jump.is_some());
    for b in 0..(1 << 15) {
        assert_eq!(dag.contains(b), dag.contains_scalar(b));
    }
    words.reverse();
    assert_eq!(bytes, encode(&words, false));
    for b in words {
        assert!(dag.contains(b));
        assert!(!dag.contains(b | (1 << 60)));
        assert!(!dag.contains(b ^ 1));
    }
    assert!(!dag.contains(15 << 50));
    let forced = (1 << 20) - 1;
    let slice = [forced | (15 << 20), forced | (15 << 29)];
    let live = encode(&slice, true);
    assert_eq!(live[11], LIVE);
    assert_eq!(u16::from_le_bytes([live[12], live[13]]), 1 << 6);
    let mut leaf = Dag::decode(&live);
    assert_eq!(leaf.plies(), 1 << 6);
    assert!(leaf.is_complete(6));
    assert!(!leaf.is_complete(16));
    leaf.accelerate();
    assert!(leaf.jump.is_none());
    assert!(slice.iter().all(|&b| leaf.contains(b)));
    assert!(!leaf.contains(forced | (15 << 22)));
    let terminal = (1u64 << 60) - 1;
    assert!(Dag::decode(&encode(&[terminal], true)).contains(terminal));
}

#[test]
fn muse_membership_skip_forced_rows_and_tail_matches_scalar() {
    let rows = (1u64 << 20) - 1;
    let words: Vec<_> = (0u64..1 << 16)
        .filter(|v| v.count_ones() == 8 && v % 3 == 1)
        .map(|v| rows | (v << 20))
        .collect();
    let mut d = Dag::decode(&encode(&words, false));
    d.accelerate();
    let j = d.jump.as_ref().unwrap();
    assert_eq!(j.fixed & rows, rows);
    assert!(!j.terminal.is_empty());
    assert!(std::mem::size_of::<Jump>() + j.prefix.len() * 4 + j.terminal.len() * 8 <= JUMP_BUDGET);
    for v in 0..(1u64 << 16) {
        let b = rows | (v << 20);
        assert_eq!(d.contains(b), d.contains_scalar(b));
        assert!(!d.contains((b ^ 1) | (1 << 49)));
    }
    d.jump.as_mut().unwrap().terminal = Box::default();
    assert!(words.iter().all(|&b| d.contains(b)));
}

#[test]
#[should_panic(expected = "CRC mismatch")]
fn muse_membership_rejects_corruption() {
    let mut bytes = encode(&[0], true);
    bytes[11] = SNAPSHOT;
    Dag::decode(&bytes);
}

#[test]
#[should_panic(expected = "60 bits")]
fn muse_membership_rejects_reserved_bits_before_transformation() {
    encode(&[1u64 << 60], false);
}

#[test]
fn muse_four_rows_preserve_width_policy_and_all_plies() {
    let fields = [0u64, 15, 15 << 36, (1 << 20) - 1, (1 << 40) - 1];
    for first in [false, true] {
        let encoded = encode_four(&fields, first);
        assert_eq!(&encoded[..8], MAGIC);
        assert_eq!(&encoded[8..12], &[4, 0, u8::from(first), LIVE]);
        assert_eq!(
            u16::from_le_bytes([encoded[12], encoded[13]]),
            1 | 2 | 1 << 5 | 1 << 10
        );
        let mut reader = Reader {
            bytes: &encoded,
            pos: 14 * 8,
        };
        for k in 0..16 {
            assert_eq!(
                reader.var(),
                fields.iter().filter(|b| b.count_ones() / 4 == k).count() as u64
            );
        }
        for j in 0..40 {
            assert_eq!(reader.get(6), 10 * (j % 4) + j / 4);
        }
        let dag = Dag::decode(&encoded);
        assert_eq!((dag.height(), dag.first_pc()), (4, first));
        assert!(fields.iter().all(|&b| dag.contains(b)));
        assert!(!dag.contains(1 << 40));
        let mut reversed = fields;
        reversed.reverse();
        assert_eq!(encoded, encode_four(&reversed, first));
    }
}

#[test]
#[should_panic(expected = "40 bits")]
fn muse_four_rejects_reserved_bits_before_transformation() {
    encode_four(&[1u64 << 40], false);
}

#[test]
fn muse_four_jump_matches_scalar_with_reserved_bits() {
    let words = (0u64..(1 << 14))
        .filter(|b| b.count_ones() == 8)
        .map(|b| b << 26)
        .collect::<Vec<_>>();
    let mut dag = Dag::decode(&encode_four(&words, true));
    dag.accelerate();
    assert!(dag.jump.is_some());
    for b in 0u64..(1 << 14) {
        let field = b << 26;
        assert_eq!(dag.contains(field), b.count_ones() == 8);
        assert_eq!(dag.contains(field), dag.contains_scalar(field));
        assert!(!dag.contains(field | 1 << 40));
    }
}
