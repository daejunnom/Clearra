use clearra_naga_eyes::physics::*;

const I: usize = 0;
const O: usize = 1;
const T: usize = 2;
const S: usize = 3;
const J: usize = 5;
const EMPTY: Board = [0; 24];

fn board(rows: &[u16]) -> Board {
    let mut b = EMPTY;
    b[..rows.len()].copy_from_slice(rows);
    b
}

#[test]
fn spin_singles() {
    // Neyra regression positions. The boards are bottom row first.
    let t = board(&[1007, 71, 15]);
    let t_goal = [(3, 1), (4, 0), (4, 1), (5, 1)];
    let a = replay(&t, T, "CSCH").unwrap();
    assert!(a.spin && !a.mini);
    assert_eq!((a.kick, a.cleared), (Some(0), Some(0)));
    assert_eq!(a.cells, t_goal);
    assert_eq!(a.after, board(&[127, 15]));
    assert!(replay(&t, T, "CSCSSH").unwrap().spin);

    let raised = replay(&board(&[16, 1007, 71, 15]), T, "CSCH").unwrap();
    assert_eq!(raised.cleared, Some(1));
    assert_eq!(raised.after, board(&[16, 127, 15]));

    // A later kick into a pocket earns a non-T mini by immobility.
    let s = board(&[991, 0, 40, 0, 8]);
    let s_goal = [(4, 1), (4, 2), (5, 0), (5, 1)];
    let b = replay(&s, S, "RSLCH").unwrap();
    assert!(b.spin && b.mini);
    assert_eq!((b.kick, b.cleared), (Some(3), Some(0)));
    assert_eq!(b.cells, s_goal);
    assert_eq!(b.after, board(&[48, 56, 0, 8]));

    for (start, piece, lock) in [(t, T, a), (s, S, b)] {
        let path = witness(&start, piece, lock.cells).unwrap();
        let played = replay(&start, piece, &path.inputs).unwrap();
        for result in [path, played] {
            assert!(result.spin);
            assert_eq!(result.cells, lock.cells);
            assert_eq!(result.after, lock.after);
            assert_eq!(result.cleared, lock.cleared);
        }
    }
}

#[test]
fn spin_depends_on_the_last_effective_move() {
    // A right-facing T can drop in or rotate in after a slide. Three corners
    // count even with an unobstructed upward move.
    let goal = [(4, 0), (4, 1), (4, 2), (5, 1)];
    let quiet = board(&[1006, 0, 8]);
    let drop = replay(&quiet, T, "CH").unwrap();
    let turn = replay(&quiet, T, "RSLCH").unwrap();
    assert_eq!(drop.cells, goal);
    assert!(!drop.spin && !drop.mini && drop.kick.is_none());
    assert_eq!(turn.cells, goal);
    assert!(turn.spin && turn.mini && turn.cleared.is_none());
    assert_eq!(turn.kick, Some(0));

    // Only one front corner is occupied. The fifth quarter-turn kick
    // promotes this to a full spin, preserved by the stationary Sonic drop.
    let fifth = replay(&board(&[4, 0, 20, 0, 8]), T, "RSLCSH").unwrap();
    assert!(fifth.spin && !fifth.mini);
    assert_eq!((fifth.kick, fifth.rotation), (Some(4), 1));

    let single = board(&[1007, 0, 8]);
    assert!(replay(&single, T, "CH").is_err());
    assert!(replay(&single, T, "CSH").is_err());
    assert!(replay(&single, T, "RSLCH").unwrap().spin);
    // The earlier ordinary drop must not suppress a later spin witness.
    let path = witness(&single, T, goal).unwrap();
    assert!(path.spin);
    assert_eq!((path.cells, path.cleared), (goal, Some(0)));
}

#[test]
fn reject_doubles_and_ordinary_clears() {
    let double = board(&[1007, 967, 15]);
    assert!(replay(&double, T, "CSCH").is_err());
    assert!(witness(&double, T, [(3, 1), (4, 0), (4, 1), (5, 1)]).is_none());
    assert!(replay(&board(&[975]), O, "SCH").is_err());
    assert!(replay(&board(&[903]), I, "H").is_err());
    assert!(!replay(&EMPTY, O, "SC2H").unwrap().spin);
    let half = replay(&EMPTY, I, "S2H").unwrap();
    assert_eq!(half.cells, replay(&EMPTY, I, "H").unwrap().cells);
    assert_eq!(half.kick, Some(1));
    assert!(!half.spin && !half.mini);
}

#[test]
fn spawn_and_ceiling() {
    let mut b = EMPTY;
    b[21] = 1 << 6;
    assert!(!can_spawn(&b, I) && can_spawn(&b, T));
    assert!(replay(&b, I, "LH").is_err());
    assert!(witness(&b, I, replay(&EMPTY, I, "H").unwrap().cells).is_none());

    // J 1->3. The first two attempts hit row 20. The third clears the
    // stack but protrudes at y=24. A fourth attempt would fit and is illegal.
    b = EMPTY;
    b[20] = 40;
    assert!(replay(&b, J, "C2H").is_err());

    // An immobile O at spawn still cannot spin.
    b = EMPTY;
    b[20] = 16;
    b[23] = 16;
    b[21] = 975;
    assert!(replay(&b, O, "CH").is_err());
    b[21] = 974;
    assert!(!replay(&b, O, "CH").unwrap().spin);
}

#[test]
fn invalid_inputs_and_unreachable_targets() {
    for input in ["", "S", "HH", "HLH", "DH", "LLLLH"] {
        assert!(replay(&EMPTY, I, input).is_err(), "{input:?}");
    }
    assert!(validate_board(&board(&[1023])).is_err());
    assert!(validate_board(&board(&[1024])).is_err());
    assert!(!can_spawn(&EMPTY, usize::MAX));
    assert!(replay(&EMPTY, 7, "H").is_err());
    let o = [(0, 0), (0, 1), (1, 0), (1, 1)];
    assert!(witness(&EMPTY, 7, o).is_none());
    assert!(witness(&board(&[4, 4, 3]), O, o).is_none()); // sealed
    assert!(witness(&board(&[1]), O, o).is_none()); // overlap
    assert!(witness(&EMPTY, T, o).is_none());
    assert!(witness(&EMPTY, O, [(0, 0); 4]).is_none());
    let mut bad = o;
    bad[0].0 = i8::MIN;
    assert!(witness(&EMPTY, O, bad).is_none());
    assert!(witness(&EMPTY, O, o.map(|(x, y)| (x, y + 1))).is_none());
}

// Read only the integer arrays from the reviewed fixture. No production
// shape normalization, rotation data or kick selection enters the oracle.
const FIXTURE: &str =
    include_str!("../../../tests/fixtures/rules/tetrio_srs_plus_standard_tetromino_kicks.json");

fn field<'a>(text: &'a str, key: &str) -> &'a str {
    text.split_once(&format!("\"{key}\"")).unwrap().1
}

fn pairs(text: &str, key: &str) -> Vec<(i8, i8)> {
    let array = field(text, key).split(['"', '}']).next().unwrap();
    let values: Vec<i8> = array
        .split([':', '[', ']', ','])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(values.len() % 2, 0);
    values.chunks_exact(2).map(|v| (v[0], v[1])).collect()
}

struct Matrix {
    spawn_x: i8,
    cells: [Cells; 4],
    kicks: [[Vec<(i8, i8)>; 4]; 4],
}

impl Matrix {
    fn load(name: char) -> Self {
        let shapes = field(FIXTURE, "standard_geometry_y_down");
        let offsets = pairs(field(shapes, &name.to_string()), "cells");
        assert_eq!(offsets.len(), 16);
        let transitions = field(FIXTURE, "transitions_y_up");
        Self {
            spawn_x: if name == 'O' { 4 } else { 3 },
            cells: std::array::from_fn(|r| offsets[4 * r..4 * r + 4].try_into().unwrap()),
            kicks: std::array::from_fn(|from| {
                std::array::from_fn(|to| {
                    if from == to {
                        return Vec::new();
                    }
                    let seq = pairs(transitions, &format!("{name}:{from}{to}"));
                    assert_eq!(seq.first(), Some(&(0, 0)));
                    seq
                })
            }),
        }
    }

    fn landing(&self, from: usize, to: usize, obstacle: (i8, i8)) -> Option<(Cells, Option<usize>)> {
        let cells = |x: i8, y: i8, r: usize| self.cells[r].map(|(dx, dy)| (x + dx, y - dy));
        let fits = |c: Cells| {
            c.into_iter()
                .all(|(x, y)| (0..10).contains(&x) && y >= 0 && (x, y) != obstacle)
        };
        let (mut x, mut y) = (self.spawn_x, 22);
        if !fits(cells(x, y, 0)) {
            return None;
        }
        let mut kick = None;
        for (a, b) in [(0, from), (from, to)] {
            if a == b {
                continue;
            }
            let (index, &(dx, dy)) = self.kicks[a][b]
                .iter()
                .enumerate()
                .find(|&(_, &(dx, dy))| fits(cells(x + dx, y + dy, b)))?;
            x += dx;
            y += dy;
            if cells(x, y, b).iter().any(|&(_, cy)| cy >= 24) {
                return None;
            }
            kick = Some(index);
        }
        while fits(cells(x, y - 1, to)) {
            y -= 1;
            kick = None;
        }
        let mut result = cells(x, y, to);
        result.sort_unstable();
        Some((result, kick))
    }
}

#[test]
fn srs_plus_84_transitions_by_61_obstacles() {
    const TURN: [&str; 4] = ["", "C", "2", "A"];
    let mut cases = 0;
    for (piece, name) in "IOTSZJL".chars().enumerate() {
        let matrix = Matrix::load(name);
        for from in 0..4 {
            for delta in 1..4 {
                let to = (from + delta) % 4;
                let path = format!("{}{}H", TURN[from], TURN[delta]);
                let obstacles = (18..24).flat_map(|y| (0..10).map(move |x| (x, y)));
                for (x, y) in obstacles.chain([(-1, -1)]) {
                    let mut b = EMPTY;
                    if y >= 0 {
                        b[y as usize] = 1 << x;
                    }
                    let expected = matrix.landing(from, to, (x, y));
                    let actual = replay(&b, piece, &path)
                        .ok()
                        .map(|lock| (lock.cells, lock.kick, lock.rotation));
                    assert_eq!(
                        actual,
                        expected.map(|(cells, kick)| (cells, kick, to)),
                        "{name} {from}->{to} {path} obstacle ({x}, {y})"
                    );
                    cases += 1;
                }
            }
        }
    }
    assert_eq!(cases, 5124);
}

#[test]
fn all_locks_equal_individually_probed_fixture_targets() {
    use std::collections::BTreeSet;

    // Independent target universe from the reviewed matrices. Query each
    // target by scalar Sonic replay, which uses neither the column distance
    // nor the dense lock aliases or row-deficit filter in bulk enumeration.
    let mut high = EMPTY;
    high[20] = 40;
    high[21] = 64;
    let boards = [
        EMPTY,
        board(&[1007, 0, 8]), // ordinary drop fails, later T spin succeeds
        board(&[991, 0, 40, 0, 8]), // S mini via fourth kick
        board(&[1007, 967, 15]), // spin double forbidden
        board(&[4, 4, 3]), // sealed cave
        high,
    ];
    for (p, name) in "IOTSZJL".chars().enumerate() {
        let mut targets = BTreeSet::new();
        for shape in Matrix::load(name).cells {
            for x in -3..10 {
                for y in 0..27 {
                    let mut cells = shape.map(|(dx, dy)| (x + dx, y - dy));
                    if cells
                        .iter()
                        .all(|&(x, y)| (0..10).contains(&x) && (0..24).contains(&y))
                    {
                        cells.sort_unstable();
                        targets.insert(cells);
                    }
                }
            }
        }
        assert_eq!(targets.len(), [378, 207, 764, 382, 382, 764, 764][p]);
        for b in boards {
            let expected: BTreeSet<_> = targets
                .iter()
                .filter_map(|&cells| witness(&b, p, cells).map(|lock| (cells, lock.cleared)))
                .collect();
            let actual = locks(&b, p);
            assert_eq!(actual, locks(&b, p), "nondeterministic {name}");
            let mut seen = BTreeSet::new();
            for lock in actual {
                assert!(seen.insert((lock.cells, lock.cleared)), "duplicate {name}");
                assert_eq!(lock, replay(&b, p, &lock.inputs).unwrap());
            }
            assert_eq!(expected, seen, "{name} on {b:?}");
        }
    }
}
