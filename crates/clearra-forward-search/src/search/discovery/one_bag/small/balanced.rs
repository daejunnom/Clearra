//! Six locks and no clear leave 24 cells. Only T has unequal checkerboard
//! color counts, so a balanced result must omit T. Inputs starting with T
//! force each of the 6! remaining orders. Conversely any input can defer T
//! to play those six in order. Seed with seven necessary orders, then apply
//! the production verifier across the complete P7 supply.

use super::super::tiling::Solver;
use super::*;

// A first seed has over 35 million distinct keys. Store one copy of the
// sorted masks and use 32-bit indices with full-key collision checks.
struct Candidates {
    fields: Vec<u128>,
    slots: Vec<u32>,
}

impl Candidates {
    fn new(mut fields: Vec<u128>) -> Self {
        fields.sort_unstable();
        fields.dedup();
        fields.shrink_to_fit();
        assert!(fields.len() < u32::MAX as usize);
        let size = (fields.len() * 3 / 2 + 1).next_power_of_two();
        let mut slots = vec![0; size];
        for (i, &field) in fields.iter().enumerate() {
            let mut slot = hash(field) as usize & (size - 1);
            while slots[slot] != 0 {
                slot = (slot + 1) & (size - 1);
            }
            slots[slot] = i as u32 + 1;
        }
        Self { fields, slots }
    }

    fn contains(&self, field: u128) -> bool {
        let mask = self.slots.len() - 1;
        let mut slot = hash(field) as usize & mask;
        while self.slots[slot] != 0 {
            if self.fields[self.slots[slot] as usize - 1] == field {
                return true;
            }
            slot = (slot + 1) & mask;
        }
        false
    }
}

// Every non-T piece can be forced to play first on an empty board. Its
// footprint must survive on the floor of the target or of its reflection.
fn floor_possible(catalog: &[Vec<Pose>; 7], field: u128) -> bool {
    let ground = |piece| {
        catalog[piece_index(piece)].iter().any(|pose| {
            let [x, y, z] = pose.offsets;
            field & (field >> x) & (field >> y) & (field >> z) & pose.anchors & FULL != 0
        })
    };
    ground(PieceKind::I)
        && ground(PieceKind::O)
        && (ground(PieceKind::S) || ground(PieceKind::Z))
        && (ground(PieceKind::J) || ground(PieceKind::L))
}

fn generate(
    catalog: &[Vec<Pose>; 7],
    reach: &mut ReachabilityWorkspace,
    order: &[usize],
    before: u128,
    previous: Option<&Candidates>,
    found: &mut Vec<u128>,
) {
    let p = order[0];
    placements(&catalog[p], before, |mask| {
        let (after, lines) = compact(before | mask);
        if lines != 0 {
            return;
        }
        if order.len() == 1 {
            let key = canonical(after);
            let keep = previous.map_or_else(
                || floor_possible(catalog, after),
                |candidates| candidates.contains(key),
            );
            if keep && reachable(reach, before, p, mask) {
                found.push(key);
            }
        } else if reachable(reach, before, p, mask) {
            generate(catalog, reach, &order[1..], after, previous, found);
        }
    });
}

fn seed(
    control: &ExecutionControl,
    catalog: &[Vec<Pose>; 7],
    order: &[usize; 6],
    previous: Option<&Candidates>,
) -> Candidates {
    let mut jobs = Vec::new();
    for first in starts(catalog, 1 << order[0]) {
        placements(&catalog[order[1]], first.field, |mask| {
            jobs.push((first.field, mask))
        });
    }
    let fields = Mutex::new(Vec::new());
    try_for_each_chunk(
        control,
        jobs.len(),
        1,
        || Ok::<_, ()>(workspace()),
        |reach, range| {
            let mut found = Vec::new();
            for &(first, mask) in &jobs[range] {
                if reachable(reach, first, order[1], mask) {
                    generate(
                        catalog,
                        reach,
                        &order[2..],
                        first | mask,
                        previous,
                        &mut found,
                    );
                }
            }
            fields.lock().unwrap().append(&mut found);
            Ok(())
        },
    )
    .unwrap();
    Candidates::new(fields.into_inner().unwrap())
}

fn candidates(control: &ExecutionControl) -> Vec<u128> {
    let catalog = PIECES.map(poses);
    let mut previous = None;
    for (draws, expected) in [
        (b"OISZJL", 35_284_076),
        (b"LISJOZ", 2_021_927),
        (b"SJOLZI", 296_474),
        (b"IJZLOS", 284_686),
        (b"ZJISLO", 128_307),
        (b"ZLOISJ", 120_772),
        (b"JLSOIZ", 71_096),
    ] {
        let order = draws.map(|p| piece_index(PieceKind::from_ascii(char::from(p)).unwrap()));
        assert_eq!(
            order.iter().fold(0u8, |bits, &p| bits | (1 << p)),
            BAG ^ (1 << piece_index(PieceKind::T))
        );
        let next = seed(control, &catalog, &order, previous.as_ref());
        assert_eq!(next.fields.len(), expected);
        previous = Some(next);
    }
    previous.unwrap().fields
}

fn t_locks(reach: &mut ReachabilityWorkspace, field: u128) -> Vec<u128> {
    let mut fields = reach
        .forward_locks(board(field), PieceKind::T, false, false)
        .iter()
        .map(|lock| canonical(compact(field | packed(lock.mask)).0))
        .collect::<Vec<_>>();
    fields.sort_unstable();
    fields.dedup();
    fields
}

#[test]
#[ignore = "exhaustive balanced P7 search, use a supervised release build"]
fn empty_p7_balanced_fields() {
    let control = ExecutionControl::default().with_parallelism(9);
    try_for_each_chunk(
        &control,
        1,
        1,
        || Ok::<_, ()>(()),
        |_, _| {
            let fields = candidates(&control);
            let bag = compile("P7", true).unwrap();
            let total = Mutex::new((Vec::new(), Vec::new()));
            try_for_each_chunk(
                &control,
                fields.len(),
                64,
                || Ok::<_, ()>((Solver::new(), workspace())),
                |(solver, reach), range| {
                    let mut balanced = Vec::new();
                    let mut extensions = Vec::new();
                    for &field in &fields[range] {
                        if !solver.accepts(&bag, reach, field, &control).unwrap() {
                            continue;
                        }
                        balanced.push(field);
                        // The deferred T is always available. Check both physical
                        // orientations because kicks need not commute with reflection.
                        let direct = t_locks(reach, field);
                        let reflected = t_locks(reach, mirror(field));
                        extensions.extend(
                            direct
                                .into_iter()
                                .filter(|f| reflected.binary_search(f).is_ok()),
                        );
                    }
                    let mut all = total.lock().unwrap();
                    all.0.append(&mut balanced);
                    all.1.append(&mut extensions);
                    Ok(())
                },
            )
            .unwrap();
            let (mut balanced, mut extensions) = total.into_inner().unwrap();
            balanced.sort_unstable();
            assert_eq!(balanced.len(), 55_457);
            assert_eq!(checksum(&balanced), 0x59349f10c469b388c3bb4ec37837e994);
            extensions.sort_unstable();
            extensions.dedup();
            let counts =
                [8, 18, 28].map(|n| extensions.iter().filter(|f| f.count_ones() == n).count());
            assert_eq!(counts[0], 41);
            assert_eq!(counts[2], 1_885_271);
            assert_eq!(counts.iter().sum::<usize>(), extensions.len());
            eprintln!(
                "T extensions [8, 18, 28] {counts:?}, checksum {:032x}",
                checksum(&extensions)
            );
            Ok(())
        },
    )
    .unwrap();
}
