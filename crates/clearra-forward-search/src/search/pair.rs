//! Necessary conditions for clearing two rows with distinct remaining pieces.
//!
//! Track the first two rows that disappear in the current coordinate system.
//! Before the first clear a piece adds one clipped footprint to the row pair.
//! After a single clear only one tracked row remains; the piece may add any
//! of its horizontal sections to it. Forgetting order, support and collisions
//! outside the pair relaxes real play. No two contributions may overlap.

use std::sync::OnceLock;

use crate::reachability::piece_index;

use super::{standard_tetromino_registry, ForwardBoard, PieceKind, RotationState};

const FULL: u16 = 0x3ff;
const WORDS: usize = 1 << (20 - 6);
const T: u8 = 1 << piece_index(PieceKind::T);
const WIDE: u8 = T | (1 << piece_index(PieceKind::J)) | (1 << piece_index(PieceKind::L));
const I: u8 = 1 << piece_index(PieceKind::I);
const O: u8 = 1 << piece_index(PieceKind::O);

// For two rows separated by at least one intervening row the maximum
// contribution equals the largest single section for each standard piece:
// I=4, O=S=Z=2, J=L=T=3. The whole first bag contributes at most 19.
// This bound also covers a newly created sky row after the first clear.
#[inline]
fn separated_limit(supply: u8) -> u32 {
    2 * supply.count_ones() + (supply & WIDE).count_ones() + 2 * u32::from(supply & I != 0)
}

/// Tests the scanned field, including a possible fresh row at the ceiling.
/// Supply contains each remaining piece exactly once, indexed by piece_index.
pub(super) fn fits(board: ForwardBoard, height: u8, supply: u8) -> bool {
    if supply == 0 || height == 0 {
        return false;
    }
    let separated = separated_limit(supply);
    let capacity = 4 * supply.count_ones();
    // All rows above the occupied region have the same footprint. Two
    // consecutive empty rows cover all distinct pair shapes there.
    let occupied = board.occupied_height_10();
    let mut low = FULL ^ board.row_10(0);
    let mut low_count = low.count_ones();
    let mut earlier_min = 21;
    for y in 1..=height.min(occupied + 1) {
        let high = if y >= occupied {
            FULL
        } else {
            FULL ^ board.row_10(y)
        };
        let high_count = high.count_ones();
        if high_count + earlier_min <= separated
            || (low_count + high_count <= capacity && adjacent(low, high, supply))
        {
            return true;
        }
        earlier_min = earlier_min.min(low_count);
        low = high;
        low_count = high_count;
    }
    false
}

/// Gaps in two adjacent rows, allowing them to disappear at different steps.
#[inline]
pub(super) fn adjacent(low: u16, high: u16, supply: u8) -> bool {
    // Every section of I and O is also an outer section at the same x
    // on either side. These supplies can use one shared product.
    if supply & !(I | O) == 0 {
        return simultaneous(low, high, supply);
    }
    accepts(low, high, supply, Projection::Split)
}

/// Both adjacent rows must be completed before either of them disappears.
#[inline]
pub(super) fn simultaneous(low: u16, high: u16, supply: u8) -> bool {
    accepts(low, high, supply, Projection::Together)
}

/// The last T must touch both rows. Supply excludes that T.
#[inline]
pub(super) fn with_final_t(low: u16, high: u16, before_t: u8) -> bool {
    debug_assert_eq!(before_t & T, 0);
    low != 0 && high != 0 && accepts(low, high, before_t | T, Projection::FinalT)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Projection {
    Together,
    Split,
    FinalT,
}

#[inline]
fn accepts(low: u16, high: u16, supply: u8, mode: Projection) -> bool {
    debug_assert!(low <= FULL && high <= FULL && supply < 128);
    let gap = usize::from(low) | (usize::from(high) << 10);
    let count = supply.count_ones();
    if count == 0 {
        return gap == 0;
    }
    if gap.count_ones() > 4 * count
        || low.count_ones().max(high.count_ones()) > separated_limit(supply)
    {
        return false;
    }
    if count == 1 {
        return sections(supply, mode).binary_search(&gap).is_ok();
    }
    let table = product(supply, mode);
    (table[gap >> 6] >> (gap & 63)) & 1 != 0
}

struct Sections {
    together: Vec<usize>,
    split: Vec<usize>,
    both: Vec<usize>,
}

fn sections(piece_bit: u8, mode: Projection) -> &'static [usize] {
    static PIECES: [OnceLock<Sections>; 7] = [const { OnceLock::new() }; 7];
    debug_assert!(piece_bit.is_power_of_two());
    let index = piece_bit.trailing_zeros() as usize;
    let catalog = PIECES[index].get_or_init(|| {
        let piece = PieceKind::STANDARD_TETROMINOES
            .into_iter()
            .find(|&piece| piece_index(piece) == index)
            .expect("standard index");
        let definition = standard_tetromino_registry()
            .get(piece)
            .expect("standard piece");
        let mut together = vec![0];
        let mut split = Vec::new();
        for rotation in RotationState::ALL {
            let shape = definition.shape(rotation);
            // Padding above and below includes all clipped edge sections.
            let mut rows = [0usize; 6];
            let mut width = 0;
            for cell in shape.cells() {
                rows[1 + cell.y() as usize] |= 1 << cell.x();
                width = width.max(cell.x() + 1);
            }
            for x in 0..=10 - width {
                for window in rows.windows(2) {
                    together.push((window[0] | (window[1] << 10)) << x);
                }
                for row in rows {
                    split.push(row << x);
                    split.push(row << (10 + x));
                }
            }
        }
        together.sort_unstable();
        together.dedup();
        split.extend_from_slice(&together);
        split.sort_unstable();
        split.dedup();
        let both = together
            .iter()
            .copied()
            .filter(|mask| mask & 1023 != 0 && mask >> 10 != 0)
            .collect();
        Sections {
            together,
            split,
            both,
        }
    });
    match mode {
        Projection::Together => &catalog.together,
        Projection::Split => &catalog.split,
        Projection::FinalT => &catalog.both,
    }
}

// A product occupies 128 KiB and is allocated only for queried subsets
// of size >= 2 and the shorter prefixes used to build them. A lone piece
// only needs the small sorted section list. Factor T out first, so a forced
// last T reuses the simultaneous product for all its predecessors. Split
// products also admit interior sections, including at either side wall.
fn product(supply: u8, mode: Projection) -> &'static [u64] {
    static PRODUCTS: [OnceLock<Box<[u64]>>; 384] = [const { OnceLock::new() }; 384];
    let id = usize::from(supply) + (mode as usize) * 128;
    PRODUCTS[id].get_or_init(|| {
        let piece = if supply & T != 0 {
            T
        } else {
            supply.isolate_lowest_one()
        };
        let rest = supply ^ piece;
        let prefix = if mode == Projection::FinalT {
            Projection::Together
        } else {
            mode
        };
        let choices = sections(piece, mode);
        let mut result = vec![0; WORDS].into_boxed_slice();
        if rest.is_power_of_two() {
            for &a in sections(rest, prefix) {
                for &b in choices {
                    if a & b == 0 {
                        result[(a | b) >> 6] |= 1 << ((a | b) & 63);
                    }
                }
            }
        } else {
            extend(product(rest, prefix), choices, &mut result);
        }
        result
    })
}

// Word j contains the masks (j << 6) | k. Inserting section s requires
// j & (s >> 6) == 0 and k & (s & 63) == 0. For admissible k, setting the
// bits of s is equivalent to adding s with no carry. One shift therefore
// handles all 64 low patterns and enumerating submasks handles the rest.
fn extend(prefix: &[u64], choices: &[usize], result: &mut [u64]) {
    const FREE: [u64; 64] = {
        let mut array = [0; 64];
        let mut s = 0;
        while s < 64 {
            let mut k = 0;
            while k < 64 {
                if k & s == 0 {
                    array[s] |= 1 << k;
                }
                k += 1;
            }
            s += 1;
        }
        array
    };
    for &section in choices {
        if section == 0 {
            // Sections are sorted and deduplicated, so zero comes first.
            result.copy_from_slice(prefix);
            continue;
        }
        let high = section >> 6;
        let low = section & 63;
        let free = FREE[low];
        let available = (WORDS - 1) ^ high;
        let mut j = available;
        loop {
            result[j | high] |= (prefix[j] & free) << low;
            if j == 0 {
                break;
            }
            j = (j - 1) & available;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const J: u8 = 1 << piece_index(PieceKind::J);
    const S: u8 = 1 << piece_index(PieceKind::S);

    #[test]
    fn clipping_preserves_each_extra_single_and_separated_capacity() {
        for piece in PieceKind::STANDARD_TETROMINOES {
            let bit = 1 << piece_index(piece);
            let single = sections(bit, Projection::Split);
            let clipped = sections(bit, Projection::Together);
            if bit & (I | O) != 0 {
                assert_eq!(single, clipped);
            }
            if bit == S {
                // At a side wall an interior section can have the same
                // width as an edge section but different allowed x values.
                assert_ne!(single, clipped);
            }
            assert!(clipped
                .iter()
                .all(|mask| single.binary_search(mask).is_ok()));
            let definition = standard_tetromino_registry().get(piece).unwrap();
            let mut maximum = 0;
            for rotation in RotationState::ALL {
                let shape = definition.shape(rotation);
                for distance in 2..=4 {
                    for bottom in -4..=4 {
                        let count = shape
                            .cells()
                            .iter()
                            .filter(|c| c.y() == bottom || c.y() == bottom + distance)
                            .count();
                        maximum = maximum.max(count as u32);
                    }
                }
            }
            assert_eq!(maximum, separated_limit(bit));
        }
        assert_eq!(separated_limit(127), 19);
        assert!(adjacent(3, 0, T));
        assert!(!simultaneous(3, 0, T));
        assert!(with_final_t(7, 2, 0));
        assert!(!with_final_t(7, 0, 0));
    }

    #[test]
    fn word_transfer_equals_every_disjoint_three_piece_union() {
        for mode in [Projection::Together, Projection::Split, Projection::FinalT] {
            let mut reference = vec![0_u64; WORDS];
            let prefix = if mode == Projection::Split {
                Projection::Split
            } else {
                Projection::Together
            };
            for &a in sections(I, prefix) {
                for &b in sections(S, prefix) {
                    for &c in sections(T, mode) {
                        if a & b == 0 && (a | b) & c == 0 {
                            let mask = a | b | c;
                            reference[mask >> 6] |= 1 << (mask & 63);
                        }
                    }
                }
            }
            assert!(product(I | S | T, mode) == reference.as_slice());
        }
    }

    #[test]
    fn paired_rows_respect_overlap_and_line_shifts() {
        let holes = ForwardBoard::from_words([0x3fe | (0x3fd << 10), 0, 0, 0]);
        assert!(!fits(holes, 4, O));
        let separated = ForwardBoard::from_words([0x3fe | (0x3fe << 20), 0, 0, 0]);
        assert!(fits(separated, 4, I));
        let ceiling = ForwardBoard::from_words([0x3ef, 0, 0, 0]);
        // The second clear may be in a newly created row. Three ordinary
        // sections and a J tip suffice to cover the relaxed gaps.
        assert!(fits(ceiling, 1, I | WIDE));
        let almost_two_rows = ForwardBoard::from_words([0x3fc | (0x3fc << 10), 0, 0, 0]);
        assert!(fits(almost_two_rows, 2, O));
        // With only five pieces filling both blank rows would require
        // a perfect cover. The unique T breaks checkerboard balance.
        assert!(!fits(ForwardBoard::EMPTY, 8, I | O | J | S | T));
    }
}
