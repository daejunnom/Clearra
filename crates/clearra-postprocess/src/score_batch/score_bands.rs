//! Disjoint differences of the descending score thresholds for a word.
//! Keeping a zero-score band distinguishes a legal execution from a failure.
//! Each lane belongs to at most one band, including different attacks at ties.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct Band {
    pub start: usize,
    pub lanes: u64,
    pub score: u64,
    pub attack: u32,
}

const _: () = assert!(size_of::<Band>() <= size_of::<ExactScoredExecution>());

pub struct ExactScoreBands {
    pub(super) bands: Vec<Band>,
    pub(super) complete: bool,
}

impl ExactScoreBands {
    pub fn complete(&self) -> bool {
        self.complete
    }

    pub fn successful_cells(&self) -> usize {
        self.bands
            .iter()
            .map(|b| b.lanes.count_ones() as usize)
            .sum()
    }

    /// Remove only strict losers among fields whose words start at the
    /// same pattern. Staggered ranges and different tiles may still overlap,
    /// so consumers must combine their maxima. Run *after* field averages.
    pub fn into_word_maxima(mut self, patterns: usize) -> Self {
        use std::cmp::Reverse;
        if self.bands.len() < 2 || patterns == 0 {
            return self;
        }
        self.bands
            .sort_unstable_by_key(|b| (b.start % patterns, Reverse(b.score)));
        for word in self
            .bands
            .chunk_by_mut(|a, b| a.start % patterns == b.start % patterns)
        {
            let mut higher = 0;
            for layer in word.chunk_by_mut(|a, b| a.score == b.score) {
                let mut covered = 0;
                for band in layer {
                    band.lanes &= !higher;
                    covered |= band.lanes;
                }
                // Other candidates at this same score remain witnesses.
                higher |= covered;
            }
        }
        self.bands.retain(|band| band.lanes != 0);
        self.bands.sort_unstable_by_key(|band| band.start);
        self
    }

    /// Ordered, sparse (source ordinal, score, attack). In particular, this
    /// preserves the exact floating-point addition order for arbitrary weights.
    pub fn cells(&self) -> impl Iterator<Item = (usize, u64, u32)> + '_ {
        self.bands
            .chunk_by(|a, b| a.start == b.start)
            .flat_map(|word| {
                let mut union = 0;
                let mut owner = [0u8; 64];
                for (i, band) in word.iter().enumerate() {
                    debug_assert_ne!(band.lanes, 0);
                    debug_assert_eq!(union & band.lanes, 0);
                    union |= band.lanes;
                    if i != 0 {
                        let mut lanes = band.lanes;
                        while lanes != 0 {
                            owner[lanes.trailing_zeros() as usize] = i as u8;
                            lanes &= lanes - 1;
                        }
                    }
                }
                std::iter::from_fn(move || {
                    if union == 0 {
                        return None;
                    }
                    let offset = union.trailing_zeros() as usize;
                    union &= union - 1;
                    let band = word[owner[offset] as usize];
                    Some((band.start + offset, band.score, band.attack))
                })
            })
    }
}

#[test]
fn sparse_threshold_union_matches_scalar_max_with_ties_zero_and_partial_words() {
    for patterns in [1, 17, 63, 64, 65, 129] {
        let mut bands = Vec::new();
        let mut expected = Vec::new();
        let mut best = vec![0u64; patterns];
        for field in 0..11 {
            for start in (0..patterns).step_by(64) {
                let mut masks = [0; 7];
                for p in start..(start + 64).min(patterns) {
                    if (field + p) % 3 == 1 {
                        continue;
                    }
                    let value = (field * (p % 13) + p % 4) % 7;
                    let score = (value / 2) as u64 * 50;
                    best[p] = best[p].max(score);
                    expected.push((field * patterns + p, score, value as u32));
                    masks[value] |= 1u64 << (p - start);
                }
                for (value, lanes) in masks.into_iter().enumerate().rev() {
                    if lanes != 0 {
                        bands.push(Band {
                            start: field * patterns + start,
                            lanes,
                            score: (value / 2) as u64 * 50,
                            attack: value as u32,
                        });
                    }
                }
            }
        }
        let tile = ExactScoreBands {
            bands,
            complete: true,
        };
        assert_eq!(tile.successful_cells(), expected.len());
        assert!(tile.cells().eq(expected.iter().copied()));
        expected.retain(|&(ordinal, score, _)| score == best[ordinal % patterns]);
        let maxima = tile.into_word_maxima(patterns);
        assert!(maxima.cells().eq(expected));
    }
}
