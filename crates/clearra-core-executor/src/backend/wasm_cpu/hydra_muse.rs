//! Native muse918 codec-new/FORMAT.md membership DAG for 10×4 and 10×6 boards.
//! Internal words use bit 10*y+x with the bottom left at bit zero. Row
//! reversal belongs exclusively to Hydra's external keys. No edge IDs,
//! scores or traces are part of a ZPCDAG10 file.
//!
//! An incomplete set of certified positives is a snapshot (kind 3).
//! A missing word there says nothing about its physical feasibility.
//! Prefix and suffix files carry intermediate constraints, not live facts.
//! Only a certified exhaustive partition may be marked live (kind 0).
//! For a split bundle use one nonempty input per (ply, cleared rows),
//! recording that scope outside the file, as in muse918's known.csv.
//! Unknown or empty slices cannot be represented by a positive DAG root.

use super::compact_exact_u64_map::{ExactU64MemoMap, ExactU64MemoStorage};

const BITS: usize = 60;
const MAGIC: &[u8; 8] = b"ZPCDAG10";
pub(super) const LIVE: u8 = 0;
pub(super) const PREFIX: u8 = 1;
pub(super) const SUFFIX: u8 = 2;
pub(super) const SNAPSHOT: u8 = 3;
pub(super) const PROVISIONAL_SUFFIX: u8 = 6;

fn valid_kind(kind: u8) -> bool {
    matches!(kind, LIVE | PREFIX | SUFFIX | SNAPSHOT | PROVISIONAL_SUFFIX)
}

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

/// The 10*c mandatory ones are the most significant bits in an ordered
/// word. Consecutive groups of h-c bits then describe columns from left
/// to right. Output shards can therefore be split on a column boundary,
/// without changing the physical representation or the encoded bit order.
pub(super) struct LayerOrder {
    pub(super) order: Box<[u8]>,
    forward: Box<Shuffle>,
    inverse: Box<Shuffle>,
    rows: u32,
}

impl LayerOrder {
    pub(super) fn new(height: u8, clears: usize) -> Self {
        assert!(clears <= usize::from(height));
        let order: Box<[u8]> = match height {
            4 => Box::new(order::<40>(clears)),
            6 => Box::new(order::<BITS>(clears)),
            _ => panic!("unsupported Hydra height"),
        };
        let last = order.len() - 1;
        let mut inverse = [0u8; BITS];
        for (i, &bit) in order.iter().enumerate() {
            inverse[last - usize::from(bit)] = (last - i) as u8;
        }
        Self {
            forward: Box::new(shuffle_table(&order)),
            inverse: Box::new(shuffle_table(&inverse[..order.len()])),
            order,
            rows: (1u32 << clears) - 1,
        }
    }

    #[inline]
    pub(super) fn word(&self, board: u64) -> u64 {
        assert_eq!(board >> self.order.len(), 0, "reserved board bits");
        shuffle(board, &self.forward)
    }

    #[inline]
    pub(super) fn board(&self, word: u64) -> u64 {
        assert_eq!(word >> self.order.len(), 0, "reserved ordered bits");
        shuffle(word, &self.inverse)
    }

    /// Required before reusing a decoded word stream under this permutation.
    pub(super) fn matches(&self, dag: &Dag) -> bool {
        self.order == dag.order
    }

    /// Consume one nonempty (ply, cleared rows, prefix) shard in one
    /// pass. Only distinct DAG nodes and the compressed output survive
    /// the scan. The manifest owns the extent of the prefix.
    pub(super) fn encode_sorted(
        &self,
        ply: usize,
        first: bool,
        kind: u8,
        words: impl IntoIterator<Item = u64>,
    ) -> Vec<u8> {
        assert!(ply <= self.order.len() / 4 && valid_kind(kind));
        let mut counts = [0u64; 16];
        let checked = words.into_iter().inspect(|&word| {
            let board = self.board(word);
            assert_eq!(word.count_ones() as usize, 4 * ply, "wrong ply");
            assert_eq!(
                u32::from(super::grounded_cut::full_rows_10(board)),
                self.rows,
                "wrong cleared rows"
            );
            counts[ply] += 1;
        });
        let levels = build(self.order.len(), checked);
        encode_dag(&self.order, counts, first, kind, levels)
    }
}

pub(super) fn intern(level: &mut ExactU64MemoMap, low: u32, high: u32) -> u32 {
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
fn build(bits: usize, words: impl IntoIterator<Item = u64>) -> Vec<ExactU64MemoMap> {
    let mut words = words.into_iter().peekable();
    let shortcut = words
        .size_hint()
        .1
        .unwrap_or(1 << 16)
        .max(1)
        .ilog2()
        .min(16) as usize;
    let mut levels: Vec<_> = (0..bits)
        .map(|_| ExactU64MemoMap::new(ExactU64MemoStorage::Compact))
        .collect();
    let mut cache = vec![0u32; 2 << shortcut];
    cache[1] = 1;
    let mut sibling = [0u32; BITS + 1];
    let mut previous = bits;
    while let Some(word) = words.next() {
        let next = words.peek().copied().unwrap_or(1 << bits);
        assert!(word < next, "membership words must strictly increase");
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
    assert_eq!(sibling[bits], 1, "missing DAG root");
    levels
}

// Renumber *after* reduction. Canonical order depends only on the
// children and the weight residue, never hash table iteration order.
fn encode_levels(w: &mut Writer, levels: impl IntoIterator<Item = ExactU64MemoMap>) {
    let mut prev = vec![(0u32, 0u8), (1, 0)];
    let mut width = [1u64, 0, 0, 0];
    for level in levels {
        let mut next = vec![(0u32, 0u8); level.len() + 1];
        let mut groups: [Vec<(u64, u32)>; 12] = std::array::from_fn(|_| Vec::new());
        level
            .try_visit_entries::<()>(|key, id| {
                let (l, lr) = prev[(key >> 32) as usize];
                let (h, hr) = prev[key as u32 as usize];
                let r = usize::from(if l != 0 { lr } else { (hr + 1) % 4 });
                let q = (r + 3) % 4;
                assert!(h == 0 || usize::from(hr) == q);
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
                    next[id as usize] = (sizes[r] as u32, r as u8);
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
    }
    let order = order::<N>(clears as usize);
    let levels = build(N, sorted_words(boards, &order));
    encode_dag(
        &order,
        counts,
        first,
        if complete { LIVE } else { SNAPSHOT },
        levels,
    )
}

pub(super) fn encode_dag(
    order: &[u8],
    counts: [u64; 16],
    first: bool,
    kind: u8,
    levels: impl IntoIterator<Item = ExactU64MemoMap>,
) -> Vec<u8> {
    let layers = counts
        .iter()
        .enumerate()
        .fold(0u16, |mask, (k, &n)| mask | (u16::from(n != 0) << k));
    let mut w = Writer::default();
    w.bytes.extend_from_slice(MAGIC);
    w.bytes
        .extend([(order.len() / 10) as u8, 0, u8::from(first), kind]);
    w.bytes.extend(layers.to_le_bytes());
    for n in counts {
        w.var(n);
    }
    for &bit in order {
        w.put(u64::from(bit), 6);
    }
    w.pad();
    encode_levels(&mut w, levels);
    w.pad();
    let crc = crc32(&w.bytes);
    w.bytes.extend(crc.to_le_bytes());
    w.bytes
}

pub(super) struct Dag {
    order: Box<[u8]>,
    first_pc: bool,
    pub(super) levels: Vec<Vec<[u32; 2]>>,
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
        assert!(valid_kind(input[11]));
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
        let single = layers.count_ones() == 1;
        let mut packed = vec![0u64, 1 << 6];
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
            if single {
                // Every path reaching the same node can combine with
                // every accepted suffix. At one fixed ply, those suffixes
                // must have equal weight. C(60,30) < 2^57 leaves six
                // spare bits for that weight, even at the widest level.
                let mut next = Vec::with_capacity(children.len());
                next.push(0);
                for &[a, b] in &children[1..] {
                    let (lo, hi) = (packed[a as usize], packed[b as usize]);
                    assert!(
                        lo == 0 || hi == 0 || (lo & 63) == ((hi + 1) & 63),
                        "inconsistent single-ply suffix weights"
                    );
                    let weight = if lo == 0 { hi + 1 } else { lo } & 63;
                    next.push((lo & !63) + (hi & !63) + weight);
                }
                packed = next;
            } else {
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
            }
            width = sizes;
            levels.push(children);
        }
        assert_eq!(width, [1, 0, 0, 0]);
        if single {
            assert_eq!(
                packed[1] & 63,
                u64::from(layers.trailing_zeros()) * 4,
                "wrong ply"
            );
            assert_eq!(packed[1] >> 6, total, "wrong ply count");
        } else {
            assert_eq!(prev[1], expected, "wrong ply counts");
        }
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
    pub(super) fn fields(&self) -> u64 {
        self.fields
    }

    /// Emit stored fields in the file's variable order. Only pending
    /// high branches need a stack entry. Each visited prefix is walked
    /// once, even when millions of words have that prefix in common.
    fn walk<const BOARD: bool>(
        &self,
        prefix: u64,
        bits: usize,
        end: usize,
    ) -> impl Iterator<Item = u64> + '_ {
        let n = self.order.len();
        assert!(
            bits <= end && end <= n && prefix >> bits == 0,
            "invalid DAG prefix"
        );
        let bit = move |i: usize| {
            1u64 << if BOARD {
                usize::from(self.order[i])
            } else {
                n - 1 - i
            }
        };
        let mut start = 0;
        let mut id = 1u32;
        for i in 0..bits {
            let high = (prefix >> (bits - i - 1)) & 1 != 0;
            id = self.levels[i][id as usize][usize::from(high)];
            if id == 0 {
                break;
            }
            if high {
                start |= bit(i);
            }
        }
        let mut stack = Vec::new();
        let mut head = (id != 0).then_some((start, bits, id));
        std::iter::from_fn(move || {
            let (mut field, at, mut node) = head.take().or_else(|| stack.pop())?;
            for i in at..end {
                let [lo, hi] = self.levels[i][node as usize];
                if lo == 0 {
                    field |= bit(i);
                    node = hi;
                } else {
                    if hi != 0 {
                        stack.push((field | bit(i), i + 1, hi));
                    }
                    node = lo;
                }
            }
            debug_assert!(end != n || node == 1);
            Some(field)
        })
    }

    pub(super) fn words(&self) -> impl Iterator<Item = u64> + '_ {
        self.walk::<false>(0, 0, self.order.len())
    }

    pub(super) fn boards(&self) -> impl Iterator<Item = u64> + '_ {
        self.boards_with_prefix(0, 0)
    }

    /// The low `bits` bits of `prefix` are the most significant bits
    /// of the ordered word, including its mandatory one bits.
    pub(super) fn boards_with_prefix(
        &self,
        prefix: u64,
        bits: usize,
    ) -> impl Iterator<Item = u64> + '_ {
        self.walk::<true>(prefix, bits, self.order.len())
    }

    /// Ordered prefixes split the traversal into disjoint subgraphs.
    pub(super) fn word_prefixes(&self, bits: usize) -> impl Iterator<Item = u64> + '_ {
        let shift = self.order.len() - bits;
        self.walk::<false>(0, 0, bits).map(move |x| x >> shift)
    }

    /// Distinct physical prefixes only. Stop at the cut without
    /// expanding the right subgraph, even for a shared suffix.
    pub(super) fn board_prefixes(&self, bits: usize) -> impl Iterator<Item = u64> + '_ {
        self.walk::<true>(0, 0, bits)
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

#[test]
fn muse_streamed_shards_reproduce_the_canonical_codec() {
    for height in [4u8, 6] {
        for cleared in 0..=usize::from(height) {
            let order = LayerOrder::new(height, cleared);
            let active = usize::from(height) - cleared;
            let bottom = (1u64 << (10 * cleared)) - 1;
            let prefix = bottom << (10 * active);
            assert_eq!(order.word(bottom), prefix);
            for y in 0..active {
                for x in 0..10 {
                    let board = bottom | (1 << (10 * (y + cleared) + x));
                    let word = prefix | (1 << (10 * active - 1 - active * x - y));
                    assert_eq!(order.word(board), word);
                    assert_eq!(order.board(word), board);
                }
            }
            // Select a single legal weight even if ten times the clear
            // count is not divisible by four.
            let weight = if active == 0 {
                0
            } else {
                4 - (10 * cleared) % 4
            };
            let ply = (10 * cleared + weight) / 4;
            let mut boards = (0u64..1 << (10 * active).min(14))
                .filter(|v| v.count_ones() as usize == weight)
                .map(|v| bottom | (v << (10 * cleared)))
                .collect::<Vec<_>>();
            boards.sort_unstable_by_key(|&b| order.word(b));
            let words: Vec<_> = boards.iter().map(|&b| order.word(b)).collect();
            let first = height == 6;
            let expected = if first {
                encode(&boards, true)
            } else {
                encode_four(&boards, false)
            };
            // from_fn deliberately supplies neither a length nor rewind.
            let mut input = words.iter().copied();
            let bytes = order.encode_sorted(ply, first, LIVE, std::iter::from_fn(|| input.next()));
            assert_eq!(bytes, expected);
            let dag = Dag::decode(&bytes);
            assert!(order.matches(&dag));
            assert_eq!(dag.fields(), boards.len() as u64);
            assert!(dag.is_complete(ply));
            assert!(dag.words().eq(words.iter().copied()));
            assert!(dag.boards().eq(boards.iter().copied()));
            let extra = (active * 10).min(4);
            let parts = (0..1 << extra)
                .flat_map(|v| dag.boards_with_prefix((bottom << extra) | v, 10 * cleared + extra));
            assert!(parts.eq(boards.iter().copied()));
            assert!(dag
                .boards_with_prefix(words[0], 10 * usize::from(height))
                .eq([boards[0]]));
        }
    }
}

#[test]
fn muse_intermediate_kinds_do_not_certify_live_coverage() {
    let order = LayerOrder::new(6, 0);
    let word = order.word(15);
    for kind in [PREFIX, SUFFIX, SNAPSHOT, PROVISIONAL_SUFFIX] {
        let dag = Dag::decode(&order.encode_sorted(1, true, kind, [word]));
        assert_eq!(dag.kind(), kind);
        assert!(!dag.is_complete(1));
        assert!(dag.contains(15));
        assert!(!LayerOrder::new(6, 1).matches(&dag));
    }
}

#[test]
#[should_panic(expected = "strictly increase")]
fn muse_stream_rejects_duplicate_keys() {
    let order = LayerOrder::new(6, 0);
    order.encode_sorted(1, true, LIVE, [order.word(15); 2]);
}

#[test]
#[should_panic(expected = "wrong cleared rows")]
fn muse_stream_rejects_mixed_clear_counts() {
    let order = LayerOrder::new(6, 0);
    order.encode_sorted(5, true, LIVE, [order.word((1 << 20) - 1)]);
}

#[test]
#[should_panic(expected = "wrong ply")]
fn muse_stream_rejects_wrong_ply_even_with_valid_crc() {
    let mut bytes = encode(&[15], true);
    bytes[12] = 1 << 2;
    bytes[15] = 0;
    bytes[16] = 1;
    bytes.truncate(bytes.len() - 4);
    bytes.extend(crc32(&bytes).to_le_bytes());
    Dag::decode(&bytes);
}
