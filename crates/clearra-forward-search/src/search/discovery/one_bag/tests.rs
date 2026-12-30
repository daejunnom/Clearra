use super::*;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
use std::collections::HashMap;

pub(super) fn compile(pattern: &str, hold: bool) -> Option<OneBag> {
    let visible = QueuePatternExpression::parse(pattern, 5040)
        .unwrap()
        .prefix(7);
    let query = ForwardSearchQuery::new_with_source(
        Board256Mask::from_words([0; 4]),
        8,
        ForwardPieceSource::pattern(visible),
        hold,
        RuleProfileId::SrsPlus,
        SpinProfileId::AllMiniPlus,
        None,
        None,
        ForwardSearchMode::MaximumDamage,
    )
    .with_guarantee(ForwardGuarantee {
        kind: Kind::Build,
        all_locks: false,
    });
    let control = ExecutionControl::default();
    let mut plan = Plan::new(&query, &control).unwrap();
    // Historical prefix fixtures are private verifier inputs only.
    assert!(plan.condition.all_locks);
    plan.condition.all_locks = false;
    assert_eq!(plan.total, 5040);
    assert_eq!(query.piece_source().sequence_len(), 7);
    OneBag::compile(
        plan,
        query.piece_source(),
        &mut FirstLocks::default(),
        &control,
    )
    .unwrap()
}

#[test]
fn equal_cardinality_and_width_do_not_imply_one_bag() {
    // The hidden suffix contributes 5,040 ranks but only one visible order.
    assert!(compile("IOTSZJLP7", true).is_none());
    assert!(compile("IIIIIIIP7", true).is_none());
    assert!(compile("P7", false).is_none());
}

// Take either of the first two remaining draws. Taking the second keeps
// the first in reserve. At the last step only the reserved piece remains.
fn prefixes(q: &mut [PieceKind], depth: usize, visit: &mut impl FnMut(&[PieceKind])) {
    visit(&q[..depth]);
    if depth < q.len() {
        prefixes(q, depth + 1, visit);
    }
    if depth + 1 < q.len() {
        q.swap(depth, depth + 1);
        prefixes(q, depth + 1, visit);
        q.swap(depth, depth + 1);
    }
}

#[test]
fn every_p7_prefix_covers_exactly_the_inputs_that_can_play_it() {
    let bag = compile("P7", true).unwrap();
    let source = ForwardPieceSource::pattern(QueuePatternExpression::parse("P7", 5040).unwrap());
    let mut all = [0; WORDS];
    for i in 0..2520 {
        all[i / 64] |= 1 << (i % 64);
    }
    assert_eq!(OneBag::missing(), all);
    let mut inputs = HashSet::new();
    // Check both members independently so a union cannot hide a discrepancy.
    for swapped in [false, true] {
        let mut expected = HashMap::<Vec<PieceKind>, Missing>::new();
        for (bit, &index) in bag.indices.iter().enumerate() {
            let mut q = source.sequence_at(index);
            if swapped {
                q.swap(0, 1);
            }
            assert!(inputs.insert(q.clone()));
            prefixes(&mut q, 0, &mut |order| {
                if !expected.contains_key(order) {
                    expected.insert(order.to_vec(), all);
                }
                expected.get_mut(order).unwrap()[bit / 64] &= !(1 << (bit % 64));
            });
        }
        assert_eq!(expected.keys().filter(|p| p.len() == 7).count(), 5040);
        for (order, reference) in expected {
            let mut actual = OneBag::missing();
            bag.apply(&mut actual, order.iter().copied());
            assert_eq!(actual, reference, "prefix {order:?}, swapped {swapped}");
        }
    }
    assert_eq!(inputs.len(), 5040);
}

// Relax collisions and gravity. Even-column parity survives translations
// and mirroring, and flips on a clear (five cells). Checkerboard parity is only
// used with no clear. A single requires at least ten cells in one row.
fn signatures(pieces: &[PieceKind], clears: usize) -> u8 {
    let mut possible = 0;
    for mut turns in 0..4usize.pow(pieces.len() as u32) {
        let mut parity = clears;
        let mut width = 0;
        for &p in pieces {
            let definition = standard_tetromino_registry().get(p).unwrap();
            let shape = definition.shape(RotationState::ALL[turns % 4]);
            turns /= 4;
            let mut rows = [0; 4];
            for c in shape.cells() {
                rows[c.y() as usize] += 1;
                parity ^= c.x() as usize & 1;
                if clears == 0 {
                    parity ^= ((c.x() + c.y()) as usize & 1) << 1;
                }
            }
            width += rows.into_iter().max().unwrap();
        }
        if clears == 0 || width >= 10 {
            possible |= 1 << parity;
        }
    }
    possible
}

#[test]
fn pruned_sizes_have_no_common_color_signature_even_without_gravity() {
    for cells in [2, 6, 12, 16, 20] {
        assert!(impossible(cells));
        let mut common = u8::MAX;
        for input in ["OSZJLIT", "OSZJTLI", "TOSZIJL", "TJOISLZ"] {
            let mut q: Vec<_> = input
                .chars()
                .map(|c| PieceKind::from_ascii(c).unwrap())
                .collect();
            let mut inventories = HashSet::new();
            prefixes(&mut q, 0, &mut |order| {
                if (4 * order.len())
                    .checked_sub(cells)
                    .is_some_and(|n| n.is_multiple_of(10))
                {
                    let mut pieces = order.to_vec();
                    pieces.sort_unstable();
                    inventories.insert(pieces);
                }
            });
            let mut union = 0;
            for pieces in inventories {
                union |= signatures(&pieces, (4 * pieces.len() - cells) / 10);
            }
            common &= union;
        }
        assert_eq!(common, 0, "remaining cells {cells}");
    }
    // The two-clear routes cannot be ruled out by the no-clear proof.
    assert!(!impossible(4));
    assert!(!impossible(8));
}

#[test]
fn reverse_tiling_recovers_different_stop_depths_and_preserves_cancellation() {
    let bag = compile("P7", true).unwrap();
    let mut solver = tiling::Solver::new();
    let mut reach = ReachabilityWorkspace::new(8, RuleProfileId::SrsPlus).unwrap();
    let ctl = ExecutionControl::default();
    for mask in [0xbdff, 0x7feff, 0x7f3ffef, 0x45fdffd7, 0x1cffddffd] {
        for field in [mask, tiling::mirror(mask)] {
            assert!(
                solver.accepts(&bag, &mut reach, field, &ctl).unwrap(),
                "{field:x}"
            );
        }
    }
    for n in [10, 14, 18, 24, 28] {
        let high = ((1u128 << (n + n / 9)) - 1) & !(tiling::COLUMN << 9);
        assert!(!solver.accepts(&bag, &mut reach, high << 40, &ctl).unwrap());
    }
    let token = clearra_core_domain::execution_cancellation::CancellationToken::new();
    token.handle().cancel();
    let ctl = ExecutionControl::new(token);
    assert!(matches!(
        solver.accepts(&bag, &mut reach, 0x7feff, &ctl),
        Err(ForwardSearchError::Cancelled)
    ));
}
