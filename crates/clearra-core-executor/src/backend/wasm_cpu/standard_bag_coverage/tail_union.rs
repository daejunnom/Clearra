//! A complete final bag gives every earlier draw prefix exactly 7! ranks.
//! Preserve the original ordinals, including non-word-aligned group starts.
//! The memo belongs to one decision arena. A collision costs a decode only.
use super::*;

#[cfg(all(feature = "parallel", feature = "placement-dependency-pc"))]
use super::super::parallel_coverage::TailPublication;

const RANKS: usize = 5040;
const WORDS: usize = RANKS.div_ceil(64);
const SLOTS: usize = 512;

struct Tail {
    root: u32,
    words: [u64; WORDS],
}

#[derive(Default)]
pub(super) struct TailUnion {
    pub(super) slots: usize,
    cache: Vec<Tail>,
}

impl TailUnion {
    pub(super) fn new(tables: &StandardBagRequestTables, count: usize) -> Self {
        let ends = tables.cursor_transitions.permutation_ends;
        let depth = tables.sequence_len;
        // A standard repeating bag may be longer than the boundary
        // bitmap. Only finite products encode explicit permutation ends.
        let enabled = (8..=64).contains(&depth)
            && ends >> (depth - 8) == 0x81
            && tables.suffix_counts[usize::from(FULL_STANDARD_BAG)] == count as u128;
        #[cfg(feature = "local-search-ab")]
        let enabled = enabled && std::env::var_os("CLEARRA_AB_NO_TAIL_UNION").is_none();
        Self {
            slots: if enabled { SLOTS.min(count / RANKS) } else { 0 },
            ..Self::default()
        }
    }

    pub(super) fn retained_bytes(&self) -> usize {
        self.cache.capacity() * core::mem::size_of::<Tail>()
    }

    pub(super) fn reset(&mut self) {
        // Keep the buffers, invalidate the arena-local IDs. Decoding a
        // cache miss replaces every word including the trailing padding.
        for entry in &mut self.cache {
            entry.root = REJECT;
        }
    }
}

// Each emitted block is indexed by original ordinal. The local and shared
// consumers use the same decoding and handling of unaligned block boundaries.
trait Output {
    fn full(&self, _base: usize) -> bool {
        false
    }
    fn block(&mut self, base: usize, block: &[u64; WORDS]) -> usize;
    fn range(&mut self, base: usize, len: usize) -> usize;
}

impl Output for Vec<u64> {
    fn block(&mut self, base: usize, block: &[u64; WORDS]) -> usize {
        merge_block(self, base, block)
    }
    fn range(&mut self, base: usize, len: usize) -> usize {
        set_range_count_new(self, base, base + len)
    }
}

#[cfg(all(feature = "parallel", feature = "placement-dependency-pc"))]
impl Output for TailPublication<'_> {
    fn full(&self, base: usize) -> bool {
        self.full(base)
    }
    fn block(&mut self, base: usize, block: &[u64; WORDS]) -> usize {
        let n = emit_block(base, block, |i, mask| self.add(i, mask));
        self.record(base, n);
        n
    }
    fn range(&mut self, base: usize, len: usize) -> usize {
        const ALL: [u64; WORDS] = {
            let mut words = [u64::MAX; WORDS];
            words[WORDS - 1] = u64::MAX >> (WORDS * 64 - RANKS);
            words
        };
        debug_assert!(len.is_multiple_of(RANKS));
        let mut total = 0;
        for start in (base..base + len).step_by(RANKS) {
            if !self.full(start) {
                total += self.block(start, &ALL);
            }
        }
        total
    }
}

impl StandardBagCoverage {
    fn prepare_tail_cache(&mut self) -> bool {
        if !self.tail.cache.is_empty() {
            return true;
        }
        if self.tail.cache.try_reserve_exact(self.tail.slots).is_err() {
            return false;
        }
        self.tail.cache.resize_with(self.tail.slots, || Tail {
            root: REJECT,
            words: [0; WORDS],
        });
        true
    }

    #[cfg(all(feature = "parallel", feature = "placement-dependency-pc"))]
    pub(in super::super) fn publish_tail(
        &mut self,
        root: u32,
        request: &Arc<SharedStandardBagRequest>,
        destination: &super::super::parallel_coverage::SharedCoverage,
    ) -> Result<bool, WasmExactSearchError> {
        if !self.use_tail_blocks() || root == ACCEPT || root == REJECT || self.global_is_complete()
        {
            return Ok(false);
        }
        #[cfg(feature = "local-search-ab")]
        {
            static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *DISABLED.get_or_init(|| std::env::var_os("CLEARRA_AB_NO_SHARED_TAIL").is_some()) {
                return Ok(false);
            }
        }
        self.require_coverage_root_mode()?;
        if !request
            .snapshot
            .get()
            .and_then(|s| s.tables.as_ref().ok()?.as_ref())
            .is_some_and(|tables| Arc::ptr_eq(tables, &self.tables))
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_standard_bag_shared_saturation_request_mismatch",
            ));
        }
        if !self.prepare_tail_cache() {
            return Ok(false);
        }
        let limit = self.materialized_pattern_count;
        let Some(mut sink) = destination.tail_publication(request, limit)? else {
            return Ok(false);
        };
        let span = crate::performance::SearchStageSpan::begin(
            crate::performance::ExecutorSearchStage::WasmCandidateSymbolicMerge,
        );
        self.accumulate_blocks(
            root,
            SourceState {
                depth: 0,
                bag_remainder: FULL_STANDARD_BAG,
            },
            0,
            limit,
            &mut sink,
        )?;
        self.global_merge_calls = self.global_merge_calls.saturating_add(1);
        span.finish(1);
        Ok(true)
    }

    fn use_tail_blocks(&self) -> bool {
        self.tail.slots != 0 && self.resource_boundary.is_none() && self.resource_owner.is_none()
    }

    pub(super) fn merge_tail(&mut self, root: u32) -> Result<(), WasmExactSearchError> {
        // Keep small unions symbolic. Once recycling has allocated exact
        // output words, or the decision arena already costs as much as those
        // words, stop building an extra DAG for the running union.
        if self.use_tail_blocks()
            && root != REJECT
            && root != ACCEPT
            && (!self.global_words.is_empty()
                || self.local_live_bytes()
                    >= self.materialized_pattern_count.div_ceil(64) * core::mem::size_of::<u64>())
        {
            if self.epoch_global_root != REJECT {
                self.flush_epoch_global()?;
                if self.global_is_complete() {
                    return Ok(());
                }
            }
            self.epoch_global_root = root;
            return self.flush_epoch_global();
        }
        self.epoch_global_root = self.union(self.epoch_global_root, root)?;
        Ok(())
    }

    pub(super) fn accumulate_epoch(&mut self, root: u32) -> Result<usize, WasmExactSearchError> {
        let source = SourceState {
            depth: 0,
            bag_remainder: FULL_STANDARD_BAG,
        };
        let limit = self.materialized_pattern_count;
        if self.use_tail_blocks() && self.prepare_tail_cache() {
            let mut words = core::mem::take(&mut self.global_words);
            let added = self.accumulate_blocks(root, source, 0, limit, &mut words);
            self.global_words = words;
            return added;
        }
        self.accumulate_global(root, source, 0, limit as u128)
    }

    fn accumulate_blocks(
        &mut self,
        root: u32,
        source: SourceState,
        base: usize,
        len: usize,
        output: &mut impl Output,
    ) -> Result<usize, WasmExactSearchError> {
        if root == REJECT {
            return Ok(0);
        }
        if root == ACCEPT {
            return Ok(output.range(base, len));
        }
        let index = reference_index(root);
        if self.node_levels.get(index).copied() != Some(source.depth) {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_standard_bag_decision_level_mismatch",
            ));
        }
        if self.sequence_len - source.depth == 7 {
            debug_assert_eq!(source.bag_remainder, FULL_STANDARD_BAG);
            debug_assert_eq!(len, RANKS);
            if output.full(base) {
                return Ok(0);
            }
            let slot = index % self.tail.slots;
            if self.tail.cache[slot].root != root {
                let mut words = [0; WORDS];
                self.accumulate_into(root, source, 0, RANKS as u128, &mut words)?;
                self.tail.cache[slot] = Tail { root, words };
            }
            return Ok(output.block(base, &self.tail.cache[slot].words));
        }
        let children = self.nodes[index].children;
        let mut valid = source.bag_remainder;
        let span = len / valid.count_ones() as usize;
        let mut start = base;
        let mut added = 0;
        while valid != 0 {
            let piece = valid.trailing_zeros() as usize;
            valid &= valid - 1;
            let child = children[piece];
            if child != REJECT {
                let next = self.advance_source(source, piece)?;
                added += self.accumulate_blocks(child, next, start, span, output)?;
            }
            start += span;
        }
        Ok(added)
    }
}

fn merge_block(words: &mut [u64], start: usize, block: &[u64; WORDS]) -> usize {
    emit_block(start, block, |i, mask| set_word_mask(&mut words[i], mask))
}

fn emit_block(
    start: usize,
    block: &[u64; WORDS],
    mut set: impl FnMut(usize, u64) -> usize,
) -> usize {
    let offset = start % 64;
    let first = start / 64;
    if offset == 0 {
        return block
            .iter()
            .enumerate()
            .map(|(i, &b)| set(first + i, b))
            .sum();
    }
    let mut carry = 0;
    let mut count = 0;
    for (i, &word) in block.iter().enumerate() {
        count += set(first + i, (word << offset) | carry);
        carry = word >> (64 - offset);
    }
    if carry != 0 {
        count += set(first + WORDS, carry);
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_block_unions_preserve_neighbors_and_new_bit_counts() {
        let mut dest = vec![0; (RANKS * 7).div_ceil(64)];
        let mut expected = dest.clone();
        for group in [4, 1, 6, 3, 0, 2, 5, 1, 0] {
            let mut block = [0; WORDS];
            let mut count = 0;
            for bit in [
                0,
                1,
                15,
                16,
                31,
                32,
                47,
                48,
                63,
                64,
                65,
                2037,
                RANKS - 2,
                RANKS - 1,
            ] {
                block[bit / 64] |= 1 << (bit % 64);
                let global = group * RANKS + bit;
                let mask = 1 << (global % 64);
                count += usize::from(expected[global / 64] & mask == 0);
                expected[global / 64] |= mask;
            }
            assert_eq!(merge_block(&mut dest, group * RANKS, &block), count);
            assert_eq!(dest, expected);
        }
    }
}
