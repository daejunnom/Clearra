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

#[test]
fn subset_coverage_matches_explicit_orders_in_every_input_class() {
    let bag = tests::compile("P7", true).unwrap();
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
                    _ => {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                        left & (seed >> 56) as u8
                    }
                }
            });
            let mut missing = OneBag::missing();
            enumerate(&bag, active, &edges, 0, &mut Vec::new(), &mut missing);
            let all = OneBag::missing();
            let expected: Missing = std::array::from_fn(|i| all[i] ^ missing[i]);
            let actual = tiling::coverage_for_test(&bag, active, &edges);
            assert_eq!(actual, expected, "active={active:07b}, case={case}");
        }
    }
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
