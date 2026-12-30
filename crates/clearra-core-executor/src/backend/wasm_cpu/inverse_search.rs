//! Clearra Inverse Search Engine. Specify logical cells BEFORE line deletion.
//! The same ILC and APDP operate on the normalized frame for PC, Build,
//! Setup Finder and each fixed stage of Boundary Recovery.
use super::{
    build_clear_rows::ClearRowDomain, catalog::GeometryCatalog,
    extended_inverse_catalog::ExtendedInverseCatalog, WasmExactSearchError,
};
use clearra_core_domain::board::standard_pc_board::Board256Mask;
use clearra_problem::{BuildProbabilityField, SearchProblem};

#[derive(Clone, Copy)]
pub(super) enum Goal {
    FillFrame,
    /// New cells disjoint from the base. This mask precedes line deletion.
    Add(u64),
}
pub(super) struct InverseTarget {
    pub width: u8,
    pub height: u8,
    pub initial_board: u64,
    pub required_cells: u64,
    pub completed_rows: ClearRowDomain,
}
impl InverseTarget {
    pub fn for_problem(
        problem: &SearchProblem,
        initial_board: u64,
        goal: Goal,
    ) -> Result<Self, WasmExactSearchError> {
        let width = u8::try_from(problem.initial_board().width())
            .map_err(|_| WasmExactSearchError::InvalidProblem("wasm_board_width_overflow"))?;
        let (height, proven_empty) = match goal {
            Goal::FillFrame => (
                problem.compact_pc_geometry_height(),
                problem.compact_pc_proven_empty_family_depth().is_some(),
            ),
            Goal::Add(_) => (problem.visible_height(), false),
        };
        let height = u8::try_from(height).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_target_frame_height_overflow")
        })?;
        Self::new(width, height, initial_board, goal, proven_empty)
    }
    pub fn new(
        width: u8,
        height: u8,
        initial_board: u64,
        goal: Goal,
        legacy_proven_empty: bool,
    ) -> Result<Self, WasmExactSearchError> {
        let cell_count = usize::from(width) * usize::from(height);
        if width == 0 || height == 0 || cell_count > u64::BITS as usize || height > 16 {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_geometry_requires_board64_target_height_at_most_16",
            ));
        }
        let all_cells = if cell_count == u64::BITS as usize {
            u64::MAX
        } else {
            (1_u64 << cell_count) - 1
        };
        if initial_board & !all_cells != 0 {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_initial_board_outside_search_region",
            ));
        }

        let required_cells = match goal {
            Goal::FillFrame => all_cells & !initial_board,
            Goal::Add(cells) => cells,
        };
        // Only logical rows completed by B ∪ T can disappear in any prefix.
        // FillFrame yields every in-frame row as a special case.
        if required_cells & !all_cells != 0 {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_build_target_outside_search_region",
            ));
        }
        if required_cells & initial_board != 0 {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_build_target_overlaps_initial_board",
            ));
        }
        if !required_cells.count_ones().is_multiple_of(4) && !legacy_proven_empty {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_required_fill_area_not_tetromino_aligned",
            ));
        }

        let full_row = if width == 64 {
            u64::MAX
        } else {
            (1_u64 << width) - 1
        };
        let completed_rows = ClearRowDomain::for_completed_target(width, height, |row| {
            ((initial_board | required_cells) >> (u32::from(row) * u32::from(width))) & full_row
        });

        Ok(Self {
            width,
            height,
            initial_board,
            required_cells,
            completed_rows,
        })
    }
    pub fn compile(self) -> Result<GeometryCatalog, WasmExactSearchError> {
        let rows = self.completed_rows;
        GeometryCatalog::compile_inverse(self, rows)
    }
    pub fn extended_pc(
        problem: &SearchProblem,
    ) -> Result<BuildProbabilityField, WasmExactSearchError> {
        let height = problem.visible_height() as u8;
        let initial = Board256Mask::from_words(problem.initial_board().occupied_words());
        let full = Board256Mask::all_cells(u16::from(height) * 10)
            .map_err(|_| WasmExactSearchError::InvalidProblem("extended_pc_height_invalid"))?;
        let required = full.without(initial);
        if required.is_empty()
            || !required.count_ones().is_multiple_of(4)
            || problem.exact_pieces() != Some(required.count_ones() as usize / 4)
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "extended_pc_area_invalid",
            ));
        }
        BuildProbabilityField::from_words_preserving_height(
            height,
            initial.words(),
            required.words(),
        )
        .map_err(|_| WasmExactSearchError::InvalidProblem("extended_pc_field_invalid"))
    }
    pub fn extended(
        field: BuildProbabilityField,
        limit: Option<usize>,
    ) -> Result<ExtendedInverseCatalog, WasmExactSearchError> {
        match limit {
            Some(limit) => ExtendedInverseCatalog::compile_bounded(field, limit),
            None => ExtendedInverseCatalog::compile(field),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_frame_and_explicit_goal_preserve_every_realization_and_ordinal() {
        for (width, height, base) in [(4, 4, 0), (10, 4, 0x3c0f03c0f), (10, 6, 0), (8, 8, 0)] {
            let pc = InverseTarget::new(width, height, base, Goal::FillFrame, false).unwrap();
            let cells = pc.required_cells;
            let add = InverseTarget::new(width, height, base, Goal::Add(cells), false).unwrap();
            let reference = GeometryCatalog::compile_for_required_cells_on_dimensions(
                width, height, base, cells,
            )
            .unwrap();
            for target in [pc, add] {
                let actual = target.compile().unwrap();
                assert_eq!(actual.completed_rows(), (1u32 << height) - 1);
                assert_eq!(actual.skeleton_count(), reference.skeleton_count());
                assert_eq!(actual.realization_count(), reference.realization_count());
                for id in 0..actual.skeleton_count() as u32 {
                    assert_eq!(actual.skeleton(id), reference.skeleton(id));
                    assert_eq!(actual.realizations(id), reference.realizations(id));
                }
            }
        }
    }

    #[test]
    fn partial_goal_can_only_delete_completed_rows() {
        let target = InverseTarget::new(10, 3, 0x3fc, Goal::Add(0xc03), false).unwrap();
        assert_eq!(target.completed_rows.bits(), 1);
        let catalog = target.compile().unwrap();
        assert_eq!(catalog.terminal_board(), 3);
        for id in 0..catalog.skeleton_count() as u32 {
            assert!(catalog
                .realizations(id)
                .iter()
                .all(|r| r.required_deleted_rows & !1 == 0));
        }
        assert!(InverseTarget::new(10, 3, 1, Goal::Add(15), false).is_err());
        assert!(InverseTarget::new(10, 3, 0, Goal::Add(1 << 30), false).is_err());
        assert!(InverseTarget::new(10, 3, 0, Goal::Add(1), false).is_err());
    }
}
