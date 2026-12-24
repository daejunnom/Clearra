//! A negative-only ILC dependency closure for every supported field height.
//!
//! Unselected operations are optimistically already present. A completed
//! target row can be deleted once all its selected contributors have been
//! placed. Every real placement order is contained in this relaxation, so a
//! stalled closure proves impossibility. Success provides no movement,
//! grounding, queue, coverage, or execution-multiplicity evidence.

use super::{
    catalog::GeometryCatalog, extended_inverse_catalog::ExtendedInverseCatalog, MAX_BOARD64_PIECES,
};

const MAX_OPERATIONS: usize = 60;

#[cfg(feature = "placement-dependency-pc")]
#[inline]
pub(super) fn deletion_supersets(rows: u16) -> u64 {
    // Bit d stands for the board after deleting exactly the original rows d.
    // Each column of this table marks all deletion sets containing that row.
    const CONTAINING: [u64; 6] = [
        0xaaaa_aaaa_aaaa_aaaa,
        0xcccc_cccc_cccc_cccc,
        0xf0f0_f0f0_f0f0_f0f0,
        0xff00_ff00_ff00_ff00,
        0xffff_0000_ffff_0000,
        0xffff_ffff_0000_0000,
    ];

    const TABLE: [u64; 64] = {
        let mut table = [u64::MAX; 64];
        let mut mask = 1usize;
        while mask < table.len() {
            table[mask] = table[mask & (mask - 1)] & CONTAINING[mask.trailing_zeros() as usize];
            mask += 1;
        }
        table
    };
    TABLE[usize::from(rows)]
}

#[cfg(test)]
pub(super) fn selected_compact_prefix_stalls(catalog: &GeometryCatalog, rows: &[u32]) -> bool {
    compact_dependency_stalls(catalog, rows, Some(catalog.completed_rows()))
}

/// A complete candidate has no future contributors. Keep the original
/// candidate relaxation: only rows touched by its operations can disappear.
/// A prefix instead gives every unselected cell to the optimistic board.
pub(super) fn complete_compact_candidate_stalls(catalog: &GeometryCatalog, rows: &[u32]) -> bool {
    compact_dependency_stalls(catalog, rows, None)
}

fn compact_dependency_stalls(
    catalog: &GeometryCatalog,
    rows: &[u32],
    completed_target_rows: Option<u32>,
) -> bool {
    if rows.is_empty() || rows.len() > MAX_BOARD64_PIECES {
        return false;
    }
    dependency_closure_stalls(
        rows,
        completed_target_rows,
        |id| {
            catalog
                .try_skeleton(id)
                .map(|_| u32::from(catalog.skeleton_occupied_rows(id)))
        },
        |id, deleted| catalog.realization_requirement_is_satisfied(id, deleted as u16),
    )
}

pub(super) trait DependencyCatalog {
    fn occupied(&self, id: u32) -> u32;
    fn completable(&self) -> u32;

    // Connected tetrominoes have consecutive local rows. Every rotation of
    // one skeleton needs exactly the gaps between its two extreme rows.
    fn deletion_edges(&self, id: u32) -> (u32, u32) {
        let occupied = self.occupied(id);
        let through_top = u32::MAX >> occupied.leading_zeros();
        (occupied, through_top & !(occupied - 1) & !occupied)
    }
}

impl DependencyCatalog for GeometryCatalog {
    fn occupied(&self, id: u32) -> u32 {
        u32::from(self.skeleton_occupied_rows(id))
    }

    fn completable(&self) -> u32 {
        self.completed_rows()
    }
}

impl DependencyCatalog for ExtendedInverseCatalog {
    fn occupied(&self, id: u32) -> u32 {
        self.skeleton_occupied_rows(id)
    }

    fn completable(&self) -> u32 {
        self.completed_rows()
    }
}

/// Reversible row dependencies for one depth-first traversal. An operation
/// touching rows O and requiring gaps G adds every edge O -> G. A prefix
/// stalls iff it needs a non-completable row or the graph has a cycle.
/// Keep only positions with edges. The enumerator already owns the row IDs.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PrefixDependencies {
    active: u64,
    depth: u8,
    stalled_at: Option<u8>,
}

impl PrefixDependencies {
    pub fn stalled(&self) -> bool {
        self.stalled_at.is_some()
    }

    /// A split branch may start partway through a prefix. Replay that seed
    /// once. All later task pops only undo a suffix of the same DFS path.
    pub fn restore(&mut self, catalog: &impl DependencyCatalog, rows: &[u32], depth: u8) {
        if self.depth > depth {
            self.active &= (1_u64 << depth) - 1;
            self.stalled_at = self.stalled_at.filter(|&at| at <= depth);
            self.depth = depth;
        }
        while self.depth < depth {
            self.append(catalog, rows);
        }
    }

    pub fn append(&mut self, catalog: &impl DependencyCatalog, rows: &[u32]) {
        let position = self.depth;
        self.depth += 1;
        if self.stalled() {
            return;
        }
        let (occupied, gaps) = catalog.deletion_edges(rows[usize::from(position)]);
        if gaps == 0 {
            return;
        }
        if gaps & !catalog.completable() != 0 || self.reaches(catalog, rows, gaps, occupied) {
            self.stalled_at = Some(self.depth);
        } else {
            self.active |= 1_u64 << position;
        }
    }

    // A previously acyclic prefix can only become cyclic if a new gap
    // already depends (possibly transitively) on a new occupied row.
    fn reaches(
        &self,
        catalog: &impl DependencyCatalog,
        rows: &[u32],
        mut needed: u32,
        target: u32,
    ) -> bool {
        let mut remaining = self.active;
        while remaining != 0 {
            let before = needed;
            let mut pending = remaining;
            while pending != 0 {
                let position = pending.trailing_zeros() as usize;
                pending &= pending - 1;
                let (occupied, gaps) = catalog.deletion_edges(rows[position]);
                if needed & occupied != 0 {
                    needed |= gaps;
                    if needed & target != 0 {
                        return true;
                    }
                    remaining &= !(1_u64 << position);
                }
            }
            if needed == before {
                break;
            }
        }
        false
    }
}

pub(super) fn selected_full_height_prefix_stalls(
    catalog: &ExtendedInverseCatalog,
    rows: &[u32],
) -> bool {
    if rows.is_empty() || rows.len() > MAX_OPERATIONS {
        return false;
    }
    dependency_closure_stalls(
        rows,
        Some(catalog.completed_rows()),
        |id| {
            catalog
                .skeletons()
                .get(id as usize)
                .map(|_| catalog.skeleton_occupied_rows(id))
        },
        |id, deleted| catalog.realization_requirement_is_satisfied(id, deleted),
    )
}

// A row is blocked iff some unplaced operation touches it. Accumulate these
// masks directly, without transposing the operations into a per-row table.
// The first pass places everything requiring no deletions. A larger deleted
// set can only enable more operations. An unchanged one proves a stall.
fn dependency_closure_stalls(
    rows: &[u32],
    completed_rows: Option<u32>,
    occupied_rows: impl Fn(u32) -> Option<u32>,
    requirement_is_satisfied: impl Fn(u32, u32) -> bool,
) -> bool {
    let mut remaining = u64::MAX >> (64 - rows.len());
    let mut deleted = 0;
    let mut touched = 0;
    loop {
        let mut blocked = 0;
        let mut pending = remaining;
        while pending != 0 {
            let index = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            let id = rows[index];
            let Some(occupied) = occupied_rows(id) else {
                return false;
            };
            touched |= occupied;
            if requirement_is_satisfied(id, deleted) {
                remaining &= !(1_u64 << index);
            } else {
                blocked |= occupied;
            }
        }
        if remaining == 0 {
            return false;
        }
        let next = completed_rows.unwrap_or(touched) & !blocked;
        if next == deleted {
            return true;
        }
        deleted = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::wasm_cpu::extended_board::ExtendedBoard;
    use clearra_core_domain::piece::piece_kind::PieceKind;
    use clearra_problem::BuildProbabilityField;

    fn shifted(mask: u64, offset: u8) -> ExtendedBoard {
        let mut result = ExtendedBoard::EMPTY;
        for cell in 0..40 {
            if mask & (1_u64 << cell) != 0 {
                result.insert(cell + u16::from(offset) * 10);
            }
        }
        result
    }

    #[test]
    fn compact_completion_and_prefix_keep_distinct_partial_row_domains() {
        // The unrestricted graph catalog permits a gapped O and an ordinary
        // O contributing to its gap. The old whole-candidate relaxation
        // considers touched rows. A prefix checks actual target completion.
        let cells = [3 | (3 << 20), (12 << 10) | (12 << 20)];
        let required = cells[0] | cells[1];
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, 4, 0, required).unwrap();
        let rows = cells.map(|mask| catalog.skeleton_id(PieceKind::O, mask).unwrap());
        assert!(!complete_compact_candidate_stalls(&catalog, &rows));
        assert!(selected_compact_prefix_stalls(&catalog, &rows));
        // Giving the unselected operation to the optimistic board can
        // satisfy a full target row only in the prefix case.
        let initial = ((1_u64 << 40) - 1) & !required;
        let full =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, 4, initial, required)
                .unwrap();
        let gapped = full.skeleton_id(PieceKind::O, cells[0]).unwrap();
        assert!(!selected_compact_prefix_stalls(&full, &[gapped]));
        assert!(complete_compact_candidate_stalls(&full, &[gapped]));
    }

    #[test]
    fn shared_prefix_dependency_preserves_valid_and_cyclic_fields_across_words() {
        for (cells, cyclic) in [
            ([3 | (3 << 10), (12 << 20) | (12 << 30)], false),
            // The first O needs row 1 cleared, but the second O contributes
            // to row 1 and itself needs row 2, which contains the first O.
            ([3 | (3 << 20), (12 << 10) | (12 << 30)], true),
        ] {
            let required = cells[0] | cells[1];
            let initial = ((1_u64 << 40) - 1) & !required;
            let compact =
                GeometryCatalog::compile_for_required_cells_on_dimensions(10, 4, initial, required)
                    .unwrap();
            let compact_rows = cells.map(|cells| compact.skeleton_id(PieceKind::O, cells).unwrap());
            for (height, offset) in [(7, 0), (7, 3), (13, 9), (24, 20)] {
                let field = BuildProbabilityField::from_words_preserving_height(
                    height,
                    shifted(initial, offset).words(),
                    shifted(required, offset).words(),
                )
                .unwrap();
                let full = ExtendedInverseCatalog::compile(field).unwrap();
                let full_rows = cells.map(|cells| {
                    full.skeletons()
                        .iter()
                        .position(|row| {
                            row.piece == PieceKind::O && row.cells == shifted(cells, offset)
                        })
                        .unwrap() as u32
                });
                for selected in [vec![], vec![0], vec![1], vec![0, 1]] {
                    let compact_rows = selected
                        .iter()
                        .map(|&index| compact_rows[index])
                        .collect::<Vec<_>>();
                    let full_rows = selected
                        .iter()
                        .map(|&index| full_rows[index])
                        .collect::<Vec<_>>();
                    let expected = cyclic && selected.len() == 2;
                    let mut prefix = PrefixDependencies::default();
                    prefix.restore(&full, &full_rows, full_rows.len() as u8);
                    assert_eq!(prefix.stalled(), expected);
                    prefix.restore(&full, &full_rows, 0);
                    assert!(!prefix.stalled());
                    assert_eq!(
                        selected_compact_prefix_stalls(&compact, &compact_rows),
                        expected
                    );
                    assert_eq!(
                        selected_full_height_prefix_stalls(&full, &full_rows),
                        expected,
                        "height={height}, offset={offset}, cyclic={cyclic}, selected={selected:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn shared_prefix_dependency_handles_sixty_operations_and_high_rows() {
        for (first_row, second_row) in [(0, 1), (20, 23)] {
            let rows: [u32; 60] = std::array::from_fn(|index| index as u32);
            let completed = (1_u32 << first_row) | (1_u32 << second_row);
            for cyclic in [false, true] {
                assert_eq!(
                    dependency_closure_stalls(
                        &rows,
                        Some(completed),
                        |operation| Some(
                            1 << if operation == 59 {
                                first_row
                            } else {
                                second_row
                            }
                        ),
                        |operation, deleted| {
                            let required = if operation == 59 {
                                if cyclic {
                                    1 << second_row
                                } else {
                                    0
                                }
                            } else {
                                1 << first_row
                            };
                            required & !deleted == 0
                        }
                    ),
                    cyclic
                );
            }
        }
    }
}
