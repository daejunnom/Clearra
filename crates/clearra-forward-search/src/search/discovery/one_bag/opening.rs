//! Supply tests for no-clear targets before expanding any hold orders.
//! Cover the topmost remaining cell with one of the 19 distinct shapes.
//! Each placement lies within 31 consecutive bits below that cell.
use super::tiling::{self, BAG, FULL};
use crate::board::ForwardBoard;
use crate::reachability::piece_index;
use clearra_core_domain::piece::piece_kind::PieceKind;
use std::sync::OnceLock;
const COUNT: usize = 19;
// piece_index order is I, O, T, S, Z, J, L. The table describes
// reflection of geometry only, never of a kick or scored witness.
const MIRROR: [usize; 7] = [0, 1, 2, 4, 3, 6, 5];
struct Catalog {
    fits: [[u32; 256]; 4],
    inside: [u32; 80],
    allowed: [u32; 128],
    kind: [usize; COUNT],
    masks: Box<[[u128; COUNT]]>,
    reflected: [u8; 128],
}
fn catalog() -> &'static Catalog {
    static TABLE: OnceLock<Catalog> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut c = Catalog {
            fits: [[0; 256]; 4],
            inside: [0; 80],
            allowed: [0; 128],
            kind: [0; COUNT],
            masks: vec![[0; COUNT]; 80].into_boxed_slice(),
            reflected: std::array::from_fn(|set| {
                let mut r = 0;
                for (i, &j) in MIRROR.iter().enumerate() {
                    r |= ((set as u8 >> i) & 1) << j;
                }
                r
            }),
        };
        let mut k = 0;
        for (p, poses) in tiling::catalog().iter().enumerate() {
            for &pose in poses {
                let bit = 1 << k;
                c.kind[k] = p;
                for (s, a) in c.allowed.iter_mut().enumerate() {
                    if s & (1 << p) != 0 {
                        *a |= bit
                    }
                }
                // The vertical I spans 30 bits. Right-align every
                // shape's highest cell with bit 30 for the lookup.
                assert!(pose.cells.ilog2() - pose.cells.trailing_zeros() <= 30);
                let pattern = ((pose.cells << 30) >> pose.cells.ilog2()) as u32;
                for (row, want) in c.fits.iter_mut().zip(pattern.to_le_bytes()) {
                    for (i, a) in row.iter_mut().enumerate() {
                        if i as u8 & want == want {
                            *a |= bit
                        }
                    }
                }
                pose.contained((1 << 80) - 1, |mask| {
                    let top = mask.ilog2() as usize;
                    c.inside[top] |= bit;
                    c.masks[top][k] = mask;
                });
                k += 1;
            }
        }
        assert_eq!(k, COUNT);
        c
    })
}

#[derive(Default)]
struct Openings {
    tiles: [u128; 7],
    first: u8,
    second: [u8; 7],
}
impl Catalog {
    #[inline]
    fn options(&self, free: u128, remaining: u8, top: usize) -> u32 {
        // There are no occupied bits higher than top. Intersect byte
        // requirements and the in-bounds and unused-identity masks.
        let [a, b, c, d] = (((free << 30) >> top) as u32).to_le_bytes();
        self.inside[top]
            & self.allowed[remaining as usize]
            & self.fits[0][a as usize]
            & self.fits[1][b as usize]
            & self.fits[2][c as usize]
            & self.fits[3][d as usize]
    }
    fn visit(&self, free: u128, remaining: u8, ground: u8, out: &mut Openings) {
        if free == 0 {
            out.first |= ground;
            // First two tiles must coexist in a single complete tiling.
            let mut first = ground;
            while first != 0 {
                let p = first.trailing_zeros() as usize;
                first &= first - 1;
                let mut second = ground & !(1 << p);
                let mut elevated = BAG & !remaining & !ground & !out.second[p];
                while elevated != 0 {
                    let q = elevated.trailing_zeros() as usize;
                    elevated &= elevated - 1;
                    if (out.tiles[p] << 10) & out.tiles[q] != 0 {
                        second |= 1 << q
                    }
                }
                out.second[p] |= second;
            }
            return;
        }
        let top = free.ilog2() as usize;
        let mut options = self.options(free, remaining, top);
        while options != 0 {
            let k = options.trailing_zeros() as usize;
            options &= options - 1;
            let p = self.kind[k];
            let bit = 1 << p;
            let mask = self.masks[top][k];
            out.tiles[p] = mask;
            self.visit(
                free ^ mask,
                remaining ^ bit,
                if mask & FULL != 0 {
                    ground | bit
                } else {
                    ground
                },
                out,
            )
        }
    }
}
impl Openings {
    fn possible(&self) -> bool {
        let reflect = |bits: u8| catalog().reflected[bits as usize];
        let first = self.first | reflect(self.first);
        if first.count_ones() < 6 {
            return false;
        }
        let edges: [u8; 7] =
            std::array::from_fn(|i| self.second[i] | reflect(self.second[MIRROR[i]]));
        // With a,b drawn first and c third, the two locks must be
        // ab, ba, ac or bc. If neither ab nor ba is possible, every
        // other identity c must therefore occur after a or b.
        for i in 0..7 {
            for j in 0..i {
                let pair = (1 << i) | (1 << j);
                let moves = edges[i] | edges[j];
                if moves & pair == 0 && moves | pair != BAG {
                    return false;
                }
            }
        }
        true
    }
}
/// A necessary condition for a universal no-clear field. Every
/// physical witness induces a complete tiling of one orientation.
/// Forgetting movement and support after lock two only adds edges.
pub(in crate::search::discovery) fn possible(field: u128) -> bool {
    debug_assert!(matches!(field.count_ones(), 24 | 28) && field >> 80 == 0);
    let mut out = Openings::default();
    catalog().visit(field, BAG, 0, &mut out);
    out.possible()
}
pub(in crate::search::discovery) fn last(
    before: u128,
    piece: PieceKind,
    out: &mut Vec<ForwardBoard>,
) {
    out.clear();
    tiling::placements(&tiling::catalog()[piece_index(piece)], before, |m| {
        let f = before | m;
        if tiling::has_line(f) || possible(f) {
            out.push(tiling::board(m))
        }
    })
}

// Independent checks of the geometric relaxation. The order reference
// expands all ordered draws instead of using the 21-pair equivalence.
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_in_bounds_shape_and_hole_matches_the_window() {
        let c = catalog();
        for (p, poses) in tiling::catalog().iter().enumerate() {
            assert_eq!(piece_index(tiling::PIECES[p]), p);
            for &pose in poses {
                pose.contained((1 << 80) - 1, |m| {
                    let top = m.ilog2() as usize;
                    let choices = c.options(m, 1 << p, top);
                    assert_eq!(choices.count_ones(), 1);
                    assert_eq!(c.masks[top][choices.trailing_zeros() as usize], m);
                    assert_eq!(c.options(m, BAG ^ (1 << p), top), 0);
                    let mut cells = m;
                    while cells != 0 {
                        let cell = cells.isolate_lowest_one();
                        assert_eq!(c.options(m ^ cell, BAG, top), 0);
                        cells ^= cell;
                    }
                    let r = tiling::mirror(m);
                    assert_eq!(
                        c.options(r, 1 << MIRROR[p], r.ilog2() as usize)
                            .count_ones(),
                        1
                    );
                });
            }
        }
    }
    #[test]
    fn every_first_triple_must_admit_two_consecutive_placements() {
        let mut seed = 13911u64;
        let mut flags = [false; 2];
        for _ in 0..512 {
            let mut o = Openings::default();
            for (i, q) in o.second.iter_mut().enumerate() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                *q = (seed >> 57) as u8 & !(1 << i);
                if *q != 0 {
                    o.first |= 1 << i;
                }
            }
            let edge = |a: usize, b: usize| {
                o.second[a] & (1 << b) != 0 || o.second[MIRROR[a]] & (1 << MIRROR[b]) != 0
            };
            let mut all = true;
            for a in 0..7 {
                for b in 0..7 {
                    for c in 0..7 {
                        if a != b && a != c && b != c {
                            all &= edge(a, b) || edge(b, a) || edge(a, c) || edge(b, c);
                        }
                    }
                }
            }
            assert_eq!(o.possible(), all);
            flags[usize::from(all)] = true;
        }
        assert_eq!(flags, [true; 2]);
    }
}
