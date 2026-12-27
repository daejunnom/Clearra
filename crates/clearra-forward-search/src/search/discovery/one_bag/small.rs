//! Slow, independent enumeration of the small empty-field P7 families.
//! Run the ignored release test under the search benchmark supervisor.
//! A field may be reached at different depths in different inputs. Merge
//! witnesses BEFORE testing universality, including both mirror orientations.

use super::{tests::compile, Missing, OneBag};
use crate::{
    board::place_and_clear,
    reachability::{piece_index, ReachabilityWorkspace},
    search::pair,
};
use clearra_core_domain::{
    execution_cancellation::ExecutionControl, parallel_work::try_for_each_chunk,
    piece::piece_kind::PieceKind,
};
use clearra_rules::profile::rule_profile::RuleProfileId;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Mutex,
    },
};

use super::tiling::{
    board, has_line, intersect, mirror, packed, placements, poses, reachable, Pose, BAG, FULL,
    PIECES,
};
fn canonical(bits: u128) -> u128 {
    bits.min(mirror(bits))
}
// Most speculative placements do not fill a row. Only compact actual clears.
#[inline]
fn compact(bits: u128) -> (u128, u8) {
    if !has_line(bits) {
        return (bits, 0);
    }
    let (after, _, count) = place_and_clear(10, 8, board(bits));
    (packed(after), count)
}

// Minimum pieces needed to tile a ten-bit row gap with distinct horizontal
// sections. Ignoring support and collisions outside the row is a relaxation.
struct RowBound(Box<[[u8; 1024]]>);

impl RowBound {
    fn new(catalog: &[Vec<Pose>; 7]) -> Self {
        let sections = catalog.each_ref().map(|poses| {
            let mut parts = Vec::new();
            for pose in poses {
                let mut rows = pose.cells;
                while rows != 0 {
                    let part = (rows & FULL) as usize;
                    assert_ne!(part, 0);
                    let mut shifted = part >> part.trailing_zeros();
                    while shifted < 1024 {
                        parts.push(shifted);
                        shifted <<= 1;
                    }
                    rows >>= 10;
                }
            }
            parts.sort_unstable();
            parts.dedup();
            parts
        });
        let mut table = vec![[8u8; 1024]; 128];
        table[0][0] = 0;
        for supply in 1usize..128 {
            let rest = supply & (supply - 1);
            table[supply] = table[rest];
            for &part in &sections[supply.trailing_zeros() as usize] {
                for gap in 0..1024 {
                    if gap & part == 0 {
                        table[supply][gap | part] =
                            table[supply][gap | part].min(table[rest][gap] + 1);
                    }
                }
            }
        }
        Self(table.into_boxed_slice())
    }

    fn possible(&self, mut field: u128, supply: u8, left: usize) -> bool {
        if left == 0 {
            return false;
        }
        let table = &self.0[supply as usize];
        loop {
            if usize::from(table[(field as usize & 1023) ^ 1023]) <= left {
                return true;
            }
            if field == 0 {
                return false;
            }
            field >>= 10;
        }
    }
}

// Two nonadjacent rows would need twenty cells. The sum of the largest
// separated-row contributions of the seven standard pieces is only nineteen.
fn can_clear_pair(mut field: u128, supply: u8) -> bool {
    let capacity = 4 * supply.count_ones();
    loop {
        let low = (field as u16 & 1023) ^ 1023;
        let high = ((field >> 10) as u16 & 1023) ^ 1023;
        if low.count_ones() + high.count_ones() <= capacity && pair::adjacent(low, high, supply) {
            return true;
        }
        if field == 0 {
            return false;
        }
        field >>= 10;
    }
}

const FACT: [usize; 8] = [1, 1, 2, 6, 24, 120, 720, 5040];

// All completions of one lock prefix form a contiguous factorial-sized
// interval. Precompute the uncovered inputs for every possible full order.
fn orders(bag: &OneBag, supply: u8, prefix: &mut Vec<PieceKind>, out: &mut Vec<Missing>) {
    if supply == 0 {
        let mut missing = OneBag::missing();
        bag.apply(&mut missing, prefix.iter().copied());
        out.push(missing);
        return;
    }
    for (i, piece) in PIECES.into_iter().enumerate() {
        assert_eq!(piece_index(piece), i);
        if supply & (1 << i) != 0 {
            prefix.push(piece);
            orders(bag, supply ^ (1 << i), prefix, out);
            prefix.pop();
        }
    }
}

struct Catalog {
    poses: [Vec<Pose>; 7],
    bound: RowBound,
    missing: Vec<Missing>,
}

impl Catalog {
    fn new() -> Self {
        let poses = PIECES.map(poses);
        let bound = RowBound::new(&poses);
        let bag = compile("P7", true).unwrap();
        let mut missing = Vec::with_capacity(FACT[7]);
        orders(&bag, BAG, &mut Vec::with_capacity(7), &mut missing);
        Self {
            poses,
            bound,
            missing,
        }
    }
}

#[derive(Default)]
struct Results {
    seeds: HashSet<u128>,
    proofs: HashMap<u128, Box<Missing>>,
}

impl Results {
    fn merge(&mut self, part: Self) {
        self.seeds.extend(part.seeds);
        for (field, missing) in part.proofs {
            self.proofs
                .entry(field)
                .and_modify(|entry| intersect(entry, &missing))
                .or_insert(missing);
        }
    }

    fn universal(self) -> Vec<u128> {
        let mut fields = self
            .proofs
            .into_iter()
            .filter_map(|(field, missing)| missing.iter().all(|&x| x == 0).then_some(field))
            .collect::<Vec<_>>();
        fields.sort_unstable();
        fields
    }
}

#[derive(Clone, Copy)]
struct Node {
    field: u128,
    remaining: u8,
    cleared: u8,
    rank: usize,
}

// A full-bag seed has distinct draws. Intersect the prefix with the
// remaining supply to recover the two legal choices, or the last release.
fn draws(q: &str) -> [u8; 7] {
    let available = std::array::from_fn(|i| {
        q.chars().take(i + 2).fold(0u8, |seen, p| {
            seen | (1 << piece_index(PieceKind::from_ascii(p).unwrap()))
        })
    });
    assert_eq!(available[5], BAG);
    available
}

fn starts(poses: &[Vec<Pose>; 7], available: u8) -> Vec<Node> {
    let mut jobs = Vec::new();
    for (p, shapes) in poses.iter().enumerate() {
        if available & (1 << p) != 0 {
            placements(shapes, 0, |field| {
                jobs.push(Node {
                    field,
                    remaining: BAG ^ (1 << p),
                    cleared: 0,
                    rank: p * FACT[6],
                })
            });
        }
    }
    jobs
}

fn workspace() -> ReachabilityWorkspace {
    ReachabilityWorkspace::new(8, RuleProfileId::SrsPlus).unwrap()
}

// K=7 collects both two-clear routes and all one- and two-lock prefixes.
// K=5 and K=6 collect a single clear at exactly K locks. In a seed pass,
// restrict each lock to the first two unplayed draws of one actual input.
struct Pass<'a, const K: usize, const SEED: bool> {
    catalog: &'a Catalog,
    available: [u8; 7],
    filter: Option<&'a HashSet<u128>>,
}

impl<const K: usize, const SEED: bool> Pass<'_, K, SEED> {
    fn walk(&self, node: Node, reach: &mut ReachabilityWorkspace, result: &mut Results) {
        let used = 7 - node.remaining.count_ones() as usize;
        if K == 7 && (used <= 2 || node.cleared == 2) {
            self.record(node, result);
        }
        let left = K - used - 1;
        let mut choices = self.available[used] & node.remaining;
        while choices != 0 {
            let p = choices.trailing_zeros() as usize;
            choices &= choices - 1;
            let remaining = node.remaining ^ (1 << p);
            let ordinal = (node.remaining & ((1 << p) - 1)).count_ones() as usize;
            let rank = node.rank + ordinal * FACT[6 - used];
            placements(&self.catalog.poses[p], node.field, |mask| {
                let (field, added) = compact(node.field | mask);
                let cleared = node.cleared + added;
                let possible = match (K, cleared) {
                    (7, _) if used == 1 => true,
                    (7, 0) => can_clear_pair(field, remaining),
                    (7, 1) | (_, 0) => self.catalog.bound.possible(field, remaining, left),
                    (7, 2) | (_, 1) => true,
                    _ => false,
                };
                if !possible {
                    return;
                }
                let next = Node {
                    field,
                    remaining,
                    cleared,
                    rank,
                };
                if left == 0 && (SEED || self.filter.is_some()) {
                    let key = canonical(field);
                    if self.filter.is_some_and(|prev| !prev.contains(&key))
                        || (SEED && result.seeds.contains(&key))
                    {
                        return;
                    }
                }
                if !reachable(reach, node.field, p, mask) {
                    return;
                }
                if left == 0 {
                    self.record(next, result);
                } else {
                    self.walk(next, reach, result);
                }
            });
        }
    }

    fn record(&self, node: Node, result: &mut Results) {
        let key = canonical(node.field);
        if SEED {
            result.seeds.insert(key);
        } else {
            let missing = result
                .proofs
                .entry(key)
                .or_insert_with(|| Box::new(OneBag::missing()));
            let n = FACT[node.remaining.count_ones() as usize];
            for mask in &self.catalog.missing[node.rank..node.rank + n] {
                intersect(missing, mask);
            }
        }
    }

    fn run(&self, control: &ExecutionControl) -> Results {
        let jobs = starts(&self.catalog.poses, self.available[0]);
        let total = Mutex::new(Results::default());
        try_for_each_chunk(
            control,
            jobs.len(),
            1,
            || Ok::<_, ()>(workspace()),
            |reach, range| {
                for j in range {
                    let mut part = Results::default();
                    self.walk(jobs[j], reach, &mut part);
                    total.lock().unwrap().merge(part);
                }
                Ok(())
            },
        )
        .unwrap();
        total.into_inner().unwrap()
    }
}

fn seeds(control: &ExecutionControl, catalog: &Catalog) -> HashSet<u128> {
    let mut filter = None;
    for q in [
        "OSZTLJI", "JLTIZSO", "ILSOTZJ", "TZSJOLI", "OIJLSZT", "SZJOTIL", "ITOJZLS", "OSLIJTZ",
        "JIZTLSO", "TOSZILJ", "OZSTJIL", "OSJZITL",
    ] {
        let pass = Pass::<6, true> {
            catalog,
            available: draws(q),
            filter: filter.as_ref(),
        };
        filter = Some(pass.run(control).seeds);
    }
    filter.unwrap()
}

// Check the complete sorted masks against the original enumeration, including
// a deterministic regression checksum to catch same-count changes.
fn checksum(fields: &[u128]) -> u128 {
    fields.iter().fold(0u128, |acc, &field| {
        acc.wrapping_mul(1_099_511_628_211).wrapping_add(field)
    })
}

#[test]
#[ignore = "exhaustive P7 two-clear search, use a supervised release build"]
fn empty_p7_two_clears() {
    supervised(|control| {
        let catalog = &Catalog::new();
        let available = [BAG; 7];
        let twins = Pass::<7, false> {
            catalog,
            available,
            filter: None,
        }
        .run(control);
        let fields = twins.proofs.keys().copied().collect::<Vec<_>>();
        assert_eq!(fields.len(), 31_662);
        let twins = twins.universal();
        assert_eq!(twins.len(), 1505);
        assert_eq!(
            [0, 4, 8].map(|n| twins.iter().filter(|b| b.count_ones() == n).count()),
            [0, 15, 1490]
        );
        assert_eq!(checksum(&twins), 0x28ad3b19d77905a6b9369fef5be0faf9);

        let mut bag = compile("P7", true).unwrap();
        assert_eq!(reverse(control, &bag, &fields), twins);
        bag.all_locks = true;
        let strict = reverse(control, &bag, &fields);
        assert_eq!(strict.len(), 1485);
        assert!(strict.iter().all(|b| b.count_ones() == 8));
        assert_eq!(checksum(&strict), 0x1f1061da5dca66adb7b41f809676ac65);
    });
}

#[test]
#[ignore = "exhaustive P7 search, use a supervised release build"]
fn empty_p7_small_fields() {
    let control = ExecutionControl::default().with_parallelism(9);
    try_for_each_chunk(
        &control,
        1,
        1,
        || Ok::<_, ()>(()),
        |_, _| {
            let catalog = &Catalog::new();
            let available = [BAG; 7];
            let ten = Pass::<5, false> {
                catalog,
                available,
                filter: None,
            }
            .run(&control)
            .universal();
            assert!(ten.is_empty());

            // Keep only masks admitted by all twelve seeds, then prove each
            // survivor over the entire queue universe, with unrestricted orders.
            let filter = seeds(&control, catalog);
            assert_eq!(filter.len(), 48_827);
            let fourteen = Pass::<6, false> {
                catalog,
                available,
                filter: Some(&filter),
            }
            .run(&control)
            .universal();
            assert_eq!(fourteen.len(), 29_206);
            assert!(fourteen.iter().all(|field| field.count_ones() == 14));
            assert_eq!(checksum(&fourteen), 0xb51085551c8be55d6c618faea4c49c1a);
            Ok(())
        },
    )
    .unwrap();
}

// The one-clear, seven-lock partition is too large to retain every seed
// field. Intersect using a blocked Bloom filter. All bits for one field
// are in one word, and a complete worker join separates successive seeds.
// A collision may add a candidate. Only the exact solver can accept it.
struct Bloom(Vec<AtomicU64>);

fn hash(bits: u128) -> u64 {
    let folded = bits as u64 ^ (bits >> 64) as u64;
    let mixed = folded.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (mixed ^ (mixed >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9)
}

impl Bloom {
    fn new() -> Self {
        Self((0..1 << 25).map(|_| AtomicU64::new(0)).collect())
    }

    fn position(h: u64) -> (usize, u64) {
        let bits = (1u64 << (h & 63))
            | (1u64 << ((h >> 6) & 63))
            | (1u64 << ((h >> 12) & 63))
            | (1u64 << ((h >> 18) & 63));
        ((h >> 39) as usize, bits)
    }

    fn allows(&self, h: u64) -> bool {
        let (word, bits) = Self::position(h);
        self.0[word].load(Relaxed) & bits == bits
    }

    fn insert(&self, h: u64) {
        let (word, bits) = Self::position(h);
        self.0[word].fetch_or(bits, Relaxed);
    }
}

struct Sweep<'a, const K: usize, const LINES: u8> {
    poses: &'a [Vec<Pose>; 7],
    bound: &'a RowBound,
    available: [u8; 7],
    previous: Option<&'a Bloom>,
    next: Option<&'a Bloom>,
}

struct Worker {
    reach: ReachabilityWorkspace,
    cache: Vec<u128>,
    fields: Vec<u128>,
}

impl<const K: usize, const LINES: u8> Sweep<'_, K, LINES> {
    fn walk(&self, worker: &mut Worker, before: u128, remaining: u8, cleared: u8) {
        let used = 7 - remaining.count_ones() as usize;
        if (3..=6).contains(&used) {
            // Same seed, field and remaining identities determine all
            // future choices. The lock and clear counts follow from them.
            // Compare full keys so eviction can only cause a repeated visit.
            let key = if used + 1 == K && K == 6 && LINES == 0 {
                // A T-last seed always plays T at this step.
                debug_assert_eq!(self.available[5], 1 << piece_index(PieceKind::T));
                before
            } else {
                before | (u128::from(remaining) << 80)
            };
            let index = hash(key) as usize & (worker.cache.len() - 1);
            if worker.cache[index] == key {
                return;
            }
            worker.cache[index] = key;
        }

        let mut choices = self.available[used] & remaining;
        while choices != 0 {
            let p = choices.trailing_zeros() as usize;
            choices &= choices - 1;
            let rest = remaining ^ (1 << p);
            placements(&self.poses[p], before, |mask| {
                let (after, added) = compact(before | mask);
                let lines = cleared + added;
                if lines > LINES {
                    return;
                }
                if used + 1 == K {
                    if lines != LINES {
                        return;
                    }
                    let field = canonical(after);
                    // In the single-seed no-clear proof, reject impossible
                    // openings before collecting masks. Multi-seed controls
                    // still run their original, independent intersection.
                    if LINES == 0
                        && self.next.is_none()
                        && self.previous.is_none()
                        && !super::opening::possible(field)
                    {
                        return;
                    }
                    let h = hash(field);
                    if self.previous.is_some_and(|b| !b.allows(h))
                        || !reachable(&mut worker.reach, before, p, mask)
                    {
                        return;
                    }
                    if let Some(next) = self.next {
                        next.insert(h);
                    } else {
                        worker.fields.push(field);
                    }
                } else if (lines == LINES || self.bound.possible(after, rest, K - 1 - used))
                    && reachable(&mut worker.reach, before, p, mask)
                {
                    self.walk(worker, after, rest, lines);
                }
            });
        }
    }

    fn run(&self, control: &ExecutionControl) -> Vec<u128> {
        // Split at lock two for finer scheduling. Neither prefix can clear.
        let mut jobs = Vec::new();
        for first in starts(self.poses, self.available[0]) {
            let mut choices = self.available[1] & first.remaining;
            while choices != 0 {
                let p = choices.trailing_zeros() as usize;
                choices &= choices - 1;
                placements(&self.poses[p], first.field, |mask| {
                    jobs.push((first.field, p, mask, first.remaining ^ (1 << p)));
                });
            }
        }
        let candidates = Mutex::new(HashSet::new());
        try_for_each_chunk(
            control,
            jobs.len(),
            1,
            || {
                Ok::<_, ()>(Worker {
                    reach: workspace(),
                    cache: vec![0; 1 << 18],
                    fields: Vec::new(),
                })
            },
            |worker, range| {
                for j in range {
                    let (first, p, mask, remaining) = jobs[j];
                    if reachable(&mut worker.reach, first, p, mask) {
                        self.walk(worker, first | mask, remaining, 0);
                    }
                    if !worker.fields.is_empty() {
                        worker.fields.sort_unstable();
                        worker.fields.dedup();
                        candidates.lock().unwrap().extend(worker.fields.drain(..));
                    }
                }
                Ok(())
            },
        )
        .unwrap();
        let mut fields: Vec<_> = candidates.into_inner().unwrap().into_iter().collect();
        fields.sort_unstable();
        fields
    }
}

// For no-clear targets every prefix stays inside the final height.
// The movement solver still uses all eight physical rows.
fn verified<const K: usize, const LINES: u8>(
    control: &ExecutionControl,
    height: usize,
    seeds: &[&str],
) -> Vec<u128> {
    let mut poses = PIECES.map(poses);
    for pose in poses.iter_mut().flatten() {
        let span = pose.cells.ilog2() as usize / 10 + 1;
        let anchors = (1u128 << ((height + 1 - span) * 10)) - 1;
        pose.anchors &= anchors;
    }
    let bound = RowBound::new(&poses);
    let mut previous = None;
    let mut fields = Vec::new();
    for (i, &q) in seeds.iter().enumerate() {
        let mut available = draws(q);
        assert_eq!(available[5], BAG);
        if K == 6 {
            // An unbalanced six-lock field contains T. With T drawn
            // last, the only possible time to play it is lock six.
            assert_eq!(LINES, 0);
            assert!(q.ends_with('T'));
            available[5] = 1 << piece_index(PieceKind::T);
        }
        let next = (i + 1 < seeds.len()).then(Bloom::new);
        let sweep = Sweep::<K, LINES> {
            poses: &poses,
            bound: &bound,
            available,
            previous: previous.as_ref(),
            next: next.as_ref(),
        };
        fields = sweep.run(control);
        previous = next;
    }
    if LINES == 1 {
        assert_eq!(fields.len(), 3_175_111);
    }
    assert!(!fields.is_empty());
    assert!(fields
        .iter()
        .all(|f| f.count_ones() as usize == 4 * K - 10 * usize::from(LINES)));
    reverse(control, &compile("P7", true).unwrap(), &fields)
}
fn reverse(control: &ExecutionControl, bag: &OneBag, fields: &[u128]) -> Vec<u128> {
    let accepted = Mutex::new(Vec::new());
    try_for_each_chunk(
        control,
        fields.len(),
        64,
        || Ok::<_, ()>((super::tiling::Solver::new(), workspace())),
        |(solver, reach), range| {
            let mut part = Vec::new();
            for &field in &fields[range] {
                if solver.accepts(bag, reach, field, control).unwrap() {
                    if matches!(field.count_ones(), 24 | 28) {
                        assert!(super::opening::possible(field));
                    }
                    part.push(field);
                }
            }
            if !part.is_empty() {
                accepted.lock().unwrap().append(&mut part);
            }
            Ok(())
        },
    )
    .unwrap();
    let mut accepted = accepted.into_inner().unwrap();
    accepted.sort_unstable();

    accepted
}

fn supervised(check: impl Fn(&ExecutionControl) + Sync) {
    let control = ExecutionControl::default().with_parallelism(9);
    try_for_each_chunk(
        &control,
        1,
        1,
        || Ok::<_, ()>(()),
        |_, _| {
            check(&control);
            Ok(())
        },
    )
    .unwrap();
}

#[test]
#[ignore = "exhaustive P7 single-clear search, use a supervised release build"]
fn empty_p7_eighteen_cells() {
    supervised(|control| {
        let fields = verified::<7, 1>(
            control,
            8,
            &["OISZJLT", "SZOLJTI", "JLTOISZ", "ISLOTZJ", "OJZITSL"],
        );
        assert_eq!(fields.len(), 610445);
        assert_eq!(checksum(&fields), 0x1b5a329cdf2edca9975935aeb9c09388);
    });
}
#[test]
#[ignore = "exhaustive P7 low targets, use a supervised release build"]
fn empty_p7_low_fields() {
    supervised(|control| {
        let six = verified::<6, 0>(control, 4, &["OISZJLT", "SZJLIOT", "JLOIZST", "IZOLSJT"]);
        assert_eq!(six.len(), 199646);
        assert_eq!(checksum(&six), 0xf8fa988af58e415ad7f3e4d7780132dd);
        let seven = verified::<7, 0>(control, 4, &["OISZJLT", "SZJLTIO", "JLOITZS", "TOZILJS"]);
        assert_eq!(seven.len(), 245216);
        assert_eq!(checksum(&seven), 0xbccb3ddb1382812f22fde44da8c75983);
    });
}
// With unequal checkerboard counts this target contains T. In a
// T-last input the sixth lock must therefore be T. The preceding
// five choices are unrestricted. One such input suffices to generate
// a superset, the reverse proof still checks the full P7 universe.
#[test]
#[ignore = "exhaustive unbalanced P7 search, use a supervised release build"]
fn empty_p7_unbalanced_fields() {
    supervised(|control| {
        let fields = verified::<6, 0>(control, 8, &["OIJLSZT"]);
        assert_eq!(fields.len(), 947_395);
        assert_eq!(checksum(&fields), 0x67d676496d79d339d008fd94b8735fed);
        let mut counts = [0usize; 8];
        for field in fields {
            counts[field.ilog2() as usize / 10] += 1;
        }
        assert_eq!(counts, [0, 0, 979, 198_667, 459_151, 274_779, 13_512, 307]);
    });
}
mod balanced;
mod census;
mod floor;
