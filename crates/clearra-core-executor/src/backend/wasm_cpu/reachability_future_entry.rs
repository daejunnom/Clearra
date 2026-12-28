//! Necessary entry conditions for the remaining locks of an exact cover.
//! A negative excludes every extension of the current subset. A surviving
//! source never proves the move: the normal ordered search still owns that.

use super::super::{catalog::Realization, prefix_dependency::DependencyCatalog};
use super::*;

/// Bit d stands for the board after deleting exactly the original rows d.
/// Each column of this table marks all deletion sets containing that row.
const CONTAINING: [u64; 6] = [
    0xaaaa_aaaa_aaaa_aaaa,
    0xcccc_cccc_cccc_cccc,
    0xf0f0_f0f0_f0f0_f0f0,
    0xff00_ff00_ff00_ff00,
    0xffff_0000_ffff_0000,
    0xffff_ffff_0000_0000,
];

#[inline]
fn supersets(mut rows: u16) -> u64 {
    let mut sets = u64::MAX;
    while rows != 0 {
        sets &= CONTAINING[rows.trailing_zeros() as usize];
        rows &= rows - 1;
    }
    sets
}

pub(in super::super) struct FutureEntry {
    allowed: u64,
    pub(in super::super) gapped: u16,
    vacant: [u64; 60],
}

impl FutureEntry {
    pub(in super::super) fn new(catalog: &GeometryCatalog, rows: &[u32]) -> Option<Self> {
        #[cfg(feature = "local-search-ab")]
        {
            static ON: OnceLock<bool> = OnceLock::new();
            if !*ON.get_or_init(|| std::env::var("CLEARRA_AB_SEAL").as_deref() != Ok("0")) {
                return None;
            }
        }
        if Self::cache_bound(catalog, rows.len()) == 0 {
            return None;
        }
        Some(Self::from_rows(catalog, rows))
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

    fn from_rows(catalog: &GeometryCatalog, rows: &[u32]) -> Self {
        let mut cut = Self {
            allowed: u64::MAX,
            gapped: 0,
            vacant: [u64::MAX; 60],
        };
        for (op, &id) in rows.iter().enumerate() {
            let (occupied, gaps) = catalog.deletion_edges(id);
            if gaps != 0 {
                cut.gapped |= 1 << op;
            }
            // Reversing the set of bits maps d to its six-bit complement.
            // If even one owned row has cleared, this operation was already
            // placed and every one of its gap rows had to clear first.
            let unplaced = supersets(occupied as u16).reverse_bits();
            cut.allowed &= unplaced | supersets(gaps as u16);
            let mut cells = catalog.skeleton(id).cells;
            while cells != 0 {
                cut.vacant[cells.trailing_zeros() as usize] = unplaced;
                cells &= cells - 1;
            }
        }
        cut
    }

    #[inline]
    fn permits(&self, source: Source, board: u64, future: u64) -> bool {
        if source.empty & board != 0 {
            return false;
        }
        let mut possible = source.frames & future;
        // A clear of any row belonging to a cell's owner also forces
        // that owner to occupy this cell, even if it is not yet placed.
        let mut cells = source.empty;
        while cells != 0 && possible != 0 {
            possible &= self.vacant[cells.trailing_zeros() as usize];
            cells &= cells - 1;
        }
        possible != 0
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

/// Failure for this parent is distinct from failure in every later frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum EntryStatus {
    Unknown,
    BlockedNow,
    BlockedForever,
}

/// Offsets into the append-only source table. Only retained for the
/// lifetime of a single candidate with a fixed catalog and kick profile.
#[derive(Clone, Copy)]
pub(in super::super) struct BoundEntry {
    start: u32,
    end: u32,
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
        self.bind_entry(catalog, row).is_some_and(|entry| {
            self.entry_status(entry, cut, board, deleted, false) == EntryStatus::BlockedForever
        })
    }

    pub(in super::super) fn bind_entry(
        &mut self,
        catalog: &GeometryCatalog,
        row: u32,
    ) -> Option<BoundEntry> {
        if self.local_import.is_some() {
            return None;
        }
        let index = row as usize;
        if self
            .future_sources
            .entries
            .get(index)
            .is_none_or(Option::is_none)
            && self.compile_sources(catalog, row).is_none()
        {
            return None;
        }
        let entry = self.future_sources.entries[index].as_ref()?;
        // A row number only indexes the cache. Compare the full piece,
        // cells, rotation, anchor and gap data in case a workspace is reused.
        if entry.profile != self.kick_profile_id
            || entry.poses[..entry.count] != *catalog.realizations(row)
        {
            return None;
        }
        // SOURCES bounds both offsets, including the exclusive end.
        Some(BoundEntry {
            start: entry.range.start as u32,
            end: entry.range.end as u32,
        })
    }

    #[inline]
    pub(in super::super) fn entry_status(
        &self,
        entry: BoundEntry,
        cut: &FutureEntry,
        board: u64,
        deleted: u16,
        now: bool,
    ) -> EntryStatus {
        let sources = &self.future_sources.sources[entry.start as usize..entry.end as usize];
        // In this frame all owners forced by cleared rows are already
        // present. Defer the more expensive future-owner predicate until
        // every source in the current frame has been ruled out.
        if now {
            let current = 1_u64 << deleted;
            if sources
                .iter()
                .any(|s| s.frames & current != 0 && s.empty & board == 0)
            {
                return EntryStatus::Unknown;
            }
        }
        let future = cut.allowed & supersets(deleted);
        if !sources.iter().any(|&s| cut.permits(s, board, future)) {
            EntryStatus::BlockedForever
        } else if now {
            EntryStatus::BlockedNow
        } else {
            EntryStatus::Unknown
        }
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
