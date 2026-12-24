//! Necessary entry conditions for the remaining locks of an exact cover.
//! A negative excludes every extension of the current subset. A surviving
//! source never proves the move: the normal ordered search still owns that.

use super::super::{
    catalog::Realization,
    geometry::GeometryCandidate,
    prefix_dependency::{deletion_supersets as supersets, DependencyCatalog},
};
use super::*;

pub(in super::super) struct FutureEntry {
    allowed: u64,
    pub(in super::super) gapped: u16,
    vacant: [u64; 60],
    // One possible entrance per split lock. These belong to this cover
    // alone, unlike the shared catalog of possible source poses.
    watch: [Source; 15],
    watch_cells: u64,
}

impl FutureEntry {
    pub(in super::super) fn new(
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
    ) -> Option<Self> {
        #[cfg(feature = "local-search-ab")]
        {
            static ON: OnceLock<bool> = OnceLock::new();
            if !*ON.get_or_init(|| std::env::var("CLEARRA_AB_SEAL").as_deref() != Ok("0")) {
                return None;
            }
        }
        let rows = candidate.row_ids();
        if Self::cache_bound(catalog, rows.len()) == 0 {
            return None;
        }
        Some(Self::prepare(catalog, rows, candidate.clear_frames))
    }

    pub(in super::super) fn cache_bound(catalog: &GeometryCatalog, operations: usize) -> usize {
        if (
            catalog.width(),
            catalog.height(),
            catalog.initial_board(),
            operations,
        ) == (10, 6, 0, 15)
        {
            SourceCache::upper_bound()
        } else {
            0
        }
    }

    #[cfg(test)]
    fn from_rows(catalog: &GeometryCatalog, rows: &[u32]) -> Self {
        Self::prepare(catalog, rows, 0)
    }

    fn prepare(catalog: &GeometryCatalog, rows: &[u32], clear_frames: u64) -> Self {
        let mut cut = Self {
            allowed: if clear_frames == 0 {
                u64::MAX
            } else {
                clear_frames
            },
            gapped: 0,
            vacant: [u64::MAX; 60],
            watch: [Source::default(); 15],
            watch_cells: 0,
        };
        for (op, &id) in rows.iter().enumerate() {
            let (occupied, gaps) = catalog.deletion_edges(id);
            // Reversing bit indices maps d to its six-bit complement.
            let unplaced = supersets(occupied as u16).reverse_bits();
            if gaps != 0 {
                cut.gapped |= 1 << op;
                // Replayed and externally constructed covers have no DFS state.
                if clear_frames == 0 {
                    cut.allowed &= unplaced | supersets(gaps as u16);
                }
            }
            let mut cells = catalog.skeleton(id).cells;
            while cells != 0 {
                cut.vacant[cells.trailing_zeros() as usize] = unplaced;
                cells &= cells - 1;
            }
        }

        cut
    }

    pub(in super::super) fn refresh(
        &mut self,
        catalog: &GeometryCatalog,
        rows: &[u32],
        workspace: &mut ReachabilityWorkspace,
        op: usize,
        board: u64,
        deleted: u16,
    ) -> bool {
        let Some(source) = workspace.future_source(catalog, rows[op], self, board, deleted) else {
            return false;
        };
        self.watch_cells |= source.empty;
        self.watch[op] = source;
        true
    }

    // Board cells in the original frame and deleted rows only accumulate.
    // A replacement valid at a descendant is also valid at every ancestor
    // where this lock is pending. Backtracking needs no snapshot. The union
    // may keep obsolete cells but can only trigger an extra check.
    #[expect(
        clippy::too_many_arguments,
        reason = "Pass the added cells directly so each visit can skip unaffected entrances without saving parent boards."
    )]
    pub(in super::super) fn viable(
        &mut self,
        catalog: &GeometryCatalog,
        rows: &[u32],
        workspace: &mut ReachabilityWorkspace,
        subset: u16,
        board: u64,
        deleted: u16,
        added: u64,
    ) -> bool {
        if deleted == 0 && added & self.watch_cells == 0 {
            return true;
        }
        let mut pending = self.gapped & !subset;
        let frames = supersets(deleted);
        while pending != 0 {
            let op = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            let source = self.watch[op];
            if source.empty & board == 0 && source.frames & frames != 0 {
                continue;
            }
            if !self.refresh(catalog, rows, workspace, op, board, deleted) {
                return false;
            }
        }
        true
    }

    #[inline]
    fn possible_frames(&self, source: Source, board: u64) -> u64 {
        if source.empty & board != 0 {
            return 0;
        }
        let mut possible = source.frames & self.allowed;
        // A clear of any row belonging to a cell's owner also forces
        // that owner to occupy this cell, even if it is not yet placed.
        let mut cells = source.empty;
        while cells != 0 && possible != 0 {
            possible &= self.vacant[cells.trailing_zeros() as usize];
            cells &= cells - 1;
        }
        possible
    }
}

#[derive(Clone, Copy, Default)]
struct Source {
    empty: u64,
    frames: u64,
}

// Bounded, worker-private storage. A full table or a failed allocation
// only disables the cut for the uncached row. Neither is a failed lock.
const ROWS: usize = 3072;
const SOURCES: usize = 65536;
const MAX_ALIASES: usize = 4;
const MAX_CLAUSES: usize = 128;

struct Entry {
    profile: KickTableProfileId,
    poses: [Realization; MAX_ALIASES],
    count: usize,
    range: std::ops::Range<usize>,
}

#[derive(Default)]
pub(super) struct SourceCache {
    entries: Vec<Option<Entry>>,
    sources: Vec<Source>,
}

impl SourceCache {
    fn upper_bound() -> usize {
        ROWS * size_of::<Option<Entry>>() + SOURCES * size_of::<Source>()
    }

    pub(super) fn retained_bytes(&self) -> usize {
        self.entries.capacity() * size_of::<Option<Entry>>()
            + self.sources.capacity() * size_of::<Source>()
    }
}

impl ReachabilityWorkspace {
    pub(in super::super) fn future_blocked(
        &mut self,
        catalog: &GeometryCatalog,
        row: u32,
        cut: &FutureEntry,
        board: u64,
        deleted: u16,
    ) -> bool {
        self.future_source(catalog, row, cut, board, deleted)
            .is_none()
    }

    fn future_source(
        &mut self,
        catalog: &GeometryCatalog,
        row: u32,
        cut: &FutureEntry,
        board: u64,
        deleted: u16,
    ) -> Option<Source> {
        // Missing evidence must leave this lock unrestricted.
        let any = Some(Source {
            empty: 0,
            frames: u64::MAX,
        });
        if self.local_import.is_some() {
            return any;
        }
        let index = row as usize;
        if self
            .future_sources
            .entries
            .get(index)
            .is_none_or(Option::is_none)
            && self.compile_sources(catalog, row).is_none()
        {
            return any;
        }
        let Some(entry) = &self.future_sources.entries[index] else {
            return any;
        };
        // A row number only indexes the cache. Compare the full piece,
        // cells, rotation, anchor and gap data in case a workspace is reused.
        if entry.profile != self.kick_profile_id
            || entry.poses[..entry.count] != *catalog.realizations(row)
        {
            return any;
        }
        let sets = supersets(deleted);
        for &s in &self.future_sources.sources[entry.range.clone()] {
            let possible = cut.possible_frames(s, board);
            if possible & sets != 0 {
                return Some(Source {
                    empty: s.empty,
                    frames: possible,
                });
            }
        }
        None
    }

    #[cold]
    fn compile_sources(&mut self, catalog: &GeometryCatalog, row: u32) -> Option<()> {
        let poses = catalog.realizations(row);
        if catalog.skeleton_count() > ROWS || poses.len() > MAX_ALIASES || poses.is_empty() {
            return None;
        }
        // Template initialization can invalidate workspace caches on a
        // dimension change. Finish it before reserving the row table.
        let template = self.template(catalog, catalog.skeleton(row).piece);
        let mut buffer = [Source::default(); MAX_CLAUSES];
        let n = compile(template, catalog, row, &mut buffer);
        let cache = &mut self.future_sources;
        if cache.entries.is_empty() {
            cache
                .entries
                .try_reserve_exact(catalog.skeleton_count())
                .ok()?;
            cache.sources.try_reserve_exact(SOURCES).ok()?;
            cache.entries.resize_with(catalog.skeleton_count(), || None);
        }
        if row as usize >= cache.entries.len() {
            return None;
        }
        let start = cache.sources.len();
        let mut copies = [poses[0]; MAX_ALIASES];
        copies[..poses.len()].copy_from_slice(poses);
        // An incomplete source list must never be used for a rejection.
        let count = if let Some(n) = n.filter(|&n| start + n <= SOURCES) {
            cache.sources.extend_from_slice(&buffer[..n]);
            poses.len()
        } else {
            0
        };
        cache.entries[row as usize] = Some(Entry {
            profile: self.kick_profile_id,
            poses: copies,
            count,
            range: start..cache.sources.len(),
        });
        Some(())
    }
}

fn compile(
    template: &ReachabilityTemplate,
    catalog: &GeometryCatalog,
    row: u32,
    buffer: &mut [Source],
) -> Option<usize> {
    let mut n = 0;
    for deleted in 0..64u16 {
        let frame = 1u64 << deleted;
        // The exact cover contains no blocks above the live target rows.
        let variable = (1u64 << (10 * (6 - deleted.count_ones()))) - 1;
        let mut aliases = [0usize; MAX_ALIASES];
        let mut count = 0;
        for lock in catalog.instantiations(row, deleted) {
            let pose = state_index(
                template.width,
                template.ceiling,
                State {
                    rotation: lock.rotation,
                    x: lock.x,
                    y: lock.lock_y,
                },
            )?;
            if template.state_masks[pose] != lock.lock_mask || template.is_sky_seed(pose) {
                return None;
            }
            *aliases.get_mut(count)? = pose;
            count += 1;
        }
        // A path from the sky must enter the set of target poses from
        // outside at least once. Include every translation and every kick
        // whose earlier competitors could be blocked on SOME future board.
        let aliases = &aliases[..count];
        for &pose in aliases {
            let target = template.state_masks[pose];
            let mut add = |source: u16| -> Option<()> {
                if source == INVALID_STATE_INDEX || aliases.contains(&usize::from(source)) {
                    return Some(());
                }
                let mut empty = template.state_masks[usize::from(source)] & !target & variable;
                // Insert empty lanes bottom first. A deleted cell cannot
                // block this frame and must not occur in its source mask.
                let mut gaps = deleted;
                while gaps != 0 {
                    let below = (1u64 << (gaps.trailing_zeros() * 10)) - 1;
                    empty = (empty & below) | ((empty & !below) << 10);
                    gaps &= gaps - 1;
                }
                if let Some(s) = buffer[..n].iter_mut().find(|s| s.empty == empty) {
                    s.frames |= frame
                } else {
                    *buffer.get_mut(n)? = Source {
                        empty,
                        frames: frame,
                    };
                    n += 1;
                }
                Some(())
            };
            for source in template.reverse_translation_sources[pose] {
                add(source)?
            }
            let start = template.reverse_rotation_offsets[pose] as usize;
            let end = template.reverse_rotation_offsets[pose + 1] as usize;
            for &edge in &template.reverse_rotation_sources[start..end] {
                if edge_possible_in_cube(
                    template.state_masks[usize::from(edge.source)],
                    target,
                    reverse_rotation_prior_targets(template, edge)
                        .iter()
                        .map(|&p| template.state_masks[usize::from(p)]),
                    0,
                    variable,
                ) {
                    add(edge.source)?;
                }
            }
        }
    }
    // Prefer the least restrictive source. A superset adds no escape on
    // frames that already have the subset, but may matter on other frames.
    buffer[..n].sort_unstable_by_key(|s| s.empty.count_ones());
    let mut kept = 0;
    for i in 0..n {
        let s = buffer[i];
        if s.frames == 0 {
            continue;
        }
        buffer[kept] = s;
        kept += 1;
        for other in &mut buffer[i + 1..n] {
            if s.empty & other.empty == s.empty {
                other.frames &= !s.frames;
            }
        }
    }
    Some(kept)
}

#[cfg(test)]
#[path = "reachability_future_entry_tests.rs"]
mod tests;
