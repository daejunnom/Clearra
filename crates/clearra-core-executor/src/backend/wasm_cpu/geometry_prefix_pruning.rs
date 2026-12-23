//! Negative-only predicates on the selected rows of one geometric candidate.
//!
//! Future rows are relaxed, not solved. A pass never certifies a physical
//! order, a kick, a queue, coverage, or execution multiplicity.

use super::{GeometryCatalog, MAX_BOARD64_PIECES};

#[cfg(test)]
pub(super) use super::super::prefix_dependency::selected_compact_prefix_stalls as selected_prefix_stalls;

/// The split seed may start inside a prefix. Cache only this enumerator's
/// current path, never a copy per pending task or per solution. Entries
/// are cumulative so a sibling can discard the old suffix in constant time.
#[derive(Clone, Copy, Debug, Default)]
struct Level {
    selected: u64,
    support: u64,
    occupied: u16,
    required: u16,
    touched: u16,
    gapped: u16,
}

#[derive(Debug, Default)]
pub(super) struct Grounding {
    levels: [Level; MAX_BOARD64_PIECES + 1],
    depth: usize,
}

impl Grounding {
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
        use super::super::prefix_dependency::DependencyCatalog;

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
            let mut level = Level {
                selected: previous.selected | row.cells,
                support: row.cells >> width,
                occupied: touches as u16,
                required: gaps as u16,
                touched: previous.touched | touches as u16,
                gapped: previous.gapped,
            };
            if gaps != 0 {
                level.gapped |= 1 << self.depth;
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
        let mut board = catalog.initial_board() | (catalog.required_cells() & !top.selected);
        let mut blocked = !completed | top.touched;
        let rectangular = completed == (u16::MAX >> (16 - height));
        let mut pending = u16::MAX >> (16 - rows.len());
        while pending != 0 {
            // Once no pending lock has gaps in a full rectangle, a lowest
            // unfilled cell always provides a grounded next lock.
            if rectangular && pending & top.gapped == 0 {
                return false;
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
