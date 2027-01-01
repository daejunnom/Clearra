use clearra_core_domain::probability::probability_value::ProbabilityValue;

use crate::{
    pattern::{pattern_bitset::PatternBitSet, weighted_pattern_set::WeightedPatternSet},
    probability::probability_guard::{guard_probability, ProbabilityGuardError},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnionProbabilityError {
    MissingWeight { pattern_index: usize },
    Probability(ProbabilityGuardError),
}

pub fn union_probability(
    covered_patterns: &PatternBitSet,
    weights: &WeightedPatternSet,
) -> Result<ProbabilityValue, UnionProbabilityError> {
    if let Some(total) = weights.repeated_union_mass(covered_patterns) {
        return guard_probability(total).map_err(UnionProbabilityError::Probability);
    }
    let mut total = 0.0;
    for pattern in covered_patterns.covered_patterns_before(covered_patterns.pattern_count()) {
        let weight = weights
            .weight(pattern)
            .ok_or(UnionProbabilityError::MissingWeight {
                pattern_index: pattern.index(),
            })?;
        total += weight.get();
    }

    guard_probability(total).map_err(UnionProbabilityError::Probability)
}

#[cfg(test)]
mod tests {
    use crate::pattern::{pattern_bitset::PatternBitSet, pattern_id::PatternId};

    use super::*;

    #[test]
    fn compact_union_preserves_guard_and_first_missing_weight() {
        let compact = WeightedPatternSet::uniform_with_terminal_remainder(
            5040,
            ProbabilityValue::new(1.0 / 5040.0).unwrap(),
        )
        .unwrap();
        let explicit = WeightedPatternSet::new(
            (0..5040)
                .map(|index| compact.weight(PatternId::new(index)).unwrap())
                .collect(),
        )
        .unwrap();
        for range in [0..0, 0..5039, 1..5040, 0..5040] {
            let coverage = PatternBitSet::from_contiguous_range(5040, range).unwrap();
            assert_eq!(
                union_probability(&coverage, &compact),
                union_probability(&coverage, &explicit)
            );
        }
        let larger = PatternBitSet::from_contiguous_range(5042, 5039..5042).unwrap();
        assert_eq!(
            union_probability(&larger, &compact),
            Err(UnionProbabilityError::MissingWeight { pattern_index: 5040 })
        );
    }

    #[test]
    fn overlapping_patterns_are_measured_once_after_union() {
        let weights = WeightedPatternSet::uniform(4).expect("uniform weights");
        let first = PatternBitSet::from_patterns(4, [PatternId::new(0), PatternId::new(1)])
            .expect("first coverage");
        let second = PatternBitSet::from_patterns(4, [PatternId::new(1), PatternId::new(2)])
            .expect("second coverage");

        let union = first.union(&second).expect("matching pattern universe");
        let probability = union_probability(&union, &weights).expect("valid probability");

        assert_eq!(probability.get(), 0.75);
    }
}
