use super::{
    catalog::GeometryCatalog,
    geometry::{pack_piece_counts, TargetGroup},
    geometry_domain::{row_feasible, DomainSupportCache},
    geometry_family::{GeometrySolutionFamily, FAMILY_EMPTY, FAMILY_INVALID},
    piece_index, MAX_BOARD64_PIECES,
};

const COMPONENT_ENUMERATION_NODE_LIMIT: usize = 8_192;
const COMPONENT_MAX_CELLS: u32 = 16;
// On an empty board the component compiler enumerates only the smallest
// of at least two parts. Each operation covers four cells.
pub(super) const EMPTY_COMPONENT_MAX_PIECES: u8 = (COMPONENT_MAX_CELLS / 8) as u8;
const SEPARATOR_JOIN_MAX_CELLS: u32 = 24;
const SEPARATOR_JOIN_MAX_RESIDUAL_CELLS: u32 = COMPONENT_MAX_CELLS;
const SEPARATOR_JOIN_MAX_PATHS: u128 = 1_000_000;

#[derive(Clone, Copy, Debug)]
pub(super) struct ComponentFamilyEntry {
    pub piece_signature: u32,
    pub family: u32,
    path_count: u128,
}

#[derive(Debug)]
pub(super) struct ComponentPlan {
    pub owner_cells: u64,
    pub remainder_cells: u64,
    pub entries: Vec<ComponentFamilyEntry>,
    pub expanded_nodes: usize,
}

pub(super) enum ComponentPlanResult {
    NotApplicable,
    Impossible,
    Complete { family: u32, expanded_nodes: usize },
    Ready(ComponentPlan),
    StorageUnavailable,
}

// Component compilation keeps each bounded scratch surface explicit.
#[allow(clippy::too_many_arguments)]
pub(super) fn compile_component_plan(
    catalog: &GeometryCatalog,
    remaining: u64,
    depth: u8,
    used_counts: [u8; 7],
    targets: &[TargetGroup],
    admissible_prefixes: &[u32],
    feasible_piece_mask: u8,
    active: Option<&DomainSupportCache>,
    family: &mut GeometrySolutionFamily,
) -> ComponentPlanResult {
    if remaining.count_ones() < 8 || !component_analysis_should_run(catalog, remaining, depth) {
        return ComponentPlanResult::NotApplicable;
    }
    if catalog.initial_board() != 0 && remaining.count_ones() <= SEPARATOR_JOIN_MAX_RESIDUAL_CELLS {
        if let Some(split) = catalog.separator_catalog().certified_split(remaining) {
            if let Some(result) = compile_separator_join(
                catalog,
                split.owner_cells,
                split.remainder_cells,
                used_counts,
                targets,
                admissible_prefixes,
                family,
            ) {
                return result;
            }
        }
    }
    #[cfg(feature = "local-search-ab")]
    let active = active.filter(|_| {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ENABLED.get_or_init(|| std::env::var("CLEARRA_AB_ACTIVE_COMPONENTS").as_deref() != Ok("0"))
    });
    let mut ids = [0; 128];
    let rows = active
        .and_then(|cache| cache.active_words(depth, remaining, feasible_piece_mask))
        .and_then(|words| ComponentRows::collect(words, feasible_piece_mask, &mut ids));
    let Some(components) = decompose(catalog, remaining, feasible_piece_mask, rows) else {
        return ComponentPlanResult::Impossible;
    };
    if components.len() <= 1 {
        return ComponentPlanResult::NotApplicable;
    }
    if components
        .iter()
        .any(|component| !component.count_ones().is_multiple_of(4))
    {
        return ComponentPlanResult::Impossible;
    }
    let Some((component, remainder)) = canonical_composition_owner(remaining, &components) else {
        return ComponentPlanResult::NotApplicable;
    };
    if component.count_ones() > COMPONENT_MAX_CELLS {
        return ComponentPlanResult::NotApplicable;
    }

    let mut compiler = component_compiler(catalog, admissible_prefixes, used_counts);
    compiler.active = rows;
    compiler.enumerate(component, 0, family);
    if compiler.storage_unavailable {
        return ComponentPlanResult::StorageUnavailable;
    }
    if compiler.aborted {
        return ComponentPlanResult::NotApplicable;
    }
    if compiler.entries.is_empty() {
        return ComponentPlanResult::Impossible;
    }
    compiler
        .entries
        .sort_unstable_by_key(|entry| entry.piece_signature);
    ComponentPlanResult::Ready(ComponentPlan {
        owner_cells: component,
        remainder_cells: remainder,
        entries: compiler.entries,
        expanded_nodes: compiler.expanded_nodes,
    })
}

fn canonical_composition_owner(remaining: u64, components: &[u64]) -> Option<(u64, u64)> {
    if remaining == 0 || components.len() <= 1 {
        return None;
    }
    let mut partition = 0_u64;
    let mut previous_key = None;
    for component in components.iter().copied() {
        let key = (component.count_ones(), component.trailing_zeros());
        if component == 0
            || component & !remaining != 0
            || partition & component != 0
            || previous_key.is_some_and(|previous| previous >= key)
        {
            return None;
        }
        partition |= component;
        previous_key = Some(key);
    }
    if partition != remaining {
        return None;
    }
    let owner = components[0];
    let remainder = remaining & !owner;
    (owner != 0 && remainder != 0 && owner & remainder == 0).then_some((owner, remainder))
}

// A short-lived ordered list shared by the connectivity flood and the
// component search. The latter may remove cells or kinds, so it still
// filters each row. A broader custom prefix domain needs the full catalog.
#[derive(Clone, Copy)]
struct ComponentRows<'a> {
    ids: &'a [u32],
    allowed: u8,
}

impl<'a> ComponentRows<'a> {
    fn collect(words: &[u64], allowed: u8, buffer: &'a mut [u32]) -> Option<Self> {
        let mut n = 0;
        for (index, &word) in words.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                // Overflow simply selects the original support lists.
                *buffer.get_mut(n)? = index as u32 * 64 + bits.trailing_zeros();
                bits &= bits - 1;
                n += 1;
            }
        }
        Some(Self {
            ids: &buffer[..n],
            allowed,
        })
    }
}

fn supporting<'a>(
    catalog: &'a GeometryCatalog,
    active: Option<ComponentRows<'a>>,
    cell: u8,
    allowed: u8,
) -> impl Iterator<Item = u32> + 'a {
    let active = active.filter(|rows| allowed & !rows.allowed == 0);
    let rows = active.map_or_else(|| catalog.support(cell), |rows| rows.ids);
    rows.iter()
        .copied()
        .filter(move |&id| active.is_none() || catalog.skeleton(id).cells & (1 << cell) != 0)
}

struct ComponentCompiler<'a> {
    active: Option<ComponentRows<'a>>,
    catalog: &'a GeometryCatalog,
    admissible_prefixes: &'a [u32],
    base_used_counts: [u8; 7],
    local_counts: [u8; 7],
    rows: [u32; MAX_BOARD64_PIECES],
    entries: Vec<ComponentFamilyEntry>,
    expanded_nodes: usize,
    aborted: bool,
    storage_unavailable: bool,
}

impl ComponentCompiler<'_> {
    fn enumerate(&mut self, remaining: u64, depth: usize, family: &mut GeometrySolutionFamily) {
        if self.aborted || self.storage_unavailable {
            return;
        }
        self.expanded_nodes = self.expanded_nodes.saturating_add(1);
        if self.expanded_nodes > COMPONENT_ENUMERATION_NODE_LIMIT {
            self.aborted = true;
            return;
        }
        if remaining == 0 {
            self.record_solution(depth, family);
            return;
        }
        if depth >= MAX_BOARD64_PIECES || !remaining.count_ones().is_multiple_of(4) {
            return;
        }
        let feasible_piece_mask = self.feasible_piece_mask();
        let Some(pivot) =
            minimum_domain_cell(self.catalog, remaining, feasible_piece_mask, self.active)
        else {
            return;
        };
        for row_id in supporting(self.catalog, self.active, pivot, feasible_piece_mask) {
            if !row_feasible(self.catalog, row_id, remaining, feasible_piece_mask) {
                continue;
            }
            let piece = piece_index(self.catalog.skeleton(row_id).piece);
            self.rows[depth] = row_id;
            self.local_counts[piece] += 1;
            self.enumerate(
                remaining ^ self.catalog.skeleton(row_id).cells,
                depth + 1,
                family,
            );
            self.local_counts[piece] -= 1;
            if self.aborted || self.storage_unavailable {
                return;
            }
        }
    }

    fn feasible_piece_mask(&self) -> u8 {
        let mut mask = 0_u8;
        for piece in 0..7 {
            let mut counts = self.base_used_counts;
            for (count, local_count) in counts.iter_mut().zip(self.local_counts) {
                *count = count.saturating_add(local_count);
            }
            counts[piece] = counts[piece].saturating_add(1);
            if self
                .admissible_prefixes
                .binary_search(&pack_piece_counts(counts))
                .is_ok()
            {
                mask |= 1_u8 << piece;
            }
        }
        mask
    }

    fn record_solution(&mut self, depth: usize, family: &mut GeometrySolutionFamily) {
        let mut path = FAMILY_EMPTY;
        for row_id in self.rows[..depth].iter().rev().copied() {
            let Some(next) = family.append(row_id, path) else {
                self.storage_unavailable = true;
                return;
            };
            path = next;
        }
        let signature = pack_piece_counts(self.local_counts);
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|entry| entry.piece_signature == signature)
        {
            let Some(union) = family.union(existing.family, path) else {
                self.storage_unavailable = true;
                return;
            };
            existing.family = union;
            existing.path_count = existing.path_count.saturating_add(1);
            return;
        }
        if self.entries.try_reserve(1).is_err() {
            self.storage_unavailable = true;
            return;
        }
        self.entries.push(ComponentFamilyEntry {
            piece_signature: signature,
            family: path,
            path_count: 1,
        });
    }
}

fn minimum_domain_cell(
    catalog: &GeometryCatalog,
    remaining: u64,
    feasible_piece_mask: u8,
    active: Option<ComponentRows<'_>>,
) -> Option<u8> {
    let mut best = None;
    let mut cells = remaining;
    while cells != 0 {
        let cell = cells.trailing_zeros() as u8;
        cells &= cells - 1;
        let count = supporting(catalog, active, cell, feasible_piece_mask)
            .filter(|row_id| row_feasible(catalog, *row_id, remaining, feasible_piece_mask))
            .count();
        if count == 0 {
            return None;
        }
        if best.is_none_or(|(_, best_count)| count < best_count) {
            best = Some((cell, count));
        }
    }
    best.map(|(cell, _)| cell)
}

fn decompose(
    catalog: &GeometryCatalog,
    remaining: u64,
    feasible_piece_mask: u8,
    active: Option<ComponentRows<'_>>,
) -> Option<Vec<u64>> {
    // The same hypergraph as the placement catalog. Flood only cells
    // reached in this residual. A connecting hyperedge proves support for
    // every cell it adds. Once all cells are connected, no other catalog
    // row can change the partition.
    let mut unseen = remaining;
    let mut components = Vec::new();
    while unseen != 0 {
        let mut frontier = unseen & unseen.wrapping_neg();
        let mut connected = frontier;
        unseen ^= frontier;
        while frontier != 0 && unseen != 0 {
            let cell = frontier.trailing_zeros() as u8;
            frontier &= frontier - 1;
            for id in supporting(catalog, active, cell, feasible_piece_mask) {
                let cells = catalog.skeleton(id).cells;
                let added = cells & unseen;
                if added == 0 || !row_feasible(catalog, id, remaining, feasible_piece_mask) {
                    continue;
                }
                connected |= added;
                frontier |= added;
                unseen ^= added;
                if unseen == 0 {
                    break;
                }
            }
        }
        // A supported seed always belongs to a four-cell hyperedge.
        if connected.is_power_of_two() {
            return None;
        }
        components.push(connected);
    }
    components
        .sort_unstable_by_key(|component| (component.count_ones(), component.trailing_zeros()));
    Some(components)
}

fn component_analysis_should_run(catalog: &GeometryCatalog, remaining: u64, depth: u8) -> bool {
    (depth == 0 && catalog.initial_board() != 0)
        || (remaining.count_ones() <= COMPONENT_MAX_CELLS
            && spatially_disconnected(catalog.width(), remaining))
}

fn compile_separator_join(
    catalog: &GeometryCatalog,
    left_cells: u64,
    right_cells: u64,
    used_counts: [u8; 7],
    targets: &[TargetGroup],
    admissible_prefixes: &[u32],
    family: &mut GeometrySolutionFamily,
) -> Option<ComponentPlanResult> {
    if left_cells.count_ones() > SEPARATOR_JOIN_MAX_CELLS
        || right_cells.count_ones() > SEPARATOR_JOIN_MAX_CELLS
    {
        return None;
    }
    let checkpoint = family.checkpoint();
    let mut left = component_compiler(catalog, admissible_prefixes, used_counts);
    left.enumerate(left_cells, 0, family);
    if left.storage_unavailable {
        family.rewind(checkpoint);
        return Some(ComponentPlanResult::StorageUnavailable);
    }
    if left.aborted {
        family.rewind(checkpoint);
        return None;
    }
    if left.entries.is_empty() {
        family.rewind(checkpoint);
        return Some(ComponentPlanResult::Impossible);
    }

    let mut right = component_compiler(catalog, admissible_prefixes, used_counts);
    right.enumerate(right_cells, 0, family);
    if right.storage_unavailable {
        family.rewind(checkpoint);
        return Some(ComponentPlanResult::StorageUnavailable);
    }
    if right.aborted {
        family.rewind(checkpoint);
        return None;
    }
    if right.entries.is_empty() {
        family.rewind(checkpoint);
        return Some(ComponentPlanResult::Impossible);
    }

    let mut joined_path_count = 0_u128;
    for left_entry in &left.entries {
        for right_entry in &right.entries {
            if !combined_signature_is_target(
                used_counts,
                left_entry.piece_signature,
                right_entry.piece_signature,
                targets,
            ) {
                continue;
            }
            joined_path_count = joined_path_count
                .saturating_add(left_entry.path_count.saturating_mul(right_entry.path_count));
            if joined_path_count > SEPARATOR_JOIN_MAX_PATHS {
                family.rewind(checkpoint);
                return None;
            }
        }
    }

    let mut root = FAMILY_INVALID;
    for left_entry in &left.entries {
        for right_entry in &right.entries {
            if !combined_signature_is_target(
                used_counts,
                left_entry.piece_signature,
                right_entry.piece_signature,
                targets,
            ) {
                continue;
            }
            let Some(product) = family.product(left_entry.family, right_entry.family) else {
                family.rewind(checkpoint);
                return Some(ComponentPlanResult::StorageUnavailable);
            };
            let Some(union) = family.union(root, product) else {
                family.rewind(checkpoint);
                return Some(ComponentPlanResult::StorageUnavailable);
            };
            root = union;
        }
    }
    if root == FAMILY_INVALID {
        family.rewind(checkpoint);
        return Some(ComponentPlanResult::Impossible);
    }
    Some(ComponentPlanResult::Complete {
        family: root,
        expanded_nodes: left.expanded_nodes.saturating_add(right.expanded_nodes),
    })
}

fn component_compiler<'a>(
    catalog: &'a GeometryCatalog,
    admissible_prefixes: &'a [u32],
    used_counts: [u8; 7],
) -> ComponentCompiler<'a> {
    ComponentCompiler {
        active: None,
        catalog,
        admissible_prefixes,
        base_used_counts: used_counts,
        local_counts: [0; 7],
        rows: [0; MAX_BOARD64_PIECES],
        entries: Vec::new(),
        expanded_nodes: 0,
        aborted: false,
        storage_unavailable: false,
    }
}

fn combined_signature_is_target(
    mut counts: [u8; 7],
    left: u32,
    right: u32,
    targets: &[TargetGroup],
) -> bool {
    for (piece, count) in counts.iter_mut().enumerate() {
        let left_count = ((left >> (piece * 4)) & 0x0f) as u8;
        let right_count = ((right >> (piece * 4)) & 0x0f) as u8;
        let Some(combined_count) = count
            .checked_add(left_count)
            .and_then(|count| count.checked_add(right_count))
        else {
            return false;
        };
        *count = combined_count;
    }
    targets.iter().any(|target| target.key.counts() == counts)
}

// This gate needs only the first spatial component. The subsequent
// hypergraph flood still decides actual connectivity across row gaps.
fn spatially_disconnected(width: u8, remaining: u64) -> bool {
    let left = if width == 64 {
        1
    } else {
        // One bit in column zero of each complete row.
        (u64::MAX / ((1_u64 << width) - 1)) >> (64 % width)
    };
    let mut connected = remaining.isolate_lowest_one();
    while connected != remaining {
        let horizontal = ((connected & !left) >> 1) | ((connected << 1) & !left);
        // At width 64 these shifts wrap to the same single row, which
        // adds no new cells.
        let vertical = connected.wrapping_shl(width.into()) | connected.wrapping_shr(width.into());
        let next = connected | ((horizontal | vertical) & remaining);
        if next == connected {
            return true;
        }
        connected = next;
    }
    false
}

#[cfg(test)]
#[test]
fn spatial_gate_keeps_row_edges_separate_and_vertical_neighbours_connected() {
    for width in 1..=64 {
        for cell in 0..64 / width * width - 1 {
            let row_edge = (cell + 1) % width == 0;
            let separated = row_edge && width != 1;
            assert_eq!(spatially_disconnected(width, 3 << cell), separated);
            if cell + width < 64 / width * width {
                let column = (1_u64 << cell) | (1_u64 << (cell + width));
                assert!(!spatially_disconnected(width, column));
            }
        }
    }
}

#[cfg(test)]
#[test]
fn component_flood_uses_actual_gapped_cells_and_respects_piece_exhaustion() {
    use clearra_core_domain::piece::piece_kind::PieceKind;
    let full = (1_u64 << 40) - 1;
    let catalog =
        GeometryCatalog::compile_for_required_cells_on_dimensions(10, 4, 0, full).unwrap();
    let only_o = 1 << piece_index(PieceKind::O);
    // An O can span deleted rows. A missing wing in either chamber
    // leaves an unsupported cell, including a singleton after the flood.
    let left = 3 | (3 << 30);
    let right = (3 << 8) | (3 << 18);
    let both = left | right;
    assert_eq!(
        decompose(&catalog, both, only_o, None),
        Some(vec![left, right])
    );
    assert_eq!(decompose(&catalog, both | (1 << 39), only_o, None), None);
    assert_eq!(decompose(&catalog, both, 0, None), None);
    let strip = 0xff | (0xff << 10);
    assert_eq!(decompose(&catalog, strip, only_o, None), Some(vec![strip]));

    let mut cache = DomainSupportCache::default();
    for remaining in [both, strip] {
        let (_, enabled) = cache.minimum(&catalog, remaining, only_o, false, 0);
        // The full-catalog A/B switch may deliberately bypass active rows.
        if !enabled {
            continue;
        }
        let words = cache.active_words(0, remaining, only_o).unwrap();
        let mut ids = [0; 128];
        let active = Some(ComponentRows::collect(words, only_o, &mut ids).unwrap());
        assert_eq!(
            decompose(&catalog, remaining, only_o, active),
            decompose(&catalog, remaining, only_o, None)
        );
        assert!(ComponentRows::collect(words, only_o, &mut []).is_none());
        assert!(cache.active_words(0, remaining, 0x7f).is_none());
        for allowed in [only_o, 0x7f, 0] {
            assert_eq!(
                minimum_domain_cell(&catalog, remaining, allowed, active),
                minimum_domain_cell(&catalog, remaining, allowed, None)
            );
            for cell in 0..40 {
                let ids = |rows| {
                    supporting(&catalog, rows, cell, allowed)
                        .filter(|&id| row_feasible(&catalog, id, remaining, allowed))
                        .collect::<Vec<_>>()
                };
                assert_eq!(ids(active), ids(None));
            }
        }
    }
}
