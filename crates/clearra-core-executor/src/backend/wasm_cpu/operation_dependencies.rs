//! Necessary preconditions for one candidate, indexed by operation, never
//! by piece kind. Passing these tests does not certify a movement or a lock.

use super::{
    candidate_row_projection::{CandidateCells, CandidateRowProjection},
    extended_board::ExtendedBoard,
    prefix_dependency::DependencyCatalog,
};

// Even the 24-row carrier has at most 60 operations.
const BASE: u64 = 1 << 63;

#[derive(Debug)]
pub(super) struct OperationDependencies<const N: usize> {
    all_of: [u64; N],
    any_of: [u64; N],
}

impl<const N: usize> OperationDependencies<N> {
    pub(super) fn compile(
        catalog: &impl DependencyCatalog,
        rows: &[u32],
        projection: &CandidateRowProjection,
        cells: CandidateCells<'_>,
        initial: ExtendedBoard,
        width: u8,
    ) -> Self {
        debug_assert!(rows.len() <= N && N <= 60);
        let mut result = Self {
            all_of: [0; N],
            any_of: [0; N],
        };
        let mut owners = [u8::MAX; 256];
        for operation in 0..rows.len() {
            for cell in cells.board(operation).cells() {
                let owner = &mut owners[usize::from(cell)];
                if *owner != u8::MAX || initial.contains(cell) {
                    // Only a disjoint tiling gives unique cell owners.
                    // Leave the ordinary verifier in charge of this input.
                    result.any_of.fill(BASE);
                    return result;
                }
                *owner = operation as u8;
            }
        }
        for (operation, &row) in rows.iter().enumerate() {
            // Each gap between occupied rows must vanish first. Its exact
            // deletion predicate is a nonempty conjunction of contributors.
            // A self prerequisite keeps a partial target row blocked. If a
            // row was full initially, leave its normalization to the caller
            // and its exact deletion state to the realization check.
            let (_, mut gaps) = catalog.deletion_edges(row);
            if gaps & !projection.completed_rows() != 0 {
                result.all_of[operation] = 1 << operation;
            }
            while gaps != 0 {
                result.all_of[operation] |= projection.contributors(gaps.trailing_zeros() as u8);
                gaps &= gaps - 1;
            }
            // For a grounded physical cell, its immediate logical neighbour
            // below was occupied: it either survived as the support, or its
            // entire row was filled and deleted. The converse fails after
            // clears, so retain the exact physical grounding test.
            for cell in cells.board(operation).cells() {
                let Some(below) = cell.checked_sub(u16::from(width)) else {
                    result.any_of[operation] = BASE;
                    break;
                };
                if initial.contains(below) {
                    result.any_of[operation] = BASE;
                    break;
                }
                let owner = owners[usize::from(below)];
                if owner != u8::MAX {
                    result.any_of[operation] |= 1 << owner;
                }
            }
        }
        result
    }

    /// Intersect with an existing mask, e.g. a supply restriction. Prerequisites
    /// are evaluated against all placed operations, never the restricted set.
    pub(super) fn permitted(&self, subset: u64, mut pending: u64, grounded: bool) -> u64 {
        let mut allowed = 0;
        while pending != 0 {
            let operation = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            if self.all_of[operation] & !subset == 0
                && (!grounded || self.any_of[operation] & (subset | BASE) != 0)
            {
                allowed |= 1 << operation;
            }
        }
        allowed
    }
}

#[cfg(test)]
mod tests {
    use super::super::{buildup::placement_is_grounded, catalog::GeometryCatalog};
    use super::*;
    use clearra_core_domain::piece::piece_kind::PieceKind;

    #[test]
    fn initially_complete_gap_is_left_to_the_exact_verifier() {
        let base = 0x3ff << 10;
        let o = 3 | (3 << 20);
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, 4, base, o).unwrap();
        let row = catalog.skeleton_id(PieceKind::O, o).unwrap();
        let pieces = [o];
        let cells = CandidateCells::Compact(&pieces);
        let projection = CandidateRowProjection::compile(
            10,
            4,
            ExtendedBoard::from_words([base | o, 0, 0, 0]),
            cells,
        );
        let gates = OperationDependencies::<15>::compile(
            &catalog,
            &[row],
            &projection,
            cells,
            ExtendedBoard::from_words([base, 0, 0, 0]),
            10,
        );
        assert_eq!(gates.permitted(0, 1, true), 1);
        assert!(catalog.instantiations(row, 0).next().is_none());
    }

    #[test]
    fn every_concrete_lock_survives_across_complete_and_partial_rows() {
        // Two Os on a pair of logical rows, two horizontal Is on the rest.
        // Independently make any subset of the four rows completable.
        let mut rejected_gap = 0;
        let mut rejected_support = 0;
        let mut retained_after_clear = 0;
        for lower in 0..4 {
            for upper in lower + 1..4 {
                let o = (3_u64 << (10 * lower)) | (3_u64 << (10 * upper));
                let mut other = (0..4).filter(|&r| r != lower && r != upper);
                let mut cells = [o, o << 2, 0, 0];
                for cell in &mut cells[2..] {
                    *cell = 15_u64 << (10 * other.next().unwrap());
                }
                let target = cells.iter().fold(0, |a, b| a | b);
                for complete in 0..16 {
                    let base = (0..4)
                        .filter(|&row| complete & (1 << row) != 0)
                        .fold(0, |mask, row| mask | (0x3f0_u64 << (10 * row)));
                    let catalog = GeometryCatalog::compile_for_required_cells_on_dimensions(
                        10, 4, base, target,
                    )
                    .unwrap();
                    let rows = std::array::from_fn::<_, 4, _>(|op| {
                        let piece = if op < 2 { PieceKind::O } else { PieceKind::I };
                        catalog.skeleton_id(piece, cells[op]).unwrap()
                    });
                    let initial = ExtendedBoard::from_words([base, 0, 0, 0]);
                    let cells = CandidateCells::Compact(&cells);
                    let projection = CandidateRowProjection::compile(
                        10,
                        4,
                        ExtendedBoard::from_words([base | target, 0, 0, 0]),
                        cells,
                    );
                    let gates = OperationDependencies::<15>::compile(
                        &catalog,
                        &rows,
                        &projection,
                        cells,
                        initial,
                        10,
                    );
                    for subset in 0..16 {
                        let (board, deleted) = projection.state(initial, cells, subset);
                        let pending = 15 & !subset;
                        let geometric = gates.permitted(subset, pending, false);
                        let physical = gates.permitted(subset, pending, true);
                        rejected_gap += (pending & !geometric).count_ones();
                        rejected_support += (geometric & !physical).count_ones();
                        for (op, &row) in rows.iter().enumerate() {
                            let bit = 1 << op;
                            if pending & bit == 0 {
                                continue;
                            }
                            let mut instantiated = false;
                            for lock in catalog.instantiations(row, deleted as u16) {
                                instantiated = true;
                                if placement_is_grounded(10, board.words()[0], lock.lock_mask) {
                                    assert_ne!(physical & bit, 0);
                                    retained_after_clear += usize::from(deleted != 0);
                                }
                            }
                            assert_eq!(geometric & bit != 0, instantiated);
                            assert_eq!(gates.permitted(subset, bit, true), physical & bit);
                        }
                    }
                }
            }
        }
        assert!(rejected_gap > 0 && rejected_support > 0 && retained_after_clear > 0);
    }

    #[test]
    fn high_operation_bits_can_supply_contact_and_clear_prerequisites() {
        struct Occupancy([u32; 60]);
        impl DependencyCatalog for Occupancy {
            fn occupied(&self, id: u32) -> u32 {
                self.0[id as usize]
            }
            fn completable(&self) -> u32 {
                (1 << 24) - 1
            }
        }
        let rows = std::array::from_fn::<_, 60, _>(|i| i as u32);
        let mut cells = [ExtendedBoard::EMPTY; 60];
        let mut target = ExtendedBoard::EMPTY;
        let mut catalog = Occupancy([0; 60]);
        for cell in 0..240_u16 {
            let y = cell / 10;
            let x = cell % 10;
            // Interleave the top two Os in the left column. Operation 50
            // requires row 21. The right column stacks ordinary Os.
            let pair = if x < 2 && y >= 20 { 10 + y % 2 } else { y / 2 };
            let op = usize::from(5 * pair + x / 2);
            cells[op].insert(cell);
            catalog.0[op] |= 1 << y;
            target.insert(cell);
        }
        let cells = CandidateCells::Extended(&cells);
        let projection = CandidateRowProjection::compile(10, 24, target, cells);
        let gates = OperationDependencies::<60>::compile(
            &catalog,
            &rows,
            &projection,
            cells,
            ExtendedBoard::EMPTY,
            10,
        );
        let gap = 1 << 50;
        let required = projection.contributors(21);
        for op in [51, 52, 53, 54, 55] {
            assert_eq!(gates.permitted(required & !(1 << op), gap, false), 0);
        }
        assert_eq!(gates.permitted(required, gap, false), gap);
        assert_eq!(gates.permitted(0, 1 << 59, true), 0);
        assert_eq!(gates.permitted(1 << 54, 1 << 59, true), 1 << 59);
    }
}
