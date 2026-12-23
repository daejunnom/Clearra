pub(super) const FAMILY_INVALID: u32 = 0;
pub(super) const FAMILY_EMPTY: u32 = 1;

const FAMILY_NODE_CHUNK_CAPACITY: usize = 4096;
const FAMILY_INTERN_MIN_CAPACITY: usize = 4096;
const FAMILY_INTERN_LOAD_NUMERATOR: u64 = 7;
const FAMILY_INTERN_LOAD_DENOMINATOR: u64 = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(super) enum FamilyNodeKind {
    Append = 1,
    Union = 2,
    Product = 3,
}

/// Expanded only when a traversal needs to inspect a node. Append has
/// one child and a row; Union and Product have two children and no row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FamilyNode {
    pub left: u32,
    pub right: u32,
    pub row_id: u32,
    pub kind: FamilyNodeKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct StoredNode {
    left: u32,
    right_or_row: u32,
    kind: FamilyNodeKind,
}

const _: () = assert!(core::mem::size_of::<StoredNode>() == 12);

/// One immutable table per family. The compact representation applies
/// only to stored counts. Ordinals and products across continuations
/// remain checked u128 even when each individual count fits in u64.
#[derive(Debug)]
pub(super) enum PathCounts {
    Compact(Vec<u64>),
    Wide(Vec<u128>),
}

impl PathCounts {
    pub(super) fn get(&self, index: usize) -> Option<u128> {
        match self {
            Self::Compact(counts) => counts.get(index).copied().map(u128::from),
            Self::Wide(counts) => counts.get(index).copied(),
        }
    }

    pub(super) fn retained_bytes(&self) -> usize {
        match self {
            Self::Compact(counts) => counts.capacity() * core::mem::size_of::<u64>(),
            Self::Wide(counts) => counts.capacity() * core::mem::size_of::<u128>(),
        }
    }
}

#[derive(Debug)]
pub(super) struct GeometrySolutionFamily {
    chunks: Vec<Vec<StoredNode>>,
    node_count: u32,
    intern_slots: Vec<u32>,
    interning_disabled: bool,
    retained_limit_bytes: Option<u128>,
    refused_retained_bytes: Option<u128>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FamilyCheckpoint {
    node_count: u32,
}

impl GeometrySolutionFamily {
    pub fn new() -> Self {
        let mut intern_slots = Vec::new();
        let interning_disabled = intern_slots
            .try_reserve_exact(FAMILY_INTERN_MIN_CAPACITY)
            .is_err();
        if !interning_disabled {
            intern_slots.resize(FAMILY_INTERN_MIN_CAPACITY, FAMILY_INVALID);
        }
        Self {
            chunks: Vec::new(),
            node_count: 0,
            intern_slots,
            interning_disabled,
            retained_limit_bytes: None,
            refused_retained_bytes: None,
        }
    }

    pub fn set_retained_limit_bytes(&mut self, retained_limit_bytes: Option<u128>) {
        self.retained_limit_bytes = retained_limit_bytes;
        self.refused_retained_bytes = None;
        if retained_limit_bytes.is_some_and(|limit| self.retained_bytes() as u128 > limit) {
            self.disable_interning();
        }
    }

    pub fn refused_retained_bytes(&self) -> Option<u128> {
        self.refused_retained_bytes
    }

    pub fn append(&mut self, row_id: u32, suffix: u32) -> Option<u32> {
        if suffix == FAMILY_INVALID {
            return Some(FAMILY_INVALID);
        }
        self.intern(StoredNode {
            left: suffix,
            right_or_row: row_id,
            kind: FamilyNodeKind::Append,
        })
    }

    pub fn union(&mut self, mut left: u32, mut right: u32) -> Option<u32> {
        if left == FAMILY_INVALID {
            return Some(right);
        }
        if right == FAMILY_INVALID || left == right {
            return Some(left);
        }
        if right < left {
            core::mem::swap(&mut left, &mut right);
        }
        self.intern(StoredNode {
            left,
            right_or_row: right,
            kind: FamilyNodeKind::Union,
        })
    }

    pub fn product(&mut self, mut left: u32, mut right: u32) -> Option<u32> {
        if left == FAMILY_INVALID || right == FAMILY_INVALID {
            return Some(FAMILY_INVALID);
        }
        if left == FAMILY_EMPTY {
            return Some(right);
        }
        if right == FAMILY_EMPTY {
            return Some(left);
        }
        if right < left {
            core::mem::swap(&mut left, &mut right);
        }
        self.intern(StoredNode {
            left,
            right_or_row: right,
            kind: FamilyNodeKind::Product,
        })
    }

    pub fn node(&self, reference: u32) -> Option<FamilyNode> {
        let node = self.stored(reference)?;
        let (right, row_id) = match node.kind {
            FamilyNodeKind::Append => (FAMILY_INVALID, node.right_or_row),
            FamilyNodeKind::Union | FamilyNodeKind::Product => (node.right_or_row, 0),
        };
        Some(FamilyNode {
            left: node.left,
            right,
            row_id,
            kind: node.kind,
        })
    }

    fn stored(&self, reference: u32) -> Option<StoredNode> {
        let index = reference.checked_sub(2)? as usize;
        if index >= self.node_count as usize {
            return None;
        }
        let chunk = index / FAMILY_NODE_CHUNK_CAPACITY;
        let offset = index % FAMILY_NODE_CHUNK_CAPACITY;
        self.chunks
            .get(chunk)
            .and_then(|nodes| nodes.get(offset))
            .copied()
    }

    pub fn retained_bytes(&self) -> usize {
        self.chunks.capacity() * core::mem::size_of::<Vec<StoredNode>>()
            + self
                .chunks
                .iter()
                .map(|chunk| chunk.capacity() * core::mem::size_of::<StoredNode>())
                .sum::<usize>()
            + self.intern_slots.capacity() * core::mem::size_of::<u32>()
    }

    pub const fn node_count(&self) -> u32 {
        self.node_count
    }

    pub fn path_count(&self, root: u32) -> Option<u128> {
        self.compact_path_counts()?.get(root as usize)
    }

    pub(super) fn compact_path_counts(&self) -> Option<PathCounts> {
        let value_count = (self.node_count as usize).checked_add(2)?;
        let mut counts = Vec::new();
        counts.try_reserve_exact(value_count).ok()?;
        counts.extend([0_u64, 1]);
        for index in 2..value_count {
            let Some(count) =
                self.checked_count(index as u32, &counts, u64::checked_add, u64::checked_mul)
            else {
                // A single overflowing sum or product requires the wider
                // recurrence. Never hold both allocations at the same time.
                drop(counts);
                return self.path_count_table().map(PathCounts::Wide);
            };
            counts.push(count);
        }
        Some(PathCounts::Compact(counts))
    }

    pub fn path_count_table(&self) -> Option<Vec<u128>> {
        let value_count = (self.node_count as usize).checked_add(2)?;
        let mut counts = Vec::new();
        counts.try_reserve_exact(value_count).ok()?;
        counts.extend([0_u128, 1]);
        for index in 2..value_count {
            let count = self.path_count_for_reference(index as u32, &counts)?;
            counts.push(count);
        }
        Some(counts)
    }

    /// Direct and resumable owners use the same checked DAG recurrence.
    /// A resumable owner supplies only the already counted prefix.
    pub(super) fn path_count_for_reference(&self, reference: u32, counts: &[u128]) -> Option<u128> {
        self.checked_count(reference, counts, u128::checked_add, u128::checked_mul)
    }

    fn checked_count<T: Copy>(
        &self,
        reference: u32,
        counts: &[T],
        add: impl FnOnce(T, T) -> Option<T>,
        multiply: impl FnOnce(T, T) -> Option<T>,
    ) -> Option<T> {
        let node = self.stored(reference)?;
        let left = *counts.get(node.left as usize)?;
        match node.kind {
            FamilyNodeKind::Append => Some(left),
            FamilyNodeKind::Union => add(left, *counts.get(node.right_or_row as usize)?),
            FamilyNodeKind::Product => multiply(left, *counts.get(node.right_or_row as usize)?),
        }
    }

    /// Publish immutable nodes only. The compiler keeps the interning index,
    /// residual memo and all mutable capacity private.
    #[cfg(feature = "parallel")]
    pub fn traversal_snapshot(&self) -> Option<Self> {
        let mut chunks = Vec::new();
        chunks.try_reserve_exact(self.chunks.len()).ok()?;
        for source in &self.chunks {
            let mut chunk = Vec::new();
            chunk.try_reserve_exact(source.len()).ok()?;
            chunk.extend_from_slice(source);
            chunks.push(chunk);
        }
        Some(Self {
            chunks,
            node_count: self.node_count,
            intern_slots: Vec::new(),
            interning_disabled: true,
            retained_limit_bytes: None,
            refused_retained_bytes: None,
        })
    }

    pub fn checkpoint(&self) -> FamilyCheckpoint {
        FamilyCheckpoint {
            node_count: self.node_count,
        }
    }

    pub fn rewind(&mut self, checkpoint: FamilyCheckpoint) {
        if checkpoint.node_count >= self.node_count {
            return;
        }
        self.node_count = checkpoint.node_count;
        let retained_chunks = (self.node_count as usize).div_ceil(FAMILY_NODE_CHUNK_CAPACITY);
        self.chunks.truncate(retained_chunks);
        if let Some(last) = self.chunks.last_mut() {
            let retained_in_last =
                self.node_count as usize - (retained_chunks - 1) * FAMILY_NODE_CHUNK_CAPACITY;
            last.truncate(retained_in_last);
        }
        if self.interning_disabled {
            return;
        }
        self.intern_slots.fill(FAMILY_INVALID);
        self.index_nodes();
    }

    fn intern(&mut self, node: StoredNode) -> Option<u32> {
        if self.interning_disabled {
            return self.push_node(node);
        }
        let hash = node_hash(node);
        let mask = self.intern_slots.len() - 1;
        let tag = intern_tag(hash, mask);
        let mut slot = hash as usize & mask;
        loop {
            let entry = self.intern_slots[slot];
            if entry == FAMILY_INVALID {
                break;
            }
            // Only a matching tag warrants loading a distant DAG chunk.
            // Interning always requires equality of both operands and kind.
            let reference = entry & mask as u32;
            if entry & !(mask as u32) == tag && self.stored(reference) == Some(node) {
                return Some(reference);
            }
            slot = (slot + 1) & mask;
        }

        let reference = self.push_node(node)?;
        if u64::from(self.node_count) * FAMILY_INTERN_LOAD_DENOMINATOR
            >= self.intern_slots.len() as u64 * FAMILY_INTERN_LOAD_NUMERATOR
        {
            // The new node is already in the arena. Growth indexes it too.
            self.grow_index();
        } else {
            debug_assert_eq!(reference & !(mask as u32), 0);
            self.intern_slots[slot] = reference | tag;
        }
        Some(reference)
    }

    fn push_node(&mut self, node: StoredNode) -> Option<u32> {
        if self.node_count > u32::MAX - 2 {
            return None;
        }
        let needs_chunk = self
            .chunks
            .last()
            .is_none_or(|chunk| chunk.len() == FAMILY_NODE_CHUNK_CAPACITY);
        if needs_chunk && self.retained_limit_bytes.is_none() {
            // The unrestricted compiler can grow its chunk directory
            // geometrically. Recounting and moving all chunks for each
            // new chunk would give quadratic bookkeeping.
            if self.chunks.is_empty() {
                self.chunks.try_reserve_exact(1).ok()?;
            } else {
                self.chunks.try_reserve(1).ok()?;
            }
            let mut chunk = Vec::new();
            chunk.try_reserve_exact(FAMILY_NODE_CHUNK_CAPACITY).ok()?;
            self.chunks.push(chunk);
        } else if needs_chunk {
            if self.chunks.len() == self.chunks.capacity() {
                let requested = self.chunks.len().checked_add(1)?;
                let replacement_peak = (requested as u128)
                    .checked_mul(core::mem::size_of::<Vec<StoredNode>>() as u128)?
                    .checked_add(self.retained_bytes() as u128)?;
                if self
                    .retained_limit_bytes
                    .is_some_and(|limit| replacement_peak > limit)
                {
                    self.refused_retained_bytes = Some(replacement_peak);
                    return None;
                }
                let mut replacement = Vec::new();
                replacement.try_reserve_exact(requested).ok()?;
                let replacement_bytes = (replacement.capacity() as u128)
                    .checked_mul(core::mem::size_of::<Vec<StoredNode>>() as u128)?;
                let replacement_peak =
                    (self.retained_bytes() as u128).checked_add(replacement_bytes)?;
                if self
                    .retained_limit_bytes
                    .is_some_and(|limit| replacement_peak > limit)
                {
                    self.refused_retained_bytes = Some(replacement_peak);
                    return None;
                }
                let old = core::mem::replace(&mut self.chunks, replacement);
                self.chunks.extend(old);
            }
            let projected = (FAMILY_NODE_CHUNK_CAPACITY as u128)
                .checked_mul(core::mem::size_of::<StoredNode>() as u128)?
                .checked_add(self.retained_bytes() as u128)?;
            if self
                .retained_limit_bytes
                .is_some_and(|limit| projected > limit)
            {
                self.refused_retained_bytes = Some(projected);
                return None;
            }
            let mut chunk = Vec::new();
            chunk.try_reserve_exact(FAMILY_NODE_CHUNK_CAPACITY).ok()?;
            let chunk_bytes = (chunk.capacity() as u128)
                .checked_mul(core::mem::size_of::<StoredNode>() as u128)?;
            let projected = (self.retained_bytes() as u128).checked_add(chunk_bytes)?;
            if self
                .retained_limit_bytes
                .is_some_and(|limit| projected > limit)
            {
                self.refused_retained_bytes = Some(projected);
                return None;
            }
            self.chunks.push(chunk);
        }
        let reference = self.node_count + 2;
        self.chunks.last_mut()?.push(node);
        self.node_count += 1;
        Some(reference)
    }

    fn grow_index(&mut self) {
        let Some(next_capacity) = self.intern_slots.len().checked_mul(2) else {
            self.disable_interning();
            return;
        };
        let replacement_bytes =
            (next_capacity as u128).checked_mul(core::mem::size_of::<u32>() as u128);
        let peak = replacement_bytes
            .and_then(|replacement| (self.retained_bytes() as u128).checked_add(replacement));
        if peak.is_none()
            || self
                .retained_limit_bytes
                .zip(peak)
                .is_some_and(|(limit, peak)| peak > limit)
        {
            self.disable_interning();
            return;
        }
        let mut replacement = Vec::new();
        if replacement.try_reserve_exact(next_capacity).is_err() {
            self.disable_interning();
            return;
        }
        let actual_peak = (replacement.capacity() as u128)
            .checked_mul(core::mem::size_of::<u32>() as u128)
            .and_then(|replacement| (self.retained_bytes() as u128).checked_add(replacement));
        if actual_peak.is_none()
            || self
                .retained_limit_bytes
                .zip(actual_peak)
                .is_some_and(|(limit, peak)| peak > limit)
        {
            self.disable_interning();
            return;
        }
        replacement.resize(next_capacity, FAMILY_INVALID);
        self.intern_slots = replacement;
        self.index_nodes();
    }

    // Every node is indexed exactly once while interning remains enabled.
    // Scan the contiguous arena in reference order on growth or rewind.
    fn index_nodes(&mut self) {
        let mask = self.intern_slots.len() - 1;
        for (index, &node) in self.chunks.iter().flatten().enumerate() {
            let hash = node_hash(node);
            let mut slot = hash as usize & mask;
            while self.intern_slots[slot] != FAMILY_INVALID {
                slot = (slot + 1) & mask;
            }
            let reference = index as u32 + 2;
            debug_assert_eq!(reference & !(mask as u32), 0);
            self.intern_slots[slot] = reference | intern_tag(hash, mask);
        }
    }

    pub(super) fn disable_interning(&mut self) {
        self.intern_slots = Vec::new();
        self.interning_disabled = true;
    }
}

// The index grows at 70% occupancy and starts with 4096 slots. Even with
// both reserved IDs the largest reference fits below the power-of-two
// capacity. Larger tables naturally use fewer tag bits, down to zero.
fn intern_tag(hash: u64, mask: usize) -> u32 {
    (hash >> 32) as u32 & !(mask as u32)
}

fn node_hash(node: StoredNode) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for value in [
        node.kind as u64,
        u64::from(node.left),
        u64::from(node.right_or_row),
    ] {
        hash ^= value.wrapping_add(0x9e37_79b9_7f4a_7c15);
        hash = hash.rotate_left(17).wrapping_mul(0x94d0_49bb_1331_11eb);
    }
    hash ^ (hash >> 31)
}

#[cfg(test)]
mod tests {
    use super::{GeometrySolutionFamily, FAMILY_EMPTY, FAMILY_INVALID};

    #[test]
    fn intern_growth_and_rewind_preserve_references_across_chunk_boundaries() {
        let mut family = GeometrySolutionFamily::new();
        let first_slots = family.intern_slots.len();
        let end = super::FAMILY_NODE_CHUNK_CAPACITY as u32 + 3;
        for row in 0..end {
            assert_eq!(family.append(row, FAMILY_EMPTY), Some(row + 2));
        }
        let checkpoint = family.checkpoint();
        for row in end..2 * end {
            assert_eq!(family.append(row, FAMILY_EMPTY), Some(row + 2));
        }
        assert!(family.intern_slots.len() > first_slots);
        for row in (0..2 * end).rev() {
            assert_eq!(family.append(row, FAMILY_EMPTY), Some(row + 2));
        }
        family.rewind(checkpoint);
        for row in 0..end {
            assert_eq!(family.append(row, FAMILY_EMPTY), Some(row + 2));
        }
        // Reuse the first discarded ID for a different node.
        assert_eq!(family.append(u32::MAX, FAMILY_EMPTY), Some(end + 2));
        assert_eq!(family.append(end, FAMILY_EMPTY), Some(end + 3));
    }

    #[test]
    fn family_root_count_preserves_append_union_and_product_multiplicity() {
        let mut family = GeometrySolutionFamily::new();
        let a = family.append(4, FAMILY_EMPTY).unwrap();
        let b = family.append(5, FAMILY_EMPTY).unwrap();
        let c = family.append(6, FAMILY_EMPTY).unwrap();
        let two = family.union(a, b).unwrap();
        let three = family.union(two, c).unwrap();
        let six = family.product(two, three).unwrap();
        let root = family.append(7, six).unwrap();

        assert_eq!(family.path_count(FAMILY_INVALID), Some(0));
        assert_eq!(family.path_count(FAMILY_EMPTY), Some(1));
        assert_eq!(family.path_count(two), Some(2));
        assert_eq!(family.path_count(three), Some(3));
        assert_eq!(family.path_count(root), Some(6));
        let large = family.append(u32::MAX, root).unwrap();
        assert_eq!(family.append(u32::MAX, root), Some(large));
        let before = family.retained_bytes();
        family.disable_interning();
        assert!(family.retained_bytes() < before);
        assert_eq!(family.node(large).unwrap().row_id, u32::MAX);
        assert_eq!(family.path_count(large), Some(6));
    }

    #[test]
    fn path_counts_widen_at_u64_and_refuse_u128_overflow() {
        let mut family = GeometrySolutionFamily::new();
        let a = family.append(1, FAMILY_EMPTY).unwrap();
        let b = family.append(2, FAMILY_EMPTY).unwrap();
        let mut root = family.union(a, b).unwrap();
        for _ in 0..5 {
            root = family.product(root, root).unwrap();
        }
        let small = family.compact_path_counts().unwrap();
        assert!(matches!(small, super::PathCounts::Compact(_)));
        assert_eq!(small.get(root as usize), Some(1_u128 << 32));
        let wide = family.product(root, root).unwrap();
        let large = family.compact_path_counts().unwrap();
        assert!(matches!(large, super::PathCounts::Wide(_)));
        assert_eq!(large.get(wide as usize), Some(1_u128 << 64));
        let overflow = family.product(wide, wide).unwrap();
        assert_eq!(family.path_count(overflow), None);
    }

    #[test]
    fn capped_family_refuses_outer_chunk_backing_before_allocation() {
        let mut family = GeometrySolutionFamily::new();
        let before = family.retained_bytes() as u128;
        family.set_retained_limit_bytes(Some(before));
        assert!(family.append(7, FAMILY_EMPTY).is_none());
        assert_eq!(family.node_count(), 0);
        assert_eq!(family.chunks.capacity(), 0);
        assert_eq!(family.retained_bytes() as u128, before);
        assert!(family.refused_retained_bytes().unwrap() > before);
    }

    #[test]
    fn family_chunk_growth_accepts_exact_retained_cap_and_rejects_one_under() {
        let mut measured = GeometrySolutionFamily::new();
        measured
            .append(7, FAMILY_EMPTY)
            .expect("one family node is materialized");
        let exact_cap = measured.retained_bytes() as u128;

        let mut exact = GeometrySolutionFamily::new();
        exact.set_retained_limit_bytes(Some(exact_cap));
        assert!(exact.append(7, FAMILY_EMPTY).is_some());
        assert!(exact.retained_bytes() as u128 <= exact_cap);

        let mut one_under = GeometrySolutionFamily::new();
        one_under.set_retained_limit_bytes(Some(exact_cap - 1));
        assert!(one_under.append(7, FAMILY_EMPTY).is_none());
        assert!((one_under.retained_bytes() as u128) < exact_cap);
    }
}
