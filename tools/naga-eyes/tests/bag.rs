use clearra_naga_eyes::*;

const I: usize = 0;
const O: usize = 1;
const T: usize = 2;
const S: usize = 3;
const L: usize = 6;

fn counts(c: &Coverage) -> [[usize; 2]; 2] {
    c.map(|row| row.map(|m| m.iter().map(|x| x.count_ones() as usize).sum()))
}

// A hand-built local position. Only O needs L first. T deletes logical row 0.
fn example() -> Plan {
    let mut plan = Plan {
        lines: 1,
        slots: [
            Some([(0, 4), (0, 3), (0, 2), (0, 1)]),
            Some([(2, 9), (3, 9), (2, 10), (3, 10)]),
            Some([(4, 0), (4, 1), (3, 1), (5, 1)]),
            Some([(6, 3), (6, 2), (7, 2), (7, 1)]),
            Some([(9, 3), (9, 2), (8, 2), (8, 1)]),
            Some([(1, 5), (2, 5), (2, 6), (2, 7)]),
            Some([(2, 8), (3, 8), (3, 7), (3, 6)]),
        ],
        ..Plan::default()
    };
    plan.start[..6].copy_from_slice(&[1007, 64, 8, 0, 6, 8]);
    plan
}

#[test]
fn one_plan_all_draws() {
    let plan = example();
    let g = compile(&plan).unwrap();
    let c = verify(&g);
    assert_eq!(c, reference(&g));
    assert_eq!(counts(&c), [[2520, RANKS], [0, RANKS]]);
    assert_eq!(permutations()[0], [0, 1, 2, 3, 4, 5, 6]);
    assert_eq!(permutations().len(), RANKS);
    for (rank, q) in permutations().iter().enumerate() {
        let pos = |p| q.iter().position(|&x| x == p).unwrap();
        assert_eq!(contains(&c[E][E], rank), pos(L) < pos(O));
    }
    assert!(g[ALL].accepting && g[ALL].deleted == 1);
    assert_eq!(g[0].edges[I].as_ref().unwrap().cells[0].1, 1);
    assert_eq!(g[1 << T].edges[I].as_ref().unwrap().cells[0].1, 0);
    assert_eq!(audit(&plan, &g, &c).unwrap(), 12600);
}

#[test]
fn replay_rejects_tampering() {
    let plan = example();
    let mut g = compile(&plan).unwrap();
    let c = verify(&g);
    let mut bad = c;
    for rank in [0, RANKS - 1] {
        bad[E][E][rank / 64] ^= 1 << (rank % 64);
    }
    assert_eq!(counts(&c), counts(&bad));
    assert!(audit(&plan, &g, &bad).is_err());
    let q = &permutations()[0];
    let mut route = direct(&g, q, E).unwrap()[H].take().unwrap();
    assert_eq!(route.last().unwrap().action, 'B');
    route.last_mut().unwrap().action = 'P';
    assert!(check_route(&plan, &g, q, E, H, &route).is_err());
    route.last_mut().unwrap().action = 'B';
    g[0].edges[route[0].piece].as_mut().unwrap().inputs = "H".into();
    assert!(check_route(&plan, &g, q, E, H, &route).is_err());
}

#[test]
fn terminal_partial_plan() {
    let mut plan = example();
    plan.progress = 39;
    plan.slots[O] = None;
    let g = compile(&plan).unwrap();
    let c = verify(&g);
    assert_eq!(c, reference(&g));
    // T,O,... stops immediately with empty hold, even though O cannot be placed.
    assert_eq!(counts(&c), [[2520, RANKS - 120], [0, RANKS]]);
    assert!((0..RANKS).all(|r| contains(&c[E][E], r) || contains(&c[E][H], r)));
    assert_eq!(audit(&plan, &g, &c).unwrap(), 12480);
    let q = [T, I, O, 3, 4, 5, L];
    let mut route = direct(&g, &q, E).unwrap()[E].take().unwrap();
    assert_eq!(route, [Step { piece: T, action: 'P' }]);
    route.push(Step { piece: I, action: 'P' });
    assert!(check_route(&plan, &g, &q, E, E, &route).is_err());

    // The T-first witness still exists but two unassigned draws can now block.
    plan.slots[I] = None;
    let g = compile(&plan).unwrap();
    let c = verify(&g);
    assert_eq!(c, reference(&g));
    assert!(!contains(&c[E][E], 0) && !contains(&c[E][H], 0));
    assert!(audit(&plan, &g, &c).unwrap() > 0);
}

#[test]
fn two_singles_across_logical_gap() {
    let mut plan = Plan { progress: 38, lines: 2, ..Plan::default() };
    plan.start[..6].copy_from_slice(&[767, 1007, 64, 328, 0, 64]);
    plan.slots[T] = Some([(3, 2), (4, 1), (4, 2), (5, 2)]);
    // S is disconnected on paper. T removes row 1 before S locks.
    plan.slots[S] = Some([(7, 2), (7, 3), (8, 0), (8, 2)]);
    let g = compile(&plan).unwrap();
    assert!(g[0].edges[S].is_none() && g[1 << T].deleted == 2);
    let last = &g[(1 << T) | (1 << S)];
    assert!(last.accepting && last.deleted == 3);
    assert_eq!(&last.board[..4], &[504, 456, 0, 64]);
    let c = verify(&g);
    assert_eq!(c, reference(&g));
    assert_eq!(counts(&c), [[120, 360], [0, 480]]);
    assert_eq!(audit(&plan, &g, &c).unwrap(), 960);
}

#[test]
fn exact_target_and_invalid_plans() {
    let mut p = example();
    for lines in [2, 3] {
        p.lines = lines;
        assert_eq!(counts(&verify(&compile(&p).unwrap())), [[0; 2]; 2]);
    }
    p.progress = 38;
    assert!(compile(&p).is_err());
    p = example();
    p.slots[O] = None;
    assert!(compile(&p).is_err());
    p.slots[O] = p.slots[I];
    assert!(compile(&p).is_err());
    p = example();
    for c in [(0, 0), (0, 27), (-1, 0), (10, 0), (1, -1)] {
        p.slots[O].as_mut().unwrap()[0] = c;
        assert!(compile(&p).is_err());
    }
    p.slots[O].as_mut().unwrap()[0] = (0, 26);
    let g = compile(&p).unwrap();
    assert_eq!(counts(&verify(&g)), [[0; 2]; 2]);
    assert!(direct(&g, &[0; 7], E).is_err());
}

fn open_graph() -> Graph {
    std::array::from_fn(|used| Node {
        present: true,
        spawns: ALL,
        accepting: used == ALL,
        edges: std::array::from_fn(|p| (used & (1 << p) == 0).then(Lock::default)),
        ..Node::default()
    })
}

#[test]
fn spawn_before_hold_or_boundary() {
    let mut g = open_graph();
    for (used, node) in g.iter_mut().enumerate() {
        if used.count_ones() == 6 {
            node.spawns &= !(1 << I);
        }
    }
    let c = verify(&g);
    assert_eq!(c, reference(&g));
    assert_eq!(counts(&c), [[4320, 0], [0, 0]]);
    let mut g = open_graph();
    g[0].spawns = ALL ^ (1 << I);
    let c = verify(&g);
    assert_eq!(c, reference(&g));
    assert!(!contains(&c[E][H], 0) && contains(&c[H][H], 0));
    g[0].spawns = ALL ^ (1 << O);
    let c = verify(&g);
    assert_eq!(c, reference(&g));
    assert!(contains(&c[E][E], 0) && !contains(&c[H][H], 0));
}

#[test]
fn differential_synthetic_graphs() {
    // Hold decisions, blocked spawns and early stops independent of geometry.
    let mut seed = 0x4e414741u32;
    let mut chance = |n| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % n == 0
    };
    for trial in 0..24 {
        let mut g = open_graph();
        for (s, node) in g.iter_mut().enumerate().take(ALL) {
            if trial % 2 == 1 && s.count_ones() >= 2 && chance(8) {
                node.accepting = true;
            }
            for p in 0..KINDS {
                if chance(5) {
                    node.edges[p] = None;
                }
                if chance(23) {
                    node.spawns &= !(1 << p);
                }
            }
        }
        assert_eq!(verify(&g), reference(&g), "trial {trial}");
    }
}

#[test]
fn child_requirements_keep_exit_identity() {
    use Modes::*;
    let mut c = verify(&open_graph());
    assert_eq!(minimal_exits(&c, Empty), [Empty, Held]);
    assert_eq!(minimal_exits(&c, Both), [Held]);
    c[E][E][0] &= !1;
    c[E][H][0] &= !2;
    assert_eq!(minimal_exits(&c, Both), [Both]);
    c[H][H][0] &= !1;
    assert!(minimal_exits(&c, Both).is_empty());
    assert!(universal(&c, Empty, Both));
    assert!(!universal(&c, Both, Both));
}

#[test]
fn different_plans_never_form_one_proof() {
    // With no hold output, each graph accepts the complement of the other.
    // Both finish at the same board. Taking a union across them is forbidden.
    let mut a = open_graph();
    let mut b = open_graph();
    for p in 0..KINDS {
        if p < 3 {
            a[0].edges[p] = None;
        } else {
            b[0].edges[p] = None;
        }
    }
    let (a, b) = (verify(&a), verify(&b));
    assert!(!universal(&a, Modes::Empty, Modes::Empty));
    assert!(!universal(&b, Modes::Empty, Modes::Empty));
    for rank in 0..RANKS {
        assert_ne!(contains(&a[E][E], rank), contains(&b[E][E], rank));
    }
}

#[test]
fn product_transfer_is_an_upper_bound() {
    // With all spawns legal and no early stop, both entry modes can choose
    // either of the first two draws, and the rest follow the same recurrence.
    let mut seed = 0x81c3u32;
    let mut saw = [false; 2];
    for trial in 0..128 {
        let mut g = open_graph();
        let mut moves = [0u8; 128];
        for (s, node) in g.iter_mut().enumerate() {
            for (p, edge) in node.edges.iter_mut().enumerate() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if seed >> 24 < trial {
                    *edge = None;
                }
                if edge.is_some() {
                    moves[s] |= 1 << p;
                }
            }
        }
        let second = std::array::from_fn(|p| moves[1 << p]);
        let possible = naga_standard_rules::possible_orders(moves[0], &second, |used, p| {
            moves[used] & (1 << p) != 0
        });
        let exact = verify(&g);
        for entries in [Modes::Empty, Modes::Held] {
            assert_eq!(possible, universal(&exact, entries, Modes::Both), "trial {trial}");
        }
        saw[usize::from(possible)] = true;
        for (s, node) in g.iter_mut().enumerate() {
            if (s + trial as usize) % 11 == 1 {
                node.spawns &= !(1 << (s % KINDS));
            }
        }
        let blocked = verify(&g);
        assert!(possible || !universal(&blocked, Modes::Empty, Modes::Both));
        assert!(possible || !universal(&blocked, Modes::Held, Modes::Both));
    }
    assert_eq!(saw, [true, true]);
}
