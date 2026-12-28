//! Compiler-local row incidence for the empty-origin minimum domain.
//! A compiler owns one immutable catalog and at most one open frame per depth.
use super::{piece_index, DomainPropagation, DomainStatus, GeometryCatalog, ALL_STANDARD_PIECES};

#[derive(Debug, Default)]
struct Level {
    remaining: u64,
    allowed: u8,
    active: Vec<u64>,
    support: Vec<u32>,
}

#[derive(Debug, Default)]
pub(super) struct ActiveRows {
    // In row-ID order, one bitmap for each square followed by each kind.
    incidence: Vec<u64>,
    rows: Vec<([u8; 4], u8)>,
    levels: Vec<Level>,
}

impl ActiveRows {
    fn prepare(catalog: &GeometryCatalog) -> Option<Self> {
        // Keep the existing compact-catalog admission bound.
        let n = catalog.skeleton_count();
        if n == 0 || n > u32::MAX as usize >> 8 {
            return None;
        }
        let words = n.div_ceil(64);
        let mut this = Self::default();
        this.incidence.try_reserve_exact(71 * words).ok()?;
        this.incidence.resize(71 * words, 0);
        this.rows.try_reserve_exact(n).ok()?;
        for id in 0..n {
            let row = catalog.skeleton(id as u32);
            let kind = piece_index(row.piece);
            let bit = 1 << (id & 63);
            this.incidence[(64 + kind) * words + id / 64] |= bit;
            let mut mask = row.cells;
            if mask.count_ones() != 4 || mask & !catalog.required_cells() != 0 {
                return None;
            }
            let cells = std::array::from_fn(|_| {
                let cell = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                this.incidence[cell * words + id / 64] |= bit;
                cell as u8
            });
            this.rows.push((cells, 1 << kind));
        }
        // Slot zero is the unconstrained catalog, including for searches
        // started from an arbitrary residual or below a Product node.
        let slots = super::super::MAX_BOARD64_PIECES + 2;
        this.levels.try_reserve_exact(slots).ok()?;
        for _ in 0..slots {
            let mut level = Level::default();
            level.active.try_reserve_exact(words).ok()?;
            level.active.resize(words, 0);
            this.levels.push(level);
        }
        let root = &mut this.levels[0];
        root.remaining = catalog.required_cells();
        root.allowed = ALL_STANDARD_PIECES;
        root.active.fill(u64::MAX);
        root.active[words - 1] >>= words * 64 - n;
        Some(this)
    }

    pub(super) fn minimum(
        &mut self,
        catalog: &GeometryCatalog,
        remaining: u64,
        allowed: u8,
        depth: u8,
    ) -> Option<(DomainStatus, DomainPropagation)> {
        if catalog.initial_board() != 0
            || remaining == 0
            || remaining & !catalog.required_cells() != 0
            || usize::from(depth) > super::super::MAX_BOARD64_PIECES
        {
            return None;
        }
        if self.levels.is_empty() {
            *self = Self::prepare(catalog)?;
        }
        let allowed = allowed & ALL_STANDARD_PIECES;
        let (earlier, suffix) = self.levels.split_at_mut(usize::from(depth) + 1);
        // Never rely on ancestry alone. The cached set is a valid
        // starting point iff both its square and kind sets are supersets.
        let parent = earlier
            .iter()
            .rev()
            .find(|p| remaining & !p.remaining == 0 && allowed & !p.allowed == 0)?;
        let level = &mut suffix[0];
        level.remaining = remaining;
        level.allowed = allowed;
        level.support.clear();
        let words = level.active.len();
        let incidence = |i: usize| &self.incidence[i * words..(i + 1) * words];
        let mut cells = parent.remaining ^ remaining;
        // The common descent removes a tetromino. Compute its union of
        // conflicts directly, in one pass over the incidence bitmaps.
        if cells.count_ones() == 4 {
            let mut next = || {
                let index = cells.trailing_zeros() as usize;
                cells &= cells - 1;
                incidence(index)
            };
            let [a, b, c, d] = std::array::from_fn(|_| next());
            let exclusions = a.iter().zip(b).zip(c).zip(d);
            for ((target, &source), (((&w, &x), &y), &z)) in
                level.active.iter_mut().zip(&parent.active).zip(exclusions)
            {
                *target = source & !(w | x | y | z);
            }
        } else {
            level.active.copy_from_slice(&parent.active);
        }
        for (base, mut removed) in [(0, cells), (64, u64::from(parent.allowed ^ allowed))] {
            while removed != 0 {
                let index = base + removed.trailing_zeros() as usize;
                removed &= removed - 1;
                for (active, blocked) in level.active.iter_mut().zip(incidence(index)) {
                    *active &= !blocked;
                }
            }
        }

        // Cell multiplicities determine the pivot. Only its surviving
        // rows are needed for the piece mask, in the ordered pass below.
        let mut support = [0u32; 64];
        for (i, &word) in level.active.iter().enumerate() {
            let mut set = word;
            while set != 0 {
                let id = i * 64 + set.trailing_zeros() as usize;
                set &= set - 1;
                let (cells, _) = self.rows[id];
                for cell in cells {
                    support[usize::from(cell)] += 1;
                }
            }
        }
        let mut result = DomainPropagation::empty();
        result.pivot_support_count = usize::MAX;
        let mut kind_cell = None;
        let mut rest = remaining;
        while rest != 0 {
            let cell = rest.trailing_zeros() as usize;
            rest &= rest - 1;
            let count = support[cell] as usize;
            if count < result.pivot_support_count {
                result.pivot_cell = cell as u8;
                result.pivot_required_cells = 1 << cell;
                result.pivot_support_count = count;
                if count == 0 {
                    // The reference preserves the previous positive pivot
                    // mask even when the next cell has no owner.
                    break;
                }
                kind_cell = Some(cell);
            }
        }
        // Catalog support is ordered by row ID. Preserve this order even
        // when returning to a parent after a sibling has been compiled.
        let Some(kind_cell) = kind_cell else {
            return Some((DomainStatus::Empty, result));
        };
        level.support.try_reserve(result.pivot_support_count).ok()?;
        for (i, (&active, &pivot)) in level.active.iter().zip(incidence(kind_cell)).enumerate() {
            let mut set = active & pivot;
            while set != 0 {
                let id = i * 64 + set.trailing_zeros() as usize;
                result.pivot_piece_mask |= self.rows[id].1;
                if result.pivot_support_count > 0 {
                    level.support.push(id as u32);
                }
                set &= set - 1;
            }
        }
        debug_assert_eq!(level.support.len(), result.pivot_support_count);
        let status = if result.pivot_support_count == 0 {
            DomainStatus::Empty
        } else {
            DomainStatus::Supported
        };
        Some((status, result))
    }

    // Reuse this exact minimum-domain result for component analysis.
    // Never serve an ancestor or a stale sibling from the same level.
    pub(super) fn active_words(&self, depth: u8, remaining: u64, allowed: u8) -> Option<&[u64]> {
        let level = self.levels.get(usize::from(depth) + 1)?;
        (level.remaining == remaining && level.allowed == allowed).then_some(&level.active)
    }

    pub(super) fn support(&self, depth: u8) -> &[u32] {
        &self.levels[usize::from(depth) + 1].support
    }

    pub(super) fn retained_bytes(&self) -> usize {
        self.incidence.capacity() * size_of::<u64>()
            + self.rows.capacity() * size_of::<([u8; 4], u8)>()
            + self.levels.capacity() * size_of::<Level>()
            + self
                .levels
                .iter()
                .map(|l| {
                    l.active.capacity() * size_of::<u64>() + l.support.capacity() * size_of::<u32>()
                })
                .sum::<usize>()
    }
}
