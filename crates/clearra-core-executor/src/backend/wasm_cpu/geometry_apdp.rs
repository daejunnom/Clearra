use super::{catalog::SkeletonRow, mix_digest};

pub(super) const APDP_ARM: u8 = 1;
pub(super) const APDP_ELBOW: u8 = 2;

const APDP_ARM_ARM: u8 = 1;
const APDP_ARM_ELBOW: u8 = 2;
const APDP_ELBOW_ELBOW: u8 = 4;

#[derive(Clone, Copy, Debug)]
struct ParentRange<M> {
    partial_cells: M,
    parent_start: u32,
    parent_count: u16,
}

#[derive(Clone, Debug)]
pub(super) struct ArmPairIndex<M> {
    ranges: Vec<ParentRange<M>>,
    parent_rows: Vec<u32>,
    row_support_flags: Vec<u8>,
    identity_digest: u64,
}

pub(super) type ExactArmPairIndex = ArmPairIndex<u64>;

impl ExactArmPairIndex {
    /// Conservative peak for compiling the flat APDP association table and
    /// the retained range/row/flag arrays. This deliberately describes an
    /// upper bound, including one range per association.
    pub fn checked_compile_peak_upper_bound(row_count: usize) -> Option<u128> {
        let row_count = row_count as u128;
        let association_count = row_count.checked_mul(PARTIALS_PER_ROW as u128)?;
        association_count
            .checked_mul(core::mem::size_of::<(u64, u32)>() as u128)?
            .checked_add(
                association_count.checked_mul(core::mem::size_of::<ParentRange<u64>>() as u128)?,
            )?
            .checked_add(association_count.checked_mul(core::mem::size_of::<u32>() as u128)?)?
            .checked_add(row_count.checked_mul(core::mem::size_of::<u8>() as u128)?)
    }

    pub fn compile(width: u8, rows: &[SkeletonRow]) -> Option<Self> {
        let partials = rows.iter().map(|row| {
            let mut cells = row.cells;
            std::iter::from_fn(move || {
                if cells == 0 {
                    return None;
                }
                let bit = cells.isolate_lowest_one();
                cells &= cells - 1;
                Some(row.cells & !bit)
            })
        });
        Self::from_partials(width, partials, partial_shape_kind, mix_digest)
    }
}

const PARTIALS_PER_ROW: usize = 4;

impl<M: Copy + Default + Ord> ArmPairIndex<M> {
    pub(super) fn from_partials(
        width: u8,
        rows: impl ExactSizeIterator<Item = impl Iterator<Item = M>>,
        classify: impl Fn(u8, M) -> u8,
        mix_partial: impl Fn(u64, M) -> u64,
    ) -> Option<Self> {
        let association_capacity = rows.len().checked_mul(PARTIALS_PER_ROW)?;
        let mut parent_associations = Vec::<(M, u32)>::new();
        parent_associations
            .try_reserve_exact(association_capacity)
            .ok()?;
        let mut row_support_flags = Vec::new();
        row_support_flags.try_reserve_exact(rows.len()).ok()?;

        // Each partial omits a different cell of the same tetromino.
        // Any two therefore cover the row. A valid partial has a partner
        // exactly when at least two were classified, and needs one entry.
        for (row_id, row) in rows.enumerate() {
            let mut partials = [M::default(); PARTIALS_PER_ROW];
            let mut count = 0;
            let mut arms = 0;
            for partial in row {
                let kind = classify(width, partial);
                if kind != 0 {
                    *partials.get_mut(count)? = partial;
                    count += 1;
                    arms += usize::from(kind == APDP_ARM);
                }
            }
            let elbows = count - arms;
            let flags = (u8::from(arms >= 2) * APDP_ARM_ARM)
                | (u8::from(arms != 0 && elbows != 0) * APDP_ARM_ELBOW)
                | (u8::from(elbows >= 2) * APDP_ELBOW_ELBOW);
            row_support_flags.push(flags);
            if flags != 0 {
                let row_id = u32::try_from(row_id).ok()?;
                parent_associations.extend(partials[..count].iter().map(|&p| (p, row_id)));
            }
        }

        parent_associations.sort_unstable();
        let groups = || parent_associations.chunk_by(|a, b| a.0 == b.0);
        let mut ranges = Vec::new();
        let mut parent_rows = Vec::new();
        ranges.try_reserve_exact(groups().count()).ok()?;
        parent_rows
            .try_reserve_exact(parent_associations.len())
            .ok()?;
        for group in groups() {
            let partial_cells = group[0].0;
            let parent_start = u32::try_from(parent_rows.len()).ok()?;

            let parent_count = u16::try_from(group.len()).ok()?;
            parent_rows.extend(group.iter().map(|&(_, id)| id));
            ranges.push(ParentRange {
                partial_cells,
                parent_start,
                parent_count,
            });
        }

        let mut identity_digest = mix_digest(0, u64::from(width));
        for range in &ranges {
            identity_digest = mix_partial(identity_digest, range.partial_cells);
            identity_digest = mix_digest(identity_digest, u64::from(range.parent_start));
            identity_digest = mix_digest(identity_digest, u64::from(range.parent_count));
        }
        for parent in &parent_rows {
            identity_digest = mix_digest(identity_digest, u64::from(*parent));
        }

        Some(Self {
            ranges,
            parent_rows,
            row_support_flags,
            identity_digest,
        })
    }

    pub fn parent_rows(&self, partial_cells: M) -> &[u32] {
        let Ok(index) = self
            .ranges
            .binary_search_by_key(&partial_cells, |range| range.partial_cells)
        else {
            return &[];
        };
        let range = self.ranges[index];
        let start = range.parent_start as usize;
        let end = start + range.parent_count as usize;
        &self.parent_rows[start..end]
    }

    pub fn row_supports(&self, row_id: u32, partial_cells: M) -> bool {
        self.parent_rows(partial_cells)
            .binary_search(&row_id)
            .is_ok()
    }

    pub fn row_support_flags(&self, row_id: u32) -> u8 {
        self.row_support_flags[row_id as usize]
    }

    pub const fn identity_digest(&self) -> u64 {
        self.identity_digest
    }

    pub fn retained_bytes(&self) -> usize {
        self.ranges.capacity() * core::mem::size_of::<ParentRange<M>>()
            + self.parent_rows.capacity() * core::mem::size_of::<u32>()
            + self.row_support_flags.capacity() * core::mem::size_of::<u8>()
    }
}

pub(super) fn partial_shape_kind(width: u8, mut cells: u64) -> u8 {
    if width == 0 || cells.count_ones() != 3 {
        return 0;
    }
    let mut min_x = u8::MAX;
    let mut max_x = 0;
    let mut min_y = u8::MAX;
    let mut max_y = 0;
    while cells != 0 {
        let cell = cells.trailing_zeros() as u8;
        cells &= cells - 1;
        let x = cell % width;
        let y = cell / width;
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    if (min_y == max_y && max_x - min_x == 2) || (min_x == max_x && max_y - min_y == 2) {
        APDP_ARM
    } else if max_x - min_x == 1 && max_y - min_y == 1 {
        APDP_ELBOW
    } else {
        0
    }
}
