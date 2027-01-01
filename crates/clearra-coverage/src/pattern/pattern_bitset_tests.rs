use super::*;

#[test]
fn block_union_matches_scalar_words_without_filling_sparse_caches() {
    let n = 257 * 64 + 3;
    let rows = [
        PatternBitSet::from_pattern_indices(n, vec![1, 8191, 8192, 16384]).unwrap(),
        PatternBitSet::from_contiguous_range(n, 8188..8200).unwrap(),
        PatternBitSet::from_patterns(n, (0..n).step_by(3).map(PatternId::new)).unwrap(),
    ];
    let retained = rows.each_ref().map(PatternBitSet::checked_storage_retained_bytes);
    let words = rows[0].word_count();
    let expected = |i| rows.iter().fold(0, |union, row| union | row.word_at(i));
    assert!(PatternBitSet::union_words_match(words, rows.iter(), expected));
    for bad in [0, 127, 128, 256, words - 1] {
        assert!(!PatternBitSet::union_words_match(words, rows.iter(), |i| {
            expected(i) ^ u64::from(i == bad)
        }));
    }
    for row in &rows {
        assert!(row.to_owned_words().into_iter().eq((0..words).map(|i| row.word_at(i))));
    }
    assert_eq!(retained, rows.each_ref().map(PatternBitSet::checked_storage_retained_bytes));
}

#[test]
fn union_uses_or_semantics() {
    let left = PatternBitSet::from_patterns(4, [PatternId::new(0), PatternId::new(2)])
        .expect("valid left");
    let right = PatternBitSet::from_patterns(4, [PatternId::new(2), PatternId::new(3)])
        .expect("valid right");

    let union = left.union(&right).expect("matching pattern universe");

    assert_eq!(
        union.covered_patterns(),
        vec![PatternId::new(0), PatternId::new(2), PatternId::new(3)]
    );
}

#[test]
fn rejects_out_of_range_patterns() {
    let mut bitset = PatternBitSet::new(2);

    assert_eq!(
        bitset.insert(PatternId::new(2)),
        Err(PatternBitSetError::PatternOutOfRange {
            index: 2,
            pattern_count: 2
        })
    );
}

#[test]
fn union_rejects_different_pattern_universes() {
    let left = PatternBitSet::from_patterns(2, [PatternId::new(0)]).expect("left");
    let right = PatternBitSet::from_patterns(3, [PatternId::new(2)]).expect("right");

    assert_eq!(
        left.union(&right),
        Err(PatternBitSetError::PatternUniverseMismatch { left: 2, right: 3 })
    );
}

#[test]
fn union_with_rejects_different_pattern_universes_without_mutating() {
    let mut left = PatternBitSet::from_patterns(2, [PatternId::new(0)]).expect("left");
    let before = left.clone();
    let right = PatternBitSet::from_patterns(3, [PatternId::new(2)]).expect("right");

    assert_eq!(
        left.union_with(&right),
        Err(PatternBitSetError::PatternUniverseMismatch { left: 2, right: 3 })
    );
    assert_eq!(left, before);
}

#[test]
fn pattern_bitset_dynamic_word_allocation_budget_is_checked() {
    assert_eq!(
        PatternBitSet::new_with_word_budget(129, 2),
        Err(PatternBitSetError::WordCapacityExceeded {
            word_count: 3,
            word_limit: 2
        })
    );
    assert_eq!(
        PatternBitSet::new_with_word_budget(128, 2)
            .expect("fits budget")
            .word_count(),
        2
    );
}

#[test]
fn pattern_bitset_dynamic_word_allocation_scope_is_enforced() {
    assert_eq!(
        PatternBitSet::new_with_word_budget(192, 2),
        Err(PatternBitSetError::WordCapacityExceeded {
            word_count: 3,
            word_limit: 2
        })
    );
    assert_eq!(
        PatternBitSet::new_with_word_budget(192, 3)
            .expect("fits scoped dynamic allocation budget")
            .word_count(),
        3
    );
}

#[test]
fn is_superset_reports_matching_universe_result() {
    let covered =
        PatternBitSet::from_patterns(4, [PatternId::new(0), PatternId::new(2)]).expect("left");
    let required = PatternBitSet::from_patterns(4, [PatternId::new(2)]).expect("right");
    let missing = PatternBitSet::from_patterns(4, [PatternId::new(3)]).expect("missing");

    assert_eq!(covered.is_superset(&required), Ok(true));
    assert_eq!(covered.is_superset(&missing), Ok(false));
}

#[test]
fn is_superset_rejects_different_pattern_universes() {
    let covered = PatternBitSet::from_patterns(2, [PatternId::new(0)]).expect("covered");
    let required = PatternBitSet::from_patterns(3, [PatternId::new(0)]).expect("required");

    assert_eq!(
        covered.is_superset(&required),
        Err(PatternBitSetError::PatternUniverseMismatch { left: 2, right: 3 })
    );
}

#[test]
fn contiguous_range_detects_holes_across_words_and_sparse_ids() {
    for count in [195, 100_000] {
        for (ids, expected) in [
            (vec![], Some(0..0)),
            (vec![99], Some(99..100)),
            ((61..195).collect(), Some(61..195)),
            (vec![63, 65], None),
            (vec![31, 32, 33, 194], None),
        ] {
            let set = super::PatternBitSet::from_pattern_indices(count, ids).unwrap();
            assert_eq!(set.contiguous_range(), expected);
        }
    }
}
