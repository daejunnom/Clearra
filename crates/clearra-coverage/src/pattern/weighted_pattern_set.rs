use std::sync::Arc;

use clearra_core_domain::probability::probability_value::{
    ProbabilityValue, ProbabilityValueError,
};

use super::{pattern_bitset::PatternBitSet, pattern_id::PatternId};

#[derive(Clone, Debug, PartialEq)]
pub struct WeightedPatternSet {
    storage: WeightStorage,
}

#[derive(Clone, Debug)]
enum WeightStorage {
    Explicit(Arc<[ProbabilityValue]>),
    Uniform {
        weight: ProbabilityValue,
        count: usize,
    },
    UniformWithTerminalRemainder {
        weight: ProbabilityValue,
        terminal_weight: ProbabilityValue,
        count: usize,
    },
}

impl PartialEq for WeightStorage {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Explicit(left), Self::Explicit(right)) => left == right,
            (
                Self::Uniform {
                    weight: left_weight,
                    count: left_count,
                },
                Self::Uniform {
                    weight: right_weight,
                    count: right_count,
                },
            ) => left_weight == right_weight && left_count == right_count,
            (
                Self::UniformWithTerminalRemainder {
                    weight: left_weight,
                    terminal_weight: left_terminal_weight,
                    count: left_count,
                },
                Self::UniformWithTerminalRemainder {
                    weight: right_weight,
                    terminal_weight: right_terminal_weight,
                    count: right_count,
                },
            ) => {
                left_weight == right_weight
                    && left_terminal_weight == right_terminal_weight
                    && left_count == right_count
            }
            _ => false,
        }
    }
}

impl WeightedPatternSet {
    pub fn new(weights: Vec<ProbabilityValue>) -> Result<Self, WeightedPatternSetError> {
        let total: f64 = weights.iter().map(|weight| weight.get()).sum();
        let summation_tolerance = f64::EPSILON * weights.len().max(1) as f64 * 2.0;
        if total > 1.0 + summation_tolerance {
            return Err(WeightedPatternSetError::TotalWeightExceedsOne);
        }
        Ok(Self {
            storage: WeightStorage::Explicit(weights.into()),
        })
    }
}
impl WeightedPatternSet {
    pub fn uniform(pattern_count: usize) -> Result<Self, WeightedPatternSetError> {
        if pattern_count == 0 {
            return Err(WeightedPatternSetError::EmptyPatternUniverse);
        }

        let weight = ProbabilityValue::new(1.0 / pattern_count as f64)
            .map_err(WeightedPatternSetError::WeightOutOfRange)?;
        Self::uniform_with_weight(pattern_count, weight)
    }

    pub fn uniform_with_weight(
        pattern_count: usize,
        weight: ProbabilityValue,
    ) -> Result<Self, WeightedPatternSetError> {
        if pattern_count == 0 {
            return Err(WeightedPatternSetError::EmptyPatternUniverse);
        }
        if weight.get() * pattern_count as f64 > 1.0 + f64::EPSILON {
            return Err(WeightedPatternSetError::TotalWeightExceedsOne);
        }
        Ok(Self {
            storage: WeightStorage::Uniform {
                weight,
                count: pattern_count,
            },
        })
    }

    /// Stores a complete uniform distribution without allocating one weight per
    /// pattern. The supplied weight must be bitwise-identical to `1.0 / count`;
    /// the terminal weight is precomputed in O(1) as
    /// `1.0 - weight * (count - 1)` and shared with the eager representation.
    pub fn uniform_with_terminal_remainder(
        pattern_count: usize,
        weight: ProbabilityValue,
    ) -> Result<Self, WeightedPatternSetError> {
        if pattern_count == 0 {
            return Err(WeightedPatternSetError::EmptyPatternUniverse);
        }
        let canonical_weight = ProbabilityValue::new(1.0 / pattern_count as f64)
            .map_err(WeightedPatternSetError::WeightOutOfRange)?;
        if weight.get().to_bits() != canonical_weight.get().to_bits() {
            return Err(WeightedPatternSetError::NonCanonicalUniformWeight);
        }
        let terminal_weight = canonical_terminal_remainder(canonical_weight, pattern_count)
            .map_err(WeightedPatternSetError::WeightOutOfRange)?;
        Ok(Self {
            storage: WeightStorage::UniformWithTerminalRemainder {
                weight: canonical_weight,
                terminal_weight,
                count: pattern_count,
            },
        })
    }
}
impl WeightedPatternSet {
    pub fn len(&self) -> usize {
        match &self.storage {
            WeightStorage::Explicit(weights) => weights.len(),
            WeightStorage::Uniform { count, .. }
            | WeightStorage::UniformWithTerminalRemainder { count, .. } => *count,
        }
    }
}
impl WeightedPatternSet {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
impl WeightedPatternSet {
    pub fn weight(&self, pattern: PatternId) -> Option<ProbabilityValue> {
        match &self.storage {
            WeightStorage::Explicit(weights) => weights.get(pattern.index()).copied(),
            WeightStorage::Uniform { weight, count } => {
                (pattern.index() < *count).then_some(*weight)
            }
            WeightStorage::UniformWithTerminalRemainder {
                weight,
                terminal_weight,
                count,
            } => {
                if pattern.index() >= *count {
                    return None;
                }
                if pattern.index() + 1 == *count {
                    return Some(*terminal_weight);
                }
                Some(*weight)
            }
        }
    }
}
impl WeightedPatternSet {
    pub fn total_weight(&self) -> ProbabilityValue {
        let total = match &self.storage {
            WeightStorage::Explicit(weights) => weights.iter().map(|weight| weight.get()).sum(),
            WeightStorage::Uniform { weight, count } => weight.get() * *count as f64,
            WeightStorage::UniformWithTerminalRemainder { .. } => 1.0,
        };
        ProbabilityValue::new(normalize_total(total, self.len()))
            .expect("constructor keeps total weight <= 1")
    }

    /// Reproduce the total of the serialized weight sequence without
    /// allocating an explicit table, including for partial uniform mass.
    pub(crate) fn total_weight_in_pattern_order(&self) -> ProbabilityValue {
        let Some((weight, terminal)) = self.repeated_weights() else {
            return self.total_weight();
        };
        let total = repeated_sum(weight, terminal, self.len(), true);
        ProbabilityValue::new(normalize_total(total, self.len()))
            .expect("validated weights have bounded mass")
    }

    /// Heap payload retained by this canonical weight representation.
    ///
    /// Cloning explicit weights shares the same `Arc<[ProbabilityValue]>`, while
    /// both uniform representations are inline and retain no heap allocation.
    pub fn checked_storage_retained_bytes(&self) -> Option<u128> {
        match &self.storage {
            WeightStorage::Explicit(weights) => (weights.len() as u128)
                .checked_mul(core::mem::size_of::<ProbabilityValue>() as u128),
            WeightStorage::Uniform { .. } | WeightStorage::UniformWithTerminalRemainder { .. } => {
                Some(0)
            }
        }
    }

    pub fn covered_weight(&self, coverage: &PatternBitSet) -> Option<ProbabilityValue> {
        if coverage.pattern_count() != self.len() {
            return None;
        }
        let count = coverage.count_ones();
        self.covered_weight_from_count(coverage, count)
    }

    pub(crate) fn covered_weight_from_count(
        &self,
        coverage: &PatternBitSet,
        covered: u32,
    ) -> Option<ProbabilityValue> {
        if covered as usize == self.len() {
            return Some(self.total_weight());
        }
        let total = match &self.storage {
            WeightStorage::Uniform { weight, .. } => {
                weight.get() * f64::from(covered)
            }
            WeightStorage::UniformWithTerminalRemainder {
                weight,
                terminal_weight,
                count,
            } => {
                let covered_count = covered as usize;
                let includes_terminal = coverage.contains(PatternId::new(*count - 1));
                if includes_terminal {
                    weight.get() * covered_count.saturating_sub(1) as f64 + terminal_weight.get()
                } else {
                    weight.get() * covered_count as f64
                }
            }
            WeightStorage::Explicit(weights) => coverage
                .covered_patterns_before(weights.len())
                .map(|pattern| weights[pattern.index()].get())
                .sum(),
        };
        ProbabilityValue::new(total.min(1.0)).ok()
    }

    fn repeated_weights(&self) -> Option<(ProbabilityValue, ProbabilityValue)> {
        match &self.storage {
            WeightStorage::Explicit(_) => None,
            WeightStorage::Uniform { weight, .. } => Some((*weight, *weight)),
            WeightStorage::UniformWithTerminalRemainder {
                weight, terminal_weight, ..
            } => Some((*weight, *terminal_weight)),
        }
    }

    /// Ordered wire probability and its cardinality share the same popcount.
    pub fn ordered_covered_weight_and_count(
        &self,
        coverage: &PatternBitSet,
    ) -> Option<(ProbabilityValue, u32)> {
        if self.len() != coverage.pattern_count() {
            return None;
        }
        let count = coverage.count_ones();
        let probability = self.ordered_covered_weight(coverage, count)?;
        Some((probability, count))
    }

    pub(crate) fn ordered_covered_weight(
        &self,
        coverage: &PatternBitSet,
        count: u32,
    ) -> Option<ProbabilityValue> {
        if let Some(total) = self.repeated_partition(coverage, count as usize, true) {
            return finish_ordered(total, self.len(), count);
        }
        covered_weight_in_pattern_order(self.len(), coverage, |id| self.weight(id))
    }

    /// Return raw ordered mass for union guards, before endpoint normalization.
    /// Explicit or mismatched universes still require the checked iterator.
    pub(crate) fn repeated_union_mass(&self, coverage: &PatternBitSet) -> Option<f64> {
        if self.len() != coverage.pattern_count() || self.len() > u32::MAX as usize {
            return None;
        }
        let (weight, terminal) = self.repeated_weights()?;
        let last = coverage.contains(PatternId::new(self.len() - 1));
        Some(repeated_sum(weight, terminal, coverage.count_ones() as usize, last))
    }

    pub(crate) fn repeated_partition(
        &self,
        coverage: &PatternBitSet,
        selected: usize,
        covered: bool,
    ) -> Option<f64> {
        // count_ones saturates at u32::MAX. A larger universe needs the
        // original ordered iterator, including for its complement.
        if self.len() > u32::MAX as usize {
            return None;
        }
        let (weight, terminal) = self.repeated_weights()?;
        let last = coverage.contains(PatternId::new(self.len() - 1)) == covered;
        Some(repeated_sum(weight, terminal, selected, last))
    }
}

fn finish_ordered(total: f64, pattern_count: usize, covered: u32) -> Option<ProbabilityValue> {
    ProbabilityValue::new(if covered as usize == pattern_count {
        normalize_total(total, pattern_count)
    } else {
        total.min(1.0)
    })
    .ok()
}

/// Exact sum of a validated ordered sequence with one optional final
/// exceptional weight. Each exponent band has a uniform spacing. In units
/// of that spacing, adding a constant advances by a fixed integer, except
/// at a half-way tie where the result always has even parity. Two matching
/// steps therefore certify the stride through the rest of the band. Never
/// skip the addition that crosses into a new band.
fn repeated_sum(
    weight: ProbabilityValue,
    terminal: ProbabilityValue,
    selected: usize,
    includes_terminal: bool,
) -> f64 {
    let add = weight.get();
    let mut remaining = selected - usize::from(includes_terminal);
    let mut sum = 0.0_f64;
    // Small runs are cheaper as a direct chain of additions.
    const FRACTION: u64 = (1_u64 << 52) - 1;
    while remaining > 256 {
        let before = sum.to_bits();
        sum += add;
        remaining -= 1;
        let after = sum.to_bits();
        if after == before {
            remaining = 0;
            break;
        }
        if (before ^ after) > FRACTION {
            continue;
        }
        let stride = after - before;
        if (sum + add).to_bits() - after == stride {
            let available = (FRACTION - (after & FRACTION)) / stride;
            let skip = available.min(remaining as u64);
            sum = f64::from_bits(after + skip * stride);
            remaining -= skip as usize;
        }
    }
    for _ in 0..remaining {
        sum += add;
    }
    if includes_terminal {
        sum += terminal.get();
    }
    sum
}

/// Ordered probability of a validated repeated prefix and its actual final
/// weight. The count has already been checked against the coverage row by
/// the wire consumer. Multiplication would change rounding at the boundary.
pub fn ordered_repeated_probability(
    pattern_count: usize,
    covered: u32,
    includes_terminal: bool,
    weight: ProbabilityValue,
    terminal: ProbabilityValue,
) -> Option<ProbabilityValue> {
    if pattern_count == 0
        || pattern_count > u32::MAX as usize
        || covered as usize > pattern_count
        || (covered == 0 && includes_terminal)
        || (covered as usize == pattern_count && !includes_terminal)
    {
        return None;
    }
    let total = repeated_sum(weight, terminal, covered as usize, includes_terminal);
    finish_ordered(total, pattern_count, covered)
}

/// Evaluates serialized per-solution probability evidence in ascending pattern
/// order, independently of whether the producer stores weights compactly or
/// explicitly. Repeated addition and uniform multiplication need not have the
/// same IEEE-754 bits. A wire consumer must be able to reconstruct the former
/// from the exact weight sequence without guessing its storage provenance.
///
/// The caller must validate the whole weight source and its denominator. Only
/// covered entries are read here, with no allocation or count-sized scratch.
/// The ordinary compact `WeightedPatternSet::covered_weight` remains available
/// for internal computations which do not cross this serialized boundary.
pub fn covered_weight_in_pattern_order(
    pattern_count: usize,
    coverage: &PatternBitSet,
    mut weight_at: impl FnMut(PatternId) -> Option<ProbabilityValue>,
) -> Option<ProbabilityValue> {
    if coverage.pattern_count() != pattern_count {
        return None;
    }
    let mut total = 0.0_f64;
    for pattern in coverage.covered_patterns_before(pattern_count) {
        total += weight_at(pattern)?.get();
    }
    finish_ordered(total, pattern_count, coverage.count_ones())
}

fn canonical_terminal_remainder(
    weight: ProbabilityValue,
    count: usize,
) -> Result<ProbabilityValue, ProbabilityValueError> {
    ProbabilityValue::new(1.0 - weight.get() * count.saturating_sub(1) as f64)
}

fn normalize_total(total: f64, count: usize) -> f64 {
    let summation_tolerance = f64::EPSILON * count.max(1) as f64 * 2.0;
    if (total - 1.0).abs() <= summation_tolerance {
        1.0
    } else {
        total.min(1.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WeightedPatternSetError {
    EmptyPatternUniverse,
    WeightOutOfRange(ProbabilityValueError),
    NonCanonicalUniformWeight,
    TotalWeightExceedsOne,
}

#[cfg(test)]
#[path = "weighted_pattern_set_tests.rs"]
mod tests;
