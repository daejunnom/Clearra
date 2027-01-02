//! Differential check for ctk3_w0kCQPX__5kH9D_4mQRazUeyeIbc.
//! Build the lock language directly, without any generation cuts, subset
//! graph, targeted witness query, supply automaton or row projection helper.
use clearra_naga_eyes::*;
use std::collections::HashSet;

fn staggered() -> Plan {
    let mut cells = [const { Vec::new() }; KINDS];
    for (y, row) in include_str!("../fixtures/staggered.txt").lines().rev().enumerate() {
        for (x, ch) in row.bytes().enumerate().filter(|&(_, c)| c != b'.') {
            let p = PIECES.iter().position(|&c| c == ch).unwrap();
            cells[p].push((x as i8, y as i8));
        }
    }
    let slots = cells.map(|mut slot| {
        slot.sort_unstable();
        Some(slot.try_into().unwrap())
    });
    Plan { slots, lines: 2, ..Plan::default() }
}

fn lock_orders(
    plan: &Plan, board: Board, labels: [i8; HEIGHT], order: &mut Vec<usize>,
    valid: &mut HashSet<Queue>,
) {
    // Every possible current draw, including an arbitrary next-bag draw
    // for the last exchange, can spawn throughout this low-field example.
    assert!((0..KINDS).all(|p| can_spawn(&board, p)));
    if order.len() == KINDS {
        assert_eq!(labels[0], 2);
        assert_eq!(&board[..2], &[921, 257]);
        valid.insert(order.as_slice().try_into().unwrap());
        return;
    }
    for p in 0..KINDS {
        if order.contains(&p) { continue; }
        for lock in physics::locks(&board, p) {
            let logical = lock.cells.map(|(x, y)| (x, labels[y as usize]));
            if Some(logical) != plan.slots[p] { continue; }
            let mut next = labels;
            if let Some(row) = lock.cleared {
                assert!(lock.spin);
                next[row..].rotate_left(1);
                next[HEIGHT - 1] = labels[HEIGHT - 1] + 1;
            }
            order.push(p);
            lock_orders(plan, lock.after, next, order, valid);
            order.pop();
        }
    }
}

// Exhaust ordinary plays, first stores and exchanges. The last reserved
// piece can swap with the first draw of the next bag, leaving the H exit.
fn exits(valid: &HashSet<Queue>, draws: &[usize], held: Option<usize>, mut order: Queue) -> u8 {
    let depth = KINDS - draws.len() - usize::from(held.is_some());
    let Some((&current, rest)) = draws.split_first() else {
        if let Some(p) = held { order[depth] = p; }
        return u8::from(valid.contains(&order)) << usize::from(held.is_some());
    };
    order[depth] = current;
    let mut result = exits(valid, rest, held, order);
    if let Some(p) = held {
        order[depth] = p;
        result |= exits(valid, rest, Some(current), order);
    } else if let Some((&next, tail)) = rest.split_first() {
        order[depth] = next;
        result |= exits(valid, tail, Some(current), order);
    }
    result
}

#[test]
fn staggered_j_cannot_be_universal_even_without_pruning() {
    let plan = staggered();
    let mut valid = HashSet::new();
    let labels = std::array::from_fn(|i| i as i8);
    lock_orders(&plan, plan.start, labels, &mut Vec::new(), &mut valid);
    assert_eq!(valid.len(), 120);
    assert!(valid.iter().all(|q| q[5..] == [6, 5])); // L clears first, then J

    let masks = verify(&compile(&plan).unwrap());
    for (rank, q) in permutations().iter().enumerate() {
        let empty = exits(&valid, q, None, [0; KINDS]);
        let held = exits(&valid, &q[1..], Some(q[0]), [0; KINDS]);
        let pieces = q.map(|p| PIECES[p]);
        // One reserve can postpone only one of the last two locks.
        let can_hold = matches!(pieces[6], b'L' | b'J');
        assert_eq!(held, u8::from(can_hold) << H);
        assert_eq!(empty, held | u8::from(pieces.ends_with(b"LJ")));
        for (entry, actual) in [empty, held].into_iter().enumerate() {
            for exit in [E, H] {
                assert_eq!(contains(&masks[entry][exit], rank), actual & (1 << exit) != 0,
                           "{pieces:?} {entry} -> {exit}");
            }
        }
    }
    for entry in [E, H] {
        let hits = accepted(&masks[entry], Modes::Both);
        assert_eq!(count(&hits), 2 * 720);
        let missed = permutations()[first_missing(&hits).unwrap()];
        assert_eq!(&missed.map(|p| PIECES[p]), b"IOTSJLZ");
    }
    let mut g = Generator::new(plan.start, plan.slots, 0, Modes::Empty, Some(2)).unwrap();
    assert!(matches!(g.advance(4), Advance::Exhausted));
}
