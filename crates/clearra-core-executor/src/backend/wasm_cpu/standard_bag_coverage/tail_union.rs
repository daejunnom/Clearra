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
        // A repeating source has implicit resets at multiples of seven.
        // A finite product instead encodes explicit permutation ends.
        let enabled = (8..=64).contains(&depth)
            && (ends >> (depth - 8) == 0x81 || (ends == 0 && depth.is_multiple_of(7)))
            && tables.suffix_counts[usize::from(tables.cursor_transitions.root.bag_remainder)]
                == count as u128;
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
        let n = emit_open_block(
            base,
            block,
            |g| self.open_words(g),
            |i, mask| self.add(i, mask),
        );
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
            self.tables.cursor_transitions.root,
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
        let source = self.tables.cursor_transitions.root;
        let limit = self.materialized_pattern_count;
        if self.use_tail_blocks() && self.prepare_tail_cache() {
            let mut words = core::mem::take(&mut self.global_words);
            let added = self.accumulate_blocks(root, source, 0, limit, &mut words);
            self.global_words = words;
            return added;
        }
        self.accumulate_global(root, source, 0, limit as u128)
    }

    // A complete last bag has no more resets. At r remaining draws,
    // each available letter owns exactly (r-1)! adjacent ranks, in
    // ascending bit order. Rejected children still consume their
    // interval. The request cursor and suffix counts are constant here.
    fn decode_tail(
        &self,
        root: u32,
        remaining: u8,
        mut base: usize,
        words: &mut [u64; WORDS],
    ) -> Result<(), WasmExactSearchError> {
        let index = reference_index(root);
        let len = remaining.count_ones() as usize;
        if len == 0 || self.node_levels.get(index).copied() != Some(self.sequence_len - len as u8) {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_standard_bag_decision_level_mismatch",
            ));
        }
        let span = [1, 1, 2, 6, 24, 120, 720][len - 1];
        let children = &self.nodes[index].children;
        let mut choices = remaining;
        while choices != 0 {
            let piece = choices.trailing_zeros() as usize;
            choices &= choices - 1;
            match children[piece] {
                REJECT => (),
                ACCEPT => {
                    set_range_count_new(words, base, base + span);
                }
                child => self.decode_tail(child, remaining ^ (1 << piece), base, words)?,
            }
            base += span;
        }
        Ok(())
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
                self.decode_tail(root, FULL_STANDARD_BAG, 0, &mut words)?;
                #[cfg(debug_assertions)]
                {
                    let mut expected = [0; WORDS];
                    self.accumulate_into(root, source, 0, RANKS as u128, &mut expected)?;
                    debug_assert_eq!(words, expected);
                }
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

// Destination word i receives exactly the high bits of the previous
// source word and the low bits of the current one. Compute both directly:
// a skipped saturated word cannot discard a carry into its neighbour.
#[cfg(all(feature = "parallel", feature = "placement-dependency-pc"))]
#[inline]
fn emit_open_block(
    start: usize,
    block: &[u64; WORDS],
    open: impl Fn(usize) -> u64,
    mut set: impl FnMut(usize, u64) -> usize,
) -> usize {
    let offset = start % 64;
    let first = start / 64;
    let last = (start + RANKS - 1) / 64;
    let mut count = 0;
    for group in first / 64..=last / 64 {
        let mut active = open(group);
        if group == first / 64 {
            active &= u64::MAX << (first % 64);
        }
        if group == last / 64 {
            active &= u64::MAX >> (63 - last % 64);
        }
        while active != 0 {
            let i = group * 64 + active.trailing_zeros() as usize;
            active &= active - 1;
            let k = i - first;
            let low = if k < WORDS { block[k] << offset } else { 0 };
            let high = if offset != 0 && k != 0 {
                block[k - 1] >> (64 - offset)
            } else {
                0
            };
            count += set(i, low | high);
        }
    }
    count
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

    #[cfg(all(feature = "parallel", feature = "placement-dependency-pc"))]
    #[test]
    fn shared_saturation_preserves_partial_neighbors_and_carry_bits() {
        use super::super::super::parallel_coverage::SharedCoverage;

        let count = 7 * RANKS;
        let request = Arc::new(SharedStandardBagRequest::default());
        let shared = SharedCoverage::for_standard_bag_request(count, Arc::clone(&request));
        let mut sink = shared.tail_publication(&request, count).unwrap().unwrap();
        let mut expected = vec![0; count.div_ceil(64)];
        for pass in 0..2 {
            for group in [4, 1, 6, 3, 0, 2, 5] {
                let base = group * RANKS;
                let mut block = [u64::MAX; WORDS];
                block[WORDS - 1] >>= WORDS * 64 - RANKS;
                if pass == 0 {
                    // The missing bit is supplied by a carry when the
                    // block starts at 16, 32 or 48 bits past a word.
                    block[24] ^= 1 << 63;
                    block[0] ^= 1;
                    block[WORDS - 1] ^= 1 << 47;
                }
                let added = merge_block(&mut expected, base, &block);
                assert_eq!(sink.block(base, &block), added);
                assert_eq!(sink.block(base, &block), 0);
                assert_eq!(sink.full(base), pass == 1);
                let actual = shared.to_bitset().unwrap();
                for (i, &word) in expected.iter().enumerate() {
                    assert_eq!(actual.word_at(i), word);
                    assert_eq!(
                        sink.open_words(i / 64) & (1 << (i % 64)) == 0,
                        word == u64::MAX
                    );
                }
            }
        }
    }

    #[test]
    fn final_bag_factorial_intervals_match_the_request_cursor_for_every_rank() {
        // Construct a predicate directly in lexicographic rank order.
        // The first and last intervals collapse to terminals. Alternating
        // bits in other intervals force the decoder down to individual draws.
        fn build(c: &mut StandardBagCoverage, source: SourceState, rank: &mut usize) -> u32 {
            if source.depth == c.sequence_len {
                let r = *rank;
                *rank += 1;
                return if r < 720 || (r < 4320 && (r ^ (r >> 4)) & 1 != 0) {
                    ACCEPT
                } else {
                    REJECT
                };
            }
            let mut children = [REJECT; 7];
            for (i, child) in children.iter_mut().enumerate() {
                if source.bag_remainder & (1 << i) != 0 {
                    let next = c.advance_source(source, i).unwrap();
                    *child = build(c, next, rank);
                }
            }
            c.intern_node(source.depth, source.bag_remainder, children)
                .unwrap()
        }
        let mut c = super::super::supply_automaton_tests::coverage_for_len(14, true);
        let source = SourceState {
            depth: 7,
            bag_remainder: FULL_STANDARD_BAG,
        };
        let mut rank = 0;
        let root = build(&mut c, source, &mut rank);
        assert_eq!(rank, 5040);
        let mut literal = [0u64; WORDS];
        let mut actual = [0u64; WORDS];
        c.accumulate_into(root, source, 0, rank as u128, &mut literal)
            .unwrap();
        c.decode_tail(root, FULL_STANDARD_BAG, 0, &mut actual)
            .unwrap();
        assert_eq!(actual, literal);
    }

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
