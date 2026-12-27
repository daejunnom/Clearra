//! Exhaustive all-queue 28-cell verification. Generate a superset with
//! support alone, certify both physical orientations with the usual solver.
use super::super::{opening, tiling};
use super::*;
use PieceKind::{I, J, L, O, S, T, Z};
const PARTS: usize = 128;

// This historical census and its expected checksums use eight physical rows.
fn bounded_catalog() -> &'static [Vec<Pose>; 7] {
    static SHAPES: std::sync::OnceLock<[Vec<Pose>; 7]> = std::sync::OnceLock::new();
    SHAPES.get_or_init(|| PIECES.map(poses))
}

// A deferral records every contact already possible when the older
// piece lost priority. Later contacts contain all earlier ones.
fn contacts(b: u128) -> u128 {
    FULL | (b << 10)
}

#[inline]
fn moves(p: PieceKind, b: u128, forbidden: u128, mut cb: impl FnMut(u128)) {
    tiling::supported(&bounded_catalog()[piece_index(p)], b, forbidden, |m| {
        if !has_line(b | m) {
            cb(m);
        }
    })
}

// SZOITJL is a necessary input. Reflect the entire tiling if it starts
// with Z. O, I and T are unchanged. When both S and Z are on the floor
// take them first and retain only the smaller of the two orientations.
// When the second is elevated it cannot play first, so keep it.
fn roots() -> Vec<(u128, PieceKind, u128)> {
    let mut jobs = Vec::new();
    moves(S, 0, 0, |a| {
        moves(Z, a, 0, |b| {
            if b & FULL == 0 || a <= mirror(b) {
                jobs.push((a | b, O, 0))
            }
        });
        moves(O, a, 0, |b| jobs.push((a | b, Z, contacts(a))));
    });
    jobs
}

#[test]
fn every_elevated_second_piece_keeps_its_orientation() {
    // The overhanging cell in the upper row of Z can rest on the
    // middle row of vertical S. Bounding-box height cannot tell us
    // whether Z can be played first.
    let jobs = roots();
    let mut extra = 0;
    let poses = bounded_catalog();
    tiling::placements(&poses[piece_index(S)], 0, |a| {
        tiling::placements(&poses[piece_index(Z)], a, |b| {
            if has_line(a | b) {
                return;
            }
            let original = jobs.contains(&(a | b, O, 0));
            if b & FULL == 0 {
                assert!(original);
                extra += usize::from(a > mirror(b));
            } else {
                assert!(original || jobs.contains(&(mirror(a | b), O, 0)));
            }
        })
    });
    assert_eq!(extra, 2);
    assert_eq!(jobs.len(), 364);
}

struct Generator {
    prefix: opening::Prefix,
    fields: [Vec<u128>; PARTS],
}
impl Generator {
    fn new() -> Self {
        Self {
            prefix: opening::Prefix::new(),
            fields: std::array::from_fn(|_| Vec::new()),
        }
    }
    // Prioritize the carried piece whenever its pose is supported.
    // Moving it earlier preserves every later support and all draws.
    // The alternate branch must defer it on this exact board.
    fn step(&mut self, i: usize, b: u128, held: PieceKind, forbidden: u128) {
        if i == 4 {
            self.finish(b, held, forbidden);
            return;
        }
        let next = if i == 2 { I } else { T };
        moves(held, b, forbidden, |m| self.step(i + 1, b | m, next, 0));
        moves(next, b, 0, |m| self.step(i + 1, b | m, held, contacts(b)));
    }
    // The mirrored seed exchanges the final two draws J and L.
    // Relax the last three choices to any supported order. Prefer held,
    // then J, then L. Each lower-priority choice excludes contacts on b
    // for every higher-priority piece that was still pending.
    fn finish(&mut self, b: u128, h: PieceKind, forbidden: u128) {
        let old = contacts(b);
        moves(h, b, forbidden, |m| self.pair(b | m, J, 0, L, 0));
        moves(J, b, 0, |m| self.pair(b | m, h, old, L, 0));
        moves(L, b, 0, |m| self.pair(b | m, h, old, J, old));
    }
    fn pair(&mut self, b: u128, p: PieceKind, ban_p: u128, q: PieceKind, ban_q: u128) {
        moves(p, b, ban_p, |m| self.last(b | m, q, ban_q));
        moves(q, b, ban_q, |m| self.last(b | m, p, contacts(b)));
    }
    fn last(&mut self, b: u128, p: PieceKind, forbidden: u128) {
        moves(p, b, forbidden, |m| {
            let f = b | m;
            if self.prefix.first(f) && opening::possible(f) {
                let k = canonical(f);
                self.fields[(hash(k) >> (64 - PARTS.ilog2())) as usize].push(k);
            }
        });
    }
}
fn generate(ctl: &ExecutionControl) -> Vec<Mutex<Vec<u128>>> {
    let jobs = roots();
    assert_eq!(jobs.len(), 364);
    let bins: Vec<_> = (0..PARTS).map(|_| Mutex::new(Vec::new())).collect();
    try_for_each_chunk(
        ctl,
        jobs.len(),
        1,
        || Ok::<_, ()>(Generator::new()),
        |g, range| {
            for i in range {
                let (b, h, forbidden) = jobs[i];
                g.step(2, b, h, forbidden);
                for (bucket, group) in bins.iter().zip(&mut g.fields) {
                    group.sort_unstable();
                    group.dedup();
                    bucket.lock().unwrap().append(group);
                }
            }
            Ok(())
        },
    )
    .unwrap();
    bins
}

#[test]
#[ignore = "full P7 no-clear census, use a supervised release build"]
fn empty_p7_seven_fields() {
    supervised(|ctl| {
        let bins = generate(ctl);
        let bag = compile("P7", true).unwrap();
        let result = Mutex::new((0usize, Vec::new()));
        try_for_each_chunk(
            ctl,
            PARTS,
            1,
            || Ok::<_, ()>((tiling::Solver::new(), workspace())),
            |(solver, reach), range| {
                for i in range {
                    let mut fields = std::mem::take(&mut *bins[i].lock().unwrap());
                    fields.sort_unstable();
                    fields.dedup();
                    let count = fields.len();
                    fields.retain(|&f| solver.accepts(&bag, reach, f, ctl).unwrap());
                    let mut r = result.lock().unwrap();
                    r.0 += count;
                    r.1.append(&mut fields);
                }
                Ok(())
            },
        )
        .unwrap();
        let (n, mut fields) = result.into_inner().unwrap();
        fields.sort_unstable();
        assert_eq!(n, 63_224_899);
        assert_eq!(fields.len(), 14_542_363);
        assert_eq!(checksum(&fields), 0x1ced591e928f65280c44f0b751254b26);
        let low = fields.partition_point(|&f| f < (1 << 40));
        assert_eq!(low, 245216);
        assert_eq!(checksum(&fields[..low]), 0xbccb3ddb1382812f22fde44da8c75983);
    })
}
