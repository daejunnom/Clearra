use super::*;

// Keep paths distinct even when they reach the same placed subset.
// Only complete physical paths can discharge any input classes.
fn enumerate(
    bag: &OneBag,
    active: u8,
    edges: &[u8; 128],
    placed: u8,
    order: &mut Vec<PieceKind>,
    missing: &mut Missing,
) {
    if placed == active {
        bag.apply(missing, order.iter().copied());
        return;
    }
    for piece in PieceKind::STANDARD_TETROMINOES {
        let bit = 1 << piece_index(piece);
        if edges[usize::from(placed)] & bit != 0 {
            order.push(piece);
            enumerate(bag, active, edges, placed | bit, order, missing);
            order.pop();
        }
    }
}

// Label the existing (shuffled) input classes without using the transfer
// tables. The final four draws use their ordinary Lehmer rank.
pub(super) fn input_class(q: &[PieceKind]) -> ([usize; 3], usize) {
    assert_eq!(q.len(), 7);
    let first = std::array::from_fn(|i| piece_index(q[i]));
    let mut rank = 0;
    for i in 3..7 {
        let smaller = q[i + 1..].iter().filter(|&&p| p < q[i]).count();
        rank = rank * (7 - i) + smaller;
    }
    (first, rank)
}

pub(super) fn reflected_class(q: &[PieceKind]) -> ([usize; 3], usize) {
    let mirror: [PieceKind; 7] = std::array::from_fn(|i| match q[i] {
        PieceKind::J => PieceKind::L,
        PieceKind::L => PieceKind::J,
        PieceKind::S => PieceKind::Z,
        PieceKind::Z => PieceKind::S,
        p => p,
    });
    input_class(&mirror)
}

fn classes(bag: &OneBag) -> Vec<([usize; 3], usize)> {
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
    let source = QueuePatternExpression::parse("P7", 5040).unwrap();
    bag.indices
        .iter()
        .map(|&index| input_class(&source.sequence_at(index)))
        .collect()
}

fn verify(
    classes: &[([usize; 3], usize)],
    coverage: &coverage::Coverage,
    complete: bool,
    missing: &Missing,
) {
    for (bit, &(opening, tail)) in classes.iter().enumerate() {
        let covered = missing[bit / 64] & (1 << (bit % 64)) == 0;
        assert_eq!(
            coverage.covers(opening, tail),
            covered,
            "{opening:?} {tail}"
        );
    }
    assert_eq!(complete, missing.iter().all(|&word| word == 0));
}

// Pending arcs deliberately include both possible and impossible moves.
// Decide them only if the suffix can add a previously uncovered class.
fn include_graph(
    coverage: &mut coverage::Coverage,
    active: u8,
    edges: &[u8; 128],
    masks: &mut [u64; 128],
    pending: u8,
) -> bool {
    coverage.include(
        active,
        0,
        &[0; 7],
        masks,
        |s, _| coverage::Choices {
            ready: edges[usize::from(s)] & !pending,
            pending: pending & active & !s,
            parent: s,
        },
        |&s, p| edges[usize::from(s)] & (1 << p) != 0,
    )
}

#[test]
fn empty_suffix_needs_no_second_lock_check() {
    let mut coverage = coverage::Coverage::default();
    assert!(!coverage.include(
        7,
        0,
        &[0; 7],
        &mut [0; 128],
        |s, _| coverage::Choices {
            ready: u8::from(s == 0),
            pending: if s == 1 { 2 } else { 0 },
            parent: (),
        },
        |_, _| panic!("the third lock is impossible"),
    ));
}

#[test]
fn subset_coverage_matches_explicit_orders_in_every_input_class() {
    let bag = tests::compile("P7", true).unwrap();
    let classes = classes(&bag);
    let reflected: Vec<_> = {
        use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
        let source = QueuePatternExpression::parse("P7", 5040).unwrap();
        bag.indices
            .iter()
            .map(|&i| reflected_class(&source.sequence_at(i)))
            .collect()
    };
    let mut masks = [0; 128];
    let mut seed = 0x1973_243f_e791_502bu64;
    for active in [1u8, 64, 3, 65, 31, 109, 63, 123, 127] {
        let first = active.isolate_lowest_one();
        let pair = first | (active ^ first).isolate_lowest_one();
        for case in 0..32 {
            let edges = std::array::from_fn(|index| {
                let placed = index as u8;
                if placed & !active != 0 {
                    return 0;
                }
                let left = active & !placed;
                match case {
                    0 => left,
                    1 => 0,
                    // Every order stops one lock short, even when all draws are ready.
                    2 if left.count_ones() == 1 => 0,
                    2 => left,
                    3 => left.isolate_lowest_one(),
                    // The first two paths coalesce, but their input masks can differ.
                    4 if placed & pair != pair => left & pair,
                    4 => left.isolate_lowest_one(),
                    // S and J cannot start, but the reflected Z and L can.
                    5 if placed == 0 => left & !((1 << 3) | (1 << 5)),
                    5 => left,
                    _ => {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                        left & (seed >> 56) as u8
                    }
                }
            });
            let mut missing = OneBag::missing();
            enumerate(&bag, active, &edges, 0, &mut Vec::new(), &mut missing);
            for pending in [0, 0x35, 127] {
                let mut coverage = coverage::Coverage::default();
                let complete = include_graph(&mut coverage, active, &edges, &mut masks, pending);
                verify(&classes, &coverage, complete, &missing);
                let both = classes
                    .iter()
                    .zip(&reflected)
                    .all(|(&(a, i), &(b, j))| coverage.covers(a, i) || coverage.covers(b, j));
                assert_eq!(coverage.complete_with_reflection(), both);
                if case == 5 && active == 127 {
                    assert!(!complete && both);
                }
            }
        }
    }
}

#[test]
fn different_tilings_accumulate_complete_witnesses_only() {
    let bag = tests::compile("P7", true).unwrap();
    let classes = classes(&bag);
    let mut masks = [0; 128];
    let mut coverage = coverage::Coverage::default();
    let mut missing = OneBag::missing();
    // Add a single order at a time, switching between stopping depths.
    // The final six one-lock proofs suffice for all opening pairs.
    for order in [
        "TILOSZJ", "TLIJOSZ", "OL", "ZJISOT", "JLSTO", "SZT", "ZIOTJL", "O", "I", "L", "S", "J",
        "T",
    ] {
        let mut edges = [0; 128];
        let mut active = 0u8;
        let mut pieces = Vec::new();
        for c in order.chars() {
            let piece = PieceKind::from_ascii(c).unwrap();
            let bit = 1 << piece_index(piece);
            edges[active as usize] = bit;
            active |= bit;
            pieces.push(piece);
        }
        bag.apply(&mut missing, pieces.into_iter());
        let complete = include_graph(&mut coverage, active, &edges, &mut masks, 0x35);
        verify(&classes, &coverage, complete, &missing);
    }
    assert!(missing.iter().all(|&word| word == 0));
}

#[test]
fn two_clear_fields_respect_the_requested_stopping_depth() {
    let mut bag = tests::compile("P7", true).unwrap();
    let mut solver = tiling::Solver::new();
    let control = ExecutionControl::default();
    let mut reach = ReachabilityWorkspace::new(8, RuleProfileId::SrsPlus).unwrap();
    // Independent forward enumeration, including fields that need
    // a two-lock witness for some queues and seven locks for others.
    for (field, within, last) in [
        (0, false, false),
        (0xf, false, false),
        (0x95, true, false),
        (0x71e8, true, false),
        (0xff, true, true),
    ] {
        for (strict, expected) in [(false, within), (true, last)] {
            bag.all_locks = strict;
            for side in [field, tiling::mirror(field)] {
                assert_eq!(
                    solver.accepts(&bag, &mut reach, side, &control).unwrap(),
                    expected,
                    "target {side:x}, strict={strict}"
                );
            }
        }
    }
}

#[test]
fn support_pairs_match_explicit_hold_orders() {
    let bag = tests::compile("P7", true).unwrap();
    let classes = classes(&bag);
    let mut seed = 0x07ca_41b1_132d_357au64;
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 57) as u8
    };
    for floor in 0..=127u8 {
        let mut coverage = coverage::Coverage::default();
        let mut missing = OneBag::missing();
        for case in 0..6 {
            let graph: [u8; 7] = std::array::from_fn(|i| {
                let targets = match case {
                    0 => 0,
                    1 => 1 << ((i + 1) % 7),
                    2 => next() & next(),
                    _ => next(),
                };
                targets & !(1 << i)
            });
            let edges = std::array::from_fn(|used| {
                let mut ready = floor;
                for (i, edges) in graph.iter().enumerate() {
                    if used & (1 << i) != 0 {
                        ready |= edges;
                    }
                }
                ready & !(used as u8)
            });
            let mut alone = OneBag::missing();
            enumerate(&bag, 127, &edges, 0, &mut Vec::new(), &mut alone);
            let mut single = coverage::Coverage::default();
            let mut visits = 0;
            let complete = single.support(floor, graph, &mut visits);
            verify(&classes, &single, complete, &alone);
            // Check unions independently: every row must come from one
            // complete cover, even if other covers solve some inputs.
            for (dst, src) in missing.iter_mut().zip(alone) {
                *dst &= src;
            }
            let complete = coverage.support(floor, graph, &mut visits);
            verify(&classes, &coverage, complete, &missing);
        }
    }
}
