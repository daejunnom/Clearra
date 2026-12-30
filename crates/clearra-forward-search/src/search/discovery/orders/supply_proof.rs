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
fn same_class_exactly_when_all_concrete_stops_agree() {
    for (pattern, width) in [
        ("I", 1),
        ("II", 2),
        ("I[O]!", 2),
        ("OI", 2), // descending, but the swapped rank is absent
        ("OITI;IOIT;OIIT;IITO", 4),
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
            let mut bits = Vec::new();
            for language in &all {
                let mut matches = orders
                    .ranks
                    .iter()
                    .enumerate()
                    .filter(|&(_, &rank)| &all[rank] == language);
                bits.push(matches.next().expect("all inputs have a representative").0);
                assert!(matches.next().is_none(), "{pattern}, hold={hold}");
            }
            let mut scratch = Vec::new();
            let mut missing = Vec::new();
            for order in all.iter().flatten() {
                orders.reset(&mut missing);
                orders.prove(&mut missing, order.iter().copied(), &mut scratch);
                for (language, &bit) in all.iter().zip(&bits) {
                    assert_eq!(
                        missing[bit / 64] & (1 << (bit % 64)) == 0,
                        language.contains(order),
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
        ("I[IO]!P7", 3, 5040, 2), // first two are in different atoms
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
