use clearra_core_domain::piece::{piece_kind::PieceKind, rotation::RotationState};
use clearra_piece_registry::{
    registry::piece_registry::ShapeCell, standard::tetromino_registry::standard_tetromino_registry,
};
use clearra_problem::BuildProbabilityField;

use super::{
    build_clear_rows::ClearRowDomain,
    extended_board::{logical_row_for_physical, lower_row_mask, ExtendedBoard},
    extended_geometry_domain::ExtendedArmPairIndex,
    geometry_projection::ProjectionCatalog,
    inverse_projection::{inverse_projection_policy, ProjectionRowFilter},
    mix_digest, piece_index, WasmExactSearchError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ExtendedSkeletonRow {
    pub piece: PieceKind,
    pub cells: ExtendedBoard,
    realization_start: u32,
    realization_count: u32,
    occupied_rows: u32,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ExtendedRealization {
    piece: PieceKind,
    cells: ExtendedBoard,
    required_deleted_rows: u32,
    rotation: RotationState,
    x: i8,
    target_anchor_y: i8,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct ExtendedInstantiation {
    pub lock_mask: ExtendedBoard,
    pub rotation: RotationState,
    pub x: i8,
    pub lock_y: i8,
}

pub(super) struct ExtendedInstantiationIter<'a> {
    catalog: &'a ExtendedInverseCatalog,
    realizations: core::slice::Iter<'a, ExtendedRealization>,
    deleted_rows: u32,
}

impl Iterator for ExtendedInstantiationIter<'_> {
    type Item = ExtendedInstantiation;

    fn next(&mut self) -> Option<Self::Item> {
        for realization in self.realizations.by_ref() {
            if let Some(pose) = self.catalog.instantiate(*realization, self.deleted_rows) {
                return Some(pose);
            }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.realizations.len()))
    }
}

pub(super) struct ExtendedInverseCatalog {
    width: u8,
    height: u8,
    initial_board: ExtendedBoard,
    required_cells: ExtendedBoard,
    completed_rows: ClearRowDomain,
    skeletons: Vec<ExtendedSkeletonRow>,
    realizations: Vec<ExtendedRealization>,
    support_offsets: Vec<u32>,
    support_rows: Vec<u32>,
    apdp_index: ExtendedArmPairIndex,
    projection_catalog: ProjectionCatalog,
    dense_geometry: Option<DenseExtendedGeometryCatalog>,
    identity_digest: u64,
}

pub(super) struct DenseExtendedGeometryCatalog {
    dense_to_world: Vec<u16>,
    world_to_dense: [u8; 256],
    skeleton_cells: Vec<u64>,
}

impl DenseExtendedGeometryCatalog {
    fn compile(required_cells: ExtendedBoard, skeletons: &[ExtendedSkeletonRow]) -> Option<Self> {
        let cell_count = required_cells.count_ones() as usize;
        if cell_count == 0 || cell_count > 64 {
            return None;
        }

        let mut dense_to_world = Vec::new();
        dense_to_world.try_reserve_exact(cell_count).ok()?;
        let mut world_to_dense = [u8::MAX; 256];
        for (dense, world) in required_cells.cells().enumerate() {
            let dense = u8::try_from(dense).ok()?;
            world_to_dense[usize::from(world)] = dense;
            dense_to_world.push(world);
        }

        let mut skeleton_cells = Vec::new();
        skeleton_cells.try_reserve_exact(skeletons.len()).ok()?;
        for row in skeletons {
            let mut mask = 0_u64;
            for world in row.cells.cells() {
                let dense = *world_to_dense.get(usize::from(world))?;
                if dense == u8::MAX {
                    return None;
                }
                mask |= 1_u64 << dense;
            }
            if mask.count_ones() != 4 {
                return None;
            }
            skeleton_cells.push(mask);
        }

        Some(Self {
            dense_to_world,
            world_to_dense,
            skeleton_cells,
        })
    }

    pub fn encode(&self, cells: ExtendedBoard) -> Option<u64> {
        let mut mask = 0_u64;
        for world in cells.cells() {
            let dense = *self.world_to_dense.get(usize::from(world))?;
            if dense == u8::MAX {
                return None;
            }
            mask |= 1_u64 << dense;
        }
        Some(mask)
    }

    pub fn decode(&self, mut mask: u64) -> Option<ExtendedBoard> {
        let mut cells = ExtendedBoard::EMPTY;
        while mask != 0 {
            let dense = mask.trailing_zeros() as u8;
            cells.insert(self.world_cell(dense)?);
            mask &= mask - 1;
        }
        Some(cells)
    }

    pub fn cell_count(&self) -> usize {
        self.dense_to_world.len()
    }

    pub fn world_cell(&self, dense: u8) -> Option<u16> {
        self.dense_to_world.get(usize::from(dense)).copied()
    }

    pub fn skeleton_cells(&self, row_id: u32) -> Option<u64> {
        self.skeleton_cells.get(row_id as usize).copied()
    }

    fn retained_bytes(&self) -> usize {
        self.dense_to_world.capacity() * core::mem::size_of::<u16>()
            + self.skeleton_cells.capacity() * core::mem::size_of::<u64>()
    }
}

impl ExtendedInverseCatalog {
    pub fn compile(field: BuildProbabilityField) -> Result<Self, WasmExactSearchError> {
        Self::compile_with_clear_row_pruning(field, true)
    }

    /// Bounded producer for a request that already owns finite memory. The
    /// caller credits 2048 bytes per realization (including geometric Vec
    /// growth, its skeleton, at most four APDP partial/parent entries,
    /// support lists, projection scratch and simultaneous catalog owners),
    /// plus a 32KiB fixed carrier, before catalog construction starts.
    pub fn compile_bounded(
        field: BuildProbabilityField,
        maximum_realizations: usize,
    ) -> Result<Self, WasmExactSearchError> {
        Self::compile_with_realization_limit(field, true, maximum_realizations)
    }

    #[cfg(test)]
    pub(super) fn compile_unpruned(
        field: BuildProbabilityField,
    ) -> Result<Self, WasmExactSearchError> {
        Self::compile_with_clear_row_pruning(field, false)
    }

    fn compile_with_clear_row_pruning(
        field: BuildProbabilityField,
        prune: bool,
    ) -> Result<Self, WasmExactSearchError> {
        Self::compile_with_realization_limit(field, prune, usize::MAX)
    }

    fn compile_with_realization_limit(
        field: BuildProbabilityField,
        prune: bool,
        maximum_realizations: usize,
    ) -> Result<Self, WasmExactSearchError> {
        let width = field.width();
        let height = field.height();
        if !(7..=24).contains(&height) || width != 10 {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_extended_catalog_requires_7_to_24_rows",
            ));
        }
        let initial_board = ExtendedBoard::from_mask(field.base());
        let required_cells = ExtendedBoard::from_mask(field.target());
        if initial_board.intersects(required_cells) {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_extended_build_target_overlaps_initial_board",
            ));
        }
        if !required_cells.count_ones().is_multiple_of(4) {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_extended_required_area_not_tetromino_aligned",
            ));
        }

        let completed = initial_board.union(required_cells);
        let completed_rows = ClearRowDomain::for_completed_target(width, height, |row| {
            u64::from(completed.row_bits(width, row))
        });
        let clear_rows = if prune {
            completed_rows
        } else {
            ClearRowDomain::unrestricted()
        };
        let registry = standard_tetromino_registry();
        let inverse_policy = inverse_projection_policy();
        let mut realizations = Vec::new();
        for piece in PieceKind::STANDARD_TETROMINOES {
            let definition = registry
                .get(piece)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "standard_piece_missing",
                ))?;
            for rotation in RotationState::ALL {
                let shape = definition.shape(rotation);
                let max_x = i16::from(width) - i16::from(shape.width());
                if max_x < 0 {
                    continue;
                }
                let mut local_rows = shape
                    .cells()
                    .into_iter()
                    .map(|cell| cell.y() as u8)
                    .collect::<Vec<_>>();
                local_rows.sort_unstable();
                local_rows.dedup();
                for x in 0..=max_x {
                    let available = required_cells.without(initial_board);
                    let row_filter = ProjectionRowFilter::compile(
                        inverse_policy,
                        width,
                        height,
                        shape.cells(),
                        &local_rows,
                        x as i8,
                        |row| u64::from(available.row_bits(width, row)),
                    );
                    if row_filter
                        .as_ref()
                        .is_some_and(|filter| !filter.columns_possible())
                    {
                        continue;
                    }
                    let mut target_rows = [0_u8; 4];
                    enumerate_row_projections(
                        width,
                        height,
                        initial_board,
                        required_cells,
                        piece,
                        rotation,
                        shape.cells(),
                        &local_rows,
                        &mut target_rows,
                        0,
                        x as i8,
                        row_filter.as_ref(),
                        clear_rows,
                        &mut realizations,
                        maximum_realizations,
                    )?;
                }
            }
        }
        realizations.sort_unstable();
        realizations.dedup();

        let mut skeletons = Vec::new();
        let mut ordered_realizations = Vec::with_capacity(realizations.len());
        let mut cursor = 0usize;
        while cursor < realizations.len() {
            let piece = realizations[cursor].piece;
            let cells = realizations[cursor].cells;
            let start = ordered_realizations.len();
            while cursor < realizations.len()
                && realizations[cursor].piece == piece
                && realizations[cursor].cells == cells
            {
                ordered_realizations.push(realizations[cursor]);
                cursor += 1;
            }
            skeletons.push(ExtendedSkeletonRow {
                piece,
                cells,
                realization_start: start as u32,
                realization_count: (ordered_realizations.len() - start) as u32,
                occupied_rows: occupied_rows(width, cells),
            });
        }

        let cell_count = usize::from(width) * usize::from(height);
        let mut by_cell = (0..cell_count).map(|_| Vec::new()).collect::<Vec<_>>();
        // Increasing row IDs and one visit per set bit already make each
        // support list strictly increasing, without sorting or deduplication.
        for (row_id, row) in skeletons.iter().enumerate() {
            for cell in row.cells.cells() {
                by_cell[cell as usize].push(row_id as u32);
            }
        }
        let mut support_offsets = Vec::with_capacity(cell_count + 1);
        let mut support_rows = Vec::new();
        support_offsets.push(0);
        for rows in by_cell {
            support_rows.extend(rows);
            support_offsets.push(support_rows.len() as u32);
        }
        let apdp_index = ExtendedArmPairIndex::compile(width, &skeletons).ok_or(
            WasmExactSearchError::InvalidProblem("wasm_extended_apdp_catalog_storage_unavailable"),
        )?;
        let projection_catalog = ProjectionCatalog::compile_extended(width, height, &skeletons)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_extended_projection_catalog_storage_unavailable",
            ))?;
        let dense_geometry = DenseExtendedGeometryCatalog::compile(required_cells, &skeletons);

        let mut identity_digest = mix_digest(0, u64::from(width));
        identity_digest = mix_digest(identity_digest, u64::from(height));
        for word in initial_board
            .words()
            .into_iter()
            .chain(required_cells.words())
        {
            identity_digest = mix_digest(identity_digest, word);
        }
        for realization in &ordered_realizations {
            identity_digest = mix_digest(identity_digest, piece_index(realization.piece) as u64);
            for word in realization.cells.words() {
                identity_digest = mix_digest(identity_digest, word);
            }
            identity_digest = mix_digest(
                identity_digest,
                u64::from(realization.required_deleted_rows),
            );
            identity_digest = mix_digest(
                identity_digest,
                u64::from(realization.rotation.quarter_turns()),
            );
            identity_digest = mix_digest(identity_digest, realization.x as u8 as u64);
            identity_digest = mix_digest(identity_digest, realization.target_anchor_y as u8 as u64);
        }
        identity_digest = mix_digest(identity_digest, apdp_index.identity_digest());
        identity_digest = mix_digest(identity_digest, projection_catalog.identity_digest());

        Ok(Self {
            width,
            height,
            initial_board,
            required_cells,
            completed_rows,
            skeletons,
            realizations: ordered_realizations,
            support_offsets,
            support_rows,
            apdp_index,
            projection_catalog,
            dense_geometry,
            identity_digest,
        })
    }

    pub const fn width(&self) -> u8 {
        self.width
    }

    pub const fn height(&self) -> u8 {
        self.height
    }

    pub const fn initial_board(&self) -> ExtendedBoard {
        self.initial_board
    }

    pub const fn completed_rows(&self) -> u32 {
        self.completed_rows.bits()
    }

    pub const fn required_cells(&self) -> ExtendedBoard {
        self.required_cells
    }

    pub fn skeleton(&self, row_id: u32) -> ExtendedSkeletonRow {
        self.skeletons[row_id as usize]
    }

    pub fn skeletons(&self) -> &[ExtendedSkeletonRow] {
        &self.skeletons
    }

    pub fn skeleton_occupied_rows(&self, row_id: u32) -> u32 {
        self.skeletons[row_id as usize].occupied_rows
    }

    // Every tetromino is connected, so its distinct local rows are consecutive.
    // Regardless of rotation, all and only the missing rows between the two
    // extremes of this skeleton must have disappeared before placement.
    pub(super) fn deletion_edges(&self, row_id: u32) -> (u32, u32) {
        let occupied = self.skeleton_occupied_rows(row_id);
        let through_top = u32::MAX >> occupied.leading_zeros();
        let gaps = through_top & !(occupied - 1) & !occupied;
        (occupied, gaps)
    }

    pub fn realization_requirement_is_satisfied(&self, row_id: u32, deleted_rows: u32) -> bool {
        let row = self.skeleton(row_id);
        let start = row.realization_start as usize;
        self.realizations[start..start + row.realization_count as usize]
            .iter()
            .any(|realization| realization.required_deleted_rows & !deleted_rows == 0)
    }

    pub fn support(&self, cell: u16) -> &[u32] {
        let start = self.support_offsets[cell as usize] as usize;
        let end = self.support_offsets[cell as usize + 1] as usize;
        &self.support_rows[start..end]
    }

    pub fn instantiations(&self, row_id: u32, deleted_rows: u32) -> ExtendedInstantiationIter<'_> {
        let row = self.skeleton(row_id);
        let start = row.realization_start as usize;
        // All rotations of this skeleton occupy the same logical cells.
        let end = if row.occupied_rows & deleted_rows == 0 {
            start + row.realization_count as usize
        } else {
            start
        };
        ExtendedInstantiationIter {
            catalog: self,
            realizations: self.realizations[start..end].iter(),
            deleted_rows,
        }
    }

    pub(super) fn realization_count(&self, row_id: u32) -> usize {
        self.skeleton(row_id).realization_count as usize
    }

    pub const fn identity_digest(&self) -> u64 {
        self.identity_digest
    }

    pub const fn projection_catalog(&self) -> &ProjectionCatalog {
        &self.projection_catalog
    }

    pub const fn apdp_index(&self) -> &ExtendedArmPairIndex {
        &self.apdp_index
    }

    pub const fn dense_geometry(&self) -> Option<&DenseExtendedGeometryCatalog> {
        self.dense_geometry.as_ref()
    }

    pub fn apdp_row_is_static_exact(&self, row_id: u32) -> bool {
        let row = self.skeleton(row_id);
        let start = row.realization_start as usize;
        let end = start + row.realization_count as usize;
        self.apdp_index.row_support_flags(row_id) != 0
            && self.realizations[start..end]
                .iter()
                .all(|realization| realization.required_deleted_rows == 0)
    }

    pub fn retained_bytes(&self) -> usize {
        self.skeletons.capacity() * core::mem::size_of::<ExtendedSkeletonRow>()
            + self.realizations.capacity() * core::mem::size_of::<ExtendedRealization>()
            + self.support_offsets.capacity() * core::mem::size_of::<u32>()
            + self.support_rows.capacity() * core::mem::size_of::<u32>()
            + self.apdp_index.retained_bytes()
            + self.projection_catalog.retained_bytes()
            + self
                .dense_geometry
                .as_ref()
                .map_or(0, DenseExtendedGeometryCatalog::retained_bytes)
    }

    fn instantiate(
        &self,
        realization: ExtendedRealization,
        deleted_rows: u32,
    ) -> Option<ExtendedInstantiation> {
        if realization.required_deleted_rows & !deleted_rows != 0 {
            return None;
        }
        let anchor = realization.target_anchor_y as u8;
        let deleted_below = (deleted_rows & lower_row_mask(anchor)).count_ones() as i8;
        let lock_y = realization.target_anchor_y - deleted_below;
        if lock_y < 0 {
            return None;
        }
        let shape = standard_tetromino_registry()
            .get(realization.piece)
            .expect("standard piece exists")
            .shape(realization.rotation);
        let mut physical = ExtendedBoard::EMPTY;
        let mut projected = ExtendedBoard::EMPTY;
        for cell in shape.cells() {
            let x = realization.x + cell.x();
            let y = lock_y + cell.y();
            if x < 0 || x >= self.width as i8 || y < 0 || y >= self.height as i8 {
                return None;
            }
            physical.insert(y as u16 * u16::from(self.width) + x as u16);
            let logical_y = logical_row_for_physical(self.height, deleted_rows, y as u8)?;
            projected.insert(u16::from(logical_y) * u16::from(self.width) + x as u16);
        }
        (projected == realization.cells).then_some(ExtendedInstantiation {
            lock_mask: physical,
            rotation: realization.rotation,
            x: realization.x,
            lock_y,
        })
    }
}

fn occupied_rows(width: u8, cells: ExtendedBoard) -> u32 {
    let mut rows = 0_u32;
    for cell in cells.cells() {
        rows |= 1_u32 << (cell / u16::from(width));
    }
    rows
}

fn deleted_row_interval_mask(first_deleted: u8, next_target_row: u8) -> u32 {
    debug_assert!(next_target_row <= u32::BITS as u8);
    if first_deleted >= next_target_row {
        return 0;
    }
    // The exclusive endpoint may be 32; lower_row_mask must never shift by 32.
    let below_target = if next_target_row == u32::BITS as u8 {
        u32::MAX
    } else {
        lower_row_mask(next_target_row)
    };
    below_target & !lower_row_mask(first_deleted)
}

#[cfg(test)]
mod bounded_tests {
    use super::*;
    use clearra_core_domain::board::standard_pc_board::Board256Mask;

    #[test]
    fn bounded_catalog_keeps_exact_identity_and_refuses_before_growth() {
        let mut holes = Board256Mask::EMPTY;
        for row in 0..8 {
            holes = holes.union(Board256Mask::singleton(row * 10 + row / 4).unwrap());
        }
        let base = Board256Mask::all_cells(80).unwrap().without(holes);
        let field =
            BuildProbabilityField::from_words_preserving_height(8, base.words(), holes.words())
                .unwrap();
        assert_eq!(
            ExtendedInverseCatalog::compile_bounded(field, 0)
                .err()
                .unwrap()
                .reason(),
            "extended_catalog_memory_budget_exceeded"
        );
        let reference = ExtendedInverseCatalog::compile(field).unwrap();
        let bounded = ExtendedInverseCatalog::compile_bounded(field, 1024).unwrap();
        assert_eq!(bounded.identity_digest(), reference.identity_digest());
        assert_eq!(bounded.skeletons(), reference.skeletons());
        assert_eq!(bounded.realizations, reference.realizations);
        assert!(bounded.retained_bytes() <= 32 * 1024 + 2048 * 1024);
    }

    #[test]
    fn deleted_row_intervals_match_scalar_loop_at_all_u32_boundaries() {
        for first_deleted in 0..=32 {
            for next_target_row in 0..=32 {
                let mut expected = 0_u32;
                for row in first_deleted..next_target_row {
                    expected |= 1_u32 << row;
                }
                assert_eq!(
                    deleted_row_interval_mask(first_deleted, next_target_row),
                    expected,
                    "interval {first_deleted}..{next_target_row}"
                );
            }
        }
        assert_eq!(deleted_row_interval_mask(0, 32), u32::MAX);
        assert_eq!(deleted_row_interval_mask(31, 32), 1_u32 << 31);
        assert_eq!(deleted_row_interval_mask(32, 32), 0);
        assert_eq!(deleted_row_interval_mask(23, 24), 1_u32 << 23);
    }

    #[test]
    fn catalog_support_and_deleted_rows_match_scalar_references() {
        for height in [8_u8, 24] {
            let rows: &[u16] = if height == 8 {
                &[0, 1, 2, 3, 4, 5, 6, 7]
            } else {
                &[0, 1, 6, 7, 14, 15, 22, 23]
            };
            let mut holes = Board256Mask::EMPTY;
            for &row in rows {
                for x in [4_u16, 5] {
                    holes = holes.union(Board256Mask::singleton(row * 10 + x).unwrap());
                }
            }
            let cell_count = u16::from(height) * 10;
            let base = Board256Mask::all_cells(cell_count).unwrap().without(holes);
            let field = BuildProbabilityField::from_words_preserving_height(
                height,
                base.words(),
                holes.words(),
            )
            .unwrap();
            let catalog = ExtendedInverseCatalog::compile_bounded(field, 16 * 1024).unwrap();
            assert!(!catalog.skeletons.is_empty());
            assert_eq!(catalog.support_rows.len(), 4 * catalog.skeletons.len());
            assert!((0..cell_count).any(|cell| catalog.support(cell).len() > 1));
            for cell in 0..cell_count {
                let expected = catalog
                    .skeletons
                    .iter()
                    .enumerate()
                    .filter_map(|(row_id, row)| row.cells.contains(cell).then_some(row_id as u32))
                    .collect::<Vec<_>>();
                assert_eq!(catalog.support(cell), expected.as_slice());
            }

            for realization in &catalog.realizations {
                let shape = standard_tetromino_registry()
                    .get(realization.piece)
                    .unwrap()
                    .shape(realization.rotation);
                let mut local_rows = shape
                    .cells()
                    .into_iter()
                    .map(|cell| cell.y() as u8)
                    .collect::<Vec<_>>();
                local_rows.sort_unstable();
                local_rows.dedup();
                let target_rows = (0..height)
                    .filter(|&row| {
                        (0..10).any(|x| realization.cells.contains(u16::from(row) * 10 + x))
                    })
                    .collect::<Vec<_>>();
                assert_eq!(target_rows.len(), local_rows.len());
                let mut expected = 0_u32;
                for index in 1..local_rows.len() {
                    let local_gap = local_rows[index] - local_rows[index - 1];
                    let first_deleted = target_rows[index - 1] + local_gap;
                    for row in first_deleted..target_rows[index] {
                        expected |= 1_u32 << row;
                    }
                }
                assert_eq!(realization.required_deleted_rows, expected);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn enumerate_row_projections(
    width: u8,
    height: u8,
    initial_board: ExtendedBoard,
    required_cells: ExtendedBoard,
    piece: PieceKind,
    rotation: RotationState,
    cells: [ShapeCell; 4],
    local_rows: &[u8],
    target_rows: &mut [u8; 4],
    row_index: usize,
    x: i8,
    row_filter: Option<&ProjectionRowFilter>,
    clear_rows: ClearRowDomain,
    output: &mut Vec<ExtendedRealization>,
    maximum_realizations: usize,
) -> Result<(), WasmExactSearchError> {
    if row_index == local_rows.len() {
        let mut mask = ExtendedBoard::EMPTY;
        for cell in cells {
            let local_row_index = local_rows
                .binary_search(&(cell.y() as u8))
                .expect("shape row belongs to projection domain");
            let target_y = target_rows[local_row_index];
            let target_x = x + cell.x();
            if target_x < 0 || target_x >= width as i8 {
                return Ok(());
            }
            mask.insert(u16::from(target_y) * u16::from(width) + target_x as u16);
        }
        if mask.intersects(initial_board) || !mask.is_subset_of(required_cells) {
            return Ok(());
        }
        let mut required_deleted_rows = 0_u32;
        for index in 1..local_rows.len() {
            let local_gap = local_rows[index] - local_rows[index - 1];
            let first_deleted = target_rows[index - 1] + local_gap;
            required_deleted_rows |= deleted_row_interval_mask(first_deleted, target_rows[index]);
        }
        if !clear_rows.allows_required_rows(required_deleted_rows) {
            return Ok(());
        }
        if output.len() == maximum_realizations {
            return Err(WasmExactSearchError::InvalidProblem(
                "extended_catalog_memory_budget_exceeded",
            ));
        }
        output.try_reserve(1).map_err(|_| {
            WasmExactSearchError::InvalidProblem("extended_catalog_storage_unavailable")
        })?;
        output.push(ExtendedRealization {
            piece,
            cells: mask,
            required_deleted_rows,
            rotation,
            x,
            target_anchor_y: target_rows[0] as i8,
        });
        return Ok(());
    }

    let local_row = local_rows[row_index];
    let local_last = local_rows[local_rows.len() - 1];
    let minimum = if row_index == 0 {
        local_row
    } else {
        target_rows[row_index - 1] + local_row - local_rows[row_index - 1]
    };
    let remaining_span = local_last - local_row;
    if remaining_span >= height {
        return Ok(());
    }
    let maximum = if row_index != 0 && clear_rows.is_empty() {
        minimum.min(height - 1 - remaining_span)
    } else {
        height - 1 - remaining_span
    };
    for target_row in minimum..=maximum {
        if row_index != 0 && !clear_rows.allows_gap(minimum, target_row) {
            continue;
        }
        if row_filter.is_some_and(|filter| !filter.row_allowed(row_index, target_row)) {
            continue;
        }
        target_rows[row_index] = target_row;
        enumerate_row_projections(
            width,
            height,
            initial_board,
            required_cells,
            piece,
            rotation,
            cells,
            local_rows,
            target_rows,
            row_index + 1,
            x,
            row_filter,
            clear_rows,
            output,
            maximum_realizations,
        )?;
    }
    Ok(())
}
