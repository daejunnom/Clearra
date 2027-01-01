//! Compare the order masks with the actual draw, store, swap and release
//! transitions. No geometry, compressed supply rules or mirror inference in
//! the reference language.
use super::*;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

fn visit(
    queue: &[PieceKind],
    hold: bool,
    state: StateKey,
    path: &mut Vec<PieceKind>,
    orders: &mut HashSet<Vec<PieceKind>>,
) {
    for src in placement_sources(hold, queue, state) {
        path.push(src.piece);
        orders.insert(path.clone());
        let (active, cursor, reserve) =
            next_active(queue, src.cursor_after_selection, src.hold_after_selection);
        if let Some(active) = active {
            visit(
                queue,
                hold,
                StateKey {
                    active,
                    cursor,
                    hold: reserve,
                    ..state
                },
                path,
                orders,
            );
        } else {
            assert_eq!(path.len(), queue.len());
        }
        path.pop();
    }
}

fn concrete(queue: &[PieceKind], hold: bool) -> HashSet<Vec<PieceKind>> {
    let first = StateKey {
        board: ForwardBoard::from_words([0; 4]),
        active: queue[0],
        cursor: 1,
        hold: None,
        combo: None,
        back_to_back: None,
    };
    let mut result = HashSet::new();
    visit(queue, hold, first, &mut Vec::new(), &mut result);
    result
}

fn table(expr: QueuePatternExpression, hold: bool) -> (Orders, ForwardPieceSource) {
    let source = ForwardPieceSource::pattern(expr);
    let query = ForwardSearchQuery::new_with_source(
        Board256Mask::EMPTY,
        24,
        source.clone(),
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
    let ctl = ExecutionControl::default();
    let plan = Plan::new(&query, &ctl).unwrap();
    assert_eq!(plan.total, source.pattern_count());
    let orders = Orders::compile(plan, &source, &mut FirstLocks::default(), &ctl)
        .unwrap()
        .unwrap();
    (orders, source)
}

#[test]
fn every_input_contains_a_retained_language_and_every_bit_matches_concrete_stops() {
    for (pattern, width) in [
        ("I", 1),
        ("II", 2),
        ("I[O]!", 2),
        ("OI", 2), // descending, but the swapped rank is absent
        ("OITI;IOIT;OIIT;IITO", 4),
        ("IOIO;IOIT;OIIJ;IIOT", 3), // duplicate visible rank and displaced O
        ("IOI;OII", 3), // the stricter IIO source is absent
        ("OIIIIT;IIIITO;IIIIOT;IIIOIT", 6), // non-adjacent and unequal tails
        ("IOOOT;OOOIT", 5), // the seed itself can be redundant for proof
        ("IOST;IOJL;OIST;OIJL", 2),
        ("[IO]![TS]!", 4),
        ("[IO]![SZ]!", 2), // projection duplicates both orders
        ("[IOSZ]!", 4),
        ("I[IO]![OT]!", 5),
        ("[IOT]![IOT]!", 6),
    ] {
        for hold in [false, true] {
            let expr = QueuePatternExpression::parse(pattern, 0)
                .unwrap()
                .prefix(width);
            let (orders, source) = table(expr, hold);
            let all: Vec<_> = (0..source.pattern_count())
                .map(|rank| concrete(&source.sequence_at(rank), hold))
                .collect();
            for language in &all {
                assert!(
                    orders.ranks.iter().any(|&r| all[r].is_subset(language)),
                    "{pattern}, hold={hold}"
                );
            }
            for &rank in &orders.ranks {
                assert!(
                    orders.ranks.iter().all(|&other| {
                        other == rank || !all[other].is_subset(&all[rank])
                    }),
                    "{pattern}, hold={hold}, rank={rank}"
                );
            }
            let mut scratch = Vec::new();
            let mut missing = Vec::new();
            for order in all.iter().flatten() {
                orders.reset(&mut missing);
                orders.prove(&mut missing, order.iter().copied(), &mut scratch);
                for (bit, &rank) in orders.ranks.iter().enumerate() {
                    assert_eq!(
                        missing[bit / 64] & (1 << (bit % 64)) == 0,
                        all[rank].contains(order),
                        "{pattern} hold={hold} order={order:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn ranked_heads_preserve_original_ordinals_and_hidden_suffixes() {
    for (pattern, width, stride, classes) in [
        ("P7P7", 7, 5040, 2520),
        ("[IO]!P7", 2, 5040, 1),
        ("[IO]![TS]!P7", 4, 5040, 2),
        ("I[O]!P7", 2, 5040, 1),
        ("I[OT]!P7", 3, 5040, 2), // first two are in different atoms
        ("[IOT]!P7", 3, 5040, 3),
        ("[IOSZ]!P7", 4, 5040, 12),
    ] {
        let expr = QueuePatternExpression::parse(pattern, 0)
            .unwrap()
            .prefix(width);
        assert!(expr.is_factorized());
        let (orders, source) = table(expr, true);
        assert_eq!(orders.ranks.len(), classes);
        let mut retained: HashSet<_> = orders.ranks.iter().copied().collect();
        let mut seen = HashSet::new();
        for rank in (0..source.pattern_count()).step_by(stride) {
            let mut q = source.sequence_at(rank);
            q[..2].sort_unstable();
            assert_eq!(
                retained.remove(&rank),
                seen.insert(q),
                "{pattern} rank={rank}"
            );
        }
        assert!(retained.is_empty());
    }
}

#[test]
fn repeated_opening_removes_only_implied_ranks_across_storage_kinds() {
    // Project identical hidden completions from the factorized product.
    // Compare raw ranks including the ordinal of a displaced seed.
    for (visible, width, kept) in [
        ("I[IO]!", 3, 1),
        ("OO[IO]!", 4, 1),
        ("TTT[IOT]!", 6, 4),
        ("OO[IOT]![SZ]!", 7, 8),
        ("IO[IOT]!", 5, 6),
    ] {
        let plain = QueuePatternExpression::parse(visible, 0).unwrap();
        let product = QueuePatternExpression::parse(&format!("{visible}P7"), 0)
            .unwrap()
            .prefix(width);
        assert!(plain.explicit_sequences().is_some() && product.is_factorized());
        for hold in [false, true] {
            let (a, original) = table(plain.clone(), hold);
            let (b, projected) = table(product.clone(), hold);
            let count = original.pattern_count();
            assert_eq!(projected.pattern_count(), count * 5040);
            assert_eq!(a.ranks.len(), if hold { kept } else { count });
            assert_eq!(a.ranks.len(), b.ranks.len());
            for &rank in &a.ranks {
                assert!(b.ranks.contains(&(rank * 5040)));
            }
            let all: Vec<_> = (0..count)
                .map(|r| concrete(&original.sequence_at(r), hold))
                .collect();
            for language in &all {
                assert!(a.ranks.iter().any(|&r| all[r].is_subset(language)));
            }
        }
    }
}
