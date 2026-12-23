//! Negative-only predicates on the selected rows of one geometric candidate.
//!
//! Future rows are relaxed, not solved. A pass never certifies a physical
//! order, a kick, a queue, coverage, or execution multiplicity.

use super::{GeometryCatalog, MAX_BOARD64_PIECES};

#[cfg(test)]
pub(super) use super::super::prefix_dependency::selected_compact_prefix_stalls as selected_prefix_stalls;

/// Before the first clear every lock has the original row frame. Give all
/// unselected cells to the initial board and close selected locks under every
/// possible supporter. Failure to fill any target row is a negative proof.
pub(super) fn selected_first_clear_stalls(catalog: &GeometryCatalog, rows: &[u32]) -> bool {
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
