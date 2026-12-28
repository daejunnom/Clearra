//! Entry witnesses for grounded, obstructed Boolean targets. A vertical
//! descent at a different x followed by translations at the lock height
//! uses no rotation, so no kick (including an earlier kick) needs testing.
//! Missing a witness leaves the original exact query fully intact.

use super::{
    harddrop_path_mask, map_relation_error, occupancy_planes, occupied_by_any, ExecutionControl,
    GeometryCatalog, InstantiatedRealization, PieceKind, ReachabilityWorkspace,
    SymbolicPrefixRefusal, SymbolicPrefixWork,
};

#[inline]
pub(super) fn enabled() -> bool {
    #[cfg(feature = "local-search-ab")]
    {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var("CLEARRA_AB_MOVEMENT").as_deref() != Ok("0"))
    }
    #[cfg(not(feature = "local-search-ab"))]
    true
}

// The symbolic domain has at most ten columns. Check the wall *before*
// shifting, even when the outer column is empty in the current field.
const LEFT: [u64; 11] = {
    let mut walls = [0; 11];
    let mut width = 1;
    while width <= 10 {
        let mut bit = 0;
        while bit < 64 {
            walls[width] |= 1u64 << bit;
            bit += width;
        }
        width += 1;
    }
    walls
};

/// Walk backwards from the target. At each possible drop column, all
/// intermediate footprints must be free; a solid cell stops that side.
#[inline]
fn slide_entries(
    width: u8,
    target: u64,
    lanes: u64,
    mut step: impl FnMut(u64, u64, &mut u64) -> u64,
) -> u64 {
    let Some(&left) = LEFT.get(usize::from(width)) else {
        return 0;
    };
    if width < 2 {
        return 0;
    }
    let mut proved = 0;
    for (to_left, wall) in [(true, left), (false, left << (width - 1))] {
        let mut at = target;
        let mut swept = target;
        let mut open = lanes & !proved;
        while open != 0 && at & wall == 0 {
            at = if to_left { at >> 1 } else { at << 1 };
            if at == 0 {
                break;
            }
            proved |= step(at, swept, &mut open);
            open &= !proved;
            swept |= at;
        }
    }
    proved
}

/// The original-row shadow already omits cleared cells. Horizontal shifts
/// keep every occupied target row, hence commute with gap compression.
#[cfg(feature = "placement-dependency-pc")]
#[inline]
pub(super) fn can_slide(width: u8, target: u64, board: u64, shadow: u64) -> bool {
    slide_entries(width, target, 1, |drop, _, open| {
        if drop & board != 0 {
            *open = 0;
            return 0;
        }
        u64::from(drop & shadow == 0)
    }) != 0
}

/// A cell plane contains the execution bits of the placement that owns
/// that cell (all active bits for initial cells). OR along the path is
/// precisely the disjunction of its blocking owners. Repeated cells of
/// one owner therefore impose a single condition, never independent ones.
fn slide_lanes(
    width: u8,
    target: u64,
    occupied: &[u64; 64],
    lanes: u64,
    work: &mut SymbolicPrefixWork,
) -> u64 {
    slide_entries(width, target, lanes, |drop, swept, open| {
        // A blocked horizontal step also blocks all farther starts on
        // this side. Only inspect cells newly added to the swept path.
        *open &= !occupied_by_any(occupied, drop & !swept, work);
        if *open == 0 {
            return 0;
        }
        let path = harddrop_path_mask(drop, width) & !(swept | drop);
        *open & !occupied_by_any(occupied, path, work)
    })
}

/// Apply movement conditions in the same lane space for both relations.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve(
    catalog: &GeometryCatalog,
    piece: PieceKind,
    locks: &[InstantiatedRealization],
    initial: u64,
    placements: &[u64],
    owners: &[u64],
    lanes: u64,
    movement: bool,
    workspace: &mut ReachabilityWorkspace,
    control: &ExecutionControl,
    work: &mut SymbolicPrefixWork,
) -> Result<u64, SymbolicPrefixRefusal> {
    use SymbolicPrefixRefusal::{Cancelled, RelationLimit};
    if control.is_cancelled() {
        return Err(Cancelled);
    }
    #[cfg(feature = "placement-dependency-pc")]
    if movement && lanes.is_power_of_two() {
        // Reuse the scalar occupancy and ordered-kick solver. Expanding
        // a singleton to 64 planes would only repeat one placement bit.
        let mut board = initial;
        for (&mask, &present) in placements.iter().zip(owners) {
            board |= mask & 0_u64.wrapping_sub(u64::from(present & lanes != 0));
        }
        if piece == PieceKind::O {
            if let Some(reached) = workspace.sparse_o_entry(catalog, board, &locks[0]) {
                return Ok(if reached { lanes } else { 0 });
            }
        }
        let width = catalog.width();
        let shadow = super::super::reachability::vertical_shadow(board, width);
        if can_slide(width, locks[0].lock_mask, board, shadow) {
            return Ok(lanes);
        }
        work.target_operations += 1;
        return workspace
            .compile_prefix_target_board(catalog, piece, board, locks, control, &mut work.pose)
            .map_err(map_relation_error)?
            .map(|ok| if ok { lanes } else { 0 })
            .ok_or(RelationLimit);
    }
    let mut occupied = occupancy_planes(initial, placements, owners, lanes, work);
    let mut proved = 0;
    if movement {
        #[cfg(feature = "placement-dependency-pc")]
        if piece == PieceKind::O {
            if let Some(reached) = workspace.packed_o_entry(catalog, &occupied, lanes, &locks[0]) {
                return Ok(reached);
            }
        }
        proved = slide_lanes(catalog.width(), locks[0].lock_mask, &occupied, lanes, work);
        if proved == lanes {
            return Ok(proved);
        }
        if proved != 0 {
            for word in &mut occupied {
                *word &= !proved;
            }
        }
    }
    work.target_operations += 1;
    let rest = workspace
        .compile_prefix_target_lanes_from_planes(
            catalog,
            piece,
            &occupied,
            lanes & !proved,
            locks,
            control,
            &mut work.pose,
        )
        .map_err(map_relation_error)?
        .ok_or(RelationLimit)?;
    Ok(proved | rest)
}

#[cfg(all(test, feature = "placement-dependency-pc"))]
mod tests {
    use super::*;
    use clearra_rules::kicks::KickTableProfileId;

    #[test]
    fn mixed_slide_kick_and_failure_keep_original_parent_bits() {
        // The T at (2,0) can slide from the left in the first parent.
        // Adding (1,0) seals that approach. The blocker at (1,1) then
        // forces a later SRS kick that lands in precisely the same cells.
        let target = 0x201c;
        let initial = 0x4000;
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, 3, initial, target)
                .unwrap();
        let row = catalog.skeleton_id(PieceKind::T, target).unwrap();
        let locks = super::super::target_locks(&catalog, row, 0).unwrap();
        let mut workspace = ReachabilityWorkspace::default();
        workspace.configure_kick_profile(KickTableProfileId::Srs90, false);
        let (slide, sealed, kick) = (1 << 9, 1 << 32, 1 << 63);
        let lanes = slide | sealed | kick;
        let placements = [2, 1 << 11];
        let owners = [sealed | kick, kick];
        for active in [lanes, slide, sealed, kick, slide | kick] {
            let mut work = SymbolicPrefixWork::default();
            let occupied = occupancy_planes(initial, &placements, &owners, active, &mut work);
            assert_eq!(
                slide_lanes(10, target, &occupied, active, &mut work),
                active & slide
            );
            for enabled in [false, true] {
                let result = resolve(
                    &catalog,
                    PieceKind::T,
                    &locks,
                    initial,
                    &placements,
                    &owners,
                    active,
                    enabled,
                    &mut workspace,
                    &ExecutionControl::default(),
                    &mut work,
                );
                assert_eq!(result, Ok(active & (slide | kick)));
            }
        }
    }
}
