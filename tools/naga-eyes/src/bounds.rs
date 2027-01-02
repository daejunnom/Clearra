//! Necessary conditions only. A positive result still needs actual locks
//! and a single fixed plan covering the required supplies.
use crate::{kind, Board, Cells, Plan, ALL, HEIGHT};
use clearra_core_domain::piece::piece_kind::PieceKind;
use std::sync::{LazyLock, OnceLock};
use clearra_core_domain::piece::rotation::RotationState;
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;

const WIDTH: usize = 10;
const FULL: usize = (1 << WIDTH) - 1;
const MAX_LINES: usize = 3;
const O: u8 = 1 << 1;
const T: usize = 1 << 2;

// Adapted from clearra-forward-search/src/search/demand.rs::Gaps. A P7
// suffix has no repeated kind. Instead of a multiset rank and one feasibility
// bit, keep the union of possible contributors for each gap. At most 128 KiB
// of payload, initialized lazily. A contributor may be the final lock.
#[derive(Clone, Copy)]
struct Gaps([u8; FULL + 1]);

impl Gaps {
    fn for_supply(mask: usize) -> &'static Self {
        static TABLE: [OnceLock<Gaps>; ALL + 1] = [const { OnceLock::new() }; ALL + 1];
        TABLE[mask].get_or_init(|| {
            if mask == 0 {
                return Self([0; FULL + 1]);
            }
            let p = mask.trailing_zeros() as usize;
            let widths: &[usize] = match kind(p) {
                PieceKind::I => &[1, 4],
                PieceKind::O => &[2],
                PieceKind::S | PieceKind::Z => &[1, 2],
                PieceKind::J | PieceKind::L | PieceKind::T => &[1, 2, 3],
            };
            let prefix = Self::for_supply(mask & (mask - 1));
            let mut union = *prefix; // This piece may miss the row.
            for (gap, &owners) in prefix.0.iter().enumerate() {
                if gap != 0 && owners == 0 {
                    continue;
                }
                for &width in widths {
                    for x in 0..=WIDTH - width {
                        let section = ((1 << width) - 1) << x;
                        if gap & section == 0 {
                            union.0[gap | section] |= owners | (1 << p);
                        }
                    }
                }
            }
            union
        })
    }
}

// If k locks remain and k - 1 singles are required, at most two locks
// can precede or include the FIRST clear. No rows have moved before that
// clear. Every actual solution therefore embeds one or two whole shapes
// anchored on that row, not just independently chosen horizontal slices.
// A shape that misses this row may be ignored. At least one contributor
// is a non-O because the lock completing the row must spin.
//
// Store only the six adjacent rows (three below, then three above) of
// each embedding. A shape spans at most four rows. The middle row is
// already accounted for by indexing the table with its exact gap.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Section {
    row: usize,
    sides: u64,
}

static SECTIONS: LazyLock<[Vec<Section>; crate::KINDS]> = LazyLock::new(|| {
    let registry = standard_tetromino_registry();
    std::array::from_fn(|p| {
        let piece = registry.get(kind(p)).unwrap();
        let mut out = Vec::new();
        for r in RotationState::ALL {
            let shape = piece.shape(r).cells();
            let lo = shape.iter().map(|c| c.x()).min().unwrap();
            let hi = shape.iter().map(|c| c.x()).max().unwrap();
            for x in 0..WIDTH - (hi - lo) as usize {
                for pivot in shape {
                    let mut section = Section { row: 0, sides: 0 };
                    for c in shape {
                        let column = x + (c.x() - lo) as usize;
                        let dy = c.y() as i8 - pivot.y() as i8;
                        if dy == 0 {
                            section.row |= 1 << column;
                        } else {
                            let level = (dy + if dy < 0 { 3 } else { 2 }) as usize;
                            section.sides |= 1 << (WIDTH * level + column);
                        }
                    }
                    if !out.contains(&section) { out.push(section); }
                }
            }
        }
        out
    })
});

struct FirstClear(Box<[Vec<u64>]>);

impl FirstClear {
    fn for_supply(mask: usize) -> &'static Self {
        static TABLE: [OnceLock<FirstClear>; ALL + 1] = [const { OnceLock::new() }; ALL + 1];
        TABLE[mask].get_or_init(|| {
            let mut by_gap = vec![Vec::new(); FULL + 1];
            let sections = &*SECTIONS;
            for (p, list) in sections.iter().enumerate() {
                if mask & (1 << p) == 0 { continue; }
                for &a in list {
                    if 1 << p != O { by_gap[a.row].push(a.sides); }
                    for (q, others) in sections[..p].iter().enumerate() {
                        if mask & (1 << q) == 0 { continue; }
                        for &b in others {
                            if a.row & b.row == 0 && a.sides & b.sides == 0 {
                                by_gap[a.row | b.row].push(a.sides | b.sides);
                            }
                        }
                    }
                }
            }
            for list in &mut by_gap {
                list.sort_unstable();
                list.dedup();
            }
            Self(by_gap.into_boxed_slice())
        })
    }

    #[inline]
    fn admits(&self, board: &Board) -> bool {
        for (y, &row) in board.iter().enumerate() {
            if row == 0 { continue; } // two pieces supply at most eight cells
            let list = &self.0[FULL ^ row as usize];
            if list.is_empty() { continue; }
            // Treat cells below the floor and above the lock ceiling as
            // unavailable. Neither sentinel provides physical spin evidence.
            let at = |i| u64::from(board.get(i).copied().unwrap_or(FULL as u16));
            let occupied = at(y.wrapping_sub(3)) | at(y.wrapping_sub(2)) << 10
                | at(y.wrapping_sub(1)) << 20 | at(y + 1) << 30 | at(y + 2) << 40 | at(y + 3) << 50;
            if list.iter().any(|&m| m & occupied == 0) { return true; }
        }
        false
    }
}

// A single exceptional kind must by itself tile each outstanding gap.
// Projection can change row distances, but not a horizontal section.
// Independent row choices deliberately relax orientation and vertical order.
pub(crate) fn one_left(rows: &[u16], piece: usize, goal: usize, terminal: bool) -> bool {
    let mut counts = [0usize; 5];
    let sections = Gaps::for_supply(piece);
    for &row in rows {
        let gap = FULL ^ usize::from(row);
        if gap == 0 || sections.0[gap] != 0 {
            counts[gap.count_ones() as usize] += 1;
        }
    }
    if !terminal && counts[0] > goal { return false; }
    let mut left = goal;
    let mut spent = 0;
    for (cost, n) in counts.into_iter().enumerate() {
        let take = left.min(n);
        spent += take * cost;
        left -= take;
        if left == 0 { return spent <= 4; }
    }
    false
}

// The possible last pieces of up to three rows have distinct representatives
// iff Hall's inequalities hold. The previous rows already satisfy them.
fn independent(previous: &[u8], next: u8) -> bool {
    if next == 0 || previous.iter().any(|p| (p | next).count_ones() < 2) {
        return false;
    }
    previous.len() < 2 || (previous[0] | previous[1] | next).count_ones() >= 3
}

// Extend discovery/line_budget.rs::can_fund_rows. Rows matched to distinct
// last pieces form a transversal matroid: scanning by increasing cost and
// retaining independent rows minimizes the cost for each attainable size.
// Other contributors may be reused without restriction in this relaxation.
fn can_fund(rows: &mut [(usize, u8)], needed: usize, budget: usize) -> bool {
    if rows.len() < needed {
        return false;
    }
    rows.sort_unstable_by_key(|&(cost, _)| cost);
    let mut chosen = [0; MAX_LINES];
    let mut size = 0;
    let mut spent = 0;
    for &(cost, owners) in rows.iter() {
        if spent + cost > budget {
            break;
        }
        if independent(&chosen[..size], owners) {
            chosen[size] = owners;
            size += 1;
            spent += cost;
            if size == needed {
                return true;
            }
        }
    }
    false
}

/// `remaining` includes even as-yet unassigned slots. For the final bag it
/// is an upper bound on availability, never a requirement to use all pieces.
pub(crate) fn feasible(board: &Board, remaining: usize, needed: usize, terminal: bool) -> bool {
    affordable(board, remaining, needed, true, terminal)
}

// The old field checkpoint format saved action ranges by index. Its ranges
// must be reconstructed with exactly the admission rules of that version.
pub(crate) fn affordable(board: &Board, remaining: usize, needed: usize, refine: bool, terminal: bool) -> bool {
    if needed > MAX_LINES || remaining > ALL || (remaining as u8 & !O).count_ones() < needed as u32 {
        return false;
    }
    if terminal && needed == 0 {
        return true;
    }
    let budget = 4 * remaining.count_ones() as usize;
    let cells: usize = board.iter().map(|row| row.count_ones() as usize).sum();
    // A stable board has at most nine cells per row. Only a nonterminal
    // plan must finish with the entire stock on the board or in cleared rows.
    if !terminal && cells + budget > HEIGHT * (WIDTH - 1) + WIDTH * needed {
        return false;
    }
    if needed == 0 {
        return true;
    }
    // Equality would end with a single-line PC. That requires a horizontal
    // I with no roof, so it can move up and cannot earn a spin. The ceiling
    // is not support in this physics model. A clear also leaves the top row
    // empty, even if the first lock is already a clear.
    if cells + budget <= WIDTH * needed || cells + 4 > (HEIGHT - 1) * (WIDTH - 1) + WIDTH {
        return false;
    }
    // As in demand::has_roof, a non-T immobile spin needs a filled cell
    // above a hole. A preceding lock could create one, so only test the last.
    if budget == 4 && remaining != T && !board.windows(2).any(|r| r[1] & !r[0] != 0) {
        return false;
    }

    if needed == remaining.count_ones() as usize {
        if !crate::physics::possible_single(board, remaining) { return false; }
        if needed == 1 { return true; }
    } else if refine && remaining.count_ones() as usize == needed + 1 {
        if !FirstClear::for_supply(remaining).admits(board) { return false; }
        if needed == 1 { return true; }
    }
    let gaps = Gaps::for_supply(remaining);
    let fresh = gaps.0[FULL] & !O;
    if fresh.count_ones() >= needed as u32 && budget >= WIDTH * needed {
        return true;
    }
    // A surviving row keeps its x coordinates under compaction. Any deleted
    // row that did not start with occupied cells costs ten new blocks, even
    // if it only entered the field after a previous single.
    let mut rows = [(WIDTH, fresh); HEIGHT + MAX_LINES];
    let mut len = if fresh == 0 { 0 } else { needed };
    for &row in board {
        if row == 0 {
            continue;
        }
        let gap = FULL ^ usize::from(row);
        let owners = gaps.0[gap] & !O;
        if owners != 0 {
            let cost = gap.count_ones() as usize;
            if needed == 1 && cost <= budget {
                return true;
            }
            rows[len] = (cost, owners);
            len += 1;
        }
    }
    can_fund(&mut rows[..len], needed, budget)
}

fn row_mask(slot: Cells) -> u32 {
    slot.into_iter().fold(0, |mask, (_, y)| mask | (1 << y))
}

// A tetromino cannot span an undeleted empty section of its own slot.
pub(crate) fn skipped(slot: Cells) -> u32 {
    let rows = row_mask(slot);
    let below_top = u32::MAX >> rows.leading_zeros();
    let above_bottom = u32::MAX << rows.trailing_zeros();
    below_top & above_bottom & !rows
}

// Draw a piece spanning a skipped row first and any contributor to that
// row last. The reserve stays occupied until the contributor locks. It
// must clear the skipped row alone. O cannot spin, and one lock cannot
// clear two rows. Use only compulsory slots, never a terminal dictionary.
pub(crate) fn possible_wait(plan: &Plan, skipped: u32) -> bool {
    if skipped == 0 || plan.terminal() { return true; }
    if skipped.count_ones() as usize > plan.lines { return false; }
    for (p, slot) in plan.slots.iter().enumerate() {
        if let Some(cells) = slot {
            let fill = row_mask(*cells) & skipped;
            if fill != 0 && (1 << p == O || !fill.is_power_of_two()) {
                return false;
            }
        }
    }
    true
}

// For every nonempty subset of target rows consider the last lock touching
// any of them. It must be non-O and touch exactly one of them, otherwise it
// deletes multiple rows simultaneously. Checking all at most seven subsets
// also detects obstructions left behind after a possible last row is peeled.
fn separable(rows: &[u8]) -> bool {
    for subset in 1..1 << rows.len() {
        let (mut seen, mut multiple) = (0u8, 0u8);
        for (i, &row) in rows.iter().enumerate() {
            if subset & (1 << i) != 0 {
                multiple |= seen & row;
                seen |= row;
            }
        }
        if seen & !multiple & !O == 0 {
            return false;
        }
    }
    true
}

/// Apply only to complete nonterminal diagrams. At the fortieth single
/// unused slots are optional and may close rows that never occur in play.
pub(crate) fn incidence(plan: &Plan) -> bool {
    if plan.terminal() || plan.slots.iter().any(Option::is_none) {
        return true;
    }
    let mut occupied = [0u16; HEIGHT + MAX_LINES];
    occupied[..HEIGHT].copy_from_slice(&plan.start);
    let mut pieces = [0u8; HEIGHT + MAX_LINES];
    for (p, cells) in plan.slots.iter().enumerate() {
        for &(x, y) in cells.iter().flatten() {
            let (x, y) = (x as usize, y as usize);
            if x >= WIDTH || y >= occupied.len() || occupied[y] & (1 << x) != 0 {
                return false;
            }
            occupied[y] |= 1 << x;
            pieces[y] |= 1 << p;
        }
    }
    let mut rows = [0; MAX_LINES];
    let mut n = 0;
    for (row, owners) in occupied.into_iter().zip(pieces) {
        if usize::from(row) == FULL {
            if n == rows.len() {
                return false;
            }
            rows[n] = owners;
            n += 1;
        }
    }
    n == plan.lines && separable(&rows[..n])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{permutations, witness, KINDS};

    #[test]
    fn first_clear_respects_neighbours_and_an_absent_contributor() {
        // I can fill the one-cell hole only vertically. O cannot fill
        // that hole or spin. A roof one row above blocks the vertical I.
        let mut board = [0; HEIGHT];
        board[0] = 1022;
        let pair = 1 | O as usize;
        assert_ne!(Gaps::for_supply(pair).0[1], 0);
        assert!(FirstClear::for_supply(pair).admits(&board));
        board[1] = 1;
        assert!(!feasible(&board, pair, 1, false));
        assert!(!feasible(&board, pair, 1, true));

        // The second piece can miss that row entirely, including when
        // stopping immediately on the fortieth single.
        let mut start = [0; HEIGHT];
        start[..6].copy_from_slice(&[767, 1007, 64, 328, 0, 64]);
        let first = witness(&start, 2, [(3, 2), (4, 1), (4, 2), (5, 2)]).unwrap();
        assert!(first.spin && first.cleared.is_some());
        for other in 0..KINDS {
            if other != 2 { assert!(feasible(&start, T | 1 << other, 1, true)); }
        }
    }

    #[test]
    fn every_disjoint_registry_pair_is_in_the_first_clear_table() {
        // Independently translate the registry shapes onto a seven-row
        // slab. The pivot is always row 3. Test exact masks rather than
        // merely checking that some placement fits the same gap.
        let registry = standard_tetromino_registry();
        let mut shapes: [Vec<u128>; KINDS] = std::array::from_fn(|_| Vec::new());
        for (p, list) in shapes.iter_mut().enumerate() {
            let piece = registry.get(kind(p)).unwrap();
            for r in RotationState::ALL {
                let shape = piece.shape(r).cells();
                for dx in -3..10 {
                    for dy in 0..=3 {
                        let mut mask = 0u128;
                        for c in shape {
                            let x = c.x() as i32 + dx;
                            if !(0..10).contains(&x) { continue; }
                            mask |= 1 << (10 * (c.y() as i32 + dy) + x);
                        }
                        if mask.count_ones() == 4 && mask >> 30 & 1023 != 0 {
                            list.push(mask);
                        }
                    }
                }
            }
            list.sort_unstable();
            list.dedup();
        }
        for p in 0..KINDS {
            for q in 0..p {
                let table = FirstClear::for_supply((1 << p) | (1 << q));
                for &a in &shapes[p] {
                    for &b in &shapes[q] {
                        if a & b != 0 { continue; }
                        let mask = a | b;
                        let gap = (mask >> 30 & 1023) as usize;
                        let sides = ((mask & ((1 << 30) - 1)) | ((mask >> 40) << 30)) as u64;
                        assert!(table.0[gap].binary_search(&sides).is_ok());
                    }
                }
            }
        }
    }

    #[test]
    fn deferred_kind_preserves_every_set_of_real_sections() {
        for p in 0..7 {
            let piece = standard_tetromino_registry().get(kind(p)).unwrap();
            for r in RotationState::ALL {
                let mut gaps = [0u16; 4];
                for cell in piece.shape(r).cells() {
                    gaps[cell.y() as usize] |= 1 << cell.x();
                }
                for subset in 1usize..16 {
                    let mut rows = vec![0, 1023, 0];
                    for (i, &gap) in gaps.iter().enumerate() {
                        if gap != 0 && subset & (1 << i) != 0 {
                            rows.extend([1023 ^ gap, 0]);
                        }
                    }
                    let goal = rows.len() / 2;
                    assert!(one_left(&rows, 1 << p, goal, false));
                    assert!(one_left(&rows, 1 << p, goal, true));
                }
            }
        }
        assert!(!one_left(&[1023 ^ 5], 1, 1, false)); // disconnected
        assert!(!one_left(&[1023 ^ 15, 1022], 1, 2, true)); // five cells
        assert!(!one_left(&[1023, 1023], 0, 1, false));
        assert!(one_left(&[1023, 1023], 0, 1, true));
    }

    #[test]
    fn all_registry_sections_survive_gap_projection() {
        // Independently enumerate actual translated sections, requiring
        // every selected kind to contribute, then check all supersets.
        let mut exact = vec![[false; FULL + 1]; ALL + 1];
        exact[0][0] = true;
        for p in 0..KINDS {
            let piece = standard_tetromino_registry().get(kind(p)).unwrap();
            let mut sections = Vec::new();
            for r in RotationState::ALL {
                let mut rows = [0usize; 4];
                let mut width = 0;
                for cell in piece.shape(r).cells() {
                    rows[cell.y() as usize] |= 1 << cell.x();
                    width = width.max(1 + cell.x() as usize);
                }
                for x in 0..=WIDTH - width {
                    sections.extend(rows.iter().filter(|&&row| row != 0).map(|row| row << x));
                }
            }
            sections.sort_unstable();
            sections.dedup();
            for mask in 0..1 << p {
                for gap in 0..=FULL {
                    if exact[mask][gap] {
                        for &row in &sections {
                            if gap & row == 0 {
                                exact[mask | (1 << p)][gap | row] = true;
                            }
                        }
                    }
                }
            }
        }
        for mask in 1..=ALL {
            let gaps = Gaps::for_supply(mask);
            let mut subset = mask;
            while subset != 0 {
                for (gap, &real) in exact[subset].iter().enumerate() {
                    if real {
                        assert_eq!(gaps.0[gap] & subset as u8, subset as u8);
                    }
                }
                subset = (subset - 1) & mask;
            }
        }
    }

    #[test]
    fn cheapest_independent_rows_match_exhaustive_assignments() {
        fn minimum(rows: &[(usize, u8)], used: u8, needed: usize) -> usize {
            if needed == 0 {
                return 0;
            }
            let Some((&(cost, choices), tail)) = rows.split_first() else {
                return 100;
            };
            let mut best = minimum(tail, used, needed);
            for bit in [1, 2, 4] {
                if choices & !used & bit != 0 {
                    best = best.min(cost + minimum(tail, used | bit, needed - 1));
                }
            }
            best
        }
        // All 4-row, 3-owner incidence matrices, including empty rows.
        for matrix in 0..4096 {
            let rows = [(10, 0), (1, 3), (4, 6), (2, 9)]
                .map(|(cost, shift)| (cost, ((matrix >> shift) & 7) as u8));
            for needed in 1..=3 {
                let best = minimum(&rows, 0, needed);
                for budget in 0..=17 {
                    assert_eq!(can_fund(&mut rows.clone(), needed, budget), best <= budget);
                }
            }
        }
    }

    #[test]
    fn deletion_incidence_matches_lock_orders() {
        let orders: Vec<_> = permutations()
            .iter()
            .filter(|q| q[4..] == [4, 5, 6])
            .collect();
        assert_eq!(orders.len(), 24);
        // All triples of nonempty sets over I,O,T,S. Last contributors
        // must be distinct non-O pieces in the very same order.
        for a in 1u8..16 {
            for b in 1u8..16 {
                for c in 1u8..16 {
                    let rows = [a, b, c];
                    let possible = orders.iter().any(|q| {
                        let mut last = 0u8;
                        for row in rows {
                            let p = q.iter().rev().find(|&&p| row & (1 << p) != 0).unwrap();
                            last |= 1 << p;
                        }
                        last & O == 0 && last.count_ones() == 3
                    });
                    assert_eq!(separable(&rows), possible, "{rows:?}");
                }
            }
        }
    }

    #[test]
    fn only_mandatory_slots_determine_clears() {
        // Synthetic incidence input isolates the rule from placement shape.
        let mut plan = Plan {
            slots: std::array::from_fn(|p| Some(std::array::from_fn(|i| (i as i8, p as i8)))),
            lines: 1,
            ..Plan::default()
        };
        plan.start[2] = 0x3f0;
        assert!(incidence(&plan));
        plan.start[1] = 0x3f0;
        assert!(!incidence(&plan)); // two rows must clear
        plan.lines = 2;
        assert!(!incidence(&plan)); // only O contributes to the second
        plan.progress = 38;
        assert!(incidence(&plan)); // optional slots cannot require a clear
        plan.progress = 0;
        plan.slots[5] = None;
        assert!(incidence(&plan));
    }

    #[test]
    fn terminal_prefixes_and_real_spin_singles() {
        assert!(!feasible(&[0; HEIGHT], ALL, 3, false));
        assert!(!feasible(&[0; HEIGHT], O as usize, 1, true));
        let mut crowded = [511; HEIGHT];
        crowded[HEIGHT - 1] = 0;
        assert!(!feasible(&crowded, ALL, 1, false));
        assert!(feasible(&crowded, ALL, 1, true));
        assert!(feasible(&crowded, ALL, 0, true));

        let mut start = [0; HEIGHT];
        start[..6].copy_from_slice(&[767, 1007, 64, 328, 0, 64]);
        let first = witness(&start, 2, [(3, 2), (4, 1), (4, 2), (5, 2)]).unwrap();
        let second = witness(&first.after, 3, [(7, 1), (7, 2), (8, 0), (8, 1)]).unwrap();
        assert!(first.spin && second.spin && first.cleared.is_some() && second.cleared.is_some());
        assert!(feasible(&start, T | (1 << 3), 2, true));
        assert!(feasible(&first.after, 1 << 3, 1, true));
        assert!(feasible(&second.after, 0, 0, true));
    }
}
