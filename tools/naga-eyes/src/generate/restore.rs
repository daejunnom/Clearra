//! Recover all logical placements that compact to one physical field.
//! This is an exact cover of cells. The caller still verifies lock order,
//! reachability, spin evidence, hold and the fortieth-single stop.
use super::*;
use clearra_core_domain::piece::rotation::RotationState;
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;
use std::sync::LazyLock;

const FULL: u16 = 1023;
const LOW: u128 = (1 << 60) - 1;

// A shape spans at most four rows. Restoring up to three intervening
// clears increases that span to seven. Its pivot is the leftmost cell
// of its bottom row, so it sees at most six more row labels.
struct Tile {
    mask: u128,
    cells: Cells,
    height: usize,
    piece: usize,
}

// The next *occupied* row of each lifted tile is at logical distance
// 1 + trailing_ones(skipped). A row section of a tetromino is contiguous.
// Index a necessary footprint by three cells to the right of the pivot
// and five around it in that next row. Other cells are checked separately.
// At a wall the extra bits read adjacent rows, but no in-bounds tile can
// require those bits. An out-of-bounds tile never entered this group.
#[inline]
fn footprint(window: u64, x: usize, gaps: u32) -> usize {
    let w = window >> x;
    let shift = 5 + 10 * gaps.trailing_ones();
    (((w >> 1) & 7) | ((w >> shift) & 248)) as usize
}

struct Index {
    footprint: [u32; 256],
    supply: [u32; ALL + 1],
}

#[derive(Default)]
struct Group {
    tiles: Vec<Tile>,
    index: Option<Box<Index>>,
}

impl Group {
    fn build(&mut self, x: usize, gaps: u32) {
        if self.tiles.is_empty() { return; }
        // At most the 28 rotations of the seven kinds, before alias removal.
        assert!(self.tiles.len() <= 32);
        let mut index = Box::new(Index { footprint: [0; 256], supply: [0; ALL + 1] });
        for (i, t) in self.tiles.iter().enumerate() {
            let required = footprint(t.mask as u64, x, gaps);
            for (pattern, word) in index.footprint.iter_mut().enumerate() {
                if pattern & required == required { *word |= 1 << i; }
            }
            for (mask, word) in index.supply.iter_mut().enumerate() {
                if mask & (1 << t.piece) != 0 { *word |= 1 << i; }
            }
        }
        self.index = Some(index);
    }

    #[inline]
    fn candidates(&self, window: u128, x: usize, gaps: u32, available: usize) -> u32 {
        let Some(index) = &self.index else { return 0; };
        index.footprint[footprint(window as u64, x, gaps)] & index.supply[available]
    }
}

type Bank = [[Group; 64]; 10];

static BANK: LazyLock<Bank> = LazyLock::new(|| {
    let mut bank: Bank = std::array::from_fn(|_| std::array::from_fn(|_| Group::default()));
    let registry = standard_tetromino_registry();
    for p in 0..KINDS {
        let piece = registry.get(kind(p)).unwrap();
        for r in RotationState::ALL {
            let shape = piece.shape(r).cells();
            let bottom = shape.iter().map(|c| c.y()).min().unwrap();
            let left = shape.iter().filter(|c| c.y() == bottom).map(|c| c.x()).min().unwrap();
            let height = (shape.iter().map(|c| c.y()).max().unwrap() - bottom + 1) as usize;
            for g in 0u32..64 {
                if g.count_ones() > 3 { continue; }
                let mut rows = [0i8; 4];
                for i in 1..height {
                    let mut y = rows[i - 1] + 1;
                    while g & (1 << (y - 1)) != 0 { y += 1; }
                    rows[i] = y;
                }
                // Drops below/above this shape do not change its internal
                // gaps. Emit each lifted shape just once, including aliases.
                if g >> rows[height - 1] != 0 { continue; }
                for (x, group) in bank.iter_mut().enumerate() {
                    let mut cells = shape.map(|c| {
                        (c.x() - left + x as i8, rows[(c.y() - bottom) as usize])
                    });
                    if cells.iter().any(|&(x, _)| !(0..10).contains(&x)) { continue; }
                    cells.sort_unstable();
                    let mask = cells.iter().fold(0u128, |m, &(x, y)| m | 1 << (10 * y + x));
                    let list = &mut group[g as usize].tiles;
                    if !list.iter().any(|t| t.piece == p && t.mask == mask) {
                        list.push(Tile { mask, cells, height, piece: p });
                    }
                }
            }
        }
    }
    for (x, groups) in bank.iter_mut().enumerate() {
        for (gaps, group) in groups.iter_mut().enumerate() {
            group.build(x, gaps as u32);
        }
    }
    bank
});

// Six ten-bit rows per word, plus a zero sentinel. Two words suffice
// for every seven-row window even when the pivot is at offset five.
type Free = [u64; 6];

struct Scan<'a, F> {
    visit: &'a mut F,
    pins: Slots,
    target: Board,
    plan: Plan,
    top: usize,
    bank: &'static Bank,
}

impl<F: FnMut(&Plan) -> bool> Scan<'_, F> {
    fn tile(&mut self, mut free: Free, cuts: u32, available: usize) -> bool {
        let Some(b) = free.iter().position(|&v| v != 0) else {
            return (self.plan.terminal() || available == 0) && (self.visit)(&self.plan);
        };
        let bit = free[b].trailing_zeros() as usize;
        let y = b * 6 + bit / 10;
        let shift = bit / 10 * 10;
        let pair = u128::from(free[b]) | u128::from(free[b + 1]) << 60;
        let window = pair >> shift;
        let floor = y - (cuts & ((1 << y) - 1)).count_ones() as usize;
        let gaps = (cuts >> (y + 1)) & 63;
        let mut subset = gaps;
        loop {
            let group = &self.bank[bit % 10][subset as usize];
            let mut candidates = group.candidates(window, bit % 10, subset, available);
            // Visiting set bits in increasing order preserves the certificate
            // order of the original full scan, including first-hit visitors.
            while candidates != 0 {
                let t = &group.tiles[candidates.trailing_zeros() as usize];
                candidates &= candidates - 1;
                let p = t.piece;
                // Even erasing every lower cut before this lock cannot
                // place a tile above the physical ceiling.
                if t.mask & window != t.mask
                    || floor + t.height > HEIGHT { continue; }
                let cells = t.cells.map(|(x, dy)| (x, y as i8 + dy));
                if self.pins[p].is_some_and(|pin| pin != cells) { continue; }
                self.plan.slots[p] = Some(cells);
                let next = pair ^ (t.mask << shift);
                free[b] = (next & LOW) as u64;
                free[b + 1] = (next >> 60) as u64;
                if self.tile(free, cuts, available ^ (1 << p)) { return true; }
                self.plan.slots[p] = None;
            }
            if subset == 0 { return false; }
            subset = (subset - 1) & gaps;
        }
    }

    fn restore(&mut self, mut free: Free, cuts: u32, y: usize, left: usize) -> bool {
        if y == self.top {
            return left == 0 && self.tile(free, cuts, ALL);
        }
        let initial = self.plan.start.get(y).copied().unwrap_or(0);
        let pos = y - (self.plan.lines - left);
        let block = y / 6;
        let shift = y % 6 * 10;
        // A survivor must contain the entire initial row. No piece can
        // alter its horizontal positions, even across several clears.
        if self.top - y > left {
            let end = self.target[pos];
            if end & initial == initial {
                let mut next = free;
                next[block] |= u64::from(end ^ initial) << shift;
                if self.restore(next, cuts, y + 1, left) { return true; }
            }
        }
        if left == 0 || pos >= HEIGHT { return false; }
        // Two initially empty, nonadjacent cuts require twenty cells.
        // I supplies at most 4, O/S/Z 2 each, J/L/T 3 each. Their
        // separating survivor cannot have been removed before either cut.
        if left == 1 && self.plan.lines == 2 && initial == 0
            && cuts & (1 << (y - 1)) == 0
            && self.plan.start.get(cuts.trailing_zeros() as usize).copied().unwrap_or(0) == 0 {
            return false;
        }
        free[block] |= u64::from(FULL ^ initial) << shift;
        self.restore(free, cuts | (1 << y), y + 1, left - 1)
    }
}

pub(super) fn each(
    template: &Plan, target: Board, visit: &mut impl FnMut(&Plan) -> bool,
) -> bool {
    if !(1..=3).contains(&template.lines) || target.iter().any(|&row| row >= FULL) {
        return false;
    }
    let size = |b: &Board| b.iter().map(|r| r.count_ones() as usize).sum::<usize>();
    let Some(cost) = (size(&target) + 10 * template.lines).checked_sub(size(&template.start))
        else { return false; };
    if !(4..=28).contains(&cost) || cost % 4 != 0 || (!template.terminal() && cost != 28) {
        return false;
    }
    let height = |b: &Board| b.iter().rposition(|&row| row != 0).map_or(0, |y| y + 1);
    // An initially floating row may itself disappear. Above both occupied
    // heights, an extra empty gap would leave every higher lock unsupported.
    let top = height(&template.start).max(height(&target)) + template.lines;
    let mut pins = template.slots;
    for pin in pins.iter_mut().flatten() { pin.sort_unstable(); }
    let mut scan = Scan {
        visit, pins, target, top, bank: &BANK,
        plan: Plan { slots: [None; KINDS], ..*template },
    };
    scan.restore([0; 6], 0, 0, template.lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demonstrate(rows: &[u16]) -> Board {
        let mut b = [0; HEIGHT];
        b[..rows.len()].copy_from_slice(rows);
        b
    }

    #[test]
    fn indexed_landings_match_a_linear_scan_with_every_gap_and_inventory() {
        // Test the tightest possible window for every tile. Any superset
        // only sets additional footprint bits, so cannot remove a match.
        for (x, groups) in BANK.iter().enumerate() {
            for (gaps, group) in groups.iter().enumerate() {
                for tile in &group.tiles {
                    for window in [tile.mask, tile.mask | 0x82b0_5ff8_203d_8092, u128::MAX] {
                        let mut fits = 0u32;
                        for (i, other) in group.tiles.iter().enumerate() {
                            if other.mask & window == other.mask { fits |= 1 << i; }
                        }
                        for inventory in 0..=ALL {
                            let indexed = group.candidates(window, x, gaps as u32, inventory) & fits;
                            let mut expected = 0u32;
                            for (i, other) in group.tiles.iter().enumerate() {
                                if inventory & (1 << other.piece) != 0
                                    && other.mask & window == other.mask {
                                    expected |= 1 << i;
                                }
                            }
                            assert_eq!(indexed, expected, "x={x} gaps={gaps} inventory={inventory}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn staggered_field_has_distinct_adjacent_restorations() {
        let target = demonstrate(&[921, 257]);
        let plan = Plan { lines: 2, ..Plan::default() };
        let mut diagrams = std::collections::HashSet::new();
        let mut pairs = [0; 3];
        let mut found = 0;
        assert!(!each(&plan, target, &mut |variant| {
            assert!(diagrams.insert(variant.slots));
            let mut rows = [0u16; HEIGHT + 3];
            for &(x, y) in variant.slots.iter().flatten().flatten() {
                let r = &mut rows[y as usize];
                assert_eq!(*r & (1 << x), 0);
                *r |= 1 << x;
            }
            let cuts: Vec<_> = rows.iter().enumerate()
                .filter_map(|(i, &r)| (r == FULL).then_some(i)).collect();
            assert_eq!(cuts.len(), 2);
            assert_eq!(cuts[0] + 1, cuts[1]);
            pairs[cuts[0]] += 1;
            let graph = compile(variant).unwrap();
            if graph[ALL].accepting {
                assert_eq!(graph[ALL].board, target);
                let hits = accepted(&verify(&graph)[E], Modes::Both);
                if count(&hits) > 0 {
                    assert_eq!(count(&hits), 1440);
                    found += 1;
                }
            }
            false
        }));
        assert_eq!(pairs, [9, 12, 0]);
        assert_eq!(found, 1);
    }

    #[test]
    fn nonadjacent_cuts_and_unused_pins_in_a_terminal_bag() {
        let mut plan = Plan {
            start: demonstrate(&[FULL ^ 15, 0, FULL ^ 3]),
            progress: 38, lines: 2, ..Plan::default()
        };
        plan.slots[0] = Some([(0, 0), (1, 0), (2, 0), (3, 0)]);
        plan.slots[1] = Some([(0, 1), (0, 2), (1, 1), (1, 2)]);
        let expected = plan.slots;
        plan.slots[2] = Some([(5, 5), (6, 5), (6, 6), (7, 5)]);
        let field = demonstrate(&[3]);
        assert!(each(&plan, field, &mut |v| v.slots == expected));
        plan.slots[0] = Some([(0, 6), (1, 6), (2, 6), (3, 6)]);
        assert!(!each(&plan, field, &mut |v| v.slots[0].is_some()));
    }

    #[test]
    fn lifting_can_reach_label_24_after_a_lower_cut() {
        // The T occupies physical rows 21..23 after label 21 was erased.
        // A blanket logical y < 24 filter would lose this geometry.
        let mut plan = Plan { progress: 38, lines: 2, ..Plan::default() };
        plan.start[21] = FULL ^ 15;
        plan.start[23] = FULL ^ 3;
        plan.slots[0] = Some([(0, 21), (1, 21), (2, 21), (3, 21)]);
        plan.slots[2] = Some([(0, 22), (0, 23), (0, 24), (1, 23)]);
        let mut target = [0; HEIGHT];
        target[21] = 1;
        target[22] = 1;
        assert!(each(&plan, target, &mut |v| v.slots == plan.slots));
    }

    #[test]
    fn floating_start_can_clear_above_the_surviving_field() {
        let mut plan = Plan { progress: 39, lines: 1, ..Plan::default() };
        plan.start[0] = 127;
        plan.start[18] = FULL ^ 15;
        let mut seen = 0;
        assert!(each(&plan, demonstrate(&[127]), &mut |v| {
            seen += 1;
            assert_eq!(v.slots[0], Some([(0, 18), (1, 18), (2, 18), (3, 18)]));
            true
        }));
        assert_eq!(seen, 1);
    }
}
