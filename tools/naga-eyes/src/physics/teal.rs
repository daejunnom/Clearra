//! Hard Drop's TeaL loop, bag 4, "3 spins, T last".
//! https://harddrop.com/wiki/TeaL
//! This is an isolated SRS+ Sonic test. No gravity wait is available.
//! The last spin removes TWO lines and is not a legal Naga Eyes edge.
use super::*;
use crate::{bag::project, compile, count, reference, verify, Graph, Plan, ALL, H, RANKS};

const I: usize = 0;
const T: usize = 2;
const J: usize = 5;
const BEFORE_T: usize = ALL ^ (1 << T);

fn diagram() -> Plan {
    let mut start = [0; crate::HEIGHT];
    start[..7].copy_from_slice(&[967, 999, 963, 967, 519, 1, 1]);
    let slots = [
        [(2, 2), (3, 2), (4, 2), (5, 2)],
        [(8, 5), (8, 6), (9, 5), (9, 6)],
        [(3, 3), (4, 1), (4, 3), (5, 3)],
        [(2, 5), (2, 6), (3, 4), (3, 5)],
        [(6, 5), (7, 4), (7, 5), (8, 4)],
        [(3, 0), (3, 1), (4, 0), (5, 0)],
        [(0, 7), (1, 5), (1, 6), (1, 7)],
    ].map(Some);
    Plan { start, slots, progress: 0, lines: 3 }
}

// Check the real T inputs before the normal one-line policy rejects
// the final lock. The ordinary scanner and replay are left unchanged.
fn finish(board: &Board, target: Cells) -> Lock {
    let piece = spawned(board, T).unwrap();
    let mut search = Frontier::new(piece.spawn);
    let mut head = 0;
    while head < search.nodes.len() {
        let pose = search.nodes[head].pose;
        if pose.turn.is_some() && piece.cells(pose) == target && piece.spin_at(board, pose) == Spin::Full {
            let inputs = search.path(head);
            let checked = inputs.bytes().try_fold(piece.spawn, |q, c| piece.advance(board, q, c)).unwrap();
            assert!(checked.turn.is_some());
            assert_eq!(piece.cells(checked), target);
            assert!(piece.spin_at(board, checked) == Spin::Full);
            assert_eq!(replay(board, T, &inputs).unwrap_err(), "multiple lines cleared");
            let mut after = *board;
            for (x, y) in target { after[y as usize] |= 1 << x; }
            assert_eq!(&after[..2], &[FULL, FULL]);
            after.copy_within(2.., 0);
            after[crate::HEIGHT - 2..].fill(0);
            assert_eq!(&after[..4], &[911, 975, 775, 3]);
            assert!(after[4..].iter().all(|&r| r == 0));
            return Lock { cells: target, inputs, spin: true, after,
                rotation: checked.r, kick: checked.turn.map(|t| t.0), ..Lock::default() };
        }
        search.expand(piece, head, |q, c| piece.advance(board, q, c));
        search.enqueue(piece.advance(board, pose, b'S').unwrap(), head, b'S');
        head += 1;
    }
    panic!("no Sonic T-spin double at the diagram's final target");
}

fn checked_hh(graph: &Graph) -> crate::Mask {
    let masks = verify(graph);
    assert_eq!(masks, reference(graph));
    masks[H][H]
}

#[test]
fn teal_fourth_bag_two_spin_orders_end_in_a_double() {
    let plan = diagram();
    let mut graph = compile(&plan).unwrap();
    assert!(!graph[ALL].accepting);
    // Compare orders only within this exact diagram and the published
    // T-last strategy. Do not infer dependencies for other diagrams.
    for (used, node) in graph.iter_mut().enumerate() {
        node.edges[T] = None;
        if !node.present || used & (1 << T) != 0 { continue; }
        for (p, edge) in node.edges.iter().enumerate() {
            if let Some(lock) = edge {
                let tested = replay(&node.board, p, &lock.inputs).unwrap();
                assert_eq!(tested.cells, lock.cells);
                assert_eq!(tested.after, lock.after);
                assert_eq!(tested.cleared.is_some(), p == I || p == J);
                assert!(tested.cleared.is_none() || tested.spin);
            }
        }
    }
    let before = &mut graph[BEFORE_T];
    assert!(before.present);
    assert_eq!(before.deleted, 0b0101);
    let target = project(plan.slots[T].unwrap(), before.deleted).unwrap();
    let double = finish(&before.board, target);
    let after = double.after;
    before.edges[T] = Some(double);
    graph[ALL].board = after;
    graph[ALL].deleted = 0b1111;
    graph[ALL].present = true;
    graph[ALL].accepting = true;
    let combined = checked_hh(&graph);
    let [ijt, jit] = [(I, J), (J, I)].map(|(first, second)| {
        let mut restricted = graph.clone();
        for (used, node) in restricted.iter_mut().enumerate() {
            if used & (1 << first) == 0 { node.edges[second] = None; }
        }
        checked_hh(&restricted)
    });
    assert_eq!(combined, std::array::from_fn(|i| ijt[i] | jit[i]));
    assert_eq!([count(&ijt), count(&jit), count(&combined)], [3360, 3360, RANKS]);
}

#[test]
fn three_single_variant_allows_j_after_t_on_some_queues() {
    // Independent variation on a supplied 32-cell field. This test makes
    // no claim that a chain from the empty field reaches this source.
    let mut plan = diagram();
    plan.progress = 8;
    plan.start[1] = 486;
    plan.slots[1] = Some([(0, 7), (0, 8), (1, 7), (1, 8)]);
    plan.slots[3] = Some([(5, 4), (6, 4), (6, 5), (7, 5)]);
    plan.slots[4] = Some([(7, 6), (8, 5), (8, 6), (9, 5)]);
    plan.slots[6] = Some([(1, 5), (1, 6), (2, 6), (3, 6)]);
    let graph = compile(&plan).unwrap();
    assert_eq!(&graph[ALL].board[..6], &[510, 615, 963, 399, 3, 3]);
    let coverage = verify(&graph);
    assert_eq!(count(&coverage[H][H]), RANKS);
    crate::audit(&plan, &graph, &coverage).unwrap();

    // Distinguish a strategy that suffices from a mandatory ordering.
    // Restrict only the three clears, not the four non-clearing pieces.
    let masks = [[I,J,T], [J,I,T], [I,T,J]].map(|order| {
        let mut g = graph.clone();
        for n in &mut g {
            for (p, e) in n.edges.iter_mut().enumerate() {
                if e.as_ref().is_some_and(|l| l.cleared.is_some())
                    && order[n.deleted.count_ones() as usize] != p {
                    *e = None;
                }
            }
        }
        checked_hh(&g)
    });
    assert_eq!(masks.each_ref().map(count), [3360, 3360, 2016]);
    assert_eq!(coverage[H][H], std::array::from_fn(|w| masks[0][w] | masks[1][w]));
}
