//! Bounded differential tests on a fixed local board. Construct the domain
//! without a seed queue, prefix tests, line budgets or counterexample probes.
use clearra_naga_eyes::*;
use std::collections::{BTreeMap, BTreeSet};

const I: usize = 0;
const O: usize = 1;
const S: usize = 3;
const BUDGET: usize = 50_000;
type Slots = [Option<Cells>; KINDS];

fn fixture(free: &[usize], progress: usize) -> Plan {
    let mut plan = Plan { progress, lines: 1, ..Plan::default() };
    let mut cells = [const { Vec::new() }; KINDS];
    for (y, row) in include_str!("../fixtures/one.txt").lines().rev().enumerate() {
        for (x, ch) in row.bytes().enumerate() {
            match ch {
                b'#' => plan.start[y] |= 1 << x,
                b'.' => (),
                _ => {
                    let p = PIECES.iter().position(|&name| name == ch).unwrap();
                    cells[p].push((x as i8, y as i8));
                }
            }
        }
    }
    for (p, mut target) in cells.into_iter().enumerate() {
        if !free.contains(&p) {
            target.sort_unstable();
            plan.slots[p] = Some(target.try_into().unwrap());
        }
    }
    plan
}

// Keep the original labels alongside the compacted rows. Even unreachable
// predecessor subsets are admitted to this independent candidate domain.
fn compact(start: Board, slots: Slots, used: usize) -> (Board, [i8; HEIGHT]) {
    let mut rows = [0u16; HEIGHT + 3];
    rows[..HEIGHT].copy_from_slice(&start);
    for (p, slot) in slots.into_iter().enumerate() {
        if used & (1 << p) != 0 {
            for (x, y) in slot.unwrap() {
                rows[y as usize] |= 1 << x;
            }
        }
    }
    let mut live = rows.into_iter().enumerate().filter(|&(_, bits)| bits != 1023);
    let mut labels = [0; HEIGHT];
    let board = std::array::from_fn(|y| {
        let (label, bits) = live.next().unwrap();
        labels[y] = label as i8;
        bits
    });
    (board, labels)
}

fn disjoint(slots: &Slots) -> bool {
    let mut occupied = BTreeSet::new();
    slots.iter().flatten().flatten().all(|cell| occupied.insert(*cell))
}

// The predecessor of O must consist of some subset of the six pinned kinds.
// O can sit on another kind, so checking root landings alone would lose plans.
fn o_domain(plan: &Plan) -> BTreeSet<Slots> {
    let mut domain = BTreeSet::new();
    for used in (0..=ALL).filter(|s| s & (1 << O) == 0) {
        let (board, labels) = compact(plan.start, plan.slots, used);
        for lock in physics::locks(&board, O) {
            let mut slots = plan.slots;
            slots[O] = Some(lock.cells.map(|(x, y)| (x, labels[y as usize])));
            if disjoint(&slots) {
                domain.insert(slots);
            }
        }
    }
    domain
}

// The pinned O floats. A draw beginning O,I forces I to lock first, and
// O,S forces S. This holds even if the next single ends the game. Neither
// of the two slots may be omitted, and the Cartesian product is exhaustive.
fn is_domain(plan: &Plan) -> BTreeSet<Slots> {
    assert!(witness(&plan.start, O, plan.slots[O].unwrap()).is_none());
    let mut domain = BTreeSet::new();
    let s_locks = physics::locks(&plan.start, S);
    for i in physics::locks(&plan.start, I) {
        for s in &s_locks {
            let mut slots = plan.slots;
            slots[I] = Some(i.cells);
            slots[S] = Some(s.cells);
            if disjoint(&slots) {
                domain.insert(slots);
            }
        }
    }
    domain
}

struct Proof {
    coverage: Coverage,
    exits: Vec<Modes>,
    end: Option<Board>,
}

fn exhaustive(plan: &Plan, domain: &BTreeSet<Slots>) -> BTreeMap<Slots, Proof> {
    let mut out = BTreeMap::new();
    for &slots in domain {
        let candidate = Plan { slots, ..plan.clone() };
        let graph = compile(&candidate).unwrap();
        let coverage = reference(&graph);
        assert_eq!(coverage, verify(&graph), "slots {slots:?}");
        let every = |m: usize, n: usize, r| contains(&coverage[m][n], r);
        if ![E, H].into_iter().all(|m| (0..RANKS).all(|r| every(m, E, r) || every(m, H, r))) {
            continue;
        }
        let (exits, end) = if plan.terminal() {
            (Vec::new(), None)
        } else {
            // Both entries are required. H can never become E, so the only
            // minimal exit set is H if sufficient, otherwise the pair E,H.
            assert_eq!(count(&coverage[H][E]), 0);
            let held = (0..RANKS).all(|r| every(E, H, r) && every(H, H, r));
            let end = compact(plan.start, slots, ALL).0;
            assert!(graph[ALL].accepting);
            assert_eq!(graph[ALL].board, end);
            (vec![if held { Modes::Held } else { Modes::Both }], Some(end))
        };
        out.insert(slots, Proof { coverage, exits, end });
    }
    out
}

fn collect(plan: &Plan, proofs: &BTreeMap<Slots, Proof>, chunk: usize) -> Vec<Slots> {
    let mut generator = Generator::new(
        plan.start, plan.slots, plan.progress, Modes::Both, Some(plan.lines),
    ).unwrap();
    let mut order = Vec::new();
    let mut seen = BTreeSet::new();
    for _ in 0..=BUDGET {
        let before = generator.stats().steps as usize;
        let allowance = chunk.min(BUDGET - before);
        let event = generator.advance(allowance);
        assert!(generator.stats().steps as usize <= before + allowance);
        match event {
            Advance::Pending => {
                assert!(allowance > 0, "test budget reached: {:?}", generator.stats());
            }
            Advance::Exhausted => {
                let stats = generator.stats();
                eprintln!(
                    "progress={} chunk={chunk} verified={} emitted={}",
                    plan.progress, stats.verified, stats.emitted,
                );
                assert_eq!(stats.emitted as usize, order.len());
                assert_eq!(seen, proofs.keys().copied().collect());
                assert!(matches!(generator.advance(1), Advance::Exhausted));
                return order;
            }
            Advance::Found(hit) => {
                let slots = hit.plan.slots;
                assert!(seen.insert(slots), "duplicate plan {slots:?}");
                assert_eq!(hit.plan.start, plan.start);
                assert_eq!(hit.plan.lines, plan.lines);
                assert_eq!(hit.plan.progress, plan.progress);
                let expected = proofs.get(&slots).expect("plan outside reference set");
                assert_eq!(hit.coverage, expected.coverage, "slots {slots:?}");
                assert_eq!(hit.end_board, expected.end);
                assert_eq!(hit.exits, expected.exits);
                if chunk == 1 {
                    let graph = compile(&hit.plan).unwrap();
                    let replayed = audit(&hit.plan, &graph, &hit.coverage).unwrap();
                    assert_eq!(replayed, expected.coverage.iter().flatten().map(count).sum());
                }
                order.push(slots);
            }
        }
    }
    panic!("generator did not exhaust the bounded fixture");
}

fn compare(plan: &Plan, domain: BTreeSet<Slots>, expected: usize) {
    let proofs = exhaustive(plan, &domain);
    eprintln!(
        "progress={} disjoint_candidates={} universal={}",
        plan.progress, domain.len(), proofs.len(),
    );
    assert_eq!(proofs.len(), expected);
    let single = collect(plan, &proofs, 1);
    let batch = collect(plan, &proofs, BUDGET);
    assert_eq!(single, batch, "pauses changed the candidate order");
}

#[test]
fn all_o_slots_before_and_after_compaction() {
    let plan = fixture(&[O], 0);
    compare(&plan, o_domain(&plan), 9);
}

#[test]
fn all_disjoint_i_s_pairs_including_terminal() {
    for progress in [0, 39] {
        let plan = fixture(&[I, S], progress);
        compare(&plan, is_domain(&plan), 4);
    }
}

#[test]
fn terminal_extension_obeys_all_stop_depths() {
    // Five slots cannot cover a draw beginning I,O. A cover need not add
    // both. Find the six-slot dictionary and compare ALL possible stop lengths.
    let plan = fixture(&[I, O], 39);
    let mut gen = Generator::new(plan.start, plan.slots, 39, Modes::Both, None).unwrap();
    let mut found = false;
    while gen.stats().steps < BUDGET as u64 {
        match gen.advance(500) {
            Advance::Found(c) if c.plan.slots.iter().flatten().count() == 6 => {
                let graph = compile(&c.plan).unwrap();
                let stops = c.stops.unwrap();
                for entry in [E, H] {
                    let mut worst = 0;
                    for (r, q) in permutations().iter().enumerate() {
                        let lengths = direct_stops(&graph, q, entry).unwrap();
                        assert_ne!(lengths, 0);
                        assert_eq!(lengths, stops[entry][r]);
                        worst = worst.max(lengths.trailing_zeros() + 1);
                    }
                    assert_eq!(worst, 6);
                }
                assert!(c.exits.is_empty() && c.end_board.is_none());
                found = true;
                break;
            }
            Advance::Found(_) | Advance::Pending => (),
            Advance::Exhausted => break,
        }
    }
    assert!(found && gen.stats().extensions > 0);
}

#[test]
fn descending_budgets_and_no_work_after_impossibility() {
    // The area contradiction is decided without any physical expansion.
    let mut g = Generator::new([0; HEIGHT], [None; 7], 0, Modes::Both, Some(3)).unwrap();
    assert!(matches!(g.advance(1), Advance::Exhausted));
    assert_eq!(g.stats().list_builds, 0);
    let plan = fixture(&[], 0);
    let mut g = Generator::new(plan.start, plan.slots, 0, Modes::Both, None).unwrap();
    assert!(matches!(g.advance(0), Advance::Pending));
    assert_eq!(g.stats().steps, 0);
    assert!(matches!(g.advance(1), Advance::Pending));
    assert_eq!(g.stats().goals, [0, 0, 1]);
    let Advance::Found(c) = g.advance(100) else { panic!("expected one goal") };
    assert_eq!(c.plan.lines, 1);
    assert!(c.stops.is_none());
    assert_eq!(g.stats().goals, [1, 1, 1]);
    assert_eq!(g.stats().list_builds, 7);
    assert!(matches!(g.advance(1), Advance::Exhausted));
}

// Optional local A/B. Both sides produce the same plan -> four exact masks
// map. Include constructing the candidate domain, exclude separate audits.
#[test]
#[ignore = "bounded local comparison, run through the benchmark supervisor"]
fn compare_generation_cost() {
    use std::time::Instant;

    for (missing, progress) in [(&[O][..], 0), (&[I, S][..], 0), (&[I, S][..], 39)] {
        let plan = fixture(missing, progress);
        let mut a = Vec::new();
        let mut b = Vec::new();
        for trial in 0..10 {
            let mut pair = [BTreeMap::new(), BTreeMap::new()];
            for side in [trial % 2, 1 - trial % 2] {
                let begin = Instant::now();
                if side == 0 {
                    let domain = if missing == [O] { o_domain(&plan) } else { is_domain(&plan) };
                    for slots in domain {
                        let g = compile(&Plan { slots, ..plan }).unwrap();
                        let masks = verify(&g);
                        if universal(&masks, Modes::Both, Modes::Both) {
                            pair[0].insert(slots, masks);
                        }
                    }
                    a.push(begin.elapsed().as_micros());
                } else {
                    let mut gen = Generator::new(
                        plan.start, plan.slots, progress, Modes::Both, Some(1),
                    ).unwrap();
                    loop {
                        match gen.advance(BUDGET) {
                            Advance::Exhausted => break,
                            Advance::Found(c) => {
                                assert!(pair[1].insert(c.plan.slots, c.coverage).is_none());
                            }
                            Advance::Pending => panic!("fixture did not finish"),
                        }
                        assert!(gen.stats().steps < BUDGET as u64);
                    }
                    b.push(begin.elapsed().as_micros());
                }
            }
            assert!(!pair[0].is_empty());
            assert_eq!(pair[0], pair[1]);
        }
        a.remove(0);
        b.remove(0);
        a.sort_unstable();
        b.sort_unstable();
        eprintln!("free={missing:?} progress={progress} domain_us={a:?} generated_us={b:?}");
    }
}
