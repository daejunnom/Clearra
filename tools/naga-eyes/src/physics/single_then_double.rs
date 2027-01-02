//! A separate All-Mini+ example. The normal Naga Eyes verifier must
//! continue to reject this second bag: it clears two rows in one lock.
use super::*;
use crate::{audit_field, count, direct, field_coverage, permutations, Plan, ALL, E, H, RANKS};

const LAST: usize = 6; // L in the IOTSZJL registry
const SLOTS: [Cells; LAST] = [
    [(9, 3), (9, 4), (9, 5), (9, 6)],
    [(7, 2), (7, 3), (8, 2), (8, 3)],
    [(2, 2), (3, 1), (3, 2), (3, 3)],
    [(5, 3), (5, 4), (6, 2), (6, 3)],
    [(1, 2), (1, 3), (2, 3), (2, 4)],
    [(0, 3), (0, 4), (0, 5), (1, 5)],
];

#[test]
fn single_then_mini_double_is_universal_but_not_a_naga_edge() {
    let mut start = [0; crate::HEIGHT];
    start[..3].copy_from_slice(&[1003, 1011, 513]);
    let first = Plan { lines: 1, ..Plan::default() };
    let (coverage, variants) = field_coverage(&first, start).unwrap();
    assert_eq!(count(&coverage[E][H]), RANKS);
    audit_field(&variants, start, &coverage).unwrap();

    // No rows move before L. Verify all 192 edges of the six-piece
    // subset graph, including the exact Sonic inputs from spawn.
    let mut states = [start; 1 << LAST];
    for used in 0..states.len() {
        let board = states[used];
        assert_eq!(spawn_mask(&board), ALL);
        for (p, &cells) in SLOTS.iter().enumerate() {
            if used & (1 << p) != 0 { continue; }
            let lock = witness(&board, p, cells).unwrap();
            let checked = replay(&board, p, &lock.inputs).unwrap();
            assert_eq!(checked.cells, cells);
            assert!(checked.cleared.is_none());
            let next = &mut states[used | (1 << p)];
            if *next == start {
                *next = checked.after;
            } else {
                assert_eq!(*next, checked.after);
            }
        }
    }

    // Move L to the end, keeping the relative draw order of all other
    // pieces. The final exchange holds the next bag's first draw.
    for q in permutations() {
        let draws = q.map(kind);
        let mut supply = direct::initial(&draws, H);
        for p in q.iter().copied().filter(|&p| p != LAST).chain([LAST]) {
            let (action, step) = direct::turns(&draws, supply, ALL).unwrap()
                .into_iter().flatten().find(|(_, s)| s.used_piece == kind(p)).unwrap();
            assert_eq!(action == 'B', p == LAST);
            supply = step.next_state;
        }
        assert!(!supply.hold_empty);
    }

    // Use the actual SRS+ movement and spin classifier before the
    // singles-only line-removal check. A=CCW, S=sonic, 2=180, H=lock.
    let mut board = states[(1 << LAST) - 1];
    assert_eq!(&board[..7], &[1003, 1019, 975, 1007, 549, 515, 512]);
    let piece = spawned(&board, LAST).unwrap();
    let mut pose = piece.spawn;
    for cmd in b"AS2H" {
        pose = piece.advance(&board, pose, *cmd).unwrap();
    }
    assert!(pose.turn.is_some());
    assert!(piece.spin_at(&board, pose) == Spin::Mini);
    assert_eq!(replay(&board, LAST, "AS2H").unwrap_err(), "multiple lines cleared");
    for (x, y) in piece.cells(pose) {
        board[y as usize] |= 1 << x;
    }
    let rows: Vec<_> = board.iter().enumerate().filter(|(_, r)| **r == FULL)
        .map(|(y, _)| y).collect();
    assert_eq!(rows, [2, 3]);
    board.copy_within(4.., 2);
    board[crate::HEIGHT - 2..].fill(0);
    assert_eq!(&board[..5], &[1003, 1019, 565, 515, 512]);
    assert!(board[5..].iter().all(|&r| r == 0));
}
