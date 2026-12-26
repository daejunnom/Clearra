//! Constructive lower bounds for the remaining two no-clear families.
//! Check the hold rule independently of the reverse verifier.
use super::*;
use PieceKind as K;
type Board = u128;
#[derive(Clone, Copy)]
struct DropPose {
    bits: Board,
    cols: u16,
}

fn floor(piece: K) -> Vec<DropPose> {
    let mut out = Vec::new();
    placements(&poses(piece), 0, |bits| {
        let cols = (0..4).fold(0, |col, y| col | ((bits >> (10 * y)) & FULL) as u16);
        out.push(DropPose { bits, cols });
    });
    out
}

fn drop_on(b: Board, p: DropPose) -> Option<Board> {
    let mut m = p.bits << (8 * 10);
    while m & FULL == 0 && (m >> 10) & b == 0 {
        m >>= 10;
    }
    let after = b | m;
    (after >> (8 * 10) == 0).then_some(after)
}

// Roles 0,1 = X,Y; 2,3 = mirror(X),mirror(Y); 4,5,6 = I,O,T.
// Choose the orientation in which the later of X,Y comes after both
// mirrored supports. Preserve floor order, play X at that later arrival
// and Y last. This covers adjacent arrivals too, without a double hold.
fn check_hold(q: &mut [usize; 7], i: usize) -> usize {
    if i < 7 {
        let mut n = 0;
        for j in i..7 {
            q.swap(i, j);
            n += check_hold(q, i + 1);
            q.swap(i, j);
        }
        return n;
    }
    let last = q.iter().rposition(|&p| p < 4).unwrap();
    let x = q[last] & 2;
    let y = x + 1;
    let mut desired = *q;
    let mut floor = q.iter().copied().filter(|&p| p != x && p != y);
    for (j, p) in desired.iter_mut().enumerate() {
        *p = if j == last - 1 {
            x
        } else if j == 6 {
            y
        } else {
            floor.next().unwrap()
        };
    }
    assert!([x ^ 2, y ^ 2]
        .iter()
        .all(|p| desired[..last - 1].contains(p)));
    // At each of six choices play one of the carried and next pieces,
    // carrying the other. The seventh piece is released automatically.
    assert!((0..64).any(|choices| {
        let mut order = *q;
        for j in 0..6 {
            if choices & (1 << j) != 0 {
                order.swap(j, j + 1);
            }
        }
        order == desired
    }));
    1
}

// Five floor pieces have disjoint column projections, so any order works.
// X may touch only the columns of the mirrored supports and empty columns.
// This lets us place X before any remaining I/O/T. Y drops last, anywhere.
fn build(
    t: &[&[DropPose]; 7],
    i: usize,
    b: Board,
    cols: u16,
    fixed: u16,
    out: &mut [Vec<Board>; 2],
) {
    if i < 5 {
        for &p in t[i] {
            if cols & p.cols == 0 {
                let next = cols | p.cols;
                build(
                    t,
                    i + 1,
                    b | p.bits,
                    next,
                    if i == 2 { next } else { fixed },
                    out,
                );
            }
        }
        return;
    }
    for &x in t[5] {
        if x.cols & fixed != 0 || x.cols & cols == 0 {
            continue;
        }
        let Some(a) = drop_on(b, x) else { continue };
        if compact(a).1 != 0 {
            continue;
        }
        out[0].push(canonical(a));
        for &y in t[6] {
            let Some(f) = drop_on(a, y) else { continue };
            // All prefixes are subsets of f, hence no intermediate clear.
            if (0..8).all(|r| (f >> (10 * r)) & FULL != FULL) {
                out[1].push(canonical(f));
            }
        }
    }
}

#[test]
#[ignore = "constructive P7 proof over all floor poses, use a supervised release build"]
fn empty_p7_floor_families() {
    let ctl = ExecutionControl::default().with_parallelism(9);
    try_for_each_chunk(
        &ctl,
        1,
        1,
        || Ok::<_, ()>(()),
        |_, _| {
            assert_eq!(check_hold(&mut [0, 1, 2, 3, 4, 5, 6], 0), 5040);
            let catalog = K::STANDARD_TETROMINOES.map(floor);
            let get = |k: K| catalog[piece_index(k)].as_slice();
            let mut jobs = Vec::new();
            for (j, mj) in [(K::J, K::L), (K::L, K::J)] {
                for (s, ms) in [(K::S, K::Z), (K::Z, K::S)] {
                    for (a, b) in [(j, mj), (s, ms), (K::I, K::I), (K::O, K::O), (K::T, K::T)] {
                        assert!(get(a)
                            .iter()
                            .all(|p| get(b).iter().any(|q| q.bits == mirror(p.bits))));
                    }
                    for (x, y) in [(j, s), (s, j)] {
                        let t = [K::I, K::O, K::T, mj, ms, x, y].map(get);
                        for &p in t[0] {
                            jobs.push((p, t));
                        }
                    }
                }
            }
            let fields = Mutex::new([Vec::new(), Vec::new()]);
            try_for_each_chunk(
                &ctl,
                jobs.len(),
                1,
                || Ok::<_, ()>(()),
                |_, range| {
                    let mut part = [Vec::new(), Vec::new()];
                    for j in range {
                        let (p, t) = jobs[j];
                        build(&t, 1, p.bits, p.cols, 0, &mut part);
                    }
                    for (all, local) in fields.lock().unwrap().iter_mut().zip(&mut part) {
                        all.append(local)
                    }
                    Ok(())
                },
            )
            .unwrap();

            let mut lists = fields.into_inner().unwrap();
            for v in &mut lists {
                v.sort_unstable();
                v.dedup()
            }
            assert_eq!(lists[0].len(), 105432);
            assert_eq!(checksum(&lists[0]), 0x46917189548222fe6c1fd4ea384089e8);
            assert_eq!(lists[1].len(), 2220630);
            assert_eq!(checksum(&lists[1]), 0xa1c5e7a7a63ab639c0f0d05831beb669);
            Ok(())
        },
    )
    .unwrap();
}
