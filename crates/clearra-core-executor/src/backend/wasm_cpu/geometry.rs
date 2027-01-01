use std::sync::Arc;

use clearra_core_domain::execution_cancellation::ExecutionControl;
use clearra_core_domain::solution::normalized_tiling_solution::{
    PiecePlacementMask, StandardBoard64TilingIdentity,
};
use clearra_coverage::pattern::pattern_bitset::PatternBitSet;
use clearra_supply::pattern_universe::{
    MaterializedPatternUniverse, MaterializedPatternUniverseStructure, PackingMultisetFamily,
    PatternPiecePositionIndex, PatternPiecePositionIndexCompileAdvance,
    PatternPiecePositionIndexCompileSession, PieceMultisetKey,
};

#[cfg(any(test, feature = "local-search-ab"))]
use super::mix_digest;
use super::{
    catalog::GeometryCatalog,
    exact_collections::ExactHashMap,
    geometry_component::{compile_component_plan, ComponentFamilyEntry, ComponentPlanResult},
    geometry_domain::{
        hall_impossible, DomainPropagation, DomainStatus, DomainSupportCache, SameTileParentMode,
    },
    geometry_family::{
        row_orders, FamilyNodeKind, FamilyUnion, GeometrySolutionFamily, PathCounts, ALL_ORDERS,
        FAMILY_EMPTY, FAMILY_INVALID,
    },
    geometry_projection::ProjectionReachabilityCache,
    piece_index, WasmExactSearchError, MAX_BOARD64_PIECES,
};

const NO_ROW: u32 = u32::MAX;
const RESIDUAL_ENTRY_CHUNK_CAPACITY: usize = 4096;
const AVAILABLE_ROW_CACHE_MAX_ROWS: usize = 8 * 1024 * 1024;
const TARGET_PATTERN_SCAN_WORK_BUDGET: usize = 8_192;

#[path = "geometry_residual_equivalence.rs"]
mod residual_equivalence;

#[path = "geometry_prefix_pruning.rs"]
mod prefix_pruning;
#[cfg(test)]
#[path = "geometry_prefix_pruning_tests.rs"]
pub(super) mod prefix_pruning_tests;

const PHYSICAL_PREFIX_WORK_QUANTUM: usize = 4_096;
const PREFIX_DEPENDENCY_VERIFIED: u8 = 1;
const PREFIX_FIRST_CLEAR_VERIFIED: u8 = 2;
const PREFIX_IMPOSSIBLE: u8 = 4;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum PhysicalPrefixMode {
    #[default]
    Disabled,
    /// Retain every original leaf, digest and ordinal; skip verification only.
    MarkCandidates,
    /// No raw candidate digest is requested. Exact counts preserve ordinals.
    SkipSubtrees,
}

impl PhysicalPrefixMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::MarkCandidates => "preserve-raw-candidates",
            Self::SkipSubtrees => "skip-subtrees-preserve-ordinals",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PhysicalPrefixStats {
    pub dependency_checks: usize,
    pub first_clear_checks: usize,
    pub negative_prefixes: usize,
    pub certified_candidates: usize,
    pub skipped_candidates: usize,
    pub emitted_candidates: usize,
}

impl PhysicalPrefixStats {
    fn add(&mut self, other: Self) {
        self.dependency_checks = self
            .dependency_checks
            .saturating_add(other.dependency_checks);
        self.first_clear_checks = self
            .first_clear_checks
            .saturating_add(other.first_clear_checks);
        self.negative_prefixes = self
            .negative_prefixes
            .saturating_add(other.negative_prefixes);
        self.certified_candidates = self
            .certified_candidates
            .saturating_add(other.certified_candidates);
        self.skipped_candidates = self
            .skipped_candidates
            .saturating_add(other.skipped_candidates);
        self.emitted_candidates = self
            .emitted_candidates
            .saturating_add(other.emitted_candidates);
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct PhysicalPrefixSummary {
    distributed_skip_stats: bool,
    dependencies: prefix_pruning::Dependencies,
    mode: PhysicalPrefixMode,
    stats: PhysicalPrefixStats,
    raw_candidates: usize,
    last_original_ordinal: Option<usize>,
}

#[cfg(any(feature = "local-search-ab", test))]
fn incremental_domain_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("CLEARRA_INCREMENTAL_DOMAIN").as_deref() == Ok("1"))
}

#[cfg(any(feature = "local-search-ab", test))]
fn minimum_domain_modes() -> (bool, bool) {
    static MODES: std::sync::OnceLock<(bool, bool)> = std::sync::OnceLock::new();
    *MODES.get_or_init(|| {
        (
            // Unset and explicit 0 use the product path. Only explicit
            // 1 opts into the exact pivot-cutoff experiment.
            std::env::var("CLEARRA_MINIMUM_DOMAIN_CUTOFF").as_deref() == Ok("1"),
            std::env::var("CLEARRA_MINIMUM_DOMAIN_WORK").as_deref() == Ok("1"),
        )
    })
}

/// Exact compact-domain activity of completed family compilers only. This
/// excludes early projection/cache exits, extended domains and incomplete
/// families. A zero means none in the recorded families.
#[cfg(any(feature = "local-search-ab", test))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GeometryDomainExperimentTotals {
    pub completed_families: u64,
    pub minimum_compiles: u64,
    pub minimum_resource_authoritative: u64,
    pub minimum_below_seven_pieces: u64,
    pub minimum_empty_origin: u64,
    /// Optional work counts for the minimum route; do not mix with the
    /// advanced support cache or uninstrumented timing runs.
    pub minimum_profiled_compiles: u64,
    pub minimum_incidence_rows_scanned: u64,
    pub minimum_incidence_rows_skipped: u64,
    pub minimum_cells_cut_off: u64,
    /// Reference route only. A full recompute inside the incremental route
    /// is still an incremental compile, with zero reused cells.
    pub advanced_full_compiles: u64,
    pub advanced_incremental_compiles: u64,
    /// Counts advanced-route cell support work, not minimum-route scans.
    pub support_cells_reused: u64,
    pub support_cells_recomputed: u64,
    pub same_tile_parent_scans: u64,
    pub same_tile_parent_reuses: u64,
    pub apdp_static_checks: u64,
    pub apdp_static_complete: u64,
    pub apdp_pivot_tightenings: u64,
}

#[cfg(any(feature = "local-search-ab", test))]
impl GeometryDomainExperimentTotals {
    fn record_minimum(&mut self, resource_authoritative: bool, target_depth: u8) {
        self.minimum_compiles += 1;
        // Reasons are disjoint, in the order used by the routing decision.
        if resource_authoritative {
            self.minimum_resource_authoritative += 1;
        } else if target_depth < 7 {
            self.minimum_below_seven_pieces += 1;
        } else {
            self.minimum_empty_origin += 1;
        }
    }

    fn record_advanced(
        &mut self,
        incremental: bool,
        observation: super::geometry_domain::DomainCompileObservation,
        reused: u32,
    ) {
        if incremental {
            self.advanced_incremental_compiles += 1;
        } else {
            self.advanced_full_compiles += 1;
        }
        self.support_cells_reused += u64::from(reused);
        self.support_cells_recomputed +=
            u64::from(observation.support_cells_examined.count_ones() - reused);
        self.same_tile_parent_scans += u64::from(observation.same_tile_parent_scans);
        self.same_tile_parent_reuses += u64::from(observation.same_tile_parent_reuses);
        self.apdp_static_checks += u64::from(observation.apdp_static_check);
        self.apdp_static_complete += u64::from(observation.apdp_static_complete);
        self.apdp_pivot_tightenings += u64::from(observation.apdp_pivot_tightened);
    }

    #[cfg(feature = "local-search-ab")]
    fn merge_completed_family(&mut self, family: Self) {
        let counters = [
            (&mut self.completed_families, family.completed_families),
            (&mut self.minimum_compiles, family.minimum_compiles),
            (
                &mut self.minimum_resource_authoritative,
                family.minimum_resource_authoritative,
            ),
            (
                &mut self.minimum_below_seven_pieces,
                family.minimum_below_seven_pieces,
            ),
            (&mut self.minimum_empty_origin, family.minimum_empty_origin),
            (
                &mut self.minimum_profiled_compiles,
                family.minimum_profiled_compiles,
            ),
            (
                &mut self.minimum_incidence_rows_scanned,
                family.minimum_incidence_rows_scanned,
            ),
            (
                &mut self.minimum_incidence_rows_skipped,
                family.minimum_incidence_rows_skipped,
            ),
            (
                &mut self.minimum_cells_cut_off,
                family.minimum_cells_cut_off,
            ),
            (
                &mut self.advanced_full_compiles,
                family.advanced_full_compiles,
            ),
            (
                &mut self.advanced_incremental_compiles,
                family.advanced_incremental_compiles,
            ),
            (&mut self.support_cells_reused, family.support_cells_reused),
            (
                &mut self.support_cells_recomputed,
                family.support_cells_recomputed,
            ),
            (
                &mut self.same_tile_parent_scans,
                family.same_tile_parent_scans,
            ),
            (
                &mut self.same_tile_parent_reuses,
                family.same_tile_parent_reuses,
            ),
            (&mut self.apdp_static_checks, family.apdp_static_checks),
            (&mut self.apdp_static_complete, family.apdp_static_complete),
            (
                &mut self.apdp_pivot_tightenings,
                family.apdp_pivot_tightenings,
            ),
        ];
        for (total, delta) in counters {
            *total = total.saturating_add(delta);
        }
    }
}

#[cfg(feature = "local-search-ab")]
fn completed_domain_totals() -> std::sync::MutexGuard<'static, GeometryDomainExperimentTotals> {
    static TOTALS: std::sync::OnceLock<std::sync::Mutex<GeometryDomainExperimentTotals>> =
        std::sync::OnceLock::new();
    TOTALS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Process diagnostic totals; read after joining the search workers. Not a
/// per-session receipt when multiple experiments share a process.
#[cfg(feature = "local-search-ab")]
pub fn geometry_domain_experiment_totals() -> GeometryDomainExperimentTotals {
    *completed_domain_totals()
}

// A worker may reject a complete, sorted leaf before constructing its
// public identity. The filter is borrowed only for this traversal call.
type LeafFilter<'a> = dyn FnMut(&[u32]) -> bool + 'a;

#[derive(Clone, Copy, Debug)]
pub(super) struct GeometryCandidate {
    pub identity: StandardBoard64TilingIdentity,
    row_ids: [u32; MAX_BOARD64_PIECES],
    row_count: u8,
    pub target_index: u32,
    physically_impossible: bool,
    // Issued only by this catalog's enumerator for these immutable rows.
    // This is a nonstalling necessary closure, never physical success.
    ilc_dependency_checked: bool,
}

impl GeometryCandidate {
    pub const fn physical_prefix_impossible(&self) -> bool {
        self.physically_impossible
    }

    pub const fn ilc_dependency_checked(&self) -> bool {
        self.ilc_dependency_checked
    }

    pub fn row_ids(&self) -> &[u32] {
        &self.row_ids[..usize::from(self.row_count)]
    }

    pub(super) fn from_rows(
        catalog: &GeometryCatalog,
        target_index: u32,
        rows: &[u32],
    ) -> Option<Self> {
        if rows.len() > MAX_BOARD64_PIECES {
            return None;
        }
        let mut row_ids = [0_u32; MAX_BOARD64_PIECES];
        row_ids[..rows.len()].copy_from_slice(rows);
        row_ids[..rows.len()].sort_unstable();
        Self::from_sorted(catalog, target_index, row_ids, rows.len())
    }

    fn from_sorted(
        catalog: &GeometryCatalog,
        target_index: u32,
        row_ids: [u32; MAX_BOARD64_PIECES],
        count: usize,
    ) -> Option<Self> {
        for row_id in &row_ids[..count] {
            catalog.try_skeleton(*row_id)?;
        }
        let placements = row_ids[..count].iter().copied().map(|row_id| {
            let row = catalog.skeleton(row_id);
            PiecePlacementMask::new(row.piece, row.cells)
        });
        let identity =
            StandardBoard64TilingIdentity::from_placements(catalog.initial_board(), placements)
                .ok()?;
        Some(Self {
            identity,
            row_ids,
            row_count: count as u8,
            target_index,
            physically_impossible: false,
            // Reconstructed/external candidates carry no prior proof.
            ilc_dependency_checked: false,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct ResidualKey {
    remaining: u64,
    packed_counts: u32,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct AvailableRowKey {
    remaining: u64,
    packed_counts: u32,
    after_line_clear: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct AvailableRowSlice {
    start: u32,
    len: u16,
}

impl AvailableRowSlice {
    pub(super) const fn len(self) -> usize {
        self.len as usize
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct ResidualEntry {
    remaining: u64,
    packed_counts: u32,
    suffix_family: u32,
}

const _: () = assert!(core::mem::size_of::<ResidualEntry>() == 16);

#[derive(Debug)]
struct ResidualChunk {
    entries: Vec<ResidualEntry>,
    next: Vec<u32>,
}

#[derive(Debug)]
struct ResidualMemo {
    direct: Vec<ResidualEntry>,
    bucket_heads: Vec<u32>,
    chunks: Vec<ResidualChunk>,
    entry_count: u32,
    insertion_disabled: bool,
}

impl ResidualMemo {
    fn disabled() -> Self {
        Self {
            direct: Vec::new(),
            bucket_heads: Vec::new(),
            chunks: Vec::new(),
            entry_count: 0,
            insertion_disabled: true,
        }
    }

    fn bucket_count(piece_count: u8) -> usize {
        match piece_count {
            0..=5 => 1 << 12,
            6..=7 => 1 << 14,
            8..=10 => 1 << 18,
            _ => 1 << 20,
        }
    }

    // The authoritative planner has already admitted the bucket heads.
    // Spend that fixed space on complete entries, never on growing chains.
    // Evicting a collision can only turn a potential hit into a miss.
    fn enable_direct(&mut self, slots: usize) {
        debug_assert!(self.insertion_disabled && self.bucket_heads.is_empty());
        debug_assert!(slots.is_power_of_two());
        let mut direct = Vec::new();
        if direct.try_reserve_exact(slots).is_err() || direct.capacity() > slots {
            return;
        }
        direct.resize(
            slots,
            ResidualEntry {
                remaining: 0,
                // Seven four-bit counts leave the high nibble unused.
                packed_counts: u32::MAX,
                suffix_family: FAMILY_INVALID,
            },
        );
        self.direct = direct;
    }

    fn new(piece_count: u8) -> Self {
        let bucket_count = Self::bucket_count(piece_count);
        let mut bucket_heads = Vec::new();
        let insertion_disabled = bucket_heads.try_reserve_exact(bucket_count).is_err();
        if !insertion_disabled {
            bucket_heads.resize(bucket_count, 0);
        }
        Self {
            direct: Vec::new(),
            bucket_heads,
            chunks: Vec::new(),
            entry_count: 0,
            insertion_disabled,
        }
    }

    fn lookup(&self, key: ResidualKey) -> Option<u32> {
        if !self.direct.is_empty() {
            let entry = &self.direct[residual_hash(key) as usize & (self.direct.len() - 1)];
            return (entry.remaining == key.remaining && entry.packed_counts == key.packed_counts)
                .then_some(entry.suffix_family);
        }
        if self.bucket_heads.is_empty() {
            return None;
        }
        let bucket = residual_hash(key) as usize & (self.bucket_heads.len() - 1);
        let mut link = self.bucket_heads[bucket];
        while link != 0 {
            let index = link - 1;
            let entry = self.entry(index)?;
            if entry.remaining == key.remaining && entry.packed_counts == key.packed_counts {
                return Some(entry.suffix_family);
            }
            link = self.next(index)?;
        }
        None
    }

    // Every caller has just observed a miss. Residual recursion strictly removes cells,
    // so the same key cannot be inserted by a descendant while it is being evaluated.
    fn insert_after_miss(&mut self, key: ResidualKey, suffix_family: u32) {
        if !self.direct.is_empty() {
            let slot = residual_hash(key) as usize & (self.direct.len() - 1);
            self.direct[slot] = ResidualEntry {
                remaining: key.remaining,
                packed_counts: key.packed_counts,
                suffix_family,
            };
            return;
        }
        if self.insertion_disabled {
            return;
        }
        debug_assert!(self.lookup(key).is_none());
        if self.entry_count == u32::MAX {
            self.insertion_disabled = true;
            return;
        }
        let needs_chunk = self
            .chunks
            .last()
            .is_none_or(|chunk| chunk.entries.len() == RESIDUAL_ENTRY_CHUNK_CAPACITY);
        if needs_chunk && !self.push_chunk() {
            self.insertion_disabled = true;
            return;
        }
        self.grow_buckets_if_needed();
        let bucket = residual_hash(key) as usize & (self.bucket_heads.len() - 1);
        let previous = self.bucket_heads[bucket];
        let Some(chunk) = self.chunks.last_mut() else {
            self.insertion_disabled = true;
            return;
        };
        chunk.entries.push(ResidualEntry {
            remaining: key.remaining,
            packed_counts: key.packed_counts,
            suffix_family,
        });
        chunk.next.push(previous);
        self.entry_count += 1;
        self.bucket_heads[bucket] = self.entry_count;
    }

    fn grow_buckets_if_needed(&mut self) {
        const MAX_BUCKET_COUNT: usize = 1 << 24;
        if self.bucket_heads.len() >= MAX_BUCKET_COUNT
            || (self.entry_count as usize) < self.bucket_heads.len().saturating_mul(2)
        {
            return;
        }
        let new_len = self
            .bucket_heads
            .len()
            .saturating_mul(2)
            .min(MAX_BUCKET_COUNT);
        let mut new_heads = Vec::new();
        if new_heads.try_reserve_exact(new_len).is_err() {
            return;
        }
        new_heads.resize(new_len, 0_u32);
        for index in 0..self.entry_count {
            let entry = self
                .entry(index)
                .expect("residual memo entry index is valid");
            let bucket = residual_hash(ResidualKey {
                remaining: entry.remaining,
                packed_counts: entry.packed_counts,
            }) as usize
                & (new_len - 1);
            let previous = new_heads[bucket];
            self.set_next(index, previous);
            new_heads[bucket] = index + 1;
        }
        self.bucket_heads = new_heads;
    }

    fn push_chunk(&mut self) -> bool {
        let mut entries = Vec::new();
        let mut next = Vec::new();
        if entries
            .try_reserve_exact(RESIDUAL_ENTRY_CHUNK_CAPACITY)
            .is_err()
            || next
                .try_reserve_exact(RESIDUAL_ENTRY_CHUNK_CAPACITY)
                .is_err()
            || self.chunks.try_reserve(1).is_err()
        {
            return false;
        }
        self.chunks.push(ResidualChunk { entries, next });
        true
    }

    fn entry(&self, index: u32) -> Option<ResidualEntry> {
        let index = index as usize;
        self.chunks
            .get(index / RESIDUAL_ENTRY_CHUNK_CAPACITY)?
            .entries
            .get(index % RESIDUAL_ENTRY_CHUNK_CAPACITY)
            .copied()
    }

    fn next(&self, index: u32) -> Option<u32> {
        let index = index as usize;
        self.chunks
            .get(index / RESIDUAL_ENTRY_CHUNK_CAPACITY)?
            .next
            .get(index % RESIDUAL_ENTRY_CHUNK_CAPACITY)
            .copied()
    }

    fn set_next(&mut self, index: u32, next: u32) {
        let index = index as usize;
        let slot = self
            .chunks
            .get_mut(index / RESIDUAL_ENTRY_CHUNK_CAPACITY)
            .and_then(|chunk| chunk.next.get_mut(index % RESIDUAL_ENTRY_CHUNK_CAPACITY))
            .expect("residual memo link index is valid");
        *slot = next;
    }

    fn retained_bytes(&self) -> usize {
        self.direct.capacity() * core::mem::size_of::<ResidualEntry>()
            + self.bucket_heads.capacity() * core::mem::size_of::<u32>()
            + self.chunks.capacity() * core::mem::size_of::<ResidualChunk>()
            + self
                .chunks
                .iter()
                .map(|chunk| {
                    chunk.entries.capacity() * core::mem::size_of::<ResidualEntry>()
                        + chunk.next.capacity() * core::mem::size_of::<u32>()
                })
                .sum::<usize>()
    }
}

fn residual_hash(key: ResidualKey) -> u64 {
    #[cfg(feature = "local-search-ab")]
    {
        static REFERENCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *REFERENCE.get_or_init(|| std::env::var_os("CLEARRA_AB_RESIDUAL_FNV").is_some()) {
            return mix_digest(mix_digest(0, key.remaining), u64::from(key.packed_counts));
        }
    }
    // Bucket selection only. As in the minimum-pivot cache, fold the upper
    // board rows into the lower ones before taking the high product bits.
    // Lookup compares both original fields and never enumerates by bucket.
    let mixed = key.remaining ^ u64::from(key.packed_counts).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (mixed ^ (mixed >> 32)).wrapping_mul(0x94d0_49bb_1331_11eb) >> 32
}

#[cfg(test)]
mod residual_memo_tests {
    use super::{ResidualKey, ResidualMemo};

    #[test]
    fn next_kind_masks_match_independent_prefix_lookups() {
        let mut prefixes = Vec::new();
        for target in [[2, 1, 0, 1, 1, 1, 1], [0, 2, 1, 1, 1, 0, 2]] {
            super::enumerate_count_prefixes(target, 0, &mut [0; 7], &mut prefixes);
        }
        prefixes.sort_unstable();
        prefixes.dedup();
        let masks = super::compile_next_piece_masks(&prefixes);
        assert_eq!(masks.len(), prefixes.len());
        for (&prefix, mask) in prefixes.iter().zip(masks) {
            assert_eq!(
                mask,
                super::feasible_piece_mask_for(&prefixes, super::unpack_piece_counts(prefix),)
            );
        }
    }

    #[test]
    fn fixed_residual_cache_evicts_only_after_exact_key_checks() {
        let mut memo = ResidualMemo::disabled();
        memo.enable_direct(1);
        let empty = ResidualKey {
            remaining: 0,
            packed_counts: 0,
        };
        let left = ResidualKey {
            remaining: 0xff,
            packed_counts: 0x12,
        };
        let right = ResidualKey {
            packed_counts: 0x21,
            ..left
        };
        assert_eq!(memo.lookup(empty), None);
        memo.insert_after_miss(left, super::FAMILY_INVALID);
        assert_eq!(memo.lookup(left), Some(super::FAMILY_INVALID));
        assert_eq!(memo.lookup(right), None);
        assert_eq!(
            memo.lookup(ResidualKey {
                remaining: 0x0f,
                ..left
            }),
            None
        );
        memo.insert_after_miss(right, 32);
        assert_eq!(memo.lookup(left), None);
        assert_eq!(memo.lookup(right), Some(32));
        assert_eq!(
            memo.retained_bytes(),
            core::mem::size_of::<super::ResidualEntry>()
        );
    }

    #[test]
    fn residual_bucket_collision_preserves_both_key_fields() {
        let mut memo = ResidualMemo::new(0);
        memo.bucket_heads.truncate(1);
        let left = ResidualKey {
            remaining: 0xff,
            packed_counts: 0x12,
        };
        let right = ResidualKey {
            packed_counts: 0x21,
            ..left
        };
        memo.insert_after_miss(left, 17);
        memo.insert_after_miss(right, 32);
        assert_eq!(memo.lookup(left), Some(17));
        assert_eq!(memo.lookup(right), Some(32));
        assert_eq!(
            memo.lookup(ResidualKey {
                remaining: 0xff00,
                ..right
            }),
            None
        );
    }

    #[test]
    fn growing_residual_memo_preserves_every_exact_entry() {
        let mut memo = ResidualMemo::new(0);
        let initial_bucket_count = memo.bucket_heads.len();
        let entry_count = initial_bucket_count * 2 + 1;

        for index in 0..entry_count {
            let key = ResidualKey {
                remaining: index as u64,
                packed_counts: (index as u32).rotate_left(11),
            };
            assert_eq!(memo.lookup(key), None);
            memo.insert_after_miss(key, index as u32);
        }

        assert!(memo.bucket_heads.len() > initial_bucket_count);
        for index in 0..entry_count {
            let key = ResidualKey {
                remaining: index as u64,
                packed_counts: (index as u32).rotate_left(11),
            };
            assert_eq!(memo.lookup(key), Some(index as u32));
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FamilyCompileDomain {
    PermutationClosedGeometry,
    PermutationClosedPostClearResidual,
}

impl FamilyCompileDomain {
    pub(super) const fn allows_component_composition(self) -> bool {
        matches!(
            self,
            Self::PermutationClosedGeometry | Self::PermutationClosedPostClearResidual
        )
    }
}

struct GeometryCompilerState {
    family: GeometrySolutionFamily,
    residual_memo: ResidualMemo,
    projection_cache: ProjectionReachabilityCache,
    compile_domain: FamilyCompileDomain,
}

impl GeometryCompilerState {
    fn empty_post_clear_permutation_closed(target_depth: u8) -> Self {
        Self {
            family: GeometrySolutionFamily::new(),
            residual_memo: ResidualMemo::new(target_depth),
            projection_cache: ProjectionReachabilityCache::default(),
            compile_domain: FamilyCompileDomain::PermutationClosedPostClearResidual,
        }
    }
}

// Both clear frames use one immutable PC catalog. Their residual memos and
// families stay separate. ActiveRows rechecks remaining-cell and allowed-kind
// containment before reusing any level, including across independent roots.
// A failed mask allocation leaves the exact lookup available without retrying.
#[derive(Default)]
struct SetupGeometryPrefixes {
    // Allocation only. Each residual owns new frames and its own family
    // references. A complete traversal pops the root, and an interrupted
    // traversal discards every pending frame before handing storage back.
    stack: Vec<CompileFrame>,
    counts: Vec<u32>,
    next_piece_masks: Option<Vec<u8>>,
    domain_support_cache: DomainSupportCache,
}

pub(super) struct GeometryCompletionOracle {
    permutation_closed_state: Option<GeometryCompilerState>,
    post_clear_state: Option<GeometryCompilerState>,
    targets: Arc<[TargetGroup]>,
    geometry_prefixes: SetupGeometryPrefixes,
    execution_prefixes: Vec<u32>,
    execution_next_piece_masks: Option<Vec<u8>>,
    target_depth: u8,
    traversal_marks: Vec<u32>,
    row_words: Vec<u64>,
    traversal_generation: u32,
    traversal_stack: Vec<u32>,
    available_row_cache: ExactHashMap<AvailableRowKey, AvailableRowSlice>,
    available_row_arena: Vec<u32>,
    available_row_cache_enabled: bool,
}

impl GeometryCompletionOracle {
    fn new(
        (state, geometry_prefixes): (GeometryCompilerState, SetupGeometryPrefixes),
        targets: Arc<[TargetGroup]>,
        execution_prefixes: Vec<u32>,
        target_depth: u8,
        skeleton_count: usize,
    ) -> Result<Self, WasmExactSearchError> {
        let family_value_count = state.family.node_count() as usize + 2;
        let mut traversal_marks = Vec::new();
        traversal_marks
            .try_reserve_exact(family_value_count)
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "setup_completion_traversal_storage_unavailable",
                )
            })?;
        traversal_marks.resize(family_value_count, 0);
        let words = skeleton_count.div_ceil(64);
        let mut row_words = Vec::new();
        row_words.try_reserve_exact(words).map_err(|_| {
            WasmExactSearchError::InvalidProblem("setup_completion_row_storage_unavailable")
        })?;
        row_words.resize(words, 0);
        let post_clear_state =
            GeometryCompilerState::empty_post_clear_permutation_closed(target_depth);
        Ok(Self {
            permutation_closed_state: Some(state),
            post_clear_state: Some(post_clear_state),
            targets,
            geometry_prefixes,
            execution_prefixes,
            execution_next_piece_masks: None,
            target_depth,
            traversal_marks,
            row_words,
            traversal_generation: 0,
            traversal_stack: Vec::new(),
            available_row_cache: ExactHashMap::default(),
            available_row_arena: Vec::new(),
            available_row_cache_enabled: true,
        })
    }

    // The suffix interns each physical residual once per depth and no
    // prefix row token crosses this ownership transfer. Keep the PC solver's
    // residual memo and catalog incidence; discard only the row-list copies.
    pub(super) fn release_prefix_row_cache(&mut self) {
        self.available_row_cache_enabled = false;
        self.available_row_cache = ExactHashMap::default();
        self.available_row_arena = Vec::new();
    }

    pub(super) fn collect_available_rows(
        &mut self,
        remaining: u64,
        packed_counts: u32,
        after_line_clear: bool,
        catalog: &GeometryCatalog,
        output: &mut Vec<u32>,
        control: &ExecutionControl,
    ) -> Result<(), WasmExactSearchError> {
        if let Some(cached) = self.collect_available_rows_storage(
            remaining,
            packed_counts,
            after_line_clear,
            catalog,
            output,
            control,
        )? {
            let rows = self.available_rows(cached)?;
            output.try_reserve(rows.len()).map_err(|_| {
                WasmExactSearchError::InvalidProblem("setup_completion_output_storage_unavailable")
            })?;
            output.extend_from_slice(rows);
        }
        Ok(())
    }

    pub(super) fn collect_available_rows_storage(
        &mut self,
        remaining: u64,
        packed_counts: u32,
        after_line_clear: bool,
        catalog: &GeometryCatalog,
        output: &mut Vec<u32>,
        control: &ExecutionControl,
    ) -> Result<Option<AvailableRowSlice>, WasmExactSearchError> {
        output.clear();
        if remaining == 0 {
            return Ok(None);
        }
        let cache_key = AvailableRowKey {
            remaining,
            packed_counts,
            after_line_clear,
        };
        if !self.available_row_cache.is_empty() {
            if let Some(cached) = self.available_row_cache.get(&cache_key).copied() {
                return Ok(Some(cached));
            }
        }
        let Ok(prefix_index) = self.execution_prefixes.binary_search(&packed_counts) else {
            return Ok(None);
        };

        // Spend at most the old post-clear u32 prefix copy: one byte per
        // geometry mask, the rest for the independent supply domain.
        let execution_mask = self
            .execution_next_piece_masks
            .get_or_insert_with(|| {
                let budget = self
                    .geometry_prefixes
                    .counts
                    .len()
                    .saturating_mul(core::mem::size_of::<u32>() - 1);
                if self.execution_prefixes.len() <= budget {
                    compile_next_piece_masks(&self.execution_prefixes)
                } else {
                    Vec::new()
                }
            })
            .get(prefix_index)
            .copied();
        // A geometric continuation is useless if no execution prefix
        // extends the exact multiset by even one piece.
        if execution_mask == Some(0) {
            return Ok(None);
        }
        let compile_domain = if after_line_clear {
            FamilyCompileDomain::PermutationClosedPostClearResidual
        } else {
            FamilyCompileDomain::PermutationClosedGeometry
        };
        let (root, _) = self.ensure_family_root(
            ResidualKey {
                remaining,
                packed_counts,
            },
            compile_domain,
            catalog,
            control,
        )?;
        if root == FAMILY_INVALID || root == FAMILY_EMPTY {
            return Ok(None);
        }
        self.ensure_traversal_capacity(compile_domain)?;
        let count = self.collect_family_rows(root, compile_domain)?;
        output.try_reserve(count).map_err(|_| {
            WasmExactSearchError::InvalidProblem("setup_completion_output_storage_unavailable")
        })?;
        // Each append contributes one bit regardless of the number of PC
        // completions containing it. Increasing word and bit order preserves
        // the old sorted row order, including across products and unions.
        for (index, &word) in self.row_words.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                let row_id = (index as u32) * 64 + bits.trailing_zeros();
                bits &= bits - 1;
                let row =
                    catalog
                        .try_skeleton(row_id)
                        .ok_or(WasmExactSearchError::InvalidProblem(
                            "setup_completion_family_row_invalid",
                        ))?;
                if row.cells & remaining != row.cells {
                    continue;
                }
                let piece = piece_index(row.piece);
                let allowed = match execution_mask {
                    Some(mask) => mask & (1 << piece) != 0,
                    None => add_packed_piece(packed_counts, piece)
                        .is_some_and(|next| self.execution_prefixes.binary_search(&next).is_ok()),
                };
                if allowed {
                    output.push(row_id);
                }
            }
        }
        self.cache_available_rows(cache_key, output);
        Ok(None)
    }

    pub(super) fn available_rows(
        &self,
        cached: AvailableRowSlice,
    ) -> Result<&[u32], WasmExactSearchError> {
        let start = cached.start as usize;
        let end = start + cached.len();
        self.available_row_arena
            .get(start..end)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "setup_completion_available_row_cache_invalid",
            ))
    }

    fn cache_available_rows(&mut self, key: AvailableRowKey, rows: &[u32]) {
        if !self.available_row_cache_enabled
            || rows.len() > usize::from(u16::MAX)
            || self.available_row_arena.len().saturating_add(rows.len())
                > AVAILABLE_ROW_CACHE_MAX_ROWS
        {
            return;
        }
        let Ok(start) = u32::try_from(self.available_row_arena.len()) else {
            self.available_row_cache_enabled = false;
            return;
        };
        let Ok(len) = u16::try_from(rows.len()) else {
            return;
        };
        if self.available_row_arena.try_reserve(rows.len()).is_err()
            || self.available_row_cache.try_reserve(1).is_err()
        {
            self.available_row_cache_enabled = false;
            return;
        }
        self.available_row_arena.extend_from_slice(rows);
        self.available_row_cache
            .insert(key, AvailableRowSlice { start, len });
    }

    fn collect_family_rows(
        &mut self,
        root: u32,
        compile_domain: FamilyCompileDomain,
    ) -> Result<usize, WasmExactSearchError> {
        self.row_words.fill(0);
        let mut count = 0;
        self.advance_traversal_generation();
        self.traversal_stack.clear();
        self.traversal_stack.try_reserve(64).map_err(|_| {
            WasmExactSearchError::InvalidProblem("setup_completion_stack_storage_unavailable")
        })?;
        self.traversal_stack.push(root);
        while let Some(reference) = self.traversal_stack.pop() {
            if reference == FAMILY_INVALID || reference == FAMILY_EMPTY {
                continue;
            }
            let index = reference as usize;
            let mark =
                self.traversal_marks
                    .get_mut(index)
                    .ok_or(WasmExactSearchError::InvalidProblem(
                        "setup_completion_family_reference_invalid",
                    ))?;
            if *mark == self.traversal_generation {
                continue;
            }
            *mark = self.traversal_generation;
            let node = self
                .compiler_state(compile_domain)
                .family
                .node(reference)
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "setup_completion_family_node_missing",
                ))?;
            match node.kind {
                FamilyNodeKind::Append => {
                    let word = self.row_words.get_mut(node.row_id as usize / 64).ok_or(
                        WasmExactSearchError::InvalidProblem("setup_completion_family_row_invalid"),
                    )?;
                    let bit = 1_u64 << (node.row_id % 64);
                    count += usize::from(*word & bit == 0);
                    *word |= bit;
                    self.traversal_stack.push(node.left);
                }
                FamilyNodeKind::Union | FamilyNodeKind::Product => {
                    self.traversal_stack.push(node.left);
                    self.traversal_stack.push(node.right);
                }
            }
        }
        Ok(count)
    }

    fn ensure_family_root(
        &mut self,
        key: ResidualKey,
        compile_domain: FamilyCompileDomain,
        catalog: &GeometryCatalog,
        control: &ExecutionControl,
    ) -> Result<(u32, bool), WasmExactSearchError> {
        if let Some(root) = self
            .compiler_state(compile_domain)
            .residual_memo
            .lookup(key)
        {
            return Ok((root, true));
        }

        let used_counts = unpack_piece_counts(key.packed_counts);
        let used_total = used_counts.iter().copied().sum::<u8>();
        let valid = used_total <= self.target_depth
            && key.remaining.count_ones() as usize
                == usize::from(self.target_depth - used_total) * 4
            && self
                .geometry_prefixes
                .counts
                .binary_search(&key.packed_counts)
                .is_ok();
        if !valid {
            self.compiler_state_mut(compile_domain)
                .residual_memo
                .insert_after_miss(key, FAMILY_INVALID);
            return Ok((FAMILY_INVALID, false));
        }

        let state = self
            .compiler_state_slot(compile_domain)
            .take()
            .expect("setup completion compiler state exists");
        let mut compiler = FamilyCompiler::from_residual(
            key.remaining,
            Arc::clone(&self.targets),
            used_counts,
            state,
            std::mem::take(&mut self.geometry_prefixes),
        );
        let mut work = 0_usize;
        let result = loop {
            if work & 1023 == 0 && control.is_cancelled() {
                break Err(WasmExactSearchError::Cancelled);
            }
            work = work.saturating_add(1);
            match compiler.advance(catalog) {
                CompileAdvance::Pending => {}
                CompileAdvance::Complete => break Ok((compiler.root_family, false)),
                CompileAdvance::ResourceIncomplete => {
                    break Err(WasmExactSearchError::InvalidProblem(
                        "setup_completion_family_storage_unavailable",
                    ));
                }
            }
        };
        let (state, prefixes) = compiler.into_completion_state();
        *self.compiler_state_slot(compile_domain) = Some(state);
        self.geometry_prefixes = prefixes;
        result
    }

    fn ensure_traversal_capacity(
        &mut self,
        compile_domain: FamilyCompileDomain,
    ) -> Result<(), WasmExactSearchError> {
        let required = self.compiler_state(compile_domain).family.node_count() as usize + 2;
        if required <= self.traversal_marks.len() {
            return Ok(());
        }
        self.traversal_marks
            .try_reserve(required - self.traversal_marks.len())
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "setup_completion_traversal_storage_unavailable",
                )
            })?;
        self.traversal_marks.resize(required, 0);
        Ok(())
    }

    fn advance_traversal_generation(&mut self) {
        self.traversal_generation = self.traversal_generation.wrapping_add(1);
        if self.traversal_generation == 0 {
            self.traversal_marks.fill(0);
            self.traversal_generation = 1;
        }
    }

    fn compiler_state(&self, compile_domain: FamilyCompileDomain) -> &GeometryCompilerState {
        self.compiler_state_slot_ref(compile_domain)
            .as_ref()
            .expect("setup completion compiler state exists")
    }

    fn compiler_state_mut(
        &mut self,
        compile_domain: FamilyCompileDomain,
    ) -> &mut GeometryCompilerState {
        self.compiler_state_slot(compile_domain)
            .as_mut()
            .expect("setup completion compiler state exists")
    }

    fn compiler_state_slot_ref(
        &self,
        compile_domain: FamilyCompileDomain,
    ) -> &Option<GeometryCompilerState> {
        match compile_domain {
            FamilyCompileDomain::PermutationClosedGeometry => &self.permutation_closed_state,
            FamilyCompileDomain::PermutationClosedPostClearResidual => &self.post_clear_state,
        }
    }

    fn compiler_state_slot(
        &mut self,
        compile_domain: FamilyCompileDomain,
    ) -> &mut Option<GeometryCompilerState> {
        match compile_domain {
            FamilyCompileDomain::PermutationClosedGeometry => &mut self.permutation_closed_state,
            FamilyCompileDomain::PermutationClosedPostClearResidual => &mut self.post_clear_state,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct TargetGroup {
    pub key: PieceMultisetKey,
    pub pattern_index_id: u32,
    // Immutable sorted family. An alias points back to its first owner.
    // An owner stores the inclusive end of the following run of aliases
    // (possibly itself). No extra allocation or per-target field is needed.
    pub membership_owner: u32,
    pub possible_patterns: Arc<PatternBitSet>,
    pub pattern_index: Option<Arc<PatternPiecePositionIndex>>,
}

impl TargetGroup {
    fn membership_owner_index(&self) -> usize {
        self.membership_owner.min(self.pattern_index_id) as usize
    }

    /// Witness-only verification preserves candidate membership only when the
    /// target group contains one concrete queue language.
    pub fn single_pattern_witness_is_exact(&self) -> bool {
        self.pattern_index.is_some() && self.possible_patterns.count_ones() == 1
    }
}

#[derive(Clone, Copy, Debug)]
struct CompileFrame {
    remaining: u64,
    component_cells: u64,
    component_remainder: u64,
    key: ResidualKey,
    active_support: bool,
    support_cursor: usize,
    support_end: usize,
    feasible_piece_mask: u8,
    depth: u8,
    entered: bool,
    chosen_row: u32,
    chosen_component_family: u32,
    chosen_component_signature: u32,
    component_entry_cursor: usize,
    component_entry_end: usize,
    component_scratch_checkpoint: usize,
    domain: DomainPropagation,
    union_levels: FamilyUnion,
}

impl CompileFrame {
    fn root(remaining: u64) -> Self {
        Self::child(remaining, 0, NO_ROW, 0)
    }

    fn child(
        remaining: u64,
        depth: u8,
        chosen_row: u32,
        component_scratch_checkpoint: usize,
    ) -> Self {
        Self {
            remaining,
            component_cells: 0,
            component_remainder: 0,
            key: ResidualKey {
                remaining,
                packed_counts: 0,
            },
            active_support: false,
            support_cursor: 0,
            support_end: 0,
            feasible_piece_mask: 0,
            depth,
            entered: false,
            chosen_row,
            chosen_component_family: FAMILY_INVALID,
            chosen_component_signature: 0,
            component_entry_cursor: 0,
            component_entry_end: 0,
            component_scratch_checkpoint,
            domain: DomainPropagation::empty(),
            union_levels: FamilyUnion::EMPTY,
        }
    }
}

enum CompileAdvance {
    Pending,
    Complete,
    ResourceIncomplete,
}

#[derive(Debug)]
struct FamilyCompiler {
    equivalent_inventory: Option<residual_equivalence::EquivalentInventory>,
    targets: Arc<[TargetGroup]>,
    admissible_prefixes: Vec<u32>,
    next_piece_masks: Vec<u8>,
    compile_domain: FamilyCompileDomain,
    used_counts: [u8; 7],
    stack: Vec<CompileFrame>,
    residual_memo: ResidualMemo,
    domain_support_cache: DomainSupportCache,
    same_tile_parents: SameTileParentMode,
    #[cfg(any(feature = "local-search-ab", test))]
    incremental_domain: bool,
    #[cfg(any(feature = "local-search-ab", test))]
    domain_metrics: GeometryDomainExperimentTotals,
    projection_cache: ProjectionReachabilityCache,
    family: GeometrySolutionFamily,
    component_entries: Vec<ComponentFamilyEntry>,
    target_depth: u8,
    root_family: u32,
    expanded_nodes: usize,
    peak_frontier: usize,
    domain_pruned_states: usize,
    hall_pruned_states: usize,
    column_pruned_states: usize,
    component_compositions: usize,
    resource_authoritative: bool,
}

impl FamilyCompiler {
    fn new(required_cells: u64, targets: Arc<[TargetGroup]>) -> Self {
        let admissible_prefixes = compile_admissible_prefixes(&targets);
        let mut compiler =
            Self::new_with_admissible_prefixes(required_cells, targets, admissible_prefixes);
        #[cfg(feature = "local-search-ab")]
        if std::env::var("CLEARRA_AB_FOLD_INVENTORY").as_deref() == Ok("0") {
            return compiler;
        }
        compiler.equivalent_inventory =
            residual_equivalence::EquivalentInventory::compile(&compiler.targets);
        compiler
    }

    fn try_new(
        required_cells: u64,
        targets: Arc<[TargetGroup]>,
    ) -> Result<Self, WasmExactSearchError> {
        let admissible_prefixes = compile_admissible_prefixes_checked(&targets)?;
        let target_depth = targets.first().map_or(0, |target| target.key.total_count());
        let mut stack = Vec::new();
        stack
            .try_reserve_exact(usize::from(target_depth).saturating_add(1))
            .map_err(|_| {
                WasmExactSearchError::InvalidProblem(
                    "wasm_geometry_compile_stack_storage_unavailable",
                )
            })?;
        stack.push(CompileFrame::root(required_cells));
        Ok(Self {
            equivalent_inventory: None,
            targets,
            admissible_prefixes,
            next_piece_masks: Vec::new(),
            compile_domain: FamilyCompileDomain::PermutationClosedGeometry,
            used_counts: [0; 7],
            stack,
            residual_memo: ResidualMemo::disabled(),
            domain_support_cache: DomainSupportCache::default(),
            same_tile_parents: SameTileParentMode::from_experiment(),
            #[cfg(any(feature = "local-search-ab", test))]
            incremental_domain: incremental_domain_enabled(),
            #[cfg(any(feature = "local-search-ab", test))]
            domain_metrics: GeometryDomainExperimentTotals::default(),
            projection_cache: ProjectionReachabilityCache::default(),
            family: GeometrySolutionFamily::new(),
            component_entries: Vec::new(),
            target_depth,
            root_family: FAMILY_INVALID,
            expanded_nodes: 0,
            peak_frontier: 1,
            domain_pruned_states: 0,
            hall_pruned_states: 0,
            column_pruned_states: 0,
            component_compositions: 0,
            resource_authoritative: true,
        })
    }

    fn new_with_admissible_prefixes(
        required_cells: u64,
        targets: Arc<[TargetGroup]>,
        admissible_prefixes: Vec<u32>,
    ) -> Self {
        let target_depth = targets.first().map_or(0, |target| target.key.total_count());
        Self {
            equivalent_inventory: None,
            targets,
            next_piece_masks: compile_next_piece_masks(&admissible_prefixes),
            admissible_prefixes,
            compile_domain: FamilyCompileDomain::PermutationClosedGeometry,
            used_counts: [0; 7],
            stack: vec![CompileFrame::root(required_cells)],
            residual_memo: ResidualMemo::new(target_depth),
            domain_support_cache: DomainSupportCache::default(),
            same_tile_parents: SameTileParentMode::from_experiment(),
            #[cfg(any(feature = "local-search-ab", test))]
            incremental_domain: incremental_domain_enabled(),
            #[cfg(any(feature = "local-search-ab", test))]
            domain_metrics: GeometryDomainExperimentTotals::default(),
            projection_cache: ProjectionReachabilityCache::default(),
            family: GeometrySolutionFamily::new(),
            component_entries: Vec::new(),
            target_depth,
            root_family: FAMILY_INVALID,
            expanded_nodes: 0,
            peak_frontier: 1,
            domain_pruned_states: 0,
            hall_pruned_states: 0,
            column_pruned_states: 0,
            component_compositions: 0,
            resource_authoritative: false,
        }
    }

    fn from_residual(
        remaining: u64,
        targets: Arc<[TargetGroup]>,
        used_counts: [u8; 7],
        state: GeometryCompilerState,
        prefixes: SetupGeometryPrefixes,
    ) -> Self {
        let target_depth = targets.first().map_or(0, |target| target.key.total_count());
        let depth = used_counts.iter().copied().sum();
        let mut stack = prefixes.stack;
        debug_assert!(stack.is_empty());
        stack.push(CompileFrame::child(remaining, depth, NO_ROW, 0));
        Self {
            equivalent_inventory: None,
            targets,
            next_piece_masks: prefixes
                .next_piece_masks
                .unwrap_or_else(|| compile_next_piece_masks(&prefixes.counts)),
            admissible_prefixes: prefixes.counts,
            compile_domain: state.compile_domain,
            used_counts,
            stack,
            residual_memo: state.residual_memo,
            domain_support_cache: prefixes.domain_support_cache,
            same_tile_parents: SameTileParentMode::from_experiment(),
            #[cfg(any(feature = "local-search-ab", test))]
            incremental_domain: incremental_domain_enabled(),
            #[cfg(any(feature = "local-search-ab", test))]
            domain_metrics: GeometryDomainExperimentTotals::default(),
            projection_cache: state.projection_cache,
            family: state.family,
            component_entries: Vec::new(),
            target_depth,
            root_family: FAMILY_INVALID,
            expanded_nodes: 0,
            peak_frontier: 1,
            domain_pruned_states: 0,
            hall_pruned_states: 0,
            column_pruned_states: 0,
            component_compositions: 0,
            resource_authoritative: false,
        }
    }

    fn into_completion_state(mut self) -> (GeometryCompilerState, SetupGeometryPrefixes) {
        self.stack.clear();
        (
            GeometryCompilerState {
                family: self.family,
                residual_memo: self.residual_memo,
                projection_cache: self.projection_cache,
                compile_domain: self.compile_domain,
            },
            SetupGeometryPrefixes {
                stack: self.stack,
                counts: self.admissible_prefixes,
                next_piece_masks: Some(self.next_piece_masks),
                domain_support_cache: self.domain_support_cache,
            },
        )
    }

    fn advance(&mut self, catalog: &GeometryCatalog) -> CompileAdvance {
        self.advance_support(catalog, false)
    }

    fn advance_support(&mut self, catalog: &GeometryCatalog, stream: bool) -> CompileAdvance {
        if self.stack.is_empty() {
            return CompileAdvance::Complete;
        }
        let top_index = self.stack.len() - 1;
        if !self.stack[top_index].entered {
            let remaining = self.stack[top_index].remaining;
            let packed_counts = pack_piece_counts(self.used_counts);
            let key = ResidualKey {
                remaining,
                packed_counts: self.equivalent_inventory.map_or(packed_counts, |domain| {
                    domain.memo_key(self.used_counts, packed_counts)
                }),
            };
            self.stack[top_index].key = key;
            if let Some(family) = self.residual_memo.lookup(key) {
                return self.finish_top(catalog, family, false);
            }
            self.expanded_nodes = self.expanded_nodes.saturating_add(1);
            self.peak_frontier = self.peak_frontier.max(self.stack.len());
            let depth = self.stack[top_index].depth;
            if remaining == 0 {
                let family = if depth == self.target_depth && self.completed_target().is_some() {
                    FAMILY_EMPTY
                } else {
                    FAMILY_INVALID
                };
                return self.finish_top(catalog, family, true);
            }
            if depth >= self.target_depth
                || remaining.count_ones() as usize != usize::from(self.target_depth - depth) * 4
            {
                return self.finish_top(catalog, FAMILY_INVALID, true);
            }

            let feasible_piece_mask = self.feasible_piece_mask(packed_counts);
            if ProjectionReachabilityCache::cheap_residual_impossible(
                catalog.projection_catalog(),
                &self.targets,
                self.used_counts,
                remaining,
            ) {
                self.column_pruned_states = self.column_pruned_states.saturating_add(1);
                return self.finish_top(catalog, FAMILY_INVALID, true);
            }
            let advanced_analysis_enabled = !self.resource_authoritative && self.target_depth >= 7;
            let component_composition_enabled =
                advanced_analysis_enabled && self.compile_domain.allows_component_composition();
            let advanced_domain = advanced_analysis_enabled && catalog.initial_board() != 0;
            let (domain_status, domain, cell_piece_masks) = if advanced_domain {
                #[cfg(any(feature = "local-search-ab", test))]
                let incremental_domain = self.incremental_domain;
                #[cfg(not(any(feature = "local-search-ab", test)))]
                let incremental_domain = false;
                let compilation = if incremental_domain {
                    self.domain_support_cache.compile(
                        catalog,
                        depth,
                        remaining,
                        feasible_piece_mask,
                        self.same_tile_parents,
                    )
                } else {
                    DomainPropagation::compile_with_mode(
                        catalog,
                        remaining,
                        feasible_piece_mask,
                        self.same_tile_parents,
                    )
                };
                #[cfg(any(feature = "local-search-ab", test))]
                self.domain_metrics.record_advanced(
                    incremental_domain,
                    compilation.observation,
                    if incremental_domain {
                        self.domain_support_cache.reused_support_cells()
                    } else {
                        0
                    },
                );
                (
                    compilation.status,
                    compilation.propagation,
                    compilation.cell_piece_masks,
                )
            } else {
                #[cfg(any(feature = "local-search-ab", test))]
                let experiment = {
                    self.domain_metrics
                        .record_minimum(self.resource_authoritative, self.target_depth);
                    let (cutoff, profile_work) = minimum_domain_modes();
                    if profile_work {
                        let (status, propagation, work) =
                            DomainPropagation::compile_minimum_profiled(
                                catalog,
                                remaining,
                                feasible_piece_mask,
                                cutoff,
                            );
                        let totals = &mut self.domain_metrics;
                        totals.minimum_profiled_compiles += 1;
                        totals.minimum_incidence_rows_scanned += work.incidence_rows_scanned;
                        totals.minimum_incidence_rows_skipped += work.incidence_rows_skipped;
                        totals.minimum_cells_cut_off += work.cells_cut_off;
                        Some((status, propagation))
                    } else if cutoff {
                        Some(DomainPropagation::compile_minimum_cutoff(
                            catalog,
                            remaining,
                            feasible_piece_mask,
                        ))
                    } else {
                        None
                    }
                };
                #[cfg(not(any(feature = "local-search-ab", test)))]
                let experiment = None;
                let ((status, propagation), active) = match experiment {
                    Some(pivot) => (pivot, false),
                    None => self.domain_support_cache.minimum(
                        catalog,
                        remaining,
                        feasible_piece_mask,
                        self.resource_authoritative,
                        depth,
                    ),
                };
                self.stack[top_index].active_support = active;
                (status, propagation, [0; 64])
            };
            if domain_status == DomainStatus::Empty {
                self.domain_pruned_states = self.domain_pruned_states.saturating_add(1);
                return self.finish_top(catalog, FAMILY_INVALID, true);
            }
            if advanced_domain
                && (depth <= 2 || domain.pivot_support_count >= 5)
                && hall_impossible(
                    &self.targets,
                    self.used_counts,
                    remaining,
                    &cell_piece_masks,
                )
            {
                self.hall_pruned_states = self.hall_pruned_states.saturating_add(1);
                return self.finish_top(catalog, FAMILY_INVALID, true);
            }
            let exact_projection_enabled = advanced_domain
                && remaining.count_ones() >= 24
                && (depth <= 2 || domain.pivot_support_count >= 5);
            if exact_projection_enabled
                && self.projection_cache.exact_residual_impossible(
                    catalog.projection_catalog(),
                    &self.targets,
                    self.used_counts,
                    remaining,
                )
            {
                self.column_pruned_states = self.column_pruned_states.saturating_add(1);
                return self.finish_top(catalog, FAMILY_INVALID, true);
            }
            if component_composition_enabled {
                match compile_component_plan(
                    catalog,
                    remaining,
                    depth,
                    self.used_counts,
                    &self.targets,
                    &self.admissible_prefixes,
                    feasible_piece_mask,
                    self.stack[top_index]
                        .active_support
                        .then_some(&self.domain_support_cache),
                    &mut self.family,
                ) {
                    ComponentPlanResult::NotApplicable => {}
                    ComponentPlanResult::Impossible => {
                        self.domain_pruned_states = self.domain_pruned_states.saturating_add(1);
                        return self.finish_top(catalog, FAMILY_INVALID, true);
                    }
                    ComponentPlanResult::StorageUnavailable => {
                        return CompileAdvance::ResourceIncomplete;
                    }
                    ComponentPlanResult::Complete {
                        family,
                        expanded_nodes,
                    } => {
                        self.expanded_nodes = self.expanded_nodes.saturating_add(expanded_nodes);
                        self.component_compositions = self.component_compositions.saturating_add(1);
                        return self.finish_top(catalog, family, true);
                    }
                    ComponentPlanResult::Ready(mut plan) => {
                        self.expanded_nodes =
                            self.expanded_nodes.saturating_add(plan.expanded_nodes);
                        if self
                            .component_entries
                            .try_reserve(plan.entries.len())
                            .is_ok()
                        {
                            let start = self.component_entries.len();
                            self.component_entries.append(&mut plan.entries);
                            let frame = &mut self.stack[top_index];
                            frame.component_cells = plan.owner_cells;
                            frame.component_remainder = plan.remainder_cells;
                            frame.component_entry_cursor = start;
                            frame.component_entry_end = self.component_entries.len();
                            frame.entered = true;
                            self.component_compositions =
                                self.component_compositions.saturating_add(1);
                            return CompileAdvance::Pending;
                        }
                    }
                }
            }
            let frame = &mut self.stack[top_index];
            frame.support_cursor = 0;
            frame.support_end = if frame.active_support {
                domain.pivot_support_count
            } else {
                catalog.support(domain.pivot_cell).len()
            };
            frame.feasible_piece_mask = feasible_piece_mask;
            frame.domain = domain;
            frame.entered = true;
            return CompileAdvance::Pending;
        }

        let frame = self.stack[top_index];
        if frame.component_entry_cursor < frame.component_entry_end {
            let entry = self.component_entries[frame.component_entry_cursor];
            self.stack[top_index].component_entry_cursor += 1;
            let component_piece_count = signature_total_count(entry.piece_signature);
            add_signature(&mut self.used_counts, entry.piece_signature);
            if self.stack.try_reserve(1).is_err() {
                remove_signature(&mut self.used_counts, entry.piece_signature);
                return CompileAdvance::ResourceIncomplete;
            }
            let mut child = CompileFrame::child(
                frame.component_remainder,
                frame.depth + component_piece_count,
                NO_ROW,
                self.component_entries.len(),
            );
            child.chosen_component_family = entry.family;
            child.chosen_component_signature = entry.piece_signature;
            self.stack.push(child);
            return CompileAdvance::Pending;
        }
        if frame.support_cursor < frame.support_end {
            // Stay inside this pivot's immutable support slice until we
            // descend or run out of rows. Rejected incidences change no
            // solver state and need no round trip through plan accounting.
            // Preserve the original step granularity for bounded searches.
            let support = if frame.active_support {
                self.domain_support_cache.active_support(frame.depth)
            } else {
                catalog.support(frame.domain.pivot_cell)
            };
            for (offset, &row_id) in support[frame.support_cursor..frame.support_end]
                .iter()
                .enumerate()
            {
                let cursor = frame.support_cursor + offset;
                if !frame.active_support
                    && !frame.domain.row_allowed(
                        catalog,
                        row_id,
                        frame.remaining,
                        frame.feasible_piece_mask,
                    )
                {
                    if self.resource_authoritative && !stream {
                        self.stack[top_index].support_cursor = cursor + 1;
                        return CompileAdvance::Pending;
                    }
                    continue;
                }
                self.stack[top_index].support_cursor = cursor + 1;
                let row = catalog.skeleton(row_id);
                if self.stack.try_reserve(1).is_err() {
                    return CompileAdvance::ResourceIncomplete;
                }
                self.used_counts[piece_index(row.piece)] += 1;
                self.stack.push(CompileFrame::child(
                    frame.remaining ^ row.cells,
                    frame.depth + 1,
                    row_id,
                    self.component_entries.len(),
                ));
                return CompileAdvance::Pending;
            }
        }

        let Some(family) = self.finalize_union(top_index) else {
            return CompileAdvance::ResourceIncomplete;
        };
        self.finish_top(catalog, family, true)
    }

    fn finish_top(
        &mut self,
        catalog: &GeometryCatalog,
        suffix_family: u32,
        memoize: bool,
    ) -> CompileAdvance {
        let frame = self.stack.pop().expect("geometry compile frame exists");
        self.component_entries
            .truncate(frame.component_scratch_checkpoint);
        if memoize {
            self.residual_memo
                .insert_after_miss(frame.key, suffix_family);
        }
        if frame.chosen_row == NO_ROW && frame.chosen_component_family == FAMILY_INVALID {
            self.root_family = suffix_family;
            #[cfg(any(feature = "local-search-ab", test))]
            {
                self.domain_metrics.completed_families = 1;
                #[cfg(feature = "local-search-ab")]
                completed_domain_totals().merge_completed_family(self.domain_metrics);
            }
            return CompileAdvance::Complete;
        }

        if frame.chosen_component_family != FAMILY_INVALID {
            remove_signature(&mut self.used_counts, frame.chosen_component_signature);
            if suffix_family == FAMILY_INVALID {
                return CompileAdvance::Pending;
            }
            let Some(branch) = self
                .family
                .product(frame.chosen_component_family, suffix_family)
            else {
                return CompileAdvance::ResourceIncomplete;
            };
            return if self.add_branch_to_parent(branch) {
                CompileAdvance::Pending
            } else {
                CompileAdvance::ResourceIncomplete
            };
        }

        let piece = piece_index(catalog.skeleton(frame.chosen_row).piece);
        self.used_counts[piece] -= 1;
        if suffix_family == FAMILY_INVALID {
            return CompileAdvance::Pending;
        }
        let Some(branch) = self.family.append(frame.chosen_row, suffix_family) else {
            return CompileAdvance::ResourceIncomplete;
        };
        if self.add_branch_to_parent(branch) {
            CompileAdvance::Pending
        } else {
            CompileAdvance::ResourceIncomplete
        }
    }

    fn add_branch_to_parent(&mut self, branch: u32) -> bool {
        self.stack
            .last_mut()
            .is_some_and(|parent| parent.union_levels.push(&mut self.family, branch))
    }

    fn finalize_union(&mut self, frame_index: usize) -> Option<u32> {
        self.stack[frame_index]
            .union_levels
            .finish(&mut self.family)
    }

    fn prepare_fixed_cache(&mut self, extra_slots: usize) {
        // Parallel and streaming plans can share the bucket reservation.
        // Keep the family interner even on cache hits: a direct
        // slot can be evicted and the family may then be rediscovered.
        let bytes = ResidualMemo::bucket_count(self.target_depth) * core::mem::size_of::<u32>();
        let mut slots = bytes / core::mem::size_of::<ResidualEntry>();
        if self.admissible_prefixes.len() <= bytes / 2 {
            let masks = compile_next_piece_masks(&self.admissible_prefixes);
            if !masks.is_empty() && masks.capacity() <= bytes / 2 {
                self.next_piece_masks = masks;
                slots /= 2;
            }
        }
        // The score inventory can pre-admit a larger fixed table. It
        // replaces the small direct table and dies before worker dispatch.
        self.residual_memo.enable_direct(slots.max(extra_slots));
        debug_assert!(
            self.residual_memo.retained_bytes() + self.next_piece_masks.capacity()
                <= bytes + extra_slots * core::mem::size_of::<ResidualEntry>()
        );
    }

    fn feasible_piece_mask(&self, packed_counts: u32) -> u8 {
        if !self.next_piece_masks.is_empty() {
            if let Ok(index) = self.admissible_prefixes.binary_search(&packed_counts) {
                return self.next_piece_masks[index];
            }
        }
        feasible_piece_mask_for(&self.admissible_prefixes, self.used_counts)
    }

    fn completed_target(&self) -> Option<&TargetGroup> {
        let key = PieceMultisetKey::from_counts(self.used_counts);
        self.targets
            .binary_search_by_key(&key, |target| target.key)
            .ok()
            .map(|index| &self.targets[index])
    }

    fn retained_bytes(&self) -> usize {
        target_bytes(&self.targets)
            + self.admissible_prefixes.capacity() * core::mem::size_of::<u32>()
            + self.next_piece_masks.capacity()
            + self.stack.capacity() * core::mem::size_of::<CompileFrame>()
            + self.residual_memo.retained_bytes()
            + self.domain_support_cache.retained_bytes()
            + self.projection_cache.retained_bytes()
            + self.family.retained_bytes()
            + self.component_entries.capacity() * core::mem::size_of::<ComponentFamilyEntry>()
    }

    fn set_retained_limit_bytes(&mut self, limit: u128) -> bool {
        let family_retained = self.family.retained_bytes() as u128;
        let Some(fixed_retained) = (self.retained_bytes() as u128).checked_sub(family_retained)
        else {
            return false;
        };
        let Some(family_limit) = limit.checked_sub(fixed_retained) else {
            return false;
        };
        self.family.set_retained_limit_bytes(Some(family_limit));
        self.retained_bytes() as u128 <= limit
    }

    // In a single inventory an ordinary successful family fixes its
    // remaining cells and the piece multiset. Its unique parent expansion
    // is already interned by the residual memo. Only component enumeration
    // can also construct those nodes outside the owning residual.
    fn select_node_index(&mut self, catalog: &GeometryCatalog) {
        if self.targets.len() != 1
            || self.resource_authoritative
            || self.residual_memo.insertion_disabled
            || catalog.initial_board() != 0
        {
            return;
        }
        #[cfg(feature = "local-search-ab")]
        if std::env::var("CLEARRA_AB_FAMILY_INDEX").as_deref() == Ok("1") {
            return;
        }
        self.family.index_only_components();
    }

    fn into_enumerator(
        self,
        parallel_counts: Option<&mut Option<PathCounts>>,
    ) -> (FamilyEnumerator, Option<u128>) {
        // Counting needs only the completed DAG. Release the large mutable
        // tables before allocating a count per node, not after returning.
        drop(self.residual_memo);
        drop(self.next_piece_masks);
        drop(self.admissible_prefixes);
        drop(self.domain_support_cache);
        drop(self.projection_cache);
        FamilyEnumerator::from_completed_family(
            self.targets,
            self.family,
            self.root_family,
            self.target_depth,
            parallel_counts,
        )
    }

    fn try_into_bounded_enumerator(self, limit: u128) -> Option<FamilyEnumerator> {
        FamilyEnumerator::try_new_bounded(
            self.targets,
            self.family,
            self.root_family,
            self.target_depth,
            limit,
        )
    }

    fn candidate_family_count(&self) -> Option<u128> {
        self.family.path_count(self.root_family)
    }
}

// The compiler transfers its completed family without an intermediate allocation.
#[allow(clippy::large_enum_variant)]
pub(super) enum GeometryFamilyCompileAdvance {
    Pending,
    Complete(CompiledGeometryFamily),
    ResourceIncomplete(&'static str),
    Cancelled,
}

pub(super) struct GeometryFamilyCompileSession {
    compiler: Option<GeometryFamilyCompiler>,
    execution_prefixes: Vec<u32>,
}

enum GeometryFamilyCompiler {
    Exact(FamilyCompiler),
    CompleteCandidates(CompleteCandidateFamilyCompiler),
}

struct CompleteCandidateFamilyCompiler {
    required_cells: u64,
    candidates: Arc<[StandardBoard64TilingIdentity]>,
    next_candidate: usize,
    targets: Arc<[TargetGroup]>,
    geometry_prefixes: Vec<u32>,
    target_depth: u8,
    family: GeometrySolutionFamily,
    root_family: u32,
}

pub(super) struct CompiledGeometryFamily {
    pub completion_oracle: GeometryCompletionOracle,
    pub candidate_family_count: Option<u128>,
    pub expanded_nodes: usize,
}

impl GeometryFamilyCompileSession {
    pub fn new(
        required_cells: u64,
        mut target_keys: Vec<PieceMultisetKey>,
        mut execution_prefixes: Vec<u32>,
    ) -> Result<Self, WasmExactSearchError> {
        let (targets, compiler_prefixes, _target_depth) =
            prepare_setup_geometry_targets(&mut target_keys, &mut execution_prefixes)?;
        Ok(Self {
            compiler: Some(GeometryFamilyCompiler::Exact(
                FamilyCompiler::new_with_admissible_prefixes(
                    required_cells,
                    targets,
                    compiler_prefixes,
                ),
            )),
            execution_prefixes,
        })
    }

    /// Seeds Setup's ordinary completion oracle from a sealed, complete PC
    /// candidate universe. This does not grant completeness authority: the App
    /// boundary must already have bound that authority to the exact Setup
    /// request, profile, target and snapshot. Core validates every placement
    /// against the active ILC catalog before it publishes the root family.
    pub fn new_with_complete_candidates(
        required_cells: u64,
        mut target_keys: Vec<PieceMultisetKey>,
        mut execution_prefixes: Vec<u32>,
        candidates: Arc<[StandardBoard64TilingIdentity]>,
    ) -> Result<Self, WasmExactSearchError> {
        if candidates.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(WasmExactSearchError::InvalidProblem(
                "setup_precomputed_candidates_not_strictly_canonical",
            ));
        }
        let (targets, geometry_prefixes, target_depth) =
            prepare_setup_geometry_targets(&mut target_keys, &mut execution_prefixes)?;
        Ok(Self {
            compiler: Some(GeometryFamilyCompiler::CompleteCandidates(
                CompleteCandidateFamilyCompiler {
                    required_cells,
                    candidates,
                    next_candidate: 0,
                    targets,
                    geometry_prefixes,
                    target_depth,
                    family: GeometrySolutionFamily::new(),
                    root_family: FAMILY_INVALID,
                },
            )),
            execution_prefixes,
        })
    }

    pub fn advance(
        &mut self,
        catalog: &GeometryCatalog,
        work_budget: usize,
        control: &ExecutionControl,
    ) -> GeometryFamilyCompileAdvance {
        let Some(compiler) = self.compiler.as_mut() else {
            return GeometryFamilyCompileAdvance::ResourceIncomplete(
                "setup_geometry_compile_session_already_finished",
            );
        };
        if let GeometryFamilyCompiler::CompleteCandidates(compiler) = compiler {
            for work in 0..work_budget.max(1) {
                if work & 1023 == 0 && control.is_cancelled() {
                    return GeometryFamilyCompileAdvance::Cancelled;
                }
                if let Err(reason) = compiler.advance_one(catalog) {
                    return GeometryFamilyCompileAdvance::ResourceIncomplete(reason);
                }
                if compiler.next_candidate == compiler.candidates.len() {
                    let GeometryFamilyCompiler::CompleteCandidates(compiler) = self
                        .compiler
                        .take()
                        .expect("complete candidate compiler exists")
                    else {
                        unreachable!("complete candidate compiler kind is stable")
                    };
                    let candidate_family_count = Some(compiler.candidates.len() as u128);
                    let expanded_nodes = compiler.next_candidate;
                    let target_depth = compiler.target_depth;
                    let targets = Arc::clone(&compiler.targets);
                    let state = compiler.into_completion_state();
                    return finish_setup_geometry_family(
                        state,
                        targets,
                        std::mem::take(&mut self.execution_prefixes),
                        target_depth,
                        catalog.skeleton_count(),
                        candidate_family_count,
                        expanded_nodes,
                    );
                }
            }
            return GeometryFamilyCompileAdvance::Pending;
        }
        let GeometryFamilyCompiler::Exact(compiler) = compiler else {
            unreachable!("candidate compiler returned above")
        };
        for work in 0..work_budget.max(1) {
            if work & 1023 == 0 && control.is_cancelled() {
                return GeometryFamilyCompileAdvance::Cancelled;
            }
            match compiler.advance(catalog) {
                CompileAdvance::Pending => {}
                CompileAdvance::ResourceIncomplete => {
                    return GeometryFamilyCompileAdvance::ResourceIncomplete(
                        "geometry_solution_family_storage_unavailable",
                    );
                }
                CompileAdvance::Complete => {
                    let GeometryFamilyCompiler::Exact(compiler) =
                        self.compiler.take().expect("geometry compiler exists")
                    else {
                        unreachable!("exact compiler kind is stable")
                    };
                    let candidate_family_count = compiler.candidate_family_count();
                    let targets = Arc::clone(&compiler.targets);
                    let target_depth = compiler.target_depth;
                    let expanded_nodes = compiler.expanded_nodes;
                    let state = compiler.into_completion_state();
                    return finish_setup_geometry_family(
                        state,
                        targets,
                        std::mem::take(&mut self.execution_prefixes),
                        target_depth,
                        catalog.skeleton_count(),
                        candidate_family_count,
                        expanded_nodes,
                    );
                }
            }
        }
        GeometryFamilyCompileAdvance::Pending
    }

    pub(super) fn progress_nodes(&self) -> usize {
        self.compiler.as_ref().map_or(0, |compiler| match compiler {
            GeometryFamilyCompiler::Exact(compiler) => compiler
                .expanded_nodes
                .saturating_add(compiler.family.node_count() as usize),
            GeometryFamilyCompiler::CompleteCandidates(compiler) => compiler
                .next_candidate
                .saturating_add(compiler.family.node_count() as usize),
        })
    }
}

#[cfg(test)]
mod precomputed_geometry_tests {
    use std::{collections::BTreeSet, sync::Arc};

    use clearra_core_domain::{
        execution_cancellation::{ExecutionCancellationToken, ExecutionControl},
        pc::pc_target::PcTarget,
    };
    use clearra_objectives::policy::objective_policy::ObjectivePolicy;
    use clearra_pc_graph::request::{OpeningPcSearchQuery, PcHoldPolicy, PcQueueInput};
    use clearra_problem::ProblemCompiler;

    use super::*;

    #[test]
    fn nonempty_eight_i_advanced_domain_preserves_fixture_identities() {
        use clearra_core_domain::piece::piece_kind::PieceKind;
        use clearra_pc_graph::request::{
            PcCountPolicy, PcScenarioBoard, PcScenarioQuery, PieceWindow,
        };
        use clearra_rules::profile::builtin_rules::jstris_180;
        use clearra_supply::queue::fixed_sequence::FixedSequence;

        let query = PcScenarioQuery::new(
            PcScenarioBoard::standard_10(4, 0xc030_0c03),
            PcQueueInput::fixed_sequence(FixedSequence::new(vec![PieceKind::I; 8])),
            PieceWindow::new(8),
        )
        .with_allow_hold(false)
        .with_exact_pieces(Some(8))
        .with_count_policy(PcCountPolicy::CountUnique)
        .with_rule(jstris_180());
        let problem = ProblemCompiler::compile_scenario_pc(&query).expect("four-line problem");
        let catalog = GeometryCatalog::compile(&problem).expect("nonempty geometry catalog");
        assert_eq!(catalog.height(), 4);
        assert_eq!(catalog.required_cells().count_ones(), 32);
        let universe = problem
            .piece_source()
            .materialized_universe()
            .expect("one fixed queue");
        let family = universe.packing_multiset_family_for_execution(
            8,
            problem.initial_hold(),
            false,
            super::super::packing_hold_projection(&problem),
        );
        let compile = |incremental, same_tile_parents| {
            let mut search =
                GeometrySearch::new(universe, &family, catalog.required_cells(), false)
                    .expect("geometry search");
            let mut compiler = search.compiler.take().expect("exact family compiler");
            assert_eq!(compiler.target_depth, 8);
            assert!(!compiler.resource_authoritative);
            compiler.incremental_domain = incremental;
            compiler.same_tile_parents = same_tile_parents;
            loop {
                match compiler.advance(&catalog) {
                    CompileAdvance::Pending => {}
                    CompileAdvance::Complete => break,
                    CompileAdvance::ResourceIncomplete => panic!("eight-I geometry incomplete"),
                }
            }
            let metrics = compiler.domain_metrics;
            let (mut enumerator, _) = compiler.into_enumerator(None);
            let mut identities = BTreeSet::new();
            while let Some(candidate) = enumerator.next_candidate(&catalog).expect("enumeration") {
                identities.insert(candidate.identity);
            }
            (identities, metrics)
        };

        let (full, a) = compile(false, SameTileParentMode::Scan);
        let (incremental, b) = compile(true, SameTileParentMode::Scan);
        assert!(
            !full.is_empty(),
            "eight vertical I pieces tile this residual"
        );
        assert_eq!(incremental, full);
        assert_eq!(a.completed_families, 1);
        assert_eq!(b.completed_families, 1);
        assert_eq!(a.minimum_compiles, 0);
        assert_eq!(b.minimum_compiles, 0);
        assert!(a.advanced_full_compiles > 1);
        assert_eq!(a.advanced_full_compiles, b.advanced_incremental_compiles);
        assert_eq!(a.advanced_incremental_compiles, 0);
        assert_eq!(b.advanced_full_compiles, 0);
        assert_eq!(a.support_cells_reused, 0);
        assert!(b.support_cells_reused > 0);
        assert_eq!(
            a.support_cells_recomputed,
            b.support_cells_recomputed + b.support_cells_reused
        );
        assert_eq!(a.apdp_static_checks, b.apdp_static_checks);
        assert_eq!(a.apdp_static_complete, b.apdp_static_complete);
        assert_eq!(a.apdp_pivot_tightenings, b.apdp_pivot_tightenings);

        let (parent_reuse, c) = compile(false, SameTileParentMode::Reuse);
        let (combined, d) = compile(true, SameTileParentMode::Reuse);
        assert_eq!(parent_reuse, full);
        assert_eq!(combined, full);
        assert_eq!(a.same_tile_parent_reuses, 0);
        assert_eq!(b.same_tile_parent_reuses, 0);
        assert_eq!(a.same_tile_parent_scans, b.same_tile_parent_scans);
        assert!(c.same_tile_parent_reuses > 0);
        assert!(c.same_tile_parent_scans < a.same_tile_parent_scans);
        assert_eq!(
            a.same_tile_parent_scans,
            c.same_tile_parent_scans + c.same_tile_parent_reuses
        );
        assert_eq!(
            c,
            GeometryDomainExperimentTotals {
                advanced_full_compiles: d.advanced_incremental_compiles,
                advanced_incremental_compiles: 0,
                support_cells_reused: 0,
                support_cells_recomputed: d.support_cells_recomputed + d.support_cells_reused,
                ..d
            }
        );
    }

    #[test]
    fn setup_reuses_geometry_masks_without_widening_supply_after_a_clear() {
        use clearra_core_domain::piece::piece_kind::PieceKind;

        let problem =
            ProblemCompiler::compile_opening_pc(&OpeningPcSearchQuery::new(PcTarget::two_lines()))
                .unwrap();
        let catalog = GeometryCatalog::compile(&problem).unwrap();
        let control = ExecutionControl::default();
        // Four Is and one O tile the rectangle. Geometry permits either
        // piece first but the ordered supply permits only O at the root.
        let counts = |i| [i, 1, 0, 0, 0, 0, 0];
        let session = GeometryFamilyCompileSession::new(
            catalog.required_cells(),
            vec![PieceMultisetKey::from_counts(counts(4))],
            std::iter::once(0)
                .chain((0..=4).map(|i| pack_piece_counts(counts(i))))
                .collect(),
        )
        .unwrap();
        let mut oracle = compile_session(session, &catalog, &control).completion_oracle;
        assert!(oracle.execution_next_piece_masks.is_none());
        let masks = oracle.geometry_prefixes.next_piece_masks.as_ref().unwrap();
        assert_eq!(masks[0], 0b11);
        let original = masks.as_ptr();
        let scratch = &oracle.geometry_prefixes.stack;
        assert!(scratch.is_empty() && scratch.capacity() >= 6);
        let original_stack = scratch.as_ptr();
        let mut rows = Vec::new();
        oracle
            .collect_available_rows(
                catalog.required_cells(),
                0,
                false,
                &catalog,
                &mut rows,
                &control,
            )
            .unwrap();
        assert!(!rows.is_empty());
        assert!(rows
            .iter()
            .all(|&id| catalog.skeleton(id).piece == PieceKind::O));
        assert_eq!(oracle.execution_next_piece_masks.as_ref().unwrap()[0], 0b10);
        let support_bytes = oracle
            .geometry_prefixes
            .domain_support_cache
            .retained_bytes();
        #[cfg(not(feature = "local-search-ab"))]
        if minimum_domain_modes() == (false, false) {
            assert!(support_bytes > 0);
        }
        assert!(!oracle.available_row_cache.is_empty());
        oracle.release_prefix_row_cache();
        assert_eq!(oracle.available_row_arena.capacity(), 0);
        assert_eq!(oracle.available_row_cache.capacity(), 0);

        // Query the same residual in the second memo, forcing a fresh
        // compilation. Simulate the allocation-free supply fallback.
        oracle.execution_next_piece_masks = Some(Vec::new());
        let mut fallback = Vec::new();
        oracle
            .collect_available_rows(
                catalog.required_cells(),
                0,
                true,
                &catalog,
                &mut fallback,
                &control,
            )
            .unwrap();
        assert_eq!(fallback, rows);
        assert!(oracle.geometry_prefixes.stack.is_empty());
        assert_eq!(oracle.geometry_prefixes.stack.as_ptr(), original_stack);
        assert_eq!(oracle.available_row_arena.capacity(), 0);
        assert_eq!(oracle.available_row_cache.capacity(), 0);
        assert_eq!(
            oracle
                .geometry_prefixes
                .domain_support_cache
                .retained_bytes(),
            support_bytes
        );
        assert_eq!(
            oracle
                .geometry_prefixes
                .next_piece_masks
                .as_ref()
                .unwrap()
                .as_ptr(),
            original
        );
    }

    #[test]
    fn sealed_candidates_seed_the_same_root_rows_as_exact_geometry() {
        let query = OpeningPcSearchQuery::new(PcTarget::two_lines())
            .with_queue(PcQueueInput::default())
            .with_hold_policy(PcHoldPolicy::Disabled)
            .with_objective(ObjectivePolicy::unique());
        let problem = ProblemCompiler::compile_opening_pc(&query).expect("two-line problem");
        let catalog = GeometryCatalog::compile(&problem).expect("geometry catalog");
        let universe = problem
            .piece_source()
            .materialized_universe()
            .expect("materialized universe");
        let family = universe.packing_multiset_family_for_execution(
            5,
            problem.initial_hold(),
            false,
            super::super::packing_hold_projection(&problem),
        );
        let target_keys = family
            .groups()
            .iter()
            .map(|group| group.key())
            .collect::<Vec<_>>();
        let mut execution_prefixes = Vec::new();
        let mut prefix_counts = [0_u8; 7];
        for key in &target_keys {
            enumerate_count_prefixes(key.counts(), 0, &mut prefix_counts, &mut execution_prefixes);
        }
        execution_prefixes.sort_unstable();
        execution_prefixes.dedup();

        let mut search = GeometrySearch::new(universe, &family, catalog.required_cells(), false)
            .expect("geometry search");
        let mut candidates = BTreeSet::new();
        loop {
            match search.advance(&catalog) {
                GeometryAdvance::Pending => {}
                GeometryAdvance::Candidate(candidate) => {
                    candidates.insert(candidate.identity);
                }
                GeometryAdvance::Complete => break,
                GeometryAdvance::ResourceIncomplete(reason) => {
                    panic!("geometry fixture incomplete: {reason}")
                }
            }
        }
        let candidates = candidates.into_iter().collect::<Vec<_>>();
        assert!(!candidates.is_empty());

        let control = ExecutionControl::new(ExecutionCancellationToken::new());
        let mut exact = compile_session(
            GeometryFamilyCompileSession::new(
                catalog.required_cells(),
                target_keys.clone(),
                execution_prefixes.clone(),
            )
            .expect("exact session"),
            &catalog,
            &control,
        );
        let injected = compile_session(
            GeometryFamilyCompileSession::new_with_complete_candidates(
                catalog.required_cells(),
                target_keys,
                execution_prefixes,
                Arc::from(candidates.clone()),
            )
            .expect("candidate session"),
            &catalog,
            &control,
        );
        assert_eq!(
            injected.candidate_family_count,
            Some(candidates.len() as u128)
        );

        // Independent projection of the PC leaves. A raw comparison also
        // checks exact order and uniqueness, not just set equality.
        let mut expected = BTreeSet::new();
        let mut after_first = std::collections::BTreeMap::<u32, BTreeSet<u32>>::new();
        for candidate in candidates {
            let mut ids = Vec::new();
            for i in 0..candidate.placement_count() {
                let p = candidate.placement(i).unwrap();
                ids.push(catalog.skeleton_id(p.piece(), p.cells_mask()).unwrap());
            }
            for &id in &ids {
                expected.insert(id);
                after_first
                    .entry(id)
                    .or_default()
                    .extend(ids.iter().copied().filter(|&other| other != id));
            }
        }
        // Alternate unrelated starts in the same catalog. The compiler may
        // reuse its incidence, but never the previous sibling's active rows
        // unless the catalog's cell and kind containment checks hold.
        exact.completion_oracle.release_prefix_row_cache();
        let mut rows = Vec::new();
        for (id, children) in after_first {
            let first = catalog.skeleton(id);
            let remaining = catalog.required_cells() ^ first.cells;
            let used = add_packed_piece(0, piece_index(first.piece)).unwrap();
            let children = children.into_iter().collect::<Vec<_>>();
            for cleared in [false, true] {
                let cached = exact
                    .completion_oracle
                    .collect_available_rows_storage(
                        remaining, used, cleared, &catalog, &mut rows, &control,
                    )
                    .unwrap();
                assert!(cached.is_none());
                assert_eq!(rows, children);
            }
        }
        let expected = expected.into_iter().collect::<Vec<_>>();
        assert_eq!(root_rows(exact, &catalog, &control), expected);
        assert_eq!(root_rows(injected, &catalog, &control), expected);
    }

    #[test]
    fn setup_unextendable_supply_skips_even_a_nonempty_pc_family() {
        let problem =
            ProblemCompiler::compile_opening_pc(&OpeningPcSearchQuery::new(PcTarget::two_lines()))
                .unwrap();
        let catalog = GeometryCatalog::compile(&problem).unwrap();
        let control = ExecutionControl::default();
        let counts = [0, 5, 0, 0, 0, 0, 0];
        let session = GeometryFamilyCompileSession::new(
            catalog.required_cells(),
            vec![PieceMultisetKey::from_counts(counts)],
            vec![0, pack_piece_counts(counts)],
        )
        .unwrap();
        let compiled = compile_session(session, &catalog, &control);
        assert!(compiled.candidate_family_count.unwrap() > 0);
        let mut oracle = compiled.completion_oracle;
        let mut rows = vec![0];
        for cleared in [false, true] {
            oracle
                .collect_available_rows(
                    catalog.required_cells(),
                    0,
                    cleared,
                    &catalog,
                    &mut rows,
                    &control,
                )
                .unwrap();
            assert!(rows.is_empty());
            assert_eq!(oracle.traversal_generation, 0);
        }
        // The binary-search fallback must produce exactly the same result.
        oracle.execution_next_piece_masks = Some(Vec::new());
        oracle
            .collect_available_rows(
                catalog.required_cells(),
                0,
                false,
                &catalog,
                &mut rows,
                &control,
            )
            .unwrap();
        assert!(rows.is_empty());
        assert_ne!(oracle.traversal_generation, 0);
    }

    fn compile_session(
        mut session: GeometryFamilyCompileSession,
        catalog: &GeometryCatalog,
        control: &ExecutionControl,
    ) -> CompiledGeometryFamily {
        loop {
            match session.advance(catalog, 256, control) {
                GeometryFamilyCompileAdvance::Pending => {}
                GeometryFamilyCompileAdvance::Complete(compiled) => return compiled,
                GeometryFamilyCompileAdvance::ResourceIncomplete(reason) => {
                    panic!("family compile incomplete: {reason}")
                }
                GeometryFamilyCompileAdvance::Cancelled => panic!("fixture cancelled"),
            }
        }
    }

    fn root_rows(
        mut compiled: CompiledGeometryFamily,
        catalog: &GeometryCatalog,
        control: &ExecutionControl,
    ) -> Vec<u32> {
        let mut rows = Vec::new();
        compiled
            .completion_oracle
            .collect_available_rows(
                catalog.required_cells(),
                0,
                false,
                catalog,
                &mut rows,
                control,
            )
            .expect("root rows");
        rows
    }
}

type PreparedSetupGeometryTargets = (Arc<[TargetGroup]>, Vec<u32>, u8);

fn prepare_setup_geometry_targets(
    target_keys: &mut Vec<PieceMultisetKey>,
    execution_prefixes: &mut Vec<u32>,
) -> Result<PreparedSetupGeometryTargets, WasmExactSearchError> {
    target_keys.sort_unstable();
    target_keys.dedup();
    if target_keys.is_empty() {
        return Err(WasmExactSearchError::InvalidProblem(
            "setup_geometry_has_no_admissible_piece_multiset",
        ));
    }
    let target_depth = target_keys[0].total_count();
    if target_keys
        .iter()
        .any(|target| target.total_count() != target_depth)
    {
        return Err(WasmExactSearchError::InvalidProblem(
            "setup_geometry_target_depth_mismatch",
        ));
    }
    execution_prefixes.sort_unstable();
    execution_prefixes.dedup();
    if execution_prefixes.binary_search(&0).is_err()
        || target_keys.iter().any(|target| {
            execution_prefixes
                .binary_search(&pack_piece_counts(target.counts()))
                .is_err()
        })
    {
        return Err(WasmExactSearchError::InvalidProblem(
            "setup_geometry_admissible_prefix_domain_incomplete",
        ));
    }

    let possible_patterns = Arc::new(PatternBitSet::all(1));
    let targets = target_keys
        .iter()
        .copied()
        .enumerate()
        .map(|(index, key)| TargetGroup {
            key,
            pattern_index_id: index as u32,
            membership_owner: 0,
            possible_patterns: Arc::clone(&possible_patterns),
            pattern_index: None,
        })
        .collect::<Vec<_>>();
    let geometry_prefixes = compile_admissible_prefixes(&targets);
    Ok((targets.into(), geometry_prefixes, target_depth))
}

impl CompleteCandidateFamilyCompiler {
    fn advance_one(&mut self, catalog: &GeometryCatalog) -> Result<(), &'static str> {
        let Some(identity) = self.candidates.get(self.next_candidate).copied() else {
            return Ok(());
        };
        if identity.initial_board_mask() != catalog.initial_board() {
            return Err("setup_precomputed_candidate_initial_board_mismatch");
        }
        if identity.placement_count() != usize::from(self.target_depth) {
            return Err("setup_precomputed_candidate_depth_mismatch");
        }

        let mut occupied = catalog.initial_board();
        let mut counts = [0_u8; 7];
        let mut candidate_family = FAMILY_EMPTY;
        for index in 0..identity.placement_count() {
            let placement = identity
                .placement(index)
                .ok_or("setup_precomputed_candidate_placement_missing")?;
            let cells = placement.cells_mask();
            if cells & self.required_cells != cells || occupied & cells != 0 {
                return Err("setup_precomputed_candidate_target_domain_mismatch");
            }
            let row_id = catalog
                .skeleton_id(placement.piece(), cells)
                .ok_or("setup_precomputed_candidate_not_in_ilc_catalog")?;
            let piece = piece_index(placement.piece());
            counts[piece] = counts[piece]
                .checked_add(1)
                .ok_or("setup_precomputed_candidate_supply_overflow")?;
            occupied |= cells;
            let singleton = self
                .family
                .append(row_id, FAMILY_EMPTY)
                .ok_or("geometry_solution_family_storage_unavailable")?;
            candidate_family = self
                .family
                .product(candidate_family, singleton)
                .ok_or("geometry_solution_family_storage_unavailable")?;
        }
        if occupied != catalog.initial_board() | self.required_cells {
            return Err("setup_precomputed_candidate_target_domain_mismatch");
        }
        let key = PieceMultisetKey::from_counts(counts);
        if self
            .targets
            .binary_search_by_key(&key, |target| target.key)
            .is_err()
        {
            return Err("setup_precomputed_candidate_supply_mismatch");
        }
        self.root_family = self
            .family
            .union(self.root_family, candidate_family)
            .ok_or("geometry_solution_family_storage_unavailable")?;
        self.next_candidate += 1;
        Ok(())
    }

    fn into_completion_state(self) -> (GeometryCompilerState, SetupGeometryPrefixes) {
        let mut residual_memo = ResidualMemo::new(self.target_depth);
        residual_memo.insert_after_miss(
            ResidualKey {
                remaining: self.required_cells,
                packed_counts: 0,
            },
            self.root_family,
        );
        (
            GeometryCompilerState {
                family: self.family,
                residual_memo,
                projection_cache: ProjectionReachabilityCache::default(),
                compile_domain: FamilyCompileDomain::PermutationClosedGeometry,
            },
            SetupGeometryPrefixes {
                stack: Vec::new(),
                counts: self.geometry_prefixes,
                next_piece_masks: None,
                domain_support_cache: DomainSupportCache::default(),
            },
        )
    }
}

// Preserve the existing completion-owner and independent proof-counter inputs;
// this mechanical lint repair does not change Setup execution authority.
#[allow(clippy::too_many_arguments)]
fn finish_setup_geometry_family(
    state: (GeometryCompilerState, SetupGeometryPrefixes),
    targets: Arc<[TargetGroup]>,
    execution_prefixes: Vec<u32>,
    target_depth: u8,
    skeleton_count: usize,
    candidate_family_count: Option<u128>,
    expanded_nodes: usize,
) -> GeometryFamilyCompileAdvance {
    let completion_oracle = match GeometryCompletionOracle::new(
        state,
        targets,
        execution_prefixes,
        target_depth,
        skeleton_count,
    ) {
        Ok(oracle) => oracle,
        Err(WasmExactSearchError::InvalidProblem(reason)) => {
            return GeometryFamilyCompileAdvance::ResourceIncomplete(reason);
        }
        // Admission is owned by the enclosing session and cannot originate in
        // this pure completion-oracle constructor.
        Err(error @ WasmExactSearchError::ResourceAdmission(_)) => {
            return GeometryFamilyCompileAdvance::ResourceIncomplete(error.reason());
        }
        Err(WasmExactSearchError::Cancelled) => {
            return GeometryFamilyCompileAdvance::Cancelled;
        }
    };
    GeometryFamilyCompileAdvance::Complete(CompiledGeometryFamily {
        completion_oracle,
        candidate_family_count,
        expanded_nodes,
    })
}

#[derive(Clone, Copy, Debug)]
struct TraversalTask {
    family: u32,
    // product() removes empty factors. Each pending sibling and the
    // current nonempty factor consume at least one placement, so a DFS
    // can push at most N-1 siblings in an N-placement family.
    continuations: [u32; MAX_BOARD64_PIECES - 1],
    // Common row orders of the selected prefix, this branch and all
    // pending factors. Zero on a fresh (possibly partitioned) seed.
    orders: u32,
    depth: u8,
    continuation_count: u8,
    physical_prefix_state: u8,
}

#[derive(Clone, Copy, Debug)]
#[cfg(feature = "parallel")]
struct TraversalSeed {
    task: TraversalTask,
    rows: [u32; MAX_BOARD64_PIECES],
    weight: u128,
    splittable: bool,
}

#[derive(Debug)]
struct FamilyEnumerator {
    targets: Arc<[TargetGroup]>,
    family: Arc<GeometrySolutionFamily>,
    tasks: Vec<TraversalTask>,
    active_task: Option<TraversalTask>,
    rows: [u32; MAX_BOARD64_PIECES],
    target_depth: u8,
    retained_limit_bytes: Option<u128>,
    prefix: PhysicalPrefixSummary,
    grounding: prefix_pruning::Grounding,
    // Counts the existing immutable geometry expression only. It supplies no
    // positive physical/source proof. Shared once, only for subtree skipping.
    prefix_counts: Option<Arc<PathCounts>>,
    // An exact ordinal window over the existing immutable family. This is
    // scheduling only: every retained leaf still passes the ordinary caller's
    // Geometry/BuildUp/supply path. Counts provide no positive solver proof.
    candidate_window: Option<GeometryCandidateWindow>,
    #[cfg(feature = "parallel")]
    candidate_count: Option<u128>,
}

impl FamilyEnumerator {
    fn prepare_order_pruning(&mut self, catalog: &GeometryCatalog) {
        if self.prefix.mode == PhysicalPrefixMode::Disabled || catalog.height() > 6 {
            return;
        }
        #[cfg(feature = "local-search-ab")]
        if std::env::var("CLEARRA_AB_ROW_ORDERS").as_deref() == Ok("0")
            || std::env::var_os("CLEARRA_AB_RESCAN_PREFIX").is_some()
        {
            return;
        }
        // Both physical modes reuse the immutable row-order proof. A raw
        // digest still visits every leaf, including certified negatives.
        if let Some(family) = Arc::get_mut(&mut self.family) {
            family.annotate_orders(catalog);
        }
    }

    /// The unbounded handoff queries the root once. Its value is returned to
    /// the search for reporting/admission, including an already-observed
    /// None (overflow/allocation failure). The bounded constructor does not
    /// query at all. The native parallel dispatcher reuses this table for
    /// partition weights; a no-digest pruning owner may then adopt it once.
    fn from_completed_family(
        targets: Arc<[TargetGroup]>,
        mut family: GeometrySolutionFamily,
        root_family: u32,
        target_depth: u8,
        parallel_counts: Option<&mut Option<PathCounts>>,
    ) -> (Self, Option<u128>) {
        family.disable_interning();
        let candidate_count = if let Some(counts) = parallel_counts {
            *counts = family.compact_path_counts();
            counts
                .as_ref()
                .and_then(|table| table.get(root_family as usize))
        } else {
            family.path_count(root_family)
        };
        let mut tasks = Vec::new();
        if root_family != FAMILY_INVALID {
            tasks.push(TraversalTask {
                family: root_family,
                continuations: [FAMILY_INVALID; MAX_BOARD64_PIECES - 1],
                orders: 0,
                depth: 0,
                continuation_count: 0,
                physical_prefix_state: 0,
            });
        }
        (
            Self {
                targets,
                family: Arc::new(family),
                tasks,
                active_task: None,
                rows: [0; MAX_BOARD64_PIECES],
                target_depth,
                retained_limit_bytes: None,
                prefix: PhysicalPrefixSummary::default(),
                grounding: prefix_pruning::Grounding::default(),
                prefix_counts: None,
                candidate_window: None,
                #[cfg(feature = "parallel")]
                candidate_count,
            },
            candidate_count,
        )
    }

    fn try_new_bounded(
        targets: Arc<[TargetGroup]>,
        family: GeometrySolutionFamily,
        root_family: u32,
        target_depth: u8,
        retained_limit_bytes: u128,
    ) -> Option<Self> {
        let fixed = (target_bytes(&targets) as u128)
            .checked_add(core::mem::size_of::<GeometrySolutionFamily>() as u128)?
            .checked_add(family.retained_bytes() as u128)?;
        if fixed > retained_limit_bytes {
            return None;
        }
        let mut tasks = Vec::new();
        if root_family != FAMILY_INVALID {
            let task_bytes = core::mem::size_of::<TraversalTask>() as u128;
            if fixed.checked_add(task_bytes)? > retained_limit_bytes {
                return None;
            }
            tasks.try_reserve_exact(1).ok()?;
            tasks.push(TraversalTask {
                family: root_family,
                continuations: [FAMILY_INVALID; MAX_BOARD64_PIECES - 1],
                orders: 0,
                depth: 0,
                continuation_count: 0,
                physical_prefix_state: 0,
            });
        }
        let enumerator = Self {
            targets,
            family: Arc::new(family),
            tasks,
            active_task: None,
            rows: [0; MAX_BOARD64_PIECES],
            target_depth,
            retained_limit_bytes: Some(retained_limit_bytes),
            prefix: PhysicalPrefixSummary::default(),
            grounding: prefix_pruning::Grounding::default(),
            prefix_counts: None,
            candidate_window: None,
            #[cfg(feature = "parallel")]
            candidate_count: None,
        };
        (enumerator.retained_bytes() as u128 <= retained_limit_bytes).then_some(enumerator)
    }

    #[cfg(feature = "parallel")]
    // Failure returns ownership of the enumerator so the caller can continue serially.
    #[allow(clippy::result_large_err)]
    fn into_parallel_enumerators(
        self,
        desired_partition_count: usize,
        path_counts: PathCounts,
    ) -> Result<(Vec<Self>, usize), Self> {
        if self.tasks.len() != 1 || self.active_task.is_some() {
            return Err(self);
        }
        let task = self.tasks[0];
        let mut seeds = vec![TraversalSeed {
            task,
            rows: self.rows,
            weight: traversal_weight(task, &path_counts),
            splittable: true,
        }];
        while seeds.len() < desired_partition_count {
            let Some((index, seed)) = seeds
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, seed)| seed.splittable)
                .max_by_key(|(_, seed)| seed.weight)
            else {
                break;
            };
            match split_traversal_seed(&self.family, &path_counts, seed) {
                Some((left, right)) => {
                    if seeds.try_reserve(1).is_err() {
                        return Err(self);
                    }
                    seeds[index] = left;
                    seeds.push(right);
                }
                None => seeds[index].splittable = false,
            }
        }
        // Raw candidate digests retain the original leaf stream and need no
        // table after dispatch. A no-digest skip owner shares these same exact
        // counts to preserve original ordinals; allocation is never repeated
        // per worker. An unrepresentable ordinal keeps the full leaf stream.
        let mut mode = self.prefix.mode;
        let prefix_counts = if mode == PhysicalPrefixMode::SkipSubtrees
            && self
                .candidate_count
                .is_some_and(|count| count <= usize::MAX as u128)
        {
            Some(Arc::new(path_counts))
        } else {
            if mode == PhysicalPrefixMode::SkipSubtrees {
                mode = PhysicalPrefixMode::MarkCandidates;
            }
            drop(path_counts);
            None
        };
        let shared_family_bytes = self.family.retained_bytes()
            + prefix_counts.as_deref().map_or(0, prefix_count_owner_bytes);
        let mut enumerators = Vec::new();
        if enumerators.try_reserve_exact(seeds.len()).is_err() {
            return Err(self);
        }
        for seed in seeds {
            enumerators.push(Self {
                targets: Arc::clone(&self.targets),
                family: Arc::clone(&self.family),
                tasks: vec![seed.task],
                active_task: None,
                rows: seed.rows,
                target_depth: self.target_depth,
                retained_limit_bytes: None,
                prefix: PhysicalPrefixSummary {
                    mode,
                    ..PhysicalPrefixSummary::default()
                },
                grounding: prefix_pruning::Grounding::default(),
                prefix_counts: prefix_counts.as_ref().map(Arc::clone),
                candidate_window: None,
                #[cfg(feature = "parallel")]
                candidate_count: Some(seed.weight),
            });
        }
        Ok((enumerators, shared_family_bytes))
    }

    fn next_candidate(
        &mut self,
        catalog: &GeometryCatalog,
    ) -> Result<Option<GeometryCandidate>, ()> {
        match self.next_candidate_impl::<false, false, false>(catalog, usize::MAX, None)? {
            FamilyEnumerationAdvance::Candidate(candidate) => Ok(Some(candidate)),
            FamilyEnumerationAdvance::Complete => Ok(None),
            FamilyEnumerationAdvance::Pending => Err(()),
        }
    }

    #[cfg(all(test, feature = "local-search-ab"))]
    fn next_physical_candidate(
        &mut self,
        catalog: &GeometryCatalog,
    ) -> Result<FamilyEnumerationAdvance, ()> {
        self.next_filtered(catalog, None)
    }

    fn next_filtered(
        &mut self,
        catalog: &GeometryCatalog,
        filter: Option<&mut LeafFilter<'_>>,
    ) -> Result<FamilyEnumerationAdvance, ()> {
        if self.prefix.mode == PhysicalPrefixMode::SkipSubtrees && self.prefix_counts.is_none() {
            let counts = self.family.compact_path_counts().filter(|counts| {
                self.tasks
                    .iter()
                    .try_fold(0_u128, |total, task| {
                        total.checked_add(exact_traversal_weight(*task, counts)?)
                    })
                    .is_some_and(|total| total <= usize::MAX as u128)
            });
            if let Some(counts) = counts {
                self.prefix_counts = Some(Arc::new(counts));
            } else {
                // This optional optimization cannot invent a skipped count.
                self.prefix.mode = PhysicalPrefixMode::MarkCandidates;
            }
        }
        match self.prefix.mode {
            PhysicalPrefixMode::Disabled => {
                self.next_candidate_impl::<false, false, false>(catalog, usize::MAX, None)
            }
            PhysicalPrefixMode::MarkCandidates => {
                self.next_candidate_impl::<true, false, false>(catalog, usize::MAX, None)
            }
            PhysicalPrefixMode::SkipSubtrees => self.next_candidate_impl::<true, true, true>(
                catalog,
                PHYSICAL_PREFIX_WORK_QUANTUM,
                filter,
            ),
        }
    }

    fn next_candidate_impl<const PHYSICAL: bool, const SKIP: bool, const YIELD: bool>(
        &mut self,
        catalog: &GeometryCatalog,
        work_budget: usize,
        mut filter: Option<&mut LeafFilter<'_>>,
    ) -> Result<FamilyEnumerationAdvance, ()> {
        if self
            .candidate_window
            .is_some_and(|window| window.remaining_take == 0)
        {
            self.tasks.clear();
            self.active_task = None;
            self.prefix_counts = None;
            return Ok(FamilyEnumerationAdvance::Complete);
        }
        let use_orders = PHYSICAL && self.family.has_orders();
        let mut work = 0_usize;
        while let Some(mut task) = if YIELD {
            self.active_task.take().or_else(|| self.tasks.pop())
        } else {
            self.tasks.pop()
        } {
            if PHYSICAL && task.physical_prefix_state & PREFIX_IMPOSSIBLE == 0 {
                if !use_orders {
                    self.prefix
                        .dependencies
                        .restore(catalog, &self.rows, task.depth);
                }
                self.grounding.truncate(task.depth);
            }
            loop {
                if YIELD {
                    if work >= work_budget.max(1) {
                        self.active_task = Some(task);
                        return Ok(FamilyEnumerationAdvance::Pending);
                    }
                    work += 1;
                }
                if task.family == FAMILY_INVALID {
                    break;
                }
                if let Some(window) = self.candidate_window.as_mut() {
                    if PHYSICAL || SKIP {
                        return Err(());
                    }
                    if window.remaining_skip != 0 {
                        let weight =
                            exact_traversal_weight(task, self.prefix_counts.as_deref().ok_or(())?)
                                .ok_or(())?;
                        if window.remaining_skip >= weight {
                            window.remaining_skip -= weight;
                            break;
                        }
                    } else {
                        // Once the start has been reached, ordinary traversal
                        // needs no count table. Release it before leaf work.
                        self.prefix_counts = None;
                    }
                }
                if PHYSICAL && task.physical_prefix_state & PREFIX_IMPOSSIBLE == 0 {
                    if task.physical_prefix_state & PREFIX_DEPENDENCY_VERIFIED == 0 {
                        self.prefix.stats.dependency_checks += 1;
                        let impossible = if use_orders {
                            // A split can start inside a Product or after
                            // an Append. Bind its full context exactly once.
                            if task.orders == 0 {
                                task.orders = ALL_ORDERS;
                                for &row in &self.rows[..usize::from(task.depth)] {
                                    task.orders &= row_orders(
                                        u32::from(catalog.skeleton_occupied_rows(row)),
                                        catalog.completed_rows(),
                                    );
                                }
                                for &pending in
                                    &task.continuations[..usize::from(task.continuation_count)]
                                {
                                    task.orders &= self.family.orders(pending);
                                }
                            }
                            task.orders &= self.family.orders(task.family);
                            task.orders == 0
                        } else {
                            self.prefix.dependencies.stalled()
                        };
                        if impossible {
                            task.physical_prefix_state |= PREFIX_IMPOSSIBLE;
                            self.prefix.stats.negative_prefixes += 1;
                        }
                        task.physical_prefix_state |= PREFIX_DEPENDENCY_VERIFIED;
                    }
                    let check_grounding = task.physical_prefix_state
                        & (PREFIX_IMPOSSIBLE | PREFIX_FIRST_CLEAR_VERIFIED)
                        == 0;
                    if check_grounding {
                        self.prefix.stats.first_clear_checks += 1;
                        if self
                            .grounding
                            .stalls(catalog, &self.rows[..usize::from(task.depth)])
                        {
                            task.physical_prefix_state |= PREFIX_IMPOSSIBLE;
                            self.prefix.stats.negative_prefixes += 1;
                        }
                        task.physical_prefix_state |= PREFIX_FIRST_CLEAR_VERIFIED;
                    }
                }
                if SKIP && task.physical_prefix_state & PREFIX_IMPOSSIBLE != 0 {
                    self.skip_branch(task)?;
                    break;
                }
                if task.family == FAMILY_EMPTY {
                    if task.continuation_count != 0 {
                        task.continuation_count -= 1;
                        task.family = task.continuations[task.continuation_count as usize];
                        continue;
                    }
                    if task.depth != self.target_depth {
                        return Err(());
                    }
                    // Never sort the DFS prefix in place. Sibling tasks
                    // borrow the same prefix at their respective depths.
                    let count = usize::from(task.depth);
                    let mut ids = self.rows;
                    ids[..count].sort_unstable();
                    if SKIP && filter.as_mut().is_some_and(|reject| reject(&ids[..count])) {
                        self.prefix.raw_candidates =
                            self.prefix.raw_candidates.checked_add(1).ok_or(())?;
                        self.prefix.stats.skipped_candidates = self
                            .prefix
                            .stats
                            .skipped_candidates
                            .checked_add(1)
                            .ok_or(())?;
                        break;
                    }
                    let mut candidate = self.candidate(catalog, ids, count).ok_or(())?;
                    if let Some(window) = self.candidate_window.as_mut() {
                        if window.remaining_skip != 0 || window.remaining_take == 0 {
                            return Err(());
                        }
                        window.remaining_take -= 1;
                    }
                    if PHYSICAL {
                        candidate.physically_impossible =
                            task.physical_prefix_state & PREFIX_IMPOSSIBLE != 0;
                        candidate.ilc_dependency_checked = !candidate.physically_impossible
                            && task.physical_prefix_state & PREFIX_DEPENDENCY_VERIFIED != 0;
                        self.prefix.last_original_ordinal = Some(self.prefix.raw_candidates);
                        self.prefix.raw_candidates =
                            self.prefix.raw_candidates.checked_add(1).ok_or(())?;
                        self.prefix.stats.emitted_candidates += 1;
                        self.prefix.stats.certified_candidates +=
                            usize::from(candidate.physically_impossible);
                    }
                    return Ok(FamilyEnumerationAdvance::Candidate(candidate));
                }

                let node = self.family.node(task.family).ok_or(())?;
                match node.kind {
                    FamilyNodeKind::Append => {
                        if task.depth >= self.target_depth
                            || node.row_id as usize >= catalog.skeleton_count()
                        {
                            return Err(());
                        }
                        self.rows[task.depth as usize] = node.row_id;
                        task.depth += 1;
                        task.family = node.left;
                        if PHYSICAL && task.physical_prefix_state & PREFIX_IMPOSSIBLE == 0 {
                            task.physical_prefix_state = 0;
                            if use_orders {
                                // Append and Product preserve the same intersection.
                                task.physical_prefix_state = PREFIX_DEPENDENCY_VERIFIED;
                            } else {
                                self.prefix.dependencies.append(catalog, &self.rows);
                            }
                        }
                    }
                    FamilyNodeKind::Union => {
                        if use_orders && task.physical_prefix_state & PREFIX_IMPOSSIBLE == 0 {
                            // If P = C & (L | R) is the live parent mask,
                            // P & L = C & L. If that is empty, P = C & R:
                            // right inherits the parent proof unchanged.
                            self.prefix.stats.dependency_checks += 1;
                            let left = task.orders & self.family.orders(node.left);
                            if left == 0 {
                                self.prefix.stats.negative_prefixes += 1;
                                if SKIP {
                                    task.family = node.left;
                                    self.skip_branch(task)?;
                                    task.family = node.right;
                                } else {
                                    // Emit the dead range first in canonical
                                    // order without repeating physical checks.
                                    let mut right = task;
                                    right.family = node.right;
                                    self.push_task(right)?;
                                    task.family = node.left;
                                    task.physical_prefix_state |= PREFIX_IMPOSSIBLE;
                                }
                                continue;
                            }
                            let mut right = task;
                            right.family = node.right;
                            right.physical_prefix_state &= !PREFIX_DEPENDENCY_VERIFIED;
                            self.push_task(right)?;
                            task.orders = left;
                            task.family = node.left;
                            continue;
                        }
                        let mut right = task;
                        right.family = node.right;
                        self.push_task(right)?;
                        task.family = node.left;
                    }
                    FamilyNodeKind::Product => {
                        if task.continuation_count as usize >= task.continuations.len() {
                            return Err(());
                        }
                        task.continuations[task.continuation_count as usize] = node.right;
                        task.continuation_count += 1;
                        task.family = node.left;
                    }
                }
            }
        }
        if self
            .candidate_window
            .is_some_and(|window| window.remaining_skip != 0 || window.remaining_take != 0)
        {
            return Err(());
        }
        Ok(FamilyEnumerationAdvance::Complete)
    }

    fn select_candidate_partition(
        &mut self,
        partition: &GeometryCandidatePartition,
        counts: Option<PathCounts>,
    ) -> Result<Option<u128>, &'static str> {
        if self.active_task.is_some()
            || self.tasks.len() > 1
            || self.candidate_window.is_some()
            || self.prefix.mode != PhysicalPrefixMode::Disabled
            || self.retained_limit_bytes.is_some()
        {
            return Err("wasm_geometry_partition_state_invalid");
        }
        let total = self.tasks.first().map_or(Some(0), |task| {
            exact_traversal_weight(*task, counts.as_ref()?)
        });
        let Some(total) = total else {
            // An unavailable exact count must never manufacture disjoint
            // ranges. Retain the original stream on exactly one task; its
            // siblings are empty and the original unknown-count semantics
            // survive. No complete/positive certificate is inferred here.
            if partition.index == 0 {
                return Ok(None);
            }
            self.tasks.clear();
            return Ok(Some(0));
        };
        let start = partition.boundary(total, partition.index)?;
        let end = partition.boundary(total, partition.index + 1)?;
        let take = end
            .checked_sub(start)
            .ok_or("wasm_geometry_partition_range_invalid")?;
        if take == 0 {
            self.tasks.clear();
        } else {
            self.candidate_window = Some(GeometryCandidateWindow {
                remaining_skip: start,
                remaining_take: take,
            });
            if start != 0 {
                self.prefix_counts = Some(Arc::new(
                    counts.ok_or("wasm_geometry_partition_counts_missing")?,
                ));
            }
        }
        #[cfg(feature = "parallel")]
        {
            self.candidate_count = Some(take);
        }
        Ok(Some(take))
    }

    #[inline]
    fn skip_branch(&mut self, task: TraversalTask) -> Result<(), ()> {
        let skipped = exact_traversal_weight(task, self.prefix_counts.as_deref().ok_or(())?)
            .and_then(|count| usize::try_from(count).ok())
            .ok_or(())?;
        self.prefix.raw_candidates = self.prefix.raw_candidates.checked_add(skipped).ok_or(())?;
        self.prefix.stats.skipped_candidates = self
            .prefix
            .stats
            .skipped_candidates
            .checked_add(skipped)
            .ok_or(())?;
        Ok(())
    }

    fn push_task(&mut self, task: TraversalTask) -> Result<(), ()> {
        // The family is immutable during enumeration. Recounting all its
        // chunks at every Union made candidate emission O(unions * chunks),
        // even without a retained-memory limit. Only a stack allocation can
        // increase retained bytes here; reuse already-admitted capacity.
        if self.tasks.len() == self.tasks.capacity() {
            if let Some(limit) = self.retained_limit_bytes {
                let projected = (self.retained_bytes() as u128)
                    .checked_add(core::mem::size_of::<TraversalTask>() as u128)
                    .ok_or(())?;
                if projected > limit {
                    return Err(());
                }
            }
            self.tasks.try_reserve_exact(1).map_err(|_| ())?;
            if self
                .retained_limit_bytes
                .is_some_and(|limit| self.retained_bytes() as u128 > limit)
            {
                return Err(());
            }
        }
        self.tasks.push(task);
        Ok(())
    }

    fn candidate(
        &self,
        catalog: &GeometryCatalog,
        ids: [u32; MAX_BOARD64_PIECES],
        count: usize,
    ) -> Option<GeometryCandidate> {
        let rows = &ids[..count];
        let mut counts = [0_u8; 7];
        for row_id in rows {
            counts[piece_index(catalog.skeleton(*row_id).piece)] += 1;
        }
        let key = PieceMultisetKey::from_counts(counts);
        let target = self
            .targets
            .binary_search_by_key(&key, |target| target.key)
            .ok()
            .and_then(|index| self.targets.get(index))?;
        GeometryCandidate::from_sorted(catalog, target.pattern_index_id, ids, count)
    }

    fn retained_bytes(&self) -> usize {
        usize::from(Arc::strong_count(&self.targets) == 1) * target_bytes(&self.targets)
            + usize::from(Arc::strong_count(&self.family) == 1)
                * (core::mem::size_of::<GeometrySolutionFamily>() + self.family.retained_bytes())
            + self.tasks.capacity() * core::mem::size_of::<TraversalTask>()
            + self
                .prefix_counts
                .as_ref()
                .filter(|counts| Arc::strong_count(counts) == 1)
                .map_or(0, |counts| prefix_count_owner_bytes(counts))
    }
}

enum FamilyEnumerationAdvance {
    Pending,
    Candidate(GeometryCandidate),
    Complete,
}

#[derive(Clone, Copy, Debug)]
struct GeometryCandidateWindow {
    remaining_skip: u128,
    remaining_take: u128,
}

/// A bounded transport task over one natural multiset root. Preparation stays
/// on its compute owner and reuses the normal completed-family count handoff.
pub(super) struct GeometryCandidatePartition {
    index: u32,
    count: u32,
    initialized: bool,
}

impl GeometryCandidatePartition {
    pub fn new(index: u32, count: u32) -> Result<Self, &'static str> {
        if count < 2 || index >= count {
            return Err("wasm_geometry_partition_descriptor_invalid");
        }
        Ok(Self {
            index,
            count,
            initialized: false,
        })
    }

    fn boundary(&self, total: u128, index: u32) -> Result<u128, &'static str> {
        if index > self.count {
            return Err("wasm_geometry_partition_descriptor_invalid");
        }
        // floor(total * index / count), without overflowing total * index.
        let count = u128::from(self.count);
        (total / count)
            .checked_mul(u128::from(index))
            .and_then(|whole| whole.checked_add((total % count) * u128::from(index) / count))
            .ok_or("wasm_geometry_partition_range_overflow")
    }
}

fn prefix_count_owner_bytes(counts: &PathCounts) -> usize {
    core::mem::size_of::<PathCounts>() + 2 * core::mem::size_of::<usize>() + counts.retained_bytes()
}

fn exact_traversal_weight(task: TraversalTask, counts: &PathCounts) -> Option<u128> {
    // Select the storage width once per skipped subtree, before walking
    // continuations. Both instantiations retain the same exact product.
    fn weight<T: Copy + Into<u128>>(task: &TraversalTask, counts: &[T]) -> Option<u128> {
        let initial: u128 = (*counts.get(task.family as usize)?).into();
        task.continuations[..usize::from(task.continuation_count)]
            .iter()
            .try_fold(initial, |weight, &family| {
                weight.checked_mul((*counts.get(family as usize)?).into())
            })
    }
    match counts {
        PathCounts::Compact(table) => weight(&task, table),
        PathCounts::Wide(table) => weight(&task, table),
    }
}

#[cfg(test)]
mod family_enumerator_stack_tests {
    use super::*;

    fn enumerator() -> FamilyEnumerator {
        FamilyEnumerator::from_completed_family(
            Arc::from([]),
            GeometrySolutionFamily::new(),
            FAMILY_EMPTY,
            0,
            None,
        )
        .0
    }

    #[test]
    fn ordinal_partition_boundaries_cover_without_overflow_or_overlap() {
        for total in [0_u128, 1, 243, u128::MAX] {
            for count in [2, 8] {
                let partition = GeometryCandidatePartition::new(0, count).unwrap();
                let mut previous = 0;
                let mut covered = 0_u128;
                for index in 0..count {
                    let start = partition.boundary(total, index).unwrap();
                    let end = partition.boundary(total, index + 1).unwrap();
                    assert_eq!(start, previous);
                    assert!(end >= start);
                    covered = covered.checked_add(end - start).unwrap();
                    previous = end;
                }
                assert_eq!(previous, total);
                assert_eq!(covered, total);
            }
        }
        assert!(GeometryCandidatePartition::new(0, 1).is_err());
        assert!(GeometryCandidatePartition::new(8, 8).is_err());
        let largest = GeometryCandidatePartition::new(u32::MAX - 1, u32::MAX).unwrap();
        assert_eq!(largest.boundary(u128::MAX, u32::MAX), Ok(u128::MAX));
    }

    #[test]
    fn ordinal_partition_accounts_its_one_table_and_preserves_bounded_authority() {
        let mut family = GeometrySolutionFamily::new();
        let left = family.append(21, FAMILY_EMPTY).unwrap();
        let right = family.append(22, FAMILY_EMPTY).unwrap();
        let root = family.union(left, right).unwrap();
        let mut counts = None;
        let (mut enumerator, total) = FamilyEnumerator::from_completed_family(
            Arc::from([]),
            family,
            root,
            1,
            Some(&mut counts),
        );
        assert_eq!(total, Some(2));
        let counts = counts.unwrap();
        let expected_table_bytes = prefix_count_owner_bytes(&counts);
        let before = enumerator.retained_bytes();
        let partition = GeometryCandidatePartition::new(1, 2).unwrap();
        assert_eq!(
            enumerator.select_candidate_partition(&partition, Some(counts)),
            Ok(Some(1))
        );
        assert_eq!(enumerator.retained_bytes(), before + expected_table_bytes);
        assert_eq!(enumerator.candidate_window.unwrap().remaining_skip, 1);
        assert!(enumerator
            .select_candidate_partition(&partition, None)
            .is_err());

        let mut bounded = FamilyEnumerator::try_new_bounded(
            Arc::from([]),
            GeometrySolutionFamily::new(),
            FAMILY_EMPTY,
            0,
            u128::MAX,
        )
        .unwrap();
        let retained = bounded.retained_bytes();
        assert!(bounded
            .select_candidate_partition(&partition, None)
            .is_err());
        assert_eq!(bounded.retained_limit_bytes, Some(u128::MAX));
        assert_eq!(bounded.retained_bytes(), retained);
    }

    #[test]
    fn ordinal_partition_without_exact_counts_keeps_one_complete_owner() {
        for index in 0..8 {
            let mut enumerator = enumerator();
            let partition = GeometryCandidatePartition::new(index, 8).unwrap();
            let count = enumerator
                .select_candidate_partition(&partition, None)
                .unwrap();
            assert_eq!(count, if index == 0 { None } else { Some(0) });
            assert_eq!(enumerator.tasks.len(), usize::from(index == 0));
            assert!(enumerator.prefix_counts.is_none());
        }
    }

    #[test]
    fn ordinal_partition_reassembles_the_original_small_leaf_stream() {
        use clearra_core_domain::piece::piece_kind::PieceKind;
        use clearra_pc_graph::request::{
            PcCountPolicy, PcExecutionPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery,
            PieceWindow,
        };
        use clearra_problem::ProblemCompiler;
        use clearra_supply::queue::fixed_sequence::FixedSequence;

        // Two four-row O strips have only 3^2=9 inverse-row tilings. This
        // exercises nested Product/Union continuations without a large run.
        let occupied = (0..4).fold(0_u64, |mask, row| mask | (0x3f0_u64 << (row * 10)));
        let query = PcScenarioQuery::new(
            PcScenarioBoard::standard_10(4, occupied),
            PcQueueInput::fixed_sequence(FixedSequence::new(vec![PieceKind::O; 4])),
            PieceWindow::new(4),
        )
        .with_allow_hold(false)
        .with_exact_pieces(Some(4))
        .with_min_remaining_queue(0)
        .with_count_policy(PcCountPolicy::CountUnique)
        .with_objective(clearra_objectives::policy::objective_policy::ObjectivePolicy::tiling())
        .with_execution_policy(PcExecutionPolicy::default().with_workers(1));
        let problem = ProblemCompiler::compile_scenario_pc_tiling(&query).unwrap();
        let catalog = GeometryCatalog::compile(&problem).unwrap();
        let universe = problem.piece_source().materialized_universe().unwrap();
        let family = universe.packing_multiset_family_for_execution(
            4,
            problem.initial_hold(),
            false,
            super::super::packing_hold_projection(&problem),
        );
        let collect = |partition: Option<(u32, u32)>| {
            let mut search =
                GeometrySearch::new(universe, &family, catalog.required_cells(), false).unwrap();
            let mut partition = partition
                .map(|(index, count)| GeometryCandidatePartition::new(index, count).unwrap());
            let mut identities = Vec::new();
            for _ in 0..100_000 {
                let step = match partition.as_mut() {
                    Some(partition) => search.advance_partitioned(&catalog, partition),
                    None => search.advance(&catalog),
                };
                match step {
                    GeometryAdvance::Pending => {}
                    GeometryAdvance::Candidate(candidate) => identities.push(candidate.identity),
                    GeometryAdvance::Complete => return identities,
                    GeometryAdvance::ResourceIncomplete(reason) => panic!("{reason}"),
                }
            }
            panic!("nine-family traversal exceeded its finite work bound");
        };
        let serial = collect(None);
        assert_eq!(serial.len(), 9);
        for count in [2, 8] {
            let mut reconstructed = Vec::new();
            for index in 0..count {
                let window = collect(Some((index, count)));
                let start = serial.len() * index as usize / count as usize;
                let end = serial.len() * (index + 1) as usize / count as usize;
                assert_eq!(window, serial[start..end]);
                reconstructed.extend(window);
            }
            assert_eq!(reconstructed, serial);
        }
    }

    #[test]
    fn completed_family_handoff_returns_exact_root_count_with_enumerator() {
        let mut family = GeometrySolutionFamily::new();
        let a = family.append(4, FAMILY_EMPTY).unwrap();
        let b = family.append(5, FAMILY_EMPTY).unwrap();
        let root = family.union(a, b).unwrap();
        let (enumerator, count) =
            FamilyEnumerator::from_completed_family(Arc::from([]), family, root, 1, None);

        assert_eq!(count, Some(2));
        assert_eq!(enumerator.tasks[0].family, root);
        #[cfg(feature = "parallel")]
        assert_eq!(enumerator.candidate_count, count);
    }

    #[test]
    fn completed_family_handoff_preserves_unavailable_count_and_fallback() {
        let mut family = GeometrySolutionFamily::new();
        let a = family.append(4, FAMILY_EMPTY).unwrap();
        let b = family.append(5, FAMILY_EMPTY).unwrap();
        let mut overflow = family.union(a, b).unwrap();
        for _ in 0..7 {
            overflow = family.product(overflow, overflow).unwrap();
        }
        assert!(family.node(overflow).is_some());
        // Keep a small root plus an overflowing node elsewhere in the same
        // immutable family. Even here the existing whole-table count is
        // unavailable, not a successful count of the root alone.
        let (enumerator, count) =
            FamilyEnumerator::from_completed_family(Arc::from([]), family, a, 1, None);
        assert_eq!(count, None);
        assert_eq!(enumerator.tasks[0].family, a);
    }

    #[cfg(feature = "parallel")]
    #[test]
    fn prepared_parallel_family_uses_same_partition_seeds_and_order() {
        let mut family = GeometrySolutionFamily::new();
        let a = family.append(21, FAMILY_EMPTY).unwrap();
        let b = family.append(22, FAMILY_EMPTY).unwrap();
        let c = family.append(23, FAMILY_EMPTY).unwrap();
        let d = family.append(24, FAMILY_EMPTY).unwrap();
        let left = family.union(a, b).unwrap();
        let right = family.union(c, d).unwrap();
        let product = family.product(left, right).unwrap();
        let root = family.append(7, product).unwrap();
        let mut path_counts = None;
        let (enumerator, count) = FamilyEnumerator::from_completed_family(
            Arc::from([]),
            family,
            root,
            3,
            Some(&mut path_counts),
        );
        assert_eq!(count, Some(4));
        let (partitions, _) = enumerator
            .into_parallel_enumerators(4, path_counts.expect("ready weights"))
            .expect("all four cartesian paths can split");
        let shapes = partitions
            .iter()
            .map(|branch| {
                let seed = branch.tasks[0];
                assert_eq!(seed.continuation_count, 0);
                (
                    branch.rows[..usize::from(seed.depth)].to_vec(),
                    seed.family,
                    branch.candidate_count,
                )
            })
            .collect::<Vec<_>>();
        // The highest-weight seed is split first; on a tie the last seed
        // is split first. This is not lexical emission order.
        assert_eq!(
            shapes,
            vec![
                (vec![7, 21], c, Some(1)),
                (vec![7, 22], c, Some(1)),
                (vec![7, 22], d, Some(1)),
                (vec![7, 21], d, Some(1)),
            ]
        );
    }

    #[cfg(feature = "parallel")]
    #[test]
    fn prepared_parallel_family_preserves_small_and_missing_count_fallback() {
        fn search_with(enumerator: FamilyEnumerator, count: Option<u128>) -> GeometrySearch {
            let mut geometry = GeometrySearch::placeholder();
            geometry.enumerator = Some(enumerator);
            geometry.candidate_family_count = count;
            geometry
        }

        for root_present in [false, true] {
            let mut family = GeometrySolutionFamily::new();
            let root = if root_present {
                family.append(4, FAMILY_EMPTY).unwrap()
            } else {
                FAMILY_INVALID
            };
            let mut scratch = None;
            let (enumerator, count) = FamilyEnumerator::from_completed_family(
                Arc::from([]),
                family,
                root,
                1,
                Some(&mut scratch),
            );
            assert_eq!(count, Some(u128::from(root_present)));
            let fallback = search_with(enumerator, count)
                .prepare_compiled_parallel(usize::from(root_present), scratch);
            let ParallelGeometryPreparation::Serial { geometry, reason } = fallback else {
                panic!("small family must not dispatch");
            };
            assert_eq!(reason, "small-compiled-candidate-family");
            assert_eq!(geometry.candidate_family_count, count);
            assert_eq!(
                geometry.enumerator.unwrap().tasks.len(),
                usize::from(root_present)
            );
        }

        let mut family = GeometrySolutionFamily::new();
        let a = family.append(4, FAMILY_EMPTY).unwrap();
        let b = family.append(5, FAMILY_EMPTY).unwrap();
        let mut overflow = family.union(a, b).unwrap();
        for _ in 0..7 {
            overflow = family.product(overflow, overflow).unwrap();
        }
        assert!(family.node(overflow).is_some());
        let mut scratch = None;
        let (enumerator, count) = FamilyEnumerator::from_completed_family(
            Arc::from([]),
            family,
            a,
            1,
            Some(&mut scratch),
        );
        assert_eq!(count, None);
        assert!(scratch.is_none());
        let fallback = search_with(enumerator, count).prepare_compiled_parallel(2, scratch);
        let ParallelGeometryPreparation::Serial { geometry, reason } = fallback else {
            panic!("overflowing or unavailable table cannot dispatch");
        };
        assert_eq!(reason, "exact-family-not-splittable");
        assert_eq!(geometry.candidate_family_count, None);
        assert_eq!(geometry.enumerator.unwrap().tasks[0].family, a);

        // A valid count does not turn a refused partition allocation into
        // a failure of the existing serial enumerator or its root count.
        let mut family = GeometrySolutionFamily::new();
        let a = family.append(4, FAMILY_EMPTY).unwrap();
        let b = family.append(5, FAMILY_EMPTY).unwrap();
        let root = family.union(a, b).unwrap();
        let mut reservation_scratch = None;
        let (enumerator, count) = FamilyEnumerator::from_completed_family(
            Arc::from([]),
            family,
            root,
            1,
            Some(&mut reservation_scratch),
        );
        assert!(reservation_scratch.is_some());
        let fallback = search_with(enumerator, count)
            .prepare_compiled_parallel(usize::MAX, reservation_scratch);
        let ParallelGeometryPreparation::Serial { geometry, reason } = fallback else {
            panic!("impossible partition reservation cannot dispatch");
        };
        assert_eq!(reason, "exact-family-not-splittable");
        assert_eq!(geometry.candidate_family_count, Some(2));
        assert_eq!(geometry.enumerator.unwrap().tasks[0].family, root);
    }

    #[test]
    fn bounded_family_handoff_remains_unqueried() {
        let mut family = GeometrySolutionFamily::new();
        let root = family.append(4, FAMILY_EMPTY).unwrap();
        let enumerator =
            FamilyEnumerator::try_new_bounded(Arc::from([]), family, root, 1, u128::MAX)
                .expect("bounded admission of a one-node family");
        assert_eq!(enumerator.tasks[0].family, root);
        #[cfg(feature = "parallel")]
        assert_eq!(enumerator.candidate_count, None);
    }

    #[test]
    fn admitted_stack_capacity_is_reused_at_exact_retained_limit() {
        let mut enumerator = enumerator();
        let task = enumerator.tasks.pop().unwrap();
        let capacity = enumerator.tasks.capacity();
        let admitted = enumerator.retained_bytes() as u128;
        enumerator.retained_limit_bytes = Some(admitted);
        for _ in 0..capacity {
            enumerator
                .push_task(task)
                .expect("already admitted stack storage");
        }
        assert_eq!(enumerator.tasks.len(), capacity);
        assert!(enumerator.push_task(task).is_err());
        assert_eq!(enumerator.tasks.capacity(), capacity);
        assert_eq!(enumerator.retained_bytes() as u128, admitted);
    }

    #[test]
    fn stack_growth_needs_only_its_actual_additional_capacity() {
        let mut enumerator = enumerator();
        let task = enumerator.tasks[0];
        while enumerator.tasks.len() < enumerator.tasks.capacity() {
            enumerator.tasks.push(task);
        }
        let admitted = enumerator.retained_bytes() as u128;
        enumerator.retained_limit_bytes =
            Some(admitted + core::mem::size_of::<TraversalTask>() as u128);
        enumerator
            .push_task(task)
            .expect("one exact extra stack slot");
        assert!(enumerator.retained_bytes() as u128 <= enumerator.retained_limit_bytes.unwrap());
    }
}

#[cfg(feature = "parallel")]
fn split_traversal_seed(
    family: &GeometrySolutionFamily,
    path_counts: &PathCounts,
    mut seed: TraversalSeed,
) -> Option<(TraversalSeed, TraversalSeed)> {
    loop {
        if seed.task.family == FAMILY_INVALID {
            return None;
        }
        if seed.task.family == FAMILY_EMPTY {
            if seed.task.continuation_count == 0 {
                return None;
            }
            seed.task.continuation_count -= 1;
            seed.task.family = seed.task.continuations[seed.task.continuation_count as usize];
            continue;
        }
        let node = family.node(seed.task.family)?;
        match node.kind {
            FamilyNodeKind::Append => {
                let depth = usize::from(seed.task.depth);
                if depth >= seed.rows.len() {
                    return None;
                }
                seed.rows[depth] = node.row_id;
                seed.task.depth += 1;
                seed.task.family = node.left;
                // Dispatch extends the selected prefix without running either
                // predicate. No positive certificate covers the new row yet.
                seed.task.physical_prefix_state &= PREFIX_IMPOSSIBLE;
            }
            FamilyNodeKind::Union => {
                let mut left = seed;
                let mut right = seed;
                left.task.family = node.left;
                right.task.family = node.right;
                left.weight = traversal_weight(left.task, path_counts);
                right.weight = traversal_weight(right.task, path_counts);
                return Some((left, right));
            }
            FamilyNodeKind::Product => {
                let index = usize::from(seed.task.continuation_count);
                if index >= seed.task.continuations.len() {
                    return None;
                }
                seed.task.continuations[index] = node.right;
                seed.task.continuation_count += 1;
                seed.task.family = node.left;
            }
        }
    }
}

#[cfg(feature = "parallel")]
fn traversal_weight(task: TraversalTask, path_counts: &PathCounts) -> u128 {
    let mut weight = path_counts.get(task.family as usize).unwrap_or(0);
    for family in task.continuations[..usize::from(task.continuation_count)]
        .iter()
        .copied()
    {
        weight = weight.saturating_mul(path_counts.get(family as usize).unwrap_or(0));
    }
    weight
}

fn target_bytes(targets: &[TargetGroup]) -> usize {
    core::mem::size_of_val(targets)
}

pub(super) fn compile_admissible_prefixes(targets: &[TargetGroup]) -> Vec<u32> {
    let mut prefixes = Vec::new();
    let mut counts = [0_u8; 7];
    for target in targets {
        enumerate_count_prefixes(target.key.counts(), 0, &mut counts, &mut prefixes);
    }
    prefixes.sort_unstable();
    prefixes.dedup();
    prefixes
}

fn compile_admissible_prefixes_checked(
    targets: &[TargetGroup],
) -> Result<Vec<u32>, WasmExactSearchError> {
    let capacity = targets
        .iter()
        .try_fold(0_usize, |total, target| {
            target
                .key
                .counts()
                .into_iter()
                .try_fold(1_usize, |count, piece_count| {
                    count.checked_mul(usize::from(piece_count).checked_add(1)?)
                })
                .and_then(|count| total.checked_add(count))
        })
        .ok_or(WasmExactSearchError::InvalidProblem(
            "wasm_geometry_prefix_projection_overflow",
        ))?;
    let mut prefixes = Vec::new();
    prefixes.try_reserve_exact(capacity).map_err(|_| {
        WasmExactSearchError::InvalidProblem("wasm_geometry_prefix_storage_unavailable")
    })?;
    let mut counts = [0_u8; 7];
    for target in targets {
        enumerate_count_prefixes(target.key.counts(), 0, &mut counts, &mut prefixes);
    }
    prefixes.sort_unstable();
    prefixes.dedup();
    Ok(prefixes)
}

// Every geometry state with the same piece counts has the same legal
// next kinds. The sorted prefixes and their one-piece shifts are both
// monotone. Merge once for each kind instead of making seven binary
// searches per residual. Bounded and one-shot residual queries retain
// the allocation-free lookup below.
fn compile_next_piece_masks(prefixes: &[u32]) -> Vec<u8> {
    let mut masks = Vec::new();
    if masks.try_reserve_exact(prefixes.len()).is_err() {
        return masks;
    }
    masks.resize(prefixes.len(), 0);
    for piece in 0..7 {
        let mut candidates = prefixes.iter().copied().peekable();
        for (&prefix, mask) in prefixes.iter().zip(&mut masks) {
            let Some(next) = add_packed_piece(prefix, piece) else {
                continue;
            };
            while candidates.next_if(|&key| key < next).is_some() {}
            if candidates.peek() == Some(&next) {
                *mask |= 1 << piece;
            }
        }
    }
    masks
}

fn feasible_piece_mask_for(admissible_prefixes: &[u32], used_counts: [u8; 7]) -> u8 {
    let mut mask = 0_u8;
    for piece in 0..used_counts.len() {
        let mut counts = used_counts;
        counts[piece] = counts[piece].saturating_add(1);
        if admissible_prefixes
            .binary_search(&pack_piece_counts(counts))
            .is_ok()
        {
            mask |= 1_u8 << piece;
        }
    }
    mask
}

fn enumerate_count_prefixes(
    target: [u8; 7],
    piece_index: usize,
    counts: &mut [u8; 7],
    output: &mut Vec<u32>,
) {
    if piece_index == counts.len() {
        output.push(pack_piece_counts(*counts));
        return;
    }
    for count in 0..=target[piece_index] {
        counts[piece_index] = count;
        enumerate_count_prefixes(target, piece_index + 1, counts, output);
    }
}

pub(super) fn pack_piece_counts(counts: [u8; 7]) -> u32 {
    counts
        .iter()
        .copied()
        .enumerate()
        .fold(0_u32, |packed, (index, count)| {
            packed | (u32::from(count) << (index * 4))
        })
}

pub(super) fn unpack_piece_counts(packed: u32) -> [u8; 7] {
    std::array::from_fn(|index| ((packed >> (index * 4)) & 0x0f) as u8)
}

pub(super) fn add_packed_piece(packed: u32, piece: usize) -> Option<u32> {
    let shift = piece.checked_mul(4)?;
    let count = (packed >> shift) & 0x0f;
    (count < 0x0f).then_some(packed + (1_u32 << shift))
}

fn signature_total_count(signature: u32) -> u8 {
    (0..7)
        .map(|piece| ((signature >> (piece * 4)) & 0x0f) as u8)
        .sum()
}

fn add_signature(counts: &mut [u8; 7], signature: u32) {
    for (piece, count) in counts.iter_mut().enumerate() {
        *count += ((signature >> (piece * 4)) & 0x0f) as u8;
    }
}

fn remove_signature(counts: &mut [u8; 7], signature: u32) {
    for (piece, count) in counts.iter_mut().enumerate() {
        *count -= ((signature >> (piece * 4)) & 0x0f) as u8;
    }
}

// Geometry completion owns the result and moves it directly to the next stage.
#[allow(clippy::large_enum_variant)]
pub(super) enum GeometryAdvance {
    Pending,
    Candidate(GeometryCandidate),
    Complete,
    ResourceIncomplete(&'static str),
}

pub(super) struct GeometrySearch {
    group_pattern_index_bytes: usize,
    // Historical logical dispatch payload only. A merged search takes no
    // family/count-table Arc and must not report this as current retention.
    parallel_family_dispatch_bytes: usize,
    target_preparation: Option<TargetGroupCompileSession>,
    target_preparation_mode: Option<TargetGroupPreparationMode>,
    compiler: Option<FamilyCompiler>,
    enumerator: Option<FamilyEnumerator>,
    expanded_nodes: usize,
    peak_frontier: usize,
    candidate_family_count: Option<u128>,
    domain_pruned_states: usize,
    hall_pruned_states: usize,
    column_pruned_states: usize,
    component_compositions: usize,
    external_targets: Option<Arc<[TargetGroup]>>,
    retain_terminal_targets: bool,
    resource_authoritative: bool,
    prefix: PhysicalPrefixSummary,
}

#[derive(Clone, Debug)]
pub(super) struct SharedTargetGroups {
    targets: Arc<[TargetGroup]>,
    group_pattern_index_bytes: usize,
}

enum TargetGroupPreparationMode {
    Internal { required_cells: u64 },
    External,
}

// This internal advance enum transfers prepared target storage exactly once.
#[allow(clippy::large_enum_variant)]
enum TargetGroupCompileAdvance {
    Pending,
    Complete(SharedTargetGroups),
}

// Index preparation retains one active stage in place to avoid per-transition allocation.
#[allow(clippy::large_enum_variant)]
enum TargetGroupIndexStage {
    SelectPatternIds {
        target_index: usize,
        next_pattern_id: usize,
        pattern_ids: Vec<u32>,
    },
    Compile {
        target_index: usize,
        session: PatternPiecePositionIndexCompileSession,
    },
    Finished,
}

/// Cooperative compiler for the queue-language indexes attached to exact-PC
/// target groups. Target identity and ordering are established up front, while
/// the potentially multi-million-pattern scan and bit-slice population remain
/// behind an explicit cursor. This keeps browser cancellation/event delivery
/// responsive without changing ILC geometry, target IDs, or coverage meaning.
struct TargetGroupCompileSession {
    universe: MaterializedPatternUniverse,
    targets: Vec<TargetGroup>,
    next_target: usize,
    stage: TargetGroupIndexStage,
    retained_upper_bound_bytes: usize,
}

impl TargetGroupCompileSession {
    fn new(
        universe: &MaterializedPatternUniverse,
        family: &PackingMultisetFamily,
        retained_upper_bound_bytes: usize,
    ) -> Result<Self, WasmExactSearchError> {
        let targets = target_groups_without_pattern_indexes(family)?;
        Ok(Self {
            universe: universe.clone(),
            targets,
            next_target: 0,
            stage: TargetGroupIndexStage::Finished,
            retained_upper_bound_bytes,
        })
    }

    fn advance(&mut self) -> Result<TargetGroupCompileAdvance, WasmExactSearchError> {
        loop {
            let stage = core::mem::replace(&mut self.stage, TargetGroupIndexStage::Finished);
            match stage {
                TargetGroupIndexStage::Finished => {
                    if self.next_target == self.targets.len() {
                        let targets = core::mem::take(&mut self.targets);
                        let target_nested_bytes = checked_target_nested_retained_bytes(&targets)
                            .and_then(|bytes| usize::try_from(bytes).ok())
                            .ok_or(WasmExactSearchError::InvalidProblem(
                                "wasm_pattern_index_retained_projection_overflow",
                            ))?;
                        return Ok(TargetGroupCompileAdvance::Complete(SharedTargetGroups {
                            targets: targets.into(),
                            group_pattern_index_bytes: target_nested_bytes,
                        }));
                    }
                    let owner = self.targets[self.next_target].membership_owner_index();
                    if owner != self.next_target {
                        self.targets[self.next_target].pattern_index =
                            self.targets[owner].pattern_index.clone();
                        self.next_target += 1;
                        return Ok(TargetGroupCompileAdvance::Pending);
                    }
                    let patterns = &self.targets[self.next_target].possible_patterns;
                    // A stored interval already proves the original ordinal range.
                    // Avoid constructing and discarding one u32 per member, including
                    // in non-factorized bags. Keep sparse scans cooperative.
                    let range = match self.universe.structure() {
                        MaterializedPatternUniverseStructure::FactorizedQueueExpression {
                            ..
                        } => patterns.contiguous_range(),
                        _ => patterns.stored_interval(),
                    };
                    if let Some(range) = range {
                        let session =
                            PatternPiecePositionIndexCompileSession::new_for_pattern_range(
                                &self.universe,
                                range.start,
                                range.len(),
                            )
                            .map_err(|_| {
                                WasmExactSearchError::InvalidProblem(
                                    "wasm_pattern_index_compile_failed",
                                )
                            })?;
                        self.stage = TargetGroupIndexStage::Compile {
                            target_index: self.next_target,
                            session,
                        };
                        return Ok(TargetGroupCompileAdvance::Pending);
                    }
                    let member_count = patterns.count_ones() as usize;
                    let mut pattern_ids = Vec::new();
                    pattern_ids.try_reserve_exact(member_count).map_err(|_| {
                        WasmExactSearchError::InvalidProblem(
                            "wasm_pattern_index_storage_unavailable",
                        )
                    })?;
                    self.stage = TargetGroupIndexStage::SelectPatternIds {
                        target_index: self.next_target,
                        next_pattern_id: 0,
                        pattern_ids,
                    };
                }
                TargetGroupIndexStage::SelectPatternIds {
                    target_index,
                    mut next_pattern_id,
                    mut pattern_ids,
                } => {
                    let pattern_count = self.universe.pattern_count();
                    let end = next_pattern_id
                        .saturating_add(TARGET_PATTERN_SCAN_WORK_BUDGET)
                        .min(pattern_count);
                    for pattern in self.targets[target_index]
                        .possible_patterns
                        .covered_patterns_in_range(next_pattern_id, end)
                    {
                        pattern_ids.push(u32::try_from(pattern.index()).map_err(|_| {
                            WasmExactSearchError::InvalidProblem(
                                "wasm_pattern_index_identity_overflow",
                            )
                        })?);
                    }
                    next_pattern_id = end;
                    if next_pattern_id != pattern_count {
                        self.stage = TargetGroupIndexStage::SelectPatternIds {
                            target_index,
                            next_pattern_id,
                            pattern_ids,
                        };
                        return Ok(TargetGroupCompileAdvance::Pending);
                    }
                    let session = PatternPiecePositionIndexCompileSession::new_for_pattern_ids(
                        self.universe.clone(),
                        pattern_ids,
                    )
                    .map_err(|_| {
                        WasmExactSearchError::InvalidProblem("wasm_pattern_index_compile_failed")
                    })?;
                    self.stage = TargetGroupIndexStage::Compile {
                        target_index,
                        session,
                    };
                }
                TargetGroupIndexStage::Compile {
                    target_index,
                    mut session,
                } => match session
                    .advance(TARGET_PATTERN_SCAN_WORK_BUDGET)
                    .map_err(|_| {
                        WasmExactSearchError::InvalidProblem("wasm_pattern_index_compile_failed")
                    })? {
                    PatternPiecePositionIndexCompileAdvance::Pending => {
                        self.stage = TargetGroupIndexStage::Compile {
                            target_index,
                            session,
                        };
                        return Ok(TargetGroupCompileAdvance::Pending);
                    }
                    PatternPiecePositionIndexCompileAdvance::Complete(index) => {
                        self.targets[target_index].pattern_index = Some(Arc::new(index));
                        self.next_target = target_index + 1;
                        self.stage = TargetGroupIndexStage::Finished;
                        return Ok(TargetGroupCompileAdvance::Pending);
                    }
                },
            }
        }
    }

    const fn retained_upper_bound_bytes(&self) -> usize {
        self.retained_upper_bound_bytes
    }
}

fn target_groups_without_pattern_indexes(
    family: &PackingMultisetFamily,
) -> Result<Vec<TargetGroup>, WasmExactSearchError> {
    let mut targets = Vec::<TargetGroup>::new();
    targets.try_reserve_exact(family.len()).map_err(|_| {
        WasmExactSearchError::InvalidProblem("wasm_pattern_index_storage_unavailable")
    })?;
    for group in family.groups() {
        targets.push(TargetGroup {
            key: group.key(),
            pattern_index_id: 0,
            membership_owner: 0,
            possible_patterns: group.shared_pattern_bits(),
            pattern_index: None,
        });
    }
    targets.sort_unstable_by_key(|target| target.key);
    assign_target_owners(&mut targets)?;
    Ok(targets)
}

// Yield first owners only. Even non-contiguous aliases are skipped: the
// run links describe the next *new* owner, not equal adjacent memberships.
fn target_owners(targets: &[TargetGroup]) -> impl Iterator<Item = &TargetGroup> {
    let mut next = 0;
    std::iter::from_fn(move || {
        while let Some(target) = targets.get(next) {
            if target.membership_owner < target.pattern_index_id {
                next += 1;
                continue;
            }
            next = (target.membership_owner as usize).max(next) + 1;
            return Some(target);
        }
        None
    })
}

fn assign_target_owners(targets: &mut [TargetGroup]) -> Result<(), WasmExactSearchError> {
    let mut last_owner = 0;
    for index in 0..targets.len() {
        let (prior, rest) = targets.split_at_mut(index);
        let target = &mut rest[0];
        target.pattern_index_id = u32::try_from(index).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_pattern_index_identity_overflow")
        })?;
        let owner = target_owners(prior)
            .find(|other| Arc::ptr_eq(&other.possible_patterns, &target.possible_patterns))
            .map(|other| other.pattern_index_id);
        if let Some(owner) = owner {
            target.membership_owner = owner;
            prior[last_owner].membership_owner = target.pattern_index_id;
        } else {
            last_owner = index;
            target.membership_owner = target.pattern_index_id;
        }
    }
    Ok(())
}

impl SharedTargetGroups {
    pub(super) fn checked_retained_bytes(&self) -> Option<u128> {
        (target_bytes(&self.targets) as u128)
            .checked_add(checked_target_nested_retained_bytes(&self.targets)?)
    }

    pub fn compile(
        universe: &MaterializedPatternUniverse,
        family: &PackingMultisetFamily,
        compile_pattern_indexes: bool,
    ) -> Result<Self, WasmExactSearchError> {
        let (targets, group_pattern_index_bytes) =
            compile_target_groups(universe, family, compile_pattern_indexes)?;
        Ok(Self {
            targets: targets.into(),
            group_pattern_index_bytes,
        })
    }

    pub(super) fn single_root(&self, index: usize) -> Result<Self, &'static str> {
        let mut group = self
            .targets
            .get(index)
            .cloned()
            .ok_or("wasm_tiling_root_index_invalid")?;
        group.pattern_index_id = 0;
        group.membership_owner = 0;
        let targets = Arc::<[TargetGroup]>::from([group]);
        let group_pattern_index_bytes = checked_target_nested_retained_bytes(&targets)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("wasm_pattern_index_retained_projection_overflow")?;
        Ok(Self {
            targets,
            group_pattern_index_bytes,
        })
    }

    pub(super) fn targets(&self) -> &[TargetGroup] {
        self.targets.as_ref()
    }
}

#[cfg(feature = "parallel")]
pub(super) struct ParallelGeometryPlan {
    pub targets: Arc<[TargetGroup]>,
    pub searches: Vec<GeometrySearch>,
    pub group_pattern_index_bytes: usize,
    pub shared_family_bytes: usize,
}

#[cfg(feature = "parallel")]
// A serial fallback returns the original geometry state without reallocating it.
#[allow(clippy::large_enum_variant)]
pub(super) enum ParallelGeometryPreparation {
    Serial {
        geometry: GeometrySearch,
        reason: &'static str,
    },
    Ready {
        plan: ParallelGeometryPlan,
        balanced_workers: usize,
    },
}

pub(super) fn compile_target_groups(
    universe: &MaterializedPatternUniverse,
    family: &PackingMultisetFamily,
    compile_pattern_indexes: bool,
) -> Result<(Vec<TargetGroup>, usize), WasmExactSearchError> {
    let mut targets = target_groups_without_pattern_indexes(family)?;
    if compile_pattern_indexes {
        for index in 0..targets.len() {
            let owner = targets[index].membership_owner_index();
            targets[index].pattern_index = if owner == index {
                Some(Arc::new(
                    PatternPiecePositionIndex::compile_subset_before(
                        universe,
                        targets[index].possible_patterns.as_ref(),
                        universe.pattern_count(),
                    )
                    .map_err(|_| {
                        WasmExactSearchError::InvalidProblem("wasm_pattern_index_compile_failed")
                    })?,
                ))
            } else {
                targets[owner].pattern_index.clone()
            };
        }
    }
    let target_nested_bytes = checked_target_nested_retained_bytes(&targets)
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or(WasmExactSearchError::InvalidProblem(
            "wasm_pattern_index_retained_projection_overflow",
        ))?;
    Ok((targets, target_nested_bytes))
}

// Test the constructor peak independently of the session and host overhead.
#[cfg(test)]
pub(super) fn compile_target_groups_with_memory_limit(
    universe: &MaterializedPatternUniverse,
    family: &PackingMultisetFamily,
    compile_pattern_indexes: bool,
    already_retained_bytes: u128,
    max_memory_bytes: u128,
) -> Result<(Vec<TargetGroup>, usize), WasmExactSearchError> {
    let peak =
        checked_target_group_build_peak_additional_bytes(universe, family, compile_pattern_indexes)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_pattern_index_projection_overflow",
            ))?;
    let required =
        already_retained_bytes
            .checked_add(peak)
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_pattern_index_projection_overflow",
            ))?;
    if required > max_memory_bytes {
        return Err(WasmExactSearchError::InvalidProblem(
            "wasm_pattern_index_memory_capacity_exceeded",
        ));
    }
    compile_target_groups(universe, family, compile_pattern_indexes)
}

pub(super) fn checked_target_group_build_peak_additional_bytes(
    universe: &MaterializedPatternUniverse,
    family: &PackingMultisetFamily,
    compile_pattern_indexes: bool,
) -> Option<u128> {
    let target_slot_bytes =
        (family.len() as u128).checked_mul(core::mem::size_of::<TargetGroup>() as u128)?;
    // Vec -> Arc<[TargetGroup]> may keep both payloads live during conversion.
    let mut bytes = target_slot_bytes.checked_mul(2)?;
    let admissible_prefix_count = checked_admissible_prefix_count_upper_bound(family)?;
    let target_depth = family.envelope().total_count();
    bytes = bytes
        .checked_add(admissible_prefix_count.checked_mul(core::mem::size_of::<u32>() as u128)?)?
        .checked_add(
            (u128::from(target_depth).checked_add(1)?)
                .checked_mul(core::mem::size_of::<CompileFrame>() as u128)?,
        )?
        .checked_add(
            (FAMILY_INTERN_INITIAL_SLOT_COUNT as u128)
                .checked_mul(core::mem::size_of::<u32>() as u128)?,
        )?;
    let residual_bucket_count = ResidualMemo::bucket_count(target_depth) as u128;
    bytes = bytes
        .checked_add(residual_bucket_count.checked_mul(core::mem::size_of::<u32>() as u128)?)?;
    if !compile_pattern_indexes {
        return Some(bytes);
    }
    let mut max_sequence_scratch_bytes = 0_u128;
    for (group_index, group) in family.groups().iter().enumerate() {
        let membership = group.pattern_bits();
        let already_compiled = family.groups()[..group_index]
            .iter()
            .any(|prior| std::ptr::eq(prior.pattern_bits(), membership));
        if already_compiled {
            continue;
        }
        let sequence_len = max_covered_sequence_len(universe, membership);
        max_sequence_scratch_bytes =
            max_sequence_scratch_bytes.max((sequence_len as u128).checked_mul(
                core::mem::size_of::<clearra_core_domain::piece::piece_kind::PieceKind>() as u128,
            )?);
        bytes = bytes.checked_add(core::mem::size_of::<PatternPiecePositionIndex>() as u128)?;
        if matches!(
            universe.structure(),
            MaterializedPatternUniverseStructure::FactorizedQueueExpression { .. }
        ) {
            if let Some(range) = membership.contiguous_range() {
                bytes = bytes.checked_add(PatternPiecePositionIndex::range_payload_upper_bound(
                    universe,
                    range.start,
                    range.len(),
                )?)?;
                continue;
            }
        }
        let member_count = usize::try_from(membership.count_ones()).ok()?;
        let word_count = member_count.div_ceil(u64::BITS as usize);
        let local_id_bytes = if membership.stored_interval().is_some() {
            0
        } else {
            (member_count as u128).checked_mul(core::mem::size_of::<u32>() as u128)?
        };
        let position_word_bytes = (sequence_len as u128)
            .checked_mul(7)?
            .checked_mul(word_count as u128)?
            .checked_mul(core::mem::size_of::<u64>() as u128)?;
        bytes = bytes
            .checked_add(local_id_bytes)?
            .checked_add(position_word_bytes)?;
    }
    bytes.checked_add(max_sequence_scratch_bytes)
}

fn max_covered_sequence_len(
    universe: &MaterializedPatternUniverse,
    membership: &PatternBitSet,
) -> usize {
    match universe.structure() {
        MaterializedPatternUniverseStructure::Standard7BagLexicographic { sequence_len }
        | MaterializedPatternUniverseStructure::ObservedStandard7BagLexicographic {
            sequence_len,
            ..
        }
        | MaterializedPatternUniverseStructure::FactorizedQueueExpression { sequence_len } => {
            usize::from(sequence_len) * usize::from(!membership.is_empty())
        }
        MaterializedPatternUniverseStructure::Explicit => membership
            .covered_patterns_before(universe.pattern_count())
            .map(|pattern| universe.sequence_len_at(pattern.index()))
            .max()
            .unwrap_or(0),
    }
}

#[cfg(test)]
mod target_group_memory_admission_tests {
    use clearra_core_domain::{
        piece::piece_kind::PieceKind, probability::probability_value::ProbabilityValue,
    };
    use clearra_coverage::{
        pattern::pattern_bitset::PatternBitSet,
        universe::{
            pattern_universe_id::PatternUniverseId, pattern_weight_model_id::PatternWeightModelId,
        },
    };
    use clearra_supply::{
        hold_automaton::{HoldAutomatonState, SupplyProvenanceId},
        pattern_universe::{
            MaterializedPatternUniverse, PackingHoldProjection, PatternUniverseMaterializer,
        },
        piece_source::PieceSourceId,
    };

    use super::{
        checked_target_group_build_peak_additional_bytes, compile_target_groups,
        compile_target_groups_with_memory_limit, max_covered_sequence_len,
        TargetGroupCompileAdvance, TargetGroupCompileSession, WasmExactSearchError,
    };

    #[test]
    fn sequence_length_projection_iterates_dense_sparse_and_high_cardinality_membership() {
        let universe = PatternUniverseMaterializer::standard_7_bag(14, 262_145, 91)
            .expect("lazy high-cardinality universe");
        assert_eq!(universe.pattern_count(), 262_145);

        let dense = PatternBitSet::all(universe.pattern_count());
        assert_eq!(max_covered_sequence_len(&universe, &dense), 14);

        let sparse =
            PatternBitSet::from_pattern_indices(universe.pattern_count(), vec![0, 65_537, 262_144])
                .expect("sparse membership");
        assert_eq!(max_covered_sequence_len(&universe, &sparse), 14);
    }

    #[test]
    fn target_group_constructor_accepts_exact_cap_and_rejects_one_byte_short() {
        let universe = MaterializedPatternUniverse::from_sequences(
            PatternUniverseId::new(92),
            PatternWeightModelId::new(92),
            vec![
                vec![PieceKind::I, PieceKind::O],
                vec![PieceKind::O, PieceKind::I],
                vec![PieceKind::T, PieceKind::T],
            ],
            vec![
                ProbabilityValue::new(1.0 / 3.0).expect("probability"),
                ProbabilityValue::new(1.0 / 3.0).expect("probability"),
                ProbabilityValue::new(1.0 / 3.0).expect("probability"),
            ],
            3,
            true,
            None,
        )
        .expect("mixed dense and sparse universe");
        let initial_hold = HoldAutomatonState::new(
            PieceSourceId::new(92),
            0,
            None,
            0,
            0,
            SupplyProvenanceId(92),
        );
        let family = universe.packing_multiset_family_for_execution(
            2,
            initial_hold,
            false,
            PackingHoldProjection::PreserveFinalHoldLanguage,
        );
        let peak = checked_target_group_build_peak_additional_bytes(&universe, &family, true)
            .expect("checked target construction peak");
        let already_retained = 37_u128;

        let below_cap = compile_target_groups_with_memory_limit(
            &universe,
            &family,
            true,
            already_retained,
            already_retained + peak - 1,
        );
        assert!(matches!(
            below_cap,
            Err(WasmExactSearchError::InvalidProblem(
                "wasm_pattern_index_memory_capacity_exceeded"
            ))
        ));

        let (targets, retained_bytes) = compile_target_groups_with_memory_limit(
            &universe,
            &family,
            true,
            already_retained,
            already_retained + peak,
        )
        .expect("exact cap admits target construction");
        assert_eq!(targets.len(), family.len());
        assert!(retained_bytes > 0);
        assert_eq!(targets.len(), 2);
        let mut mixed = vec![targets[0].clone(), targets[1].clone(), targets[0].clone()];
        super::assign_target_owners(&mut mixed).unwrap();
        assert_eq!(
            super::checked_target_nested_retained_bytes(&mixed),
            Some(retained_bytes as u128)
        );

        let mut aliases = vec![
            targets[0].clone(),
            targets[0].clone(),
            targets[1].clone(),
            targets[0].clone(),
            targets[1].clone(),
        ];
        super::assign_target_owners(&mut aliases).unwrap();
        assert_eq!(
            aliases
                .iter()
                .map(|t| t.membership_owner_index())
                .collect::<Vec<_>>(),
            [0, 0, 2, 0, 2]
        );
        assert_eq!(
            super::target_owners(&aliases)
                .map(|t| t.pattern_index_id)
                .collect::<Vec<_>>(),
            [0, 2]
        );
        assert_eq!(
            super::checked_target_nested_retained_bytes(&aliases),
            Some(retained_bytes as u128)
        );

        let shared =
            std::sync::Arc::new(PatternBitSet::from_pattern_indices(16_385, vec![2]).unwrap());
        mixed[0].possible_patterns = shared.clone();
        mixed[2].possible_patterns = shared.clone();
        super::assign_target_owners(&mut mixed).unwrap();
        let before = super::checked_target_nested_retained_bytes(&mixed).unwrap();
        let words = shared.words();
        let after = super::checked_target_nested_retained_bytes(&mixed).unwrap();
        assert_eq!(after - before, core::mem::size_of_val(words) as u128);
    }

    #[test]
    fn factorized_target_indexes_preserve_ranges_and_memory_admission() {
        use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
        let expression = QueuePatternExpression::parse("P1P7", 0).unwrap();
        let universe =
            PatternUniverseMaterializer::queue_pattern_expression(&expression, 93).unwrap();
        let hold = HoldAutomatonState::new(
            PieceSourceId::new(93),
            0,
            None,
            0,
            0,
            SupplyProvenanceId(93),
        );
        let family = universe.packing_multiset_family_for_execution(
            8,
            hold,
            true,
            PackingHoldProjection::ReleaseHeldAtTerminal,
        );
        let peak =
            checked_target_group_build_peak_additional_bytes(&universe, &family, true).unwrap();
        assert!(
            compile_target_groups_with_memory_limit(&universe, &family, true, 0, peak - 1).is_err()
        );
        let (eager, bytes) =
            compile_target_groups_with_memory_limit(&universe, &family, true, 0, peak).unwrap();
        let mut session =
            TargetGroupCompileSession::new(&universe, &family, peak as usize).unwrap();
        let deferred = loop {
            if let TargetGroupCompileAdvance::Complete(groups) = session.advance().unwrap() {
                break groups;
            }
        };
        assert_eq!(deferred.group_pattern_index_bytes, bytes);
        assert_eq!(deferred.targets.len(), 7);
        for (a, b) in eager.iter().zip(deferred.targets.iter()) {
            assert_eq!(a.pattern_index, b.pattern_index);
            let interval = a.possible_patterns.contiguous_range().unwrap();
            let index = a.pattern_index.as_ref().unwrap();
            assert_eq!(index.local_pattern_count(), 5040);
            assert_eq!(index.global_pattern_index(0), Some(interval.start));
            assert_eq!(index.global_pattern_index(5039), Some(interval.end - 1));
        }
    }

    #[test]
    fn target_group_pattern_indexes_compile_in_bounded_steps_with_eager_parity() {
        let universe = PatternUniverseMaterializer::standard_7_bag(14, 16_385, 93)
            .expect("bounded target-index universe");
        assert_eq!(universe.pattern_count(), 16_385);
        let initial_hold = HoldAutomatonState::new(
            PieceSourceId::new(93),
            0,
            None,
            0,
            0,
            SupplyProvenanceId(93),
        );
        let family = universe.packing_multiset_family_for_execution(
            2,
            initial_hold,
            false,
            PackingHoldProjection::PreserveFinalHoldLanguage,
        );
        let eager = compile_target_groups(&universe, &family, true)
            .expect("eager target groups remain the parity oracle");
        let peak = checked_target_group_build_peak_additional_bytes(&universe, &family, true)
            .and_then(|bytes| usize::try_from(bytes).ok())
            .expect("bounded target-index projection");
        let mut session = TargetGroupCompileSession::new(&universe, &family, peak)
            .expect("deferred target groups");
        assert!(matches!(
            session.advance().expect("first bounded step"),
            TargetGroupCompileAdvance::Pending
        ));

        let mut calls = 1usize;
        let deferred = loop {
            calls += 1;
            match session.advance().expect("deferred target-index step") {
                TargetGroupCompileAdvance::Pending => {}
                TargetGroupCompileAdvance::Complete(shared) => break shared,
            }
        };
        assert!(calls > 4, "large index must not complete in one host call");
        assert_eq!(deferred.group_pattern_index_bytes, eager.1);
        assert_eq!(deferred.targets.len(), eager.0.len());
        for (deferred, eager) in deferred.targets.iter().zip(&eager.0) {
            assert_eq!(deferred.key, eager.key);
            assert_eq!(deferred.pattern_index_id, eager.pattern_index_id);
            assert_eq!(deferred.possible_patterns, eager.possible_patterns);
            assert_eq!(deferred.pattern_index, eager.pattern_index);
        }
    }
}

// Mirrors the initial intern table in geometry_family without exposing its
// implementation-private constant as public API.
const FAMILY_INTERN_INITIAL_SLOT_COUNT: usize = 4096;

fn checked_admissible_prefix_count_upper_bound(family: &PackingMultisetFamily) -> Option<u128> {
    family.groups().iter().try_fold(0_u128, |total, group| {
        group
            .key()
            .counts()
            .into_iter()
            .try_fold(1_u128, |count, piece_count| {
                count.checked_mul(u128::from(piece_count).checked_add(1)?)
            })
            .and_then(|count| total.checked_add(count))
    })
}

fn checked_target_nested_retained_bytes(targets: &[TargetGroup]) -> Option<u128> {
    let mut bytes = 0_u128;
    // Cache ownership only. Sparse bitsets can still materialize their
    // dense words through another Arc after this family was compiled.
    for target in target_owners(targets) {
        bytes = bytes.checked_add(target.possible_patterns.checked_shared_retained_bytes()?)?;
        let Some(pattern_index) = target.pattern_index.as_ref() else {
            continue;
        };
        bytes = bytes
            .checked_add(core::mem::size_of::<PatternPiecePositionIndex>() as u128)?
            .checked_add(pattern_index.retained_bytes() as u128)?;
    }
    Some(bytes)
}

impl GeometrySearch {
    #[cfg(feature = "parallel")]
    pub fn placeholder() -> Self {
        Self {
            candidate_family_count: Some(0),
            ..Self::empty()
        }
    }

    fn empty() -> Self {
        Self {
            group_pattern_index_bytes: 0,
            parallel_family_dispatch_bytes: 0,
            target_preparation: None,
            target_preparation_mode: None,
            compiler: None,
            enumerator: None,
            expanded_nodes: 0,
            peak_frontier: 0,
            candidate_family_count: None,
            domain_pruned_states: 0,
            hall_pruned_states: 0,
            column_pruned_states: 0,
            component_compositions: 0,
            external_targets: None,
            retain_terminal_targets: false,
            resource_authoritative: false,
            prefix: PhysicalPrefixSummary::default(),
        }
    }

    pub fn new(
        universe: &MaterializedPatternUniverse,
        family: &PackingMultisetFamily,
        required_cells: u64,
        compile_pattern_indexes: bool,
    ) -> Result<Self, WasmExactSearchError> {
        Self::new_deferred(
            universe,
            family,
            TargetGroupPreparationMode::Internal { required_cells },
            compile_pattern_indexes,
            None,
        )
    }

    pub fn new_with_memory_limit(
        universe: &MaterializedPatternUniverse,
        family: &PackingMultisetFamily,
        required_cells: u64,
        compile_pattern_indexes: bool,
        already_retained_bytes: u128,
        max_memory_bytes: u128,
    ) -> Result<Self, WasmExactSearchError> {
        Self::new_deferred(
            universe,
            family,
            TargetGroupPreparationMode::Internal { required_cells },
            compile_pattern_indexes,
            Some((already_retained_bytes, max_memory_bytes)),
        )
    }

    pub fn external_deferred(
        universe: &MaterializedPatternUniverse,
        family: &PackingMultisetFamily,
        compile_pattern_indexes: bool,
        memory_limit: Option<(u128, u128)>,
    ) -> Result<Self, WasmExactSearchError> {
        Self::new_deferred(
            universe,
            family,
            TargetGroupPreparationMode::External,
            compile_pattern_indexes,
            memory_limit,
        )
    }

    fn new_deferred(
        universe: &MaterializedPatternUniverse,
        family: &PackingMultisetFamily,
        mode: TargetGroupPreparationMode,
        compile_pattern_indexes: bool,
        memory_limit: Option<(u128, u128)>,
    ) -> Result<Self, WasmExactSearchError> {
        // The external owner admits index-free targets. It does not build
        // a family compiler, so charging the local compiler peak is incorrect.
        let compiler_needed = matches!(mode, TargetGroupPreparationMode::Internal { .. });
        let mut preparation_peak = if compiler_needed || compile_pattern_indexes {
            checked_target_group_build_peak_additional_bytes(
                universe,
                family,
                compile_pattern_indexes,
            )
            .ok_or(WasmExactSearchError::InvalidProblem(
                "wasm_pattern_index_projection_overflow",
            ))?
        } else {
            0
        };
        if compile_pattern_indexes {
            let universe_clone_peak = universe
                .checked_retained_capacity_bytes()
                .and_then(|bytes| bytes.checked_mul(2))
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_pattern_index_projection_overflow",
                ))?;
            preparation_peak = preparation_peak.checked_add(universe_clone_peak).ok_or(
                WasmExactSearchError::InvalidProblem("wasm_pattern_index_projection_overflow"),
            )?;
        }
        if let Some((already_retained_bytes, max_memory_bytes)) =
            memory_limit.filter(|_| compiler_needed || compile_pattern_indexes)
        {
            let required = already_retained_bytes.checked_add(preparation_peak).ok_or(
                WasmExactSearchError::InvalidProblem("wasm_pattern_index_projection_overflow"),
            )?;
            if required > max_memory_bytes {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_pattern_index_memory_capacity_exceeded",
                ));
            }
        }
        if !compile_pattern_indexes {
            let shared = SharedTargetGroups::compile(universe, family, false)?;
            let TargetGroupPreparationMode::Internal { required_cells } = mode else {
                return Ok(Self::external_shared(&shared));
            };
            return if memory_limit.is_some() {
                Ok(Self {
                    compiler: Some(FamilyCompiler::try_new(required_cells, shared.targets)?),
                    group_pattern_index_bytes: shared.group_pattern_index_bytes,
                    resource_authoritative: true,
                    ..Self::empty()
                })
            } else {
                Ok(Self::new_shared(required_cells, &shared))
            };
        }
        let retained_upper_bound_bytes = usize::try_from(preparation_peak).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_pattern_index_projection_overflow")
        })?;
        Ok(Self {
            group_pattern_index_bytes: 0,
            parallel_family_dispatch_bytes: 0,
            target_preparation: Some(TargetGroupCompileSession::new(
                universe,
                family,
                retained_upper_bound_bytes,
            )?),
            target_preparation_mode: Some(mode),
            resource_authoritative: memory_limit.is_some(),
            ..Self::empty()
        })
    }

    pub fn new_shared(required_cells: u64, shared: &SharedTargetGroups) -> Self {
        Self {
            group_pattern_index_bytes: shared.group_pattern_index_bytes,
            compiler: Some(FamilyCompiler::new(
                required_cells,
                Arc::clone(&shared.targets),
            )),
            ..Self::empty()
        }
    }

    pub fn external_shared(shared: &SharedTargetGroups) -> Self {
        Self {
            group_pattern_index_bytes: shared.group_pattern_index_bytes,
            external_targets: Some(Arc::clone(&shared.targets)),
            ..Self::empty()
        }
    }

    pub fn advance(&mut self, catalog: &GeometryCatalog) -> GeometryAdvance {
        self.advance_internal(catalog, None, None, false)
    }

    pub fn advance_partitioned(
        &mut self,
        catalog: &GeometryCatalog,
        partition: &mut GeometryCandidatePartition,
    ) -> GeometryAdvance {
        // These partitions promise ordinals in the complete raw family.
        if partition.initialized {
            return self.advance(catalog);
        }
        if self.target_preparation.is_none() && self.compiler.is_none() {
            return GeometryAdvance::ResourceIncomplete("wasm_geometry_partition_state_invalid");
        }
        let mut counts = None;
        let advance = self.advance_internal(catalog, None, Some(&mut counts), false);
        if self.target_preparation.is_none() && self.compiler.is_none() {
            if !matches!(advance, GeometryAdvance::Pending) {
                return advance;
            }
            let Some(enumerator) = self.enumerator.as_mut() else {
                return GeometryAdvance::ResourceIncomplete(
                    "wasm_geometry_partition_enumerator_missing",
                );
            };
            match enumerator.select_candidate_partition(partition, counts) {
                Ok(count) => self.candidate_family_count = count,
                Err(reason) => return GeometryAdvance::ResourceIncomplete(reason),
            }
            partition.initialized = true;
        }
        advance
    }

    pub fn advance_with_retained_limit(
        &mut self,
        catalog: &GeometryCatalog,
        retained_limit_bytes: u128,
    ) -> GeometryAdvance {
        if !self.resource_authoritative {
            return GeometryAdvance::ResourceIncomplete("geometry_memory_authority_not_connected");
        }
        self.advance_internal(catalog, Some(retained_limit_bytes), None, false)
    }

    /// A producer with no explicit search limits may finish scanning a
    /// single immutable pivot before yielding. The host still checks its
    /// clock between descents. No change to raw leaf order or rank.
    pub(super) fn advance_stream(&mut self, catalog: &GeometryCatalog) -> GeometryAdvance {
        self.advance_internal(catalog, None, None, true)
    }

    fn advance_internal(
        &mut self,
        catalog: &GeometryCatalog,
        retained_limit_bytes: Option<u128>,
        parallel_counts: Option<&mut Option<PathCounts>>,
        stream: bool,
    ) -> GeometryAdvance {
        if let Some(mut preparation) = self.target_preparation.take() {
            if retained_limit_bytes
                .is_some_and(|limit| preparation.retained_upper_bound_bytes() as u128 > limit)
            {
                self.target_preparation = Some(preparation);
                return GeometryAdvance::ResourceIncomplete(
                    "wasm_pattern_index_memory_capacity_exceeded",
                );
            }
            match preparation.advance() {
                Ok(TargetGroupCompileAdvance::Pending) => {
                    self.target_preparation = Some(preparation);
                    return GeometryAdvance::Pending;
                }
                Err(error) => {
                    return GeometryAdvance::ResourceIncomplete(error.reason());
                }
                Ok(TargetGroupCompileAdvance::Complete(shared)) => {
                    self.group_pattern_index_bytes = shared.group_pattern_index_bytes;
                    let Some(mode) = self.target_preparation_mode.take() else {
                        return GeometryAdvance::ResourceIncomplete(
                            "geometry_target_preparation_mode_missing",
                        );
                    };
                    match mode {
                        TargetGroupPreparationMode::Internal { required_cells } => {
                            self.compiler = if self.resource_authoritative {
                                match FamilyCompiler::try_new(
                                    required_cells,
                                    Arc::clone(&shared.targets),
                                ) {
                                    Ok(compiler) => Some(compiler),
                                    Err(error) => {
                                        return GeometryAdvance::ResourceIncomplete(error.reason());
                                    }
                                }
                            } else {
                                Some(FamilyCompiler::new(
                                    required_cells,
                                    Arc::clone(&shared.targets),
                                ))
                            };
                        }
                        TargetGroupPreparationMode::External => {
                            self.external_targets = Some(Arc::clone(&shared.targets));
                        }
                    }
                    // Do not enter the recursive family compiler in the same
                    // host call that commits a potentially large index.
                    return GeometryAdvance::Pending;
                }
            }
        }
        let internal_limit = match retained_limit_bytes {
            Some(total_limit) => {
                let live_targets = self
                    .compiler
                    .as_ref()
                    .map(|compiler| compiler.targets.as_ref())
                    .or_else(|| {
                        self.enumerator
                            .as_ref()
                            .map(|enumerator| enumerator.targets.as_ref())
                    })
                    .or(self.external_targets.as_deref());
                let fixed = live_targets
                    .map_or(Some(0_u128), checked_target_nested_retained_bytes)
                    .and_then(|bytes| {
                        bytes.checked_add(
                            self.external_targets
                                .as_ref()
                                .map_or(0_u128, |targets| target_bytes(targets) as u128),
                        )
                    });
                let Some(limit) = fixed.and_then(|fixed| total_limit.checked_sub(fixed)) else {
                    return GeometryAdvance::ResourceIncomplete(
                        "geometry_memory_capacity_exceeded",
                    );
                };
                Some(limit)
            }
            None => None,
        };
        if let Some(compiler) = self.compiler.as_mut() {
            if compiler.expanded_nodes == 0
                && compiler.resource_authoritative
                && (parallel_counts.is_some() || stream)
                && internal_limit.is_none()
            {
                if compiler.residual_memo.direct.is_empty() && compiler.next_piece_masks.is_empty()
                {
                    // The parent already admitted the bucket bytes in
                    // checked_target_group_build_peak_additional_bytes.
                    // No growing memo or extra cache allowance is needed.
                    compiler.prepare_fixed_cache(0);
                }
            }
            if internal_limit.is_some_and(|limit| !compiler.set_retained_limit_bytes(limit)) {
                return GeometryAdvance::ResourceIncomplete(
                    "geometry_solution_family_memory_capacity_exceeded",
                );
            }
            if compiler.expanded_nodes == 0
                && internal_limit.is_none()
                && self.prefix.mode == PhysicalPrefixMode::SkipSubtrees
            {
                compiler.select_node_index(catalog);
            }
            let compile_advance = compiler.advance_support(catalog, stream);
            if internal_limit.is_some_and(|limit| compiler.retained_bytes() as u128 > limit) {
                return GeometryAdvance::ResourceIncomplete(
                    "geometry_solution_family_memory_capacity_exceeded",
                );
            }
            match compile_advance {
                CompileAdvance::Pending => {
                    self.observe_compiler_metrics();
                    return GeometryAdvance::Pending;
                }
                CompileAdvance::ResourceIncomplete => {
                    self.observe_compiler_metrics();
                    return GeometryAdvance::ResourceIncomplete(
                        "geometry_solution_family_storage_unavailable",
                    );
                }
                CompileAdvance::Complete => {
                    self.observe_compiler_metrics();
                    let compiler = self.compiler.take().expect("geometry compiler exists");
                    if let Some(limit) = internal_limit {
                        self.candidate_family_count = None;
                        let Some(enumerator) = compiler.try_into_bounded_enumerator(limit) else {
                            return GeometryAdvance::ResourceIncomplete(
                                "geometry_solution_family_traversal_memory_capacity_exceeded",
                            );
                        };
                        self.enumerator = Some(enumerator);
                    } else {
                        let mut serial_prefix_counts = None;
                        let count_slot = if parallel_counts.is_some() {
                            parallel_counts
                        } else if self.prefix.mode == PhysicalPrefixMode::SkipSubtrees {
                            Some(&mut serial_prefix_counts)
                        } else {
                            None
                        };
                        let (mut enumerator, root_count) = compiler.into_enumerator(count_slot);
                        enumerator.prefix.mode = if self.prefix.mode
                            == PhysicalPrefixMode::SkipSubtrees
                            && !root_count.is_some_and(|count| count <= usize::MAX as u128)
                        {
                            PhysicalPrefixMode::MarkCandidates
                        } else {
                            self.prefix.mode
                        };
                        if enumerator.prefix.mode == PhysicalPrefixMode::SkipSubtrees {
                            enumerator.prefix_counts = serial_prefix_counts.map(Arc::new);
                        }
                        enumerator.prepare_order_pruning(catalog);
                        self.prefix = enumerator.prefix;
                        self.candidate_family_count = root_count;
                        self.enumerator = Some(enumerator);
                    }
                    if retained_limit_bytes
                        .is_some_and(|limit| self.retained_bytes() as u128 > limit)
                    {
                        return GeometryAdvance::ResourceIncomplete(
                            "geometry_solution_family_traversal_memory_capacity_exceeded",
                        );
                    }
                    return GeometryAdvance::Pending;
                }
            }
        }

        self.advance_leaves(catalog, retained_limit_bytes, None)
    }

    #[cfg(all(feature = "parallel", feature = "placement-dependency-pc"))]
    pub(super) fn advance_screened(
        &mut self,
        catalog: &GeometryCatalog,
        reject: &mut LeafFilter<'_>,
    ) -> GeometryAdvance {
        debug_assert!(self.target_preparation.is_none() && self.compiler.is_none());
        self.advance_leaves(catalog, None, Some(reject))
    }

    fn advance_leaves(
        &mut self,
        catalog: &GeometryCatalog,
        retained_limit_bytes: Option<u128>,
        filter: Option<&mut LeafFilter<'_>>,
    ) -> GeometryAdvance {
        let Some(enumerator) = self.enumerator.as_mut() else {
            return GeometryAdvance::Complete;
        };
        let next = if enumerator.prefix.mode == PhysicalPrefixMode::Disabled {
            enumerator
                .next_candidate(catalog)
                .map(|candidate| match candidate {
                    Some(candidate) => FamilyEnumerationAdvance::Candidate(candidate),
                    None => FamilyEnumerationAdvance::Complete,
                })
        } else {
            enumerator.next_filtered(catalog, filter)
        };
        if matches!(&next, Ok(FamilyEnumerationAdvance::Complete)) {
            // During traversal the enumerator owns the live counters. Copy
            // once at release, not a full summary on every raw leaf.
            self.prefix = enumerator.prefix;
        }
        let advance = match next {
            Ok(FamilyEnumerationAdvance::Pending) => GeometryAdvance::Pending,
            Ok(FamilyEnumerationAdvance::Candidate(candidate)) => {
                if retained_limit_bytes.is_some_and(|limit| self.retained_bytes() as u128 > limit) {
                    GeometryAdvance::ResourceIncomplete(
                        "geometry_solution_family_traversal_memory_capacity_exceeded",
                    )
                } else {
                    GeometryAdvance::Candidate(candidate)
                }
            }
            Ok(FamilyEnumerationAdvance::Complete) => {
                if self.retain_terminal_targets {
                    self.external_targets = self
                        .enumerator
                        .as_ref()
                        .map(|owner| Arc::clone(&owner.targets));
                }
                self.enumerator = None;
                GeometryAdvance::Complete
            }
            Err(()) => GeometryAdvance::ResourceIncomplete(
                "geometry_solution_family_traversal_unavailable",
            ),
        };
        if retained_limit_bytes.is_some_and(|limit| self.retained_bytes() as u128 > limit) {
            GeometryAdvance::ResourceIncomplete("geometry_memory_capacity_exceeded")
        } else {
            advance
        }
    }

    #[cfg(feature = "parallel")]
    pub fn prepare_parallel(
        mut self,
        catalog: &GeometryCatalog,
        control: &clearra_core_domain::execution_cancellation::ExecutionControl,
        requested_workers: usize,
        balance_workers: impl FnOnce(u128, usize) -> usize,
    ) -> Result<ParallelGeometryPreparation, WasmExactSearchError> {
        use crate::performance::{ExecutorSearchStage, SearchStageSpan};
        let needed_compile = self.target_preparation.is_some() || self.compiler.is_some();
        // Children of the plan span. Report actual DFS work even if the
        // caller cancels before the family is ready to split.
        let mut index_span = self
            .target_preparation
            .as_ref()
            .map(|_| SearchStageSpan::begin(ExecutorSearchStage::WasmParallelTargetIndex));
        let mut family_span = self
            .compiler
            .as_ref()
            .map(|_| SearchStageSpan::begin(ExecutorSearchStage::WasmParallelFamilyCompile));
        let mut path_counts = None;
        #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
        let memory_probe = super::parallel_memory_peak::current();
        #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
        let mut diagnostic_ticks = 0usize;
        while self.target_preparation.is_some() || self.compiler.is_some() {
            if control.is_cancelled() {
                if let Some(span) = family_span {
                    span.finish(self.expanded_nodes as u64);
                }
                return Err(WasmExactSearchError::Cancelled);
            }
            #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
            if let Some(probe) = &memory_probe {
                if diagnostic_ticks & 0x7ff == 0 {
                    self.publish_parallel_preparation_memory(probe);
                }
                diagnostic_ticks = diagnostic_ticks.wrapping_add(1);
            }
            match self.advance_internal(catalog, None, Some(&mut path_counts), false) {
                GeometryAdvance::Pending => {}
                GeometryAdvance::ResourceIncomplete(reason) => {
                    return Err(WasmExactSearchError::InvalidProblem(reason));
                }
                GeometryAdvance::Candidate(_) | GeometryAdvance::Complete => {
                    return Err(WasmExactSearchError::InvalidProblem(
                        "wasm_parallel_geometry_compile_state_invalid",
                    ));
                }
            }
            if self.target_preparation.is_none() {
                if let Some(span) = index_span.take() {
                    span.finish(1);
                    family_span = self.compiler.as_ref().map(|_| {
                        SearchStageSpan::begin(ExecutorSearchStage::WasmParallelFamilyCompile)
                    });
                }
            }
        }
        if let Some(span) = family_span {
            span.finish(self.expanded_nodes as u64);
        }
        if let Some(total) = self.candidate_family_count {
            SearchStageSpan::count(
                ExecutorSearchStage::WasmFamilyRaw,
                u64::try_from(total).unwrap_or(u64::MAX),
            );
        }
        let balanced_workers = self
            .candidate_family_count
            .map_or(requested_workers, |count| {
                balance_workers(count, requested_workers)
            });
        if balanced_workers >= 2 && !needed_compile {
            // A caller may hand us a family compiled by the ordinary serial
            // path, which only retained a scalar. This is a new handoff, so
            // build its one transient table only when there is a split seed.
            path_counts = self
                .enumerator
                .as_mut()
                .filter(|enumerator| {
                    enumerator.tasks.len() == 1 && enumerator.active_task.is_none()
                })
                .and_then(|enumerator| match enumerator.prefix_counts.take() {
                    Some(counts) => match Arc::try_unwrap(counts) {
                        Ok(counts) => Some(counts),
                        Err(counts) => {
                            enumerator.prefix_counts = Some(counts);
                            None
                        }
                    },
                    None => enumerator.family.compact_path_counts(),
                });
        }
        #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
        if let Some(probe) = &memory_probe {
            self.publish_parallel_preparation_memory(probe);
        }
        Ok(self.prepare_compiled_parallel(balanced_workers, path_counts))
    }

    #[cfg(all(feature = "parallel", feature = "local-search-ab", target_os = "linux"))]
    fn publish_parallel_preparation_memory(
        &self,
        probe: &super::parallel_memory_peak::MemoryProbe,
    ) {
        let residual_memo_bytes = self
            .compiler
            .as_ref()
            .map_or(0, |compiler| compiler.residual_memo.retained_bytes());
        let solution_family_bytes = self.compiler.as_ref().map_or_else(
            || {
                self.enumerator
                    .as_ref()
                    .map_or(0, |enumerator| enumerator.family.retained_bytes())
            },
            |compiler| compiler.family.retained_bytes(),
        );
        probe.coordinator(super::parallel_memory_peak::CoordinatorStorage::Geometry {
            accounted_bytes: self.retained_bytes(),
            target_preparation_upper_bound: self.target_preparation.is_some(),
            residual_memo_bytes,
            solution_family_bytes,
        });
    }

    #[cfg(feature = "parallel")]
    fn prepare_compiled_parallel(
        mut self,
        balanced_workers: usize,
        path_counts: Option<PathCounts>,
    ) -> ParallelGeometryPreparation {
        if balanced_workers < 2 {
            if let Some(enumerator) = self.enumerator.as_mut() {
                if enumerator.prefix.mode == PhysicalPrefixMode::SkipSubtrees {
                    enumerator.prefix_counts = path_counts
                        .map(Arc::new)
                        .or(enumerator.prefix_counts.take());
                }
            }
            return ParallelGeometryPreparation::Serial {
                geometry: self,
                reason: "small-compiled-candidate-family",
            };
        }
        let Some(path_counts) = path_counts else {
            return ParallelGeometryPreparation::Serial {
                geometry: self,
                reason: "exact-family-not-splittable",
            };
        };
        match self.into_parallel_plan(balanced_workers, path_counts) {
            Ok(plan) => ParallelGeometryPreparation::Ready {
                plan,
                balanced_workers,
            },
            Err(geometry) => ParallelGeometryPreparation::Serial {
                geometry,
                reason: "exact-family-not-splittable",
            },
        }
    }

    #[cfg(feature = "parallel")]
    // Failure returns ownership of the prepared search so serial fallback loses no state.
    #[allow(clippy::result_large_err)]
    fn into_parallel_plan(
        mut self,
        requested_workers: usize,
        path_counts: PathCounts,
    ) -> Result<ParallelGeometryPlan, Self> {
        if self.target_preparation.is_some() || self.compiler.is_some() {
            return Err(self);
        }
        // For a full native archive the final few seeds held most workers
        // idle. Keep the public partition and representative order unchanged.
        #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
        let partitions_per_worker = if super::parallel_worker::archive::enabled() {
            128
        } else {
            8
        };
        #[cfg(not(all(feature = "local-search-ab", not(target_family = "wasm"))))]
        let partitions_per_worker = 8;
        let desired_partition_count = requested_workers
            .saturating_mul(partitions_per_worker)
            .max(2);
        let mut searches = Vec::new();
        if searches.try_reserve_exact(desired_partition_count).is_err() {
            return Err(self);
        }
        let Some(enumerator) = self.enumerator.take() else {
            return Err(self);
        };
        let (enumerators, shared_family_bytes) =
            match enumerator.into_parallel_enumerators(desired_partition_count, path_counts) {
                Ok(partitions) if partitions.0.len() >= 2 => partitions,
                Ok((mut partitions, _)) => {
                    self.enumerator = partitions.pop();
                    return Err(self);
                }
                Err(enumerator) => {
                    self.enumerator = Some(enumerator);
                    return Err(self);
                }
            };
        let targets = Arc::clone(&enumerators[0].targets);
        for (index, enumerator) in enumerators.into_iter().enumerate() {
            searches.push(Self {
                group_pattern_index_bytes: 0,
                parallel_family_dispatch_bytes: 0,
                target_preparation: None,
                target_preparation_mode: None,
                compiler: None,
                candidate_family_count: enumerator.candidate_count,
                prefix: enumerator.prefix,
                enumerator: Some(enumerator),
                expanded_nodes: usize::from(index == 0) * self.expanded_nodes,
                peak_frontier: usize::from(index == 0) * self.peak_frontier,
                domain_pruned_states: usize::from(index == 0) * self.domain_pruned_states,
                hall_pruned_states: usize::from(index == 0) * self.hall_pruned_states,
                column_pruned_states: usize::from(index == 0) * self.column_pruned_states,
                component_compositions: usize::from(index == 0) * self.component_compositions,
                external_targets: None,
                retain_terminal_targets: false,
                resource_authoritative: false,
            });
        }
        Ok(ParallelGeometryPlan {
            targets,
            searches,
            group_pattern_index_bytes: self.group_pattern_index_bytes,
            shared_family_bytes,
        })
    }

    #[cfg(feature = "parallel")]
    pub fn parallel_priority(&self) -> usize {
        self.candidate_family_count
            .unwrap_or(u128::MAX)
            .min(usize::MAX as u128) as usize
    }

    #[cfg(feature = "parallel")]
    pub fn from_parallel_searches(
        searches: &[GeometrySearch],
        group_pattern_index_bytes: usize,
        shared_family_bytes: usize,
    ) -> Self {
        let mut geometry = Self::placeholder();
        geometry.group_pattern_index_bytes = group_pattern_index_bytes;
        geometry.parallel_family_dispatch_bytes = shared_family_bytes;
        geometry.candidate_family_count = Some(0);
        for search in searches {
            geometry.add_parallel_branch(search);
        }
        geometry
    }

    #[cfg(feature = "parallel")]
    pub(super) fn add_parallel_branch(&mut self, search: &GeometrySearch) {
        let prefix = search.prefix_summary();
        self.prefix.mode = prefix.mode;
        self.prefix.stats.add(prefix.stats);
        self.prefix.raw_candidates = self
            .prefix
            .raw_candidates
            .saturating_add(prefix.raw_candidates);
        self.expanded_nodes = self.expanded_nodes.saturating_add(search.expanded_nodes);
        self.peak_frontier = self.peak_frontier.max(search.peak_frontier);
        self.domain_pruned_states = self
            .domain_pruned_states
            .saturating_add(search.domain_pruned_states);
        self.hall_pruned_states = self
            .hall_pruned_states
            .saturating_add(search.hall_pruned_states);
        self.column_pruned_states = self
            .column_pruned_states
            .saturating_add(search.column_pruned_states);
        self.component_compositions = self
            .component_compositions
            .saturating_add(search.component_compositions);
        self.candidate_family_count = self
            .candidate_family_count
            .and_then(|total| search.candidate_family_count?.checked_add(total));
    }

    fn observe_compiler_metrics(&mut self) {
        if let Some(compiler) = self.compiler.as_ref() {
            self.expanded_nodes = compiler.expanded_nodes;
            self.peak_frontier = compiler.peak_frontier;
            self.domain_pruned_states = compiler.domain_pruned_states;
            self.hall_pruned_states = compiler.hall_pruned_states;
            self.column_pruned_states = compiler.column_pruned_states;
            self.component_compositions = compiler.component_compositions;
        }
    }

    pub const fn expanded_nodes(&self) -> usize {
        self.expanded_nodes
    }

    pub const fn peak_frontier(&self) -> usize {
        self.peak_frontier
    }

    pub const fn candidate_family_count(&self) -> Option<u128> {
        self.candidate_family_count
    }

    pub const fn parallel_family_dispatch_bytes(&self) -> usize {
        self.parallel_family_dispatch_bytes
    }

    /// For one exact inventory, selected cells plus the chosen kinds
    /// already identify each ordinary suffix in the residual memo. Avoid a
    /// second global index over its nodes. Small component subgraphs may be
    /// repeated and their internal node IDs can change, so the caller must
    /// not require original traversal order, digest or witness evidence.
    pub(super) fn omit_redundant_node_index(&mut self) {
        if self.physical_prefix_mode() != PhysicalPrefixMode::SkipSubtrees {
            return;
        }
        #[cfg(feature = "local-search-ab")]
        if std::env::var("CLEARRA_AB_FAMILY_INDEX").as_deref() == Ok("1") {
            return;
        }
        if let Some(compiler) = self.compiler.as_mut() {
            if compiler.targets.len() == 1
                && !compiler.resource_authoritative
                && compiler.expanded_nodes == 0
                && !compiler.residual_memo.insertion_disabled
            {
                compiler.family.disable_interning();
            }
        }
    }

    /// Only a fresh, index-free native inventory reaches this point. The
    /// parallel planner already computes the ordinal counts. Reuse those
    /// counts and the inline order masks without changing bounded serial
    /// enumeration, candidate digests or external geometry.
    #[cfg(feature = "parallel")]
    pub(super) fn prepare_parallel_score_inventory(&mut self, admitted_cache_bytes: usize) {
        let Some(compiler) = self.compiler.as_mut() else {
            return;
        };
        if !self.resource_authoritative
            || compiler.expanded_nodes != 0
            || compiler.target_depth != 10
        {
            return;
        }
        self.prefix.mode = PhysicalPrefixMode::SkipSubtrees;
        let slots = admitted_cache_bytes / core::mem::size_of::<ResidualEntry>();
        if slots.is_power_of_two() {
            compiler.prepare_fixed_cache(slots);
        }
    }

    /// Set once before enumeration, after the caller has qualified the whole
    /// request. Bounded/external producers retain their original admission and
    /// candidate-evidence contracts.
    pub fn enable_physical_prefix_pruning(&mut self, mode: PhysicalPrefixMode) {
        if self.resource_authoritative
            || self.external_targets.is_some()
            || matches!(
                self.target_preparation_mode,
                Some(TargetGroupPreparationMode::External)
            )
        {
            return;
        }
        debug_assert_eq!(self.prefix.raw_candidates, 0);
        self.prefix.mode = mode;
        if let Some(enumerator) = self.enumerator.as_mut() {
            enumerator.prefix.mode = mode;
        }
    }

    /// A disjoint, single-inventory PC root may have no possible source
    /// queue. Retain its exact family cardinality for the public raw count
    /// and the ordinals of later roots. No digest, window or live cursor may
    /// observe a shortened stream.
    pub(super) fn skip_unsupplied_root(&mut self) {
        let Some(total) = self
            .candidate_family_count
            .and_then(|n| usize::try_from(n).ok())
        else {
            return;
        };
        let Some(enumerator) = self.enumerator.as_mut() else {
            return;
        };
        if enumerator.prefix.mode == PhysicalPrefixMode::SkipSubtrees
            && enumerator.targets.len() == 1
            && enumerator.candidate_window.is_none()
            && enumerator.prefix.raw_candidates == 0
        {
            enumerator.tasks.clear();
            enumerator.prefix.raw_candidates = total;
            enumerator.prefix.stats.skipped_candidates = total;
        }
    }

    fn prefix_summary(&self) -> &PhysicalPrefixSummary {
        self.enumerator
            .as_ref()
            .map_or(&self.prefix, |enumerator| &enumerator.prefix)
    }

    pub(super) fn candidate_ordinal(
        &self,
        emitted_count: usize,
    ) -> Result<usize, WasmExactSearchError> {
        if self.physical_prefix_mode() == PhysicalPrefixMode::SkipSubtrees {
            self.last_original_candidate_ordinal()
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "physical_prefix_candidate_ordinal_missing",
                ))
        } else {
            Ok(emitted_count)
        }
    }

    // External progress is supplied by validated receipts. Keep this
    // reporting mode separate from a local enumerator's raw cursor.
    pub(super) fn record_pc_root_skip_stats(&mut self, stats: PhysicalPrefixStats) {
        self.prefix.distributed_skip_stats = true;
        self.prefix.stats.add(stats);
    }

    pub(super) fn reported_prefix_mode(&self) -> PhysicalPrefixMode {
        if self.prefix.distributed_skip_stats {
            PhysicalPrefixMode::SkipSubtrees
        } else {
            self.physical_prefix_mode()
        }
    }

    fn finish_pc_root_skips(&mut self, raw: usize) {
        if self.prefix.distributed_skip_stats {
            self.prefix.stats.emitted_candidates =
                raw.saturating_sub(self.prefix.stats.skipped_candidates);
        }
    }

    pub fn physical_prefix_mode(&self) -> PhysicalPrefixMode {
        self.prefix_summary().mode
    }

    pub fn physical_prefix_stats(&self) -> PhysicalPrefixStats {
        self.prefix_summary().stats
    }

    pub fn raw_candidate_progress(&self) -> Option<usize> {
        match self.prefix_summary().mode {
            PhysicalPrefixMode::Disabled => None,
            _ => Some(self.prefix_summary().raw_candidates),
        }
    }

    pub fn last_original_candidate_ordinal(&self) -> Option<usize> {
        self.prefix_summary().last_original_ordinal
    }

    pub const fn target_preparation_pending(&self) -> bool {
        self.target_preparation.is_some()
    }

    pub const fn domain_pruned_states(&self) -> usize {
        self.domain_pruned_states
    }

    pub const fn hall_pruned_states(&self) -> usize {
        self.hall_pruned_states
    }

    pub const fn column_pruned_states(&self) -> usize {
        self.column_pruned_states
    }

    pub const fn component_compositions(&self) -> usize {
        self.component_compositions
    }

    pub fn target(&self, target_index: u32) -> Option<&TargetGroup> {
        self.enumerator
            .as_ref()
            .map(|enumerator| enumerator.targets.as_ref())
            .or(self.external_targets.as_deref())?
            .get(target_index as usize)
    }

    pub(super) fn external_root_targets(&self) -> Option<SharedTargetGroups> {
        Some(SharedTargetGroups {
            targets: Arc::clone(self.external_targets.as_ref()?),
            group_pattern_index_bytes: self.group_pattern_index_bytes,
        })
    }

    pub fn targets(&self) -> Option<&[TargetGroup]> {
        self.enumerator
            .as_ref()
            .map(|enumerator| enumerator.targets.as_ref())
            .or(self.external_targets.as_deref())
    }

    pub(super) fn retains_target_group_owner(&self) -> bool {
        self.compiler.is_some()
            || self.enumerator.is_some()
            || self.external_targets.is_some()
            || self.target_preparation.is_some()
    }

    pub(super) fn retain_pattern_memberships_for_terminal(&mut self) {
        self.retain_terminal_targets = true;
    }

    #[cfg(feature = "parallel")]
    pub(super) fn retain_shared_targets_for_terminal(&mut self, targets: Arc<[TargetGroup]>) {
        // A Path terminal retains only the already admitted target owner until
        // its private supply proof has taken shared pattern backing. The
        // ordinary merged search continues to release these indexes eagerly.
        self.external_targets = Some(targets);
    }

    pub fn finish_external(
        &mut self,
        candidate_count: usize,
        expanded_nodes: usize,
        peak_frontier: usize,
    ) {
        // A zero-candidate distributed worker does not need to materialize its
        // queue-language index. Finishing discards that unused preparation
        // cursor while preserving the same empty worker result.
        self.target_preparation = None;
        self.target_preparation_mode = None;
        self.finish_pc_root_skips(candidate_count);
        self.candidate_family_count = Some(candidate_count as u128);
        self.expanded_nodes = expanded_nodes;
        self.peak_frontier = peak_frontier;
    }

    pub fn finish_external_summary(
        &mut self,
        summary: &super::distributed::WasmDistributedGeometrySummary,
    ) {
        self.finish_pc_root_skips(summary.candidate_count);
        self.candidate_family_count = summary.candidate_family_count;
        self.expanded_nodes = summary.expanded_nodes;
        self.peak_frontier = summary.peak_frontier;
        self.domain_pruned_states = summary.domain_pruned_states;
        self.hall_pruned_states = summary.hall_pruned_states;
        self.column_pruned_states = summary.column_pruned_states;
        self.component_compositions = summary.component_compositions;
    }

    pub fn retained_bytes(&self) -> usize {
        if let Some(preparation) = self.target_preparation.as_ref() {
            return preparation.retained_upper_bound_bytes();
        }
        let current_target_nested_bytes = self
            .compiler
            .as_ref()
            .map(|compiler| compiler.targets.as_ref())
            .or_else(|| {
                self.enumerator
                    .as_ref()
                    .map(|enumerator| enumerator.targets.as_ref())
            })
            .or(self.external_targets.as_deref())
            .and_then(checked_target_nested_retained_bytes)
            .and_then(|bytes| usize::try_from(bytes).ok())
            .unwrap_or_else(|| {
                usize::from(
                    self.compiler.is_some()
                        || self.enumerator.is_some()
                        || self.external_targets.is_some(),
                ) * usize::MAX
            });
        current_target_nested_bytes
            + self
                .compiler
                .as_ref()
                .map_or(0, FamilyCompiler::retained_bytes)
            + self
                .enumerator
                .as_ref()
                .map_or(0, FamilyEnumerator::retained_bytes)
            + self
                .external_targets
                .as_ref()
                .map_or(0, |targets| target_bytes(targets))
    }
}
// SRP rationale: this module has one behavior-level change reason: exact WASM geometry search session transitions.
