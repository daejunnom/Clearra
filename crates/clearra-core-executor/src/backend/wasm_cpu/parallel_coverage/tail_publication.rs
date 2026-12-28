//! Publish disjoint rank ranges into the request's final output, never a
//! worker-local copy. A counter credits only bits this operation changed.
//! Partial or concurrent publications can delay a proof, never create one.
use super::*;
use std::sync::atomic::{AtomicU16, AtomicUsize};

pub(super) struct TailProgress {
    covered: Box<[AtomicU16]>,
    saturated: Box<[AtomicU64]>,
    finished: [AtomicUsize; 7],
    groups: AtomicUsize,
}

pub(in super::super) struct TailPublication<'a> {
    words: &'a [AtomicU64],
    progress: &'a TailProgress,
    complete: &'a AtomicBool,
}

impl SharedCoverage {
    pub(in super::super) fn tail_publication(
        &self,
        request: &Arc<SharedStandardBagRequest>,
        count: usize,
    ) -> Result<Option<TailPublication<'_>>, WasmExactSearchError> {
        if self.standard_bag_request.is_none() {
            return Ok(None);
        }
        self.validate_request(Some(request))?;
        if self.pattern_count != count || count == 0 || !count.is_multiple_of(7 * 5040) {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_parallel_tail_universe_mismatch",
            ));
        }
        let words = self.word_storage();
        let progress = self.tails.get_or_init(|| {
            let covered: Box<[_]> = (0..count / 5040).map(|_| AtomicU16::new(0)).collect();
            let saturated: Box<[_]> = (0..words.len().div_ceil(64))
                .map(|_| AtomicU64::new(0))
                .collect();
            #[cfg(all(feature = "local-search-ab", target_os = "linux"))]
            if let Some(probe) = &self.memory_probe {
                probe.shared_coverage_allocated(
                    core::mem::size_of_val(words)
                        + core::mem::size_of_val(covered.as_ref())
                        + core::mem::size_of_val(saturated.as_ref()),
                );
            }
            TailProgress {
                covered,
                saturated,
                groups: AtomicUsize::new(0),
                finished: std::array::from_fn(|_| AtomicUsize::new(0)),
            }
        });
        Ok(Some(TailPublication {
            words,
            progress,
            complete: &self.complete,
        }))
    }

    // Independently of all other first draws, every rank in exactly this
    // interval has already acquired a real witness on this same request.
    pub(in super::super) fn covered_first_draw(
        &self,
        request: &Arc<SharedStandardBagRequest>,
        first: usize,
    ) -> bool {
        self.standard_bag_request
            .as_ref()
            .is_some_and(|owner| Arc::ptr_eq(owner, request))
            && self.pattern_count == 7 * 5040 * 5040
            && self.tails.get().is_some_and(|p| {
                p.finished
                    .get(first)
                    .is_some_and(|v| v.load(Ordering::Acquire) == 5040)
            })
    }
}

impl TailPublication<'_> {
    // A one in the summary requires a witnessed bit at every position
    // in the shared word, even across two adjacent rank blocks. Coverage
    // only grows. A stale zero can only repeat a harmless add().
    #[inline]
    pub(in super::super) fn open_words(&self, group: usize) -> u64 {
        !self.progress.saturated[group].load(Ordering::Relaxed)
    }

    #[inline]
    pub(in super::super) fn full(&self, base: usize) -> bool {
        self.progress.covered[base / 5040].load(Ordering::Relaxed) == 5040
    }

    #[inline]
    pub(in super::super) fn add(&self, word_index: usize, mask: u64) -> usize {
        if mask == 0 {
            return 0;
        }
        let word = &self.words[word_index];
        if word.load(Ordering::Relaxed) & mask == mask {
            return 0;
        }
        let old = word.fetch_or(mask, Ordering::AcqRel);
        if old != u64::MAX && old | mask == u64::MAX {
            self.progress.saturated[word_index / 64]
                .fetch_or(1 << (word_index % 64), Ordering::Relaxed);
        }
        (mask & !old).count_ones() as usize
    }

    #[inline]
    pub(in super::super) fn record(&self, base: usize, added: usize) {
        if added == 0 {
            return;
        }
        let index = base / 5040;
        let before = self.progress.covered[index].fetch_add(added as u16, Ordering::AcqRel);
        debug_assert!(before as usize + added <= 5040);
        if before as usize + added == 5040 {
            let span = self.progress.covered.len() / 7;
            let group = index / span;
            if self.progress.finished[group].fetch_add(1, Ordering::AcqRel) + 1 == span
                // A single completion sequence also covers simultaneous
                // last writes to two different first-draw intervals.
                && self.progress.groups.fetch_add(1,Ordering::AcqRel)+1==7
            {
                self.complete.store(true, Ordering::Release);
            }
        }
    }
}
