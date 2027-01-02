use clearra_naga_eyes::{chain::*, *};
use clearra_core_domain::execution_cancellation::CancellationToken;
use std::collections::HashSet;

fn plan(diagram: &str, progress: usize, lines: usize) -> Plan {
    let mut p = Plan { progress, lines, ..Plan::default() };
    for (y, row) in diagram.lines().rev().enumerate() {
        for (x, ch) in row.bytes().enumerate() {
            if ch == b'#' {
                p.start[y] |= 1 << x;
            } else if ch != b'.' {
                let i = PIECES.iter().position(|&c| ch == c).unwrap();
                let slot = p.slots[i].get_or_insert([(-1, -1); 4]);
                *slot.iter_mut().find(|c| c.0 < 0).unwrap() = (x as i8, y as i8);
                slot.sort_unstable();
            }
        }
    }
    p
}

const FIRST: &str = include_str!("../fixtures/first.txt");
const LAST: &str = include_str!("../fixtures/last.txt");
const ONE: &str = include_str!("../fixtures/one.txt");
const START: &str = include_str!("../fixtures/start.txt");

#[test]
fn default_uses_the_whole_available_compute_budget() {
    assert_eq!(default_workers(), std::thread::available_parallelism().map_or(1, usize::from));
}

#[test]
fn checkpoint_prefix_excludes_unconfirmed_work() {
    let mut search = suffix();
    assert_eq!(search.current_prefix().count(), 0);
    for _ in 0..50 {
        assert_eq!(search.advance(1, Some(1)).unwrap(), Outcome::Pending);
        if search.current_prefix().count() > 0 {
            let recovered = Search::restore(&search.snapshot().unwrap()).unwrap();
            assert_eq!(recovered.current_goal(), Some((39, 1)));
            assert_eq!(recovered.current_prefix().collect::<Vec<_>>(),
                       vec![(&plan(FIRST, 38, 1), Modes::Both, Modes::Held)]);
            return;
        }
    }
    panic!("no first bag");
}

// Fixed regression prefix from the unpinned empty-board search. It is a
// sequence of ordinary bags only. Do not count this as a full certificate.
#[test]
fn empty_bootstrap_covers_every_draw_at_each_real_boundary() {
    let mut board = [0; HEIGHT];
    let mut progress = 0;
    let mut entry = Modes::Empty;
    for diagram in include_str!("../fixtures/bootstrap.txt").trim().split("\n---\n") {
        let lines = diagram.lines().filter(|row| !row.contains('.')).count();
        let p = plan(diagram, progress, lines);
        assert_eq!(p.start, board);
        assert!((1..=3).contains(&lines) && !p.terminal());
        let graph = compile(&p).unwrap();
        let coverage = verify(&graph);
        assert!(universal(&coverage, entry, Modes::Held));
        assert!(audit(&p, &graph, &coverage).unwrap() >= RANKS);
        assert_eq!(graph[ALL].deleted.count_ones() as usize, lines);
        assert!(graph[ALL].accepting);
        board = graph[ALL].board;
        progress += lines;
        entry = Modes::Held;
    }
    assert_eq!(progress, 8);
    assert_eq!(board.iter().map(|r| r.count_ones()).sum::<u32>(), 144);
}

fn suffix() -> Search {
    Search::new(38, Modes::Both, vec![plan(FIRST, 38, 0)]).unwrap()
}

#[test]
fn full_pair_product_matches_composition() {
    let mut s = suffix();
    let Outcome::Solved(hit) = s.advance(1, Some(1000)).unwrap() else { panic!() };
    assert_eq!(hit.entries, [Modes::Both, Modes::Held]);
    assert_eq!(hit.plans, [plan(FIRST, 38, 1), plan(LAST, 39, 1)]);
    let masks = hit.plans.iter().map(|p| reference(&compile(p).unwrap())).collect::<Vec<_>>();
    for entry in [E, H] {
        // Explicit joint check for this fixture's universally usable H exit.
        // One selected exit must handle every second draw.
        for a in 0..RANKS {
            assert!(contains(&masks[0][entry][H], a));
            for b in 0..RANKS {
                assert!(contains(&masks[1][H][H], b));
            }
        }
    }
    let cert = proof::certify(&hit.plans, &hit.entries).unwrap();
    for workers in [2, 4, 1] {
        let Outcome::Solved(other) = suffix().advance(workers, Some(5000)).unwrap() else { panic!() };
        assert_eq!(hit, other);
        assert_eq!(cert, proof::certify(&other.plans, &other.entries).unwrap());
    }
}

#[test]
fn every_serial_yield_and_cancel_resumes() {
    let mut s = suffix();
    let expected = s.advance(1, None).unwrap();
    let n = s.metrics().steps;
    let cancel = CancellationToken::new();
    cancel.handle().cancel();
    let mut s = suffix();
    assert_eq!(s.run(4, Some(1000), cancel, None).unwrap(), Outcome::Pending);
    assert_eq!(s.metrics().steps, 0);
    for cut in 0..n {
        let mut s = suffix();
        assert_eq!(s.advance(1, Some(cut)).unwrap(), Outcome::Pending);
        let bytes = s.snapshot().unwrap();
        let mut restored = Search::restore(&bytes).unwrap();
        assert_eq!(restored.metrics().steps, cut);
        assert_eq!(restored.advance(3, Some(10000)).unwrap(), expected, "cut {cut}");
    }
    let mut data = suffix().snapshot().unwrap();
    data[1] ^= 1;
    assert!(Search::restore(&data).is_err());
    assert!(Search::restore(&data[..8]).is_err());
}

#[test]
fn changed_worker_counts_resume_real_split_frontier() {
    let make = || Search::new(0, Modes::Both, vec![plan(START, 0, 2)]).unwrap();
    let mut s = make();
    for (width, ticks) in [(4, 65), (1, 115), (3, 176), (2, 191)] {
        let before = s.metrics().steps;
        assert_eq!(s.advance(width, Some(ticks)).unwrap(), Outcome::Pending);
        if width == 4 { assert!(s.metrics().splits > 0); }
        assert_eq!(s.metrics().steps - before, ticks);
        let bytes = s.snapshot().unwrap();
        s = Search::restore(&bytes).unwrap();
        assert_eq!(s.snapshot().unwrap(), bytes);
    }
}

#[test]
fn exact_order_and_exhaustion_despite_speculation() {
    for progress in [0, 39] {
        let p = plan(&ONE.replace(['I', 'S'], "."), progress, 1);
        let mut expected = Vec::new();
        let mut serial = Generator::new(p.start, p.slots, progress, Modes::Both, Some(1)).unwrap();
        loop {
            match serial.advance(10000) {
                Advance::Found(c) => expected.push((c.plan.slots, c.coverage, c.stops)),
                Advance::Exhausted => break,
                Advance::Pending => panic!("bounded fixture"),
            }
        }
        assert_eq!(expected.len(), 4);
        for width in [4, 1, 3] {
            let mut actual = Vec::new();
            let (result, metrics) = enumerate(p.clone(), Modes::Both, width, Some(10000), &mut |c| {
                actual.push((c.plan.slots, c.coverage, c.stops.clone()));
                Ok(false)
            }).unwrap();
            assert_eq!(result, Outcome::Exhausted);
            assert_eq!(expected, actual);
            assert_eq!(actual.iter().map(|v| v.0).collect::<HashSet<_>>().len(), actual.len());
            assert!(metrics.peak_active <= width);
        }
    }
}

#[test]
fn exhausted_scope_survives_restarts_and_rejects_disconnected_boards() {
    let make = || {
        let head = plan(&ONE.replace(['I', 'S'], "."), 38, 1);
        let wrong = plan(LAST, 39, 1);
        Search::new(38, Modes::Both, vec![head, wrong]).unwrap()
    };
    assert_eq!(make().advance(1, Some(10000)).unwrap(), Outcome::Exhausted);
    let mut s = make();
    for w in [4, 1, 2] {
        assert_eq!(s.advance(w, Some(19)).unwrap(), Outcome::Pending);
        s = Search::restore(&s.snapshot().unwrap()).unwrap();
    }
    assert_eq!(s.advance(3, Some(10000)).unwrap(), Outcome::Exhausted);
}
