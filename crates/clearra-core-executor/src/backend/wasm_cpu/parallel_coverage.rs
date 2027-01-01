use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(feature = "placement-dependency-pc")]
use std::sync::Arc;
use std::sync::OnceLock;

use clearra_coverage::pattern::pattern_bitset::PatternBitSet;

#[cfg(feature = "placement-dependency-pc")]
use super::standard_bag_coverage::SharedStandardBagRequest;
use super::WasmExactSearchError;

#[cfg(feature = "placement-dependency-pc")]
mod tail_publication;
#[cfg(feature = "placement-dependency-pc")]
pub(super) use tail_publication::TailPublication;

pub(super) struct SharedCoverage {
    #[cfg(feature = "placement-dependency-pc")]
    tails: OnceLock<tail_publication::TailProgress>,
    pattern_count: usize,
    words: OnceLock<Box<[AtomicU64]>>,
    complete: AtomicBool,
    #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
    memory_probe: Option<std::sync::Arc<super::parallel_memory_peak::MemoryProbe>>,
    #[cfg(feature = "placement-dependency-pc")]
    standard_bag_request: Option<Arc<SharedStandardBagRequest>>,
}

/// The exact, monotonically published bitmap owner is the only constructor.
/// Borrowing the proof allocates nothing and does not increment an Arc.
#[cfg(feature = "placement-dependency-pc")]
pub(super) struct SharedStandardBagCoverageComplete<'a> {
    request: &'a Arc<SharedStandardBagRequest>,
    pattern_count: usize,
}

#[cfg(feature = "placement-dependency-pc")]
impl SharedStandardBagCoverageComplete<'_> {
    pub fn request(&self) -> &Arc<SharedStandardBagRequest> {
        self.request
    }

    pub const fn pattern_count(&self) -> usize {
        self.pattern_count
    }
}

impl SharedCoverage {
    pub fn new(pattern_count: usize) -> Self {
        Self {
            pattern_count,
            #[cfg(feature = "placement-dependency-pc")]
            tails: OnceLock::new(),
            words: OnceLock::new(),
            complete: AtomicBool::new(pattern_count == 0),
            #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
            memory_probe: super::parallel_memory_peak::current(),
            #[cfg(feature = "placement-dependency-pc")]
            standard_bag_request: None,
        }
    }

    #[cfg(feature = "placement-dependency-pc")]
    pub(super) fn for_standard_bag_request(
        pattern_count: usize,
        request: Arc<SharedStandardBagRequest>,
    ) -> Self {
        let mut coverage = Self::new(pattern_count);
        // Bind before any publication. An already full unbound bitmap cannot
        // be attached to another request and turned into a retirement proof.
        coverage.standard_bag_request = Some(request);
        coverage
    }

    #[cfg(feature = "placement-dependency-pc")]
    pub(super) fn standard_bag_complete_proof(
        &self,
    ) -> Option<SharedStandardBagCoverageComplete<'_>> {
        let request = self.standard_bag_request.as_ref()?;
        (self.pattern_count != 0 && self.complete.load(Ordering::Acquire)).then_some(
            SharedStandardBagCoverageComplete {
                request,
                pattern_count: self.pattern_count,
            },
        )
    }

    #[cfg(feature = "placement-dependency-pc")]
    fn validate_request(
        &self,
        request: Option<&Arc<SharedStandardBagRequest>>,
    ) -> Result<(), WasmExactSearchError> {
        if let Some(bound) = &self.standard_bag_request {
            if !request.is_some_and(|request| Arc::ptr_eq(bound, request)) {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_parallel_coverage_request_mismatch",
                ));
            }
        }
        Ok(())
    }

    #[cfg(feature = "placement-dependency-pc")]
    pub(super) fn union_for_request(
        &self,
        request: Option<&Arc<SharedStandardBagRequest>>,
        coverage: &PatternBitSet,
    ) -> Result<(), WasmExactSearchError> {
        self.validate_request(request)?;
        self.union_checked(coverage)
    }

    #[cfg(any(test, not(feature = "placement-dependency-pc")))]
    pub fn union(&self, coverage: &PatternBitSet) -> Result<(), WasmExactSearchError> {
        #[cfg(feature = "placement-dependency-pc")]
        self.validate_request(None)?;
        self.union_checked(coverage)
    }

    fn union_checked(&self, coverage: &PatternBitSet) -> Result<(), WasmExactSearchError> {
        if coverage.pattern_count() != self.pattern_count {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_coverage_universe_mismatch",
            ));
        }
        // Validate the request and universe before taking the absorbing-set
        // shortcut. Calling words() even once pins a dense cache to a row.
        if self.complete.load(Ordering::Acquire) || coverage.is_empty() {
            return Ok(());
        }
        if let Some(range) = coverage.stored_interval() {
            if range == (0..self.pattern_count) {
                self.complete.store(true, Ordering::Release);
                return Ok(());
            }
            let words = self.word_storage();
            let tail = words.len() - 1;
            let end = range.end.div_ceil(64).min(tail);
            for (index, word) in words[..end].iter().enumerate().skip(range.start / 64) {
                Self::merge_word(word, coverage.word_at(index));
            }
            self.finish_publication(&words[tail], coverage.word_at(tail));
        } else if coverage.storage_component_count() > 1 {
            // A nonempty sparse row owns both the ID slice and its header.
            // Coalesce its sorted IDs into one OR per touched word.
            let words = self.word_storage();
            let tail = words.len() - 1;
            let (mut index, mut mask) = (0, 0_u64);
            for id in coverage.covered_patterns_before(self.pattern_count) {
                let rank = id.index();
                if rank / 64 != index {
                    Self::merge_word(&words[index], mask);
                    index = rank / 64;
                    mask = 0;
                }
                mask |= 1_u64 << (rank % 64);
            }
            if index != tail {
                Self::merge_word(&words[index], mask);
                mask = 0;
            }
            self.finish_publication(&words[tail], mask);
        } else {
            self.union_valid_words(coverage.words());
        }
        Ok(())
    }

    /// Borrowed final worker coverage, on the same original universe. Validate
    /// the entire shape before any monotone atomic publication.
    #[cfg(any(test, not(feature = "placement-dependency-pc")))]
    pub(super) fn union_original_words(
        &self,
        pattern_count: usize,
        coverage: Option<&[u64]>,
    ) -> Result<(), WasmExactSearchError> {
        #[cfg(feature = "placement-dependency-pc")]
        self.validate_request(None)?;
        self.union_original_words_checked(pattern_count, coverage)
    }

    #[cfg(feature = "placement-dependency-pc")]
    pub(super) fn union_original_words_for_request(
        &self,
        request: Option<&Arc<SharedStandardBagRequest>>,
        pattern_count: usize,
        coverage: Option<&[u64]>,
    ) -> Result<(), WasmExactSearchError> {
        self.validate_request(request)?;
        self.union_original_words_checked(pattern_count, coverage)
    }

    fn union_original_words_checked(
        &self,
        pattern_count: usize,
        coverage: Option<&[u64]>,
    ) -> Result<(), WasmExactSearchError> {
        if pattern_count != self.pattern_count {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_coverage_universe_mismatch",
            ));
        }
        if let Some(words) = coverage {
            if words.len() != self.pattern_count.div_ceil(64) {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_parallel_coverage_word_shape_mismatch",
                ));
            }
            self.union_valid_words(words);
        }
        Ok(())
    }

    fn word_storage(&self) -> &[AtomicU64] {
        self.words.get_or_init(|| {
            let words: Box<[AtomicU64]> = (0..self.pattern_count.div_ceil(64))
                .map(|_| AtomicU64::new(0))
                .collect();
            #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
            if let Some(probe) = &self.memory_probe {
                probe.shared_coverage_allocated(core::mem::size_of_val(words.as_ref()));
            }
            words
        })
    }

    fn union_valid_words(&self, coverage: &[u64]) {
        if self.complete.load(Ordering::Acquire) {
            return;
        }
        // Symbolic workers normally publish only when retiring. Keep the
        // shared destination absent until the first real publication.
        let words = self.word_storage();
        let (Some((&last_word, coverage)), Some((last_destination, destinations))) =
            (coverage.split_last(), words.split_last())
        else {
            return;
        };
        for (shared, word) in destinations.iter().zip(coverage.iter().copied()) {
            Self::merge_word(shared, word);
        }
        self.finish_publication(last_destination, last_word);
    }

    #[inline]
    fn merge_word(shared: &AtomicU64, word: u64) {
        // Bits are monotone, so a stale load can only cause an extra OR.
        if word != 0 && shared.load(Ordering::Relaxed) & word != word {
            shared.fetch_or(word, Ordering::AcqRel);
        }
    }

    fn finish_publication(&self, last_destination: &AtomicU64, last_word: u64) {
        // Even when this row misses the tail, all publishers must join the
        // same AcqRel sequence before scanning for a complete union.
        last_destination.fetch_or(last_word & self.tail_mask(), Ordering::AcqRel);
        if self.is_complete() {
            self.complete.store(true, Ordering::Release);
        }
    }

    pub fn is_superset(&self, required: &PatternBitSet) -> bool {
        if required.pattern_count() != self.pattern_count {
            return false;
        }
        // A published exact full bitmap absorbs every set in this same
        // universe. Keep the count check before the O(1) monotone latch.
        if self.complete.load(Ordering::Acquire) {
            return true;
        }
        let Some(words) = self.words.get() else {
            return required.is_empty();
        };
        if let Some(range) = required.stored_interval() {
            return (range.start / 64..range.end.div_ceil(64)).all(|index| {
                let mask = required.word_at(index);
                words[index].load(Ordering::Acquire) & mask == mask
            });
        }
        if required.storage_component_count() > 1 || required.is_empty() {
            return required
                .covered_patterns_before(self.pattern_count)
                .all(|id| {
                    let rank = id.index();
                    words[rank / 64].load(Ordering::Acquire) & (1_u64 << (rank % 64)) != 0
                });
        }
        words
            .iter()
            .zip(required.words().iter().copied())
            .all(|(shared, required)| shared.load(Ordering::Acquire) & required == required)
    }

    /// The coordinator owns every word after the workers join. Retire the
    /// atomic buffer before compacting the final result, without keeping
    /// both a shared bitmap and a private staging bitmap alive through it.
    pub fn into_bitset(self) -> Result<PatternBitSet, WasmExactSearchError> {
        let complete = self.complete.into_inner();
        let words = self.words.into_inner();
        if complete || words.is_none() {
            let end = if complete { self.pattern_count } else { 0 };
            return PatternBitSet::from_contiguous_range(self.pattern_count, 0..end).ok_or(
                WasmExactSearchError::InvalidProblem("wasm_parallel_coverage_invalid"),
            );
        }
        let words = words
            .expect("published once")
            .into_vec()
            .into_iter()
            .map(AtomicU64::into_inner)
            .collect();
        PatternBitSet::from_words(self.pattern_count, words)
            .map_err(|_| WasmExactSearchError::InvalidProblem("wasm_parallel_coverage_invalid"))
    }

    // Tests may need to inspect a partial publication and keep publishing.
    #[cfg(test)]
    pub fn to_bitset(&self) -> Result<PatternBitSet, WasmExactSearchError> {
        let snapshot = Self::new(self.pattern_count);
        snapshot
            .complete
            .store(self.complete.load(Ordering::Acquire), Ordering::Relaxed);
        if let Some(words) = self.words.get() {
            snapshot.words.get_or_init(|| {
                words
                    .iter()
                    .map(|w| AtomicU64::new(w.load(Ordering::Acquire)))
                    .collect()
            });
        }
        snapshot.into_bitset()
    }

    fn is_complete(&self) -> bool {
        if self.complete.load(Ordering::Acquire) {
            return true;
        }
        let Some(words) = self.words.get() else {
            return false;
        };
        words.iter().enumerate().all(|(index, word)| {
            let expected = if index + 1 == words.len() {
                self.tail_mask()
            } else {
                u64::MAX
            };
            word.load(Ordering::Acquire) == expected
        })
    }

    fn tail_mask(&self) -> u64 {
        match self.pattern_count % u64::BITS as usize {
            0 => u64::MAX,
            remainder => (1_u64 << remainder) - 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_superset_latch_still_checks_universe_and_partial_bits() {
        let coverage = SharedCoverage::new(129);
        let present = PatternBitSet::from_words(129, vec![1, 2, 1]).unwrap();
        let absent = PatternBitSet::from_words(129, vec![2, 0, 0]).unwrap();
        coverage.union(&present).unwrap();
        assert!(!coverage.complete.load(Ordering::Acquire));
        assert!(coverage.is_superset(&present));
        assert!(!coverage.is_superset(&absent));
        assert!(!coverage.is_superset(&PatternBitSet::new(128)));
        coverage.union(&PatternBitSet::all(129)).unwrap();
        assert!(coverage.complete.load(Ordering::Acquire));
        assert!(coverage.is_superset(&absent));
        assert!(coverage.is_superset(&PatternBitSet::all(129)));
        assert!(!coverage.is_superset(&PatternBitSet::new(128)));
        assert!(!coverage.is_superset(&PatternBitSet::new(130)));
    }

    #[cfg(feature = "placement-dependency-pc")]
    #[test]
    fn bound_publication_rejects_foreign_owner_before_writes_and_requires_exact_nonempty_full_set()
    {
        let request = Arc::new(SharedStandardBagRequest::default());
        let foreign = Arc::new(SharedStandardBagRequest::default());
        let shared = SharedCoverage::for_standard_bag_request(129, Arc::clone(&request));
        assert!(shared.standard_bag_complete_proof().is_none());
        assert!(shared.union(&PatternBitSet::all(129)).is_err());
        assert!(shared
            .union_for_request(Some(&foreign), &PatternBitSet::all(129))
            .is_err());
        assert!(shared
            .union_original_words(129, Some(&[u64::MAX; 3]))
            .is_err());
        assert!(shared
            .union_original_words_for_request(Some(&foreign), 129, Some(&[u64::MAX; 3]))
            .is_err());
        assert!(shared
            .union_original_words_for_request(Some(&request), 128, Some(&[u64::MAX; 2]))
            .is_err());
        assert!(shared
            .union_original_words_for_request(Some(&request), 129, Some(&[u64::MAX; 2]))
            .is_err());
        assert!(shared.to_bitset().unwrap().is_empty());
        shared
            .union_original_words_for_request(Some(&request), 129, Some(&[u64::MAX, u64::MAX, 0]))
            .unwrap();
        assert!(shared.standard_bag_complete_proof().is_none());
        // Invalid high tail bits are masked; only the real 129th ordinal can
        // complete this universe, regardless of unused storage bits.
        shared
            .union_original_words_for_request(Some(&request), 129, Some(&[0, 0, !1]))
            .unwrap();
        assert!(shared.standard_bag_complete_proof().is_none());
        shared
            .union_original_words_for_request(Some(&request), 129, Some(&[0, 0, u64::MAX]))
            .unwrap();
        let proof = shared.standard_bag_complete_proof().unwrap();
        assert!(Arc::ptr_eq(proof.request(), &request));
        assert_eq!(proof.pattern_count(), 129);
        assert!(shared
            .union_for_request(Some(&foreign), &PatternBitSet::all(129))
            .is_err());
        assert_eq!(shared.to_bitset().unwrap(), PatternBitSet::all(129));
        let unbound = SharedCoverage::new(129);
        unbound.union(&PatternBitSet::all(129)).unwrap();
        assert!(unbound.standard_bag_complete_proof().is_none());
        let empty = SharedCoverage::for_standard_bag_request(0, request);
        assert!(empty.standard_bag_complete_proof().is_none());
    }

    #[test]
    fn complete_interval_absorbs_partial_publications_without_dense_storage() {
        let shared = SharedCoverage::new(129);
        let some = PatternBitSet::from_contiguous_range(129, 63..73).unwrap();
        assert!(!shared.is_superset(&some));
        shared
            .union(&PatternBitSet::from_contiguous_range(129, 0..129).unwrap())
            .unwrap();
        let sparse = PatternBitSet::from_pattern_indices(129, vec![0, 128]).unwrap();
        let before = (some.retained_bytes(), sparse.retained_bytes());
        shared.union(&some).unwrap();
        shared.union(&sparse).unwrap();
        assert!(shared.is_superset(&some));
        assert_eq!(before, (some.retained_bytes(), sparse.retained_bytes()));
        assert!(matches!(
            shared.union(&PatternBitSet::all(128)),
            Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_coverage_universe_mismatch"
            ))
        ));
        assert!(shared.words.get().is_none());
        assert_eq!(shared.to_bitset().unwrap(), PatternBitSet::all(129));
    }

    #[test]
    fn sparse_and_interval_publications_preserve_owners_and_exact_ranks() {
        let shared = SharedCoverage::new(513);
        let ranks = vec![0, 1, 62, 63, 64, 129, 448, 512];
        let sparse = PatternBitSet::from_pattern_indices(513, ranks.clone()).unwrap();
        let interval = PatternBitSet::from_contiguous_range(513, 127..201).unwrap();
        let empty = PatternBitSet::from_pattern_indices(513, vec![]).unwrap();
        let before = [
            sparse.retained_bytes(),
            interval.retained_bytes(),
            empty.retained_bytes(),
        ];
        shared.union(&empty).unwrap();
        assert!(shared.words.get().is_none());
        shared.union(&sparse).unwrap();
        assert!(shared.is_superset(&sparse));
        assert!(!shared.is_superset(&interval));
        assert!(shared.is_superset(&empty));
        shared.union(&interval).unwrap();
        shared.union(&sparse).unwrap();
        let expected =
            PatternBitSet::from_pattern_indices(513, ranks.into_iter().chain(127..201).collect())
                .unwrap();
        assert_eq!(shared.to_bitset().unwrap(), expected);
        assert!(!shared.complete.load(Ordering::Acquire));
        assert_eq!(
            before,
            [
                sparse.retained_bytes(),
                interval.retained_bytes(),
                empty.retained_bytes()
            ]
        );
    }

    #[test]
    fn sparse_publishers_can_complete_different_nontail_words() {
        let shared = SharedCoverage::new(513);
        let mut words = vec![u64::MAX; 9];
        words[0] ^= 1 << 1;
        words[7] ^= 1 << 63;
        shared.union_original_words(513, Some(&words)).unwrap();
        assert!(!shared.complete.load(Ordering::Acquire));
        let a = PatternBitSet::from_pattern_indices(513, vec![1]).unwrap();
        let b = PatternBitSet::from_pattern_indices(513, vec![511]).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| shared.union(&a).unwrap());
            shared.union(&b).unwrap();
        });
        assert!(shared.complete.load(Ordering::Acquire));
        assert_eq!(shared.into_bitset().unwrap(), PatternBitSet::all(513));
    }

    #[test]
    fn terminal_borrowed_union_masks_tail_and_rejects_malformed_shapes() {
        let direct = SharedCoverage::new(129);
        let materialized = SharedCoverage::new(129);
        direct.union_original_words(129, None).expect("empty union");
        assert!(direct.to_bitset().expect("valid universe").is_empty());
        for words in [[3, 0, u64::MAX], [!3, u64::MAX, 0], [3, 0, u64::MAX]] {
            direct
                .union_original_words(129, Some(&words))
                .expect("borrowed");
            materialized
                .union(&PatternBitSet::from_words(129, words.to_vec()).expect("valid shape"))
                .expect("existing materialized union");
            assert_eq!(
                direct.to_bitset().expect("borrowed result"),
                materialized.to_bitset().expect("materialized result")
            );
        }
        assert!(direct.is_complete());
        assert_eq!(direct.words.get().unwrap()[2].load(Ordering::Acquire), 1);

        let unchanged = SharedCoverage::new(129);
        assert!(matches!(
            unchanged.union_original_words(130, Some(&[1, 2, 3])),
            Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_coverage_universe_mismatch"
            ))
        ));
        assert!(matches!(
            unchanged.union_original_words(129, Some(&[1, 2])),
            Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_coverage_word_shape_mismatch"
            ))
        ));
        assert!(unchanged.to_bitset().expect("valid result").is_empty());
    }
}
