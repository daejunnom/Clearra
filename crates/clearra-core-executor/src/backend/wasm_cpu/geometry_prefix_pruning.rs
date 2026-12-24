//! Negative-only predicates on the selected rows of one geometric candidate.
//!
//! Future rows are relaxed, not solved. A pass never certifies a physical
//! order, a kick, a queue, coverage, or execution multiplicity.

use super::super::prefix_dependency::{DependencyCatalog, PrefixDependencies};
use super::{GeometryCatalog, MAX_BOARD64_PIECES};

#[cfg(test)]
pub(super) use super::super::prefix_dependency::selected_compact_prefix_stalls as selected_prefix_stalls;

/// The same acyclic row relation as PrefixDependencies. For up to seven
/// rows each byte can hold one row's reflexive transitive closure and a
/// spare high bit. Keep a word per depth on this DFS path, so removing a
/// suffix never needs to reconstruct paths through earlier placements.
#[derive(Clone, Copy, Debug)]
pub(super) struct Dependencies {
    closure: [u64; MAX_BOARD64_PIECES + 1],
    depth: usize,
    general: PrefixDependencies,
}

impl Default for Dependencies {
    fn default() -> Self {
        Self {
            closure: [0x0040_2010_0804_0201; MAX_BOARD64_PIECES + 1],
            depth: 0,
            general: PrefixDependencies::default(),
        }
    }
}

impl Dependencies {
    #[inline]
    pub(super) fn restore_orders(&mut self, catalog: &GeometryCatalog, rows: &[u32], depth: u8) {
        self.closure[0] = u64::from(super::ALL_ORDERS);
        self.depth = self.depth.min(usize::from(depth));
        while self.depth < usize::from(depth) {
            self.append_order(catalog, rows[self.depth]);
        }
    }

    #[inline]
    pub(super) fn append_order(&mut self, catalog: &GeometryCatalog, row: u32) {
        let choices = super::row_orders(
            u32::from(catalog.skeleton_occupied_rows(row)),
            catalog.completed_rows(),
        );
        self.closure[self.depth + 1] = self.closure[self.depth] & u64::from(choices);
        self.depth += 1;
    }

    #[inline]
    pub(super) fn orders(&self) -> u32 {
        self.closure[self.depth] as u32
    }

    #[inline]
    fn packed(catalog: &GeometryCatalog) -> bool {
        #[cfg(feature = "local-search-ab")]
        {
            static RESCAN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *RESCAN.get_or_init(|| std::env::var_os("CLEARRA_AB_RESCAN_PREFIX").is_some()) {
                return false;
            }
        }
        catalog.height() <= 7
    }

    #[inline]
    pub fn restore(&mut self, catalog: &GeometryCatalog, rows: &[u32], depth: u8) {
        if !Self::packed(catalog) {
            self.general.restore(catalog, rows, depth);
            return;
        }
        self.depth = self.depth.min(usize::from(depth));
        while self.depth < usize::from(depth) {
            self.append_packed(catalog, rows);
        }
    }

    #[inline]
    pub fn append(&mut self, catalog: &GeometryCatalog, rows: &[u32]) {
        if Self::packed(catalog) {
            self.append_packed(catalog, rows);
        } else {
            self.general.append(catalog, rows);
        }
    }

    #[inline]
    pub fn stalled(&self) -> bool {
        self.closure[self.depth] == u64::MAX || self.general.stalled()
    }

    #[inline]
    fn append_packed(&mut self, catalog: &GeometryCatalog, rows: &[u32]) {
        let current = self.closure[self.depth];
        let (occupied, gaps) = catalog.deletion_edges(rows[self.depth]);
        self.depth += 1;
        self.closure[self.depth] = if gaps == 0 || current == u64::MAX {
            current
        } else if gaps & !catalog.completed_rows() != 0 {
            u64::MAX
        } else {
            Self::extend(current, u64::from(occupied), gaps)
        };
    }

    #[inline]
    fn extend(current: u64, occupied: u64, mut gaps: u32) -> u64 {
        // Every new edge goes from an occupied row to every gap. A cycle
        // exists iff some gap already reaches an occupied row. Otherwise
        // every new path uses exactly one new edge.
        let mut destinations = 0;
        while gaps != 0 {
            destinations |= (current >> (8 * gaps.trailing_zeros())) & 0xff;
            if destinations & occupied != 0 {
                return u64::MAX;
            }
            gaps &= gaps - 1;
        }
        // In each lane 0..127 + 127 sets the high bit iff the intersection
        // is nonempty. No carry into the neighboring byte is possible.
        const ONES: u64 = 0x0101_0101_0101_0101;
        let hits = current & (occupied * ONES);
        let sources = ((hits + 0x7f7f_7f7f_7f7f_7f7f) >> 7) & ONES;
        current | (sources * destinations)
    }
}

/// The split seed may start inside a prefix. Cache only this enumerator's
/// current path, never a copy per pending task or per solution. Entries
/// are cumulative so a sibling can discard the old suffix in constant time.
#[derive(Clone, Copy, Debug, Default)]
struct Level {
    // Bit d rules out having cleared exactly the six-bit row set d.
    #[cfg(feature = "placement-dependency-pc")]
    forbidden: u64,
    selected: u64,
    support: u64,
    grounded: u64,
    occupied: u16,
    required: u16,
    touched: u16,
    gapped: u16,
    pending: u16,
    passed: bool,
}

#[derive(Debug, Default)]
pub(super) struct Grounding {
    levels: [Level; MAX_BOARD64_PIECES + 1],
    depth: usize,
}

impl Grounding {
    // Zero is reserved for a path without a complete dependency record.
    // The empty deletion set is always allowed. The intersection is
    // independent of the order in which the leaf's ids will be sorted.
    #[cfg(feature = "placement-dependency-pc")]
    pub(super) fn clear_frames(&self, depth: usize) -> u64 {
        if self.depth == depth && self.levels[depth].passed {
            !self.levels[depth].forbidden
        } else {
            0
        }
    }

    pub fn truncate(&mut self, depth: u8) {
        self.depth = self.depth.min(usize::from(depth));
    }

    pub fn stalls(&mut self, catalog: &GeometryCatalog, rows: &[u32]) -> bool {
        #[cfg(feature = "local-search-ab")]
        {
            static FIRST_ONLY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *FIRST_ONLY.get_or_init(|| std::env::var_os("CLEARRA_AB_FIRST_CLEAR_ONLY").is_some())
            {
                return first_clear_only(catalog, rows);
            }
        }
        self.grounded_closure_stalls(catalog, rows)
    }

    /// A first clear alone need not free the locks that remain. A lock
    /// needs all of its gap rows cleared and a possible supporter. Give
    /// every unselected cell to the board and retain even the cells of
    /// deleted rows. This only overestimates what any real order can use.
    fn grounded_closure_stalls(&mut self, catalog: &GeometryCatalog, rows: &[u32]) -> bool {
        let width = u32::from(catalog.width());
        let height = u32::from(catalog.height());
        let completed = catalog.completed_rows() as u16;
        if rows.is_empty()
            || rows.len() > MAX_BOARD64_PIECES
            || completed == 0
            || width == 0
            || width >= 64
            || !(1..=16).contains(&height)
            || width * height > 64
        {
            return false;
        }
        let floor = (1_u64 << width) - 1;
        #[cfg(feature = "local-search-ab")]
        let reuse = {
            static REGROUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            !*REGROUND.get_or_init(|| std::env::var_os("CLEARRA_AB_REGROUND_PREFIX").is_some())
        };
        #[cfg(not(feature = "local-search-ab"))]
        let reuse = true;
        while self.depth < rows.len() {
            let previous = self.levels[self.depth];
            let id = rows[self.depth];
            let Some(row) = catalog.try_skeleton(id) else {
                return false;
            };
            if row.cells.count_ones() != 4
                || row.cells & !(catalog.required_cells() & !previous.selected) != 0
            {
                return false;
            }
            let (touches, mut gaps) = catalog.deletion_edges(id);
            // Within this relaxation locks never remove their supporters.
            // A gapless lock on the floor or supported by a proven chain
            // can be placed before the remaining locks in every descendant.
            // An unselected cell is a valid supporter for this step only.
            let support = row.cells >> width;
            let fixed = previous.grounded | catalog.initial_board();
            let selected = previous.selected | row.cells;
            let anchored = reuse && gaps == 0 && (row.cells & floor != 0 || support & fixed != 0);
            // Placing the new lock first restores the exact optimistic
            // board used by the previous witness. A split seed may have
            // skipped this witness, in which case run the closure below.
            let passed = reuse
                && previous.passed
                && gaps == 0
                && (anchored || support & (catalog.required_cells() & !selected) != 0);
            let mut level = Level {
                #[cfg(feature = "placement-dependency-pc")]
                forbidden: previous.forbidden,
                selected,
                support,
                grounded: if anchored { fixed | row.cells } else { fixed },
                occupied: touches as u16,
                required: gaps as u16,
                touched: if anchored {
                    previous.touched
                } else {
                    previous.touched | touches as u16
                },
                gapped: previous.gapped,
                pending: if anchored {
                    previous.pending
                } else {
                    previous.pending | (1 << self.depth)
                },
                passed,
            };
            if gaps != 0 {
                level.gapped |= 1 << self.depth;
                #[cfg(feature = "placement-dependency-pc")]
                if height == 6 && width == 10 {
                    use super::super::prefix_dependency::deletion_supersets;
                    // A deleted owned row implies a placed lock, hence
                    // every gap of that lock must have cleared already.
                    let unplaced = deletion_supersets(level.occupied).reverse_bits();
                    level.forbidden |= !(unplaced | deletion_supersets(level.required));
                }
                // Skip mandatory gaps from top to bottom, even consecutive
                // ones. A real supporter may be lower if other rows cleared,
                // but each such intervening row must have been filled first.
                while gaps != 0 {
                    let y = 31 - gaps.leading_zeros();
                    gaps ^= 1 << y;
                    let band = level.support & (floor << (width * y));
                    level.support = (level.support ^ band) | (band >> width);
                }
            }
            self.depth += 1;
            self.levels[self.depth] = level;
        }

        let top = self.levels[rows.len()];
        if top.passed {
            return false;
        }
        let mut board = top.grounded | (catalog.required_cells() & !top.selected);
        let mut blocked = !completed | top.touched;
        let rectangular = completed == (u16::MAX >> (16 - height));
        let mut pending = top.pending;
        while pending != 0 {
            // Once no pending lock has gaps in a full rectangle, a lowest
            // unfilled cell always provides a grounded next lock.
            if rectangular && pending & top.gapped == 0 {
                break;
            }
            let mut scan = pending;
            let mut next = 0_u16;
            let mut unavailable = !completed;
            while scan != 0 {
                let i = scan.trailing_zeros() as usize;
                scan &= scan - 1;
                let op = &self.levels[i + 1];
                let cells = op.selected ^ self.levels[i].selected;
                if op.required & blocked == 0 && (cells & floor != 0 || op.support & board != 0) {
                    board |= cells;
                } else {
                    next |= 1 << i;
                    unavailable |= op.occupied;
                }
            }
            if pending == next {
                return true;
            }
            pending = next;
            blocked = unavailable;
        }
        self.levels[rows.len()].passed = true;
        false
    }
}

#[cfg(test)]
pub(super) fn selected_first_clear_stalls(catalog: &GeometryCatalog, rows: &[u32]) -> bool {
    Grounding::default().stalls(catalog, rows)
}

#[cfg(any(test, feature = "local-search-ab"))]
/// Before the first clear every lock has the original row frame. Give all
/// unselected cells to the initial board and close selected locks under every
/// possible supporter. Failure to fill any target row is a negative proof.
fn first_clear_only(catalog: &GeometryCatalog, rows: &[u32]) -> bool {
    let width = usize::from(catalog.width());
    let height = usize::from(catalog.height());
    if rows.is_empty()
        || rows.len() > MAX_BOARD64_PIECES
        || width == 0
        || height == 0
        || height > 16
        || width * height > 64
    {
        return false;
    }
    let completed = catalog.completed_rows() as u16;
    if completed == 0 {
        return false;
    }
    let floor = u64::MAX >> (64 - width);
    let mut board = catalog.initial_board() | catalog.required_cells();
    let mut cells = [0_u64; MAX_BOARD64_PIECES];
    let mut pending = 0_u16;
    let mut blocked = 0_u16;
    let mut touched = 0_u16;
    for (operation, &id) in rows.iter().enumerate() {
        let Some(row) = catalog.try_skeleton(id) else {
            return false;
        };
        if row.cells.count_ones() != 4 || row.cells & !(board & !catalog.initial_board()) != 0 {
            return false;
        }
        board ^= row.cells;
        let occupied = catalog.skeleton_occupied_rows(id);
        touched |= occupied;
        // At frame zero no row shifts or disappears. A skeleton with no
        // missing local rows instantiates at its original cells.
        if catalog.realization_requirement_is_satisfied(id, 0) {
            cells[operation] = row.cells;
            pending |= 1 << operation;
        } else {
            blocked |= occupied;
        }
    }
    if completed & !touched != 0 {
        return false;
    }

    // All cells outside selected locks are optimistic supporters. A lock
    // can supply the next one immediately. The board only grows, so repeat
    // until no remaining lock has a supporter. No cell-to-owner transpose
    // or explicit supporter graph is needed.
    while pending != 0 {
        let before = pending;
        let mut scan = pending;
        let mut unavailable = blocked;
        while scan != 0 {
            let i = scan.trailing_zeros() as usize;
            scan &= scan - 1;
            let mask = cells[i];
            if mask & floor != 0 || mask.checked_shr(width as u32).unwrap_or(0) & board != 0 {
                board |= mask;
                pending &= !(1 << i);
            } else {
                unavailable |= catalog.skeleton_occupied_rows(rows[i]);
            }
        }
        if completed & !unavailable != 0 {
            return false;
        }
        if before == pending {
            return true;
        }
    }
    completed & !blocked == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use clearra_core_domain::piece::piece_kind::PieceKind::{I, O};

    #[test]
    fn packed_closure_matches_rescans_after_seed_replay_and_branch_changes() {
        // Include every possible occupied-row mask at height seven. The
        // geometry of a lock is otherwise irrelevant to the row relation.
        struct Masks;
        impl DependencyCatalog for Masks {
            fn occupied(&self, id: u32) -> u32 {
                id
            }
            fn completable(&self) -> u32 {
                127
            }
        }
        for a in 1..=127 {
            for b in 1..=127 {
                let mut old = PrefixDependencies::default();
                let mut packed = Dependencies::default().closure[0];
                let rows = [a, b, 0b010_1000, 0b001_0010, 0b100_0001];
                for &row in &rows {
                    old.append(&Masks, &rows);
                    let (_, gaps) = Masks.deletion_edges(row);
                    packed = Dependencies::extend(packed, u64::from(row), gaps);
                    assert_eq!(old.stalled(), packed == u64::MAX, "{a}, {b}");
                    if old.stalled() {
                        break;
                    }
                }
            }
        }

        for height in [7, 8] {
            let full = (1_u64 << (4 * height)) - 1;
            let catalog =
                GeometryCatalog::compile_for_required_cells_on_dimensions(4, height, 0, full)
                    .unwrap();
            let rows = [0x0303, 0xc0c0, 0x00cc].map(|cells| catalog.skeleton_id(O, cells).unwrap());
            let mut path = Dependencies::default();
            path.restore(&catalog, &rows, 2);
            assert!(path.stalled());
            path.restore(&catalog, &rows, 1);
            assert!(!path.stalled());
            path.append(&catalog, &[rows[0], rows[2]]);
            assert!(!path.stalled());
        }
    }

    #[test]
    fn optimistic_support_is_not_reused_after_the_supporter_is_selected() {
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(4, 4, 0, 0xffff).unwrap();
        let rows = [(I, 0x000f), (I, 0x0f00), (O, 0x3030), (O, 0xc0c0)]
            .map(|(kind, cells)| catalog.skeleton_id(kind, cells).unwrap());
        let mut path = Grounding::default();
        for depth in 1..=3 {
            assert!(!path.grounded_closure_stalls(&catalog, &rows[..depth]));
        }
        assert!(path.grounded_closure_stalls(&catalog, &rows));
        path.truncate(2);
        let valid = [rows[0], rows[1], catalog.skeleton_id(I, 0x00f0).unwrap()];
        assert!(!path.grounded_closure_stalls(&catalog, &valid));
    }

    #[test]
    fn grounded_closure_catches_a_stall_after_a_free_first_clear() {
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(4, 4, 0, 0xffff).unwrap();
        // The bottom I can clear. The middle I needs one O underneath,
        // but both Os require that middle row to be cleared first.
        let rows = [(O, 0x3030), (O, 0xc0c0), (I, 0x0f00), (I, 0x000f)]
            .map(|(kind, cells)| catalog.skeleton_id(kind, cells).unwrap());
        for selected in [&rows[..3], &rows[..]] {
            assert!(!selected_prefix_stalls(&catalog, selected));
            assert!(!first_clear_only(&catalog, selected));
            assert!(Grounding::default().grounded_closure_stalls(&catalog, selected));
        }
    }

    #[cfg(feature = "placement-dependency-pc")]
    #[test]
    fn clear_frames_match_all_deletion_sets_after_branch_replacement() {
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, 6, 0, (1_u64 << 60) - 1)
                .unwrap();
        let mut path = Grounding::default();
        let common = catalog.skeleton_id(O, 3 | (3 << 20)).unwrap();
        for top in [5, 1, 3, 2] {
            let next = catalog.skeleton_id(O, 12 | (12 << (10 * top))).unwrap();
            path.truncate(1);
            assert_eq!(path.clear_frames(2), 0);
            assert!(!path.grounded_closure_stalls(&catalog, &[common, next]));
            let actual = path.clear_frames(2);
            for d in 0..64u16 {
                let legal = [2, top].into_iter().all(|hi| {
                    // These O locks occupy the floor and row hi.
                    let gaps = (1 << hi) - 2;
                    d & (1 | (1 << hi)) == 0 || d & gaps == gaps
                });
                assert_eq!(actual & (1 << d) != 0, legal, "top={top}, d={d}");
            }
        }
    }

    #[test]
    fn sibling_replaces_all_cached_facts_after_the_common_prefix() {
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(4, 4, 0, 0xffff).unwrap();
        let stalled = [(I, 0x000f), (O, 0x3030), (O, 0xc0c0), (I, 0x0f00)]
            .map(|(kind, cells)| catalog.skeleton_id(kind, cells).unwrap());
        let valid =
            [0x000f, 0x00f0, 0x0f00, 0xf000].map(|cells| catalog.skeleton_id(I, cells).unwrap());
        let mut path = Grounding::default();
        assert!(path.grounded_closure_stalls(&catalog, &stalled));
        path.truncate(1);
        assert!(!path.grounded_closure_stalls(&catalog, &valid));
        path.truncate(0);
        assert!(path.grounded_closure_stalls(&catalog, &stalled));
    }

    #[test]
    fn grounded_closure_handles_the_highest_compact_row_and_consecutive_gaps() {
        // The two right columns support each successive horizontal I.
        // Clearing rows 1..14 joins both halves of the last O.
        let initial = 12 | (12_u64 << 60);
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(4, 16, initial, !initial)
                .unwrap();
        let mut rows = vec![catalog.skeleton_id(O, 3 | (3_u64 << 60)).unwrap()];
        rows.extend((1..15).map(|y| catalog.skeleton_id(I, 15_u64 << (y * 4)).unwrap()));
        let mut grounding = Grounding::default();
        assert!(!grounding.grounded_closure_stalls(&catalog, &rows));
        assert_eq!(grounding.levels[1].required, 0x7ffe);
        assert_eq!(grounding.levels[1].support, 3);
        rows.push(u32::MAX);
        assert!(!grounding.grounded_closure_stalls(&catalog, &rows));
    }

    #[test]
    fn grounded_closure_keeps_all_four_by_four_grounded_orders_and_their_subsets() {
        // Independent oracle. Actually remove completed rows and test the
        // projected target against the projected board, with no kick filter.
        fn compress(cells: u64, deleted: u16) -> u64 {
            let mut compact = 0;
            for y in (0..4).rev() {
                if deleted & (1 << y) == 0 {
                    compact = (compact << 4) | ((cells >> (4 * y)) & 15);
                }
            }
            compact
        }
        fn visit(
            catalog: &GeometryCatalog,
            board: u64,
            path: &mut Vec<u32>,
            seen: &mut [usize; 2],
        ) {
            if board == 0xffff {
                let gapped = path
                    .iter()
                    .any(|&id| !catalog.realization_requirement_is_satisfied(id, 0));
                seen[usize::from(gapped)] += 1;
                for subset in 1..16 {
                    let mut selected = [0; 4];
                    let mut n = 0;
                    for (i, &id) in path.iter().enumerate() {
                        if subset & (1 << i) != 0 {
                            selected[n] = id;
                            n += 1;
                        }
                    }
                    assert!(!Grounding::default().grounded_closure_stalls(catalog, &selected[..n]));
                }
                return;
            }
            let mut deleted = 0;
            for y in 0..4 {
                if (board >> (4 * y)) & 15 == 15 {
                    deleted |= 1 << y;
                }
            }
            let support = (compress(board, deleted) << 4) | 15;
            for id in 0..catalog.skeleton_count() as u32 {
                let cells = catalog.skeleton(id).cells;
                if cells & board == 0
                    && catalog.realization_requirement_is_satisfied(id, deleted)
                    && compress(cells, deleted) & support != 0
                {
                    path.push(id);
                    visit(catalog, board | cells, path, seen);
                    path.pop();
                }
            }
        }
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(4, 4, 0, 0xffff).unwrap();
        let mut seen = [0; 2];
        visit(&catalog, 0, &mut Vec::new(), &mut seen);
        assert!(seen.into_iter().all(|n| n > 0));
    }
}
