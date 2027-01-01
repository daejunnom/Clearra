//! Coverage of a witness by order, independent of its board or score.
//! All queues have the same total number of occurrences of each piece.
//! The j-th use of p can therefore be named by one common slot across queues.
use super::*;

// A terminal run of independent drops can consume any permutation of
// the remaining inventory. Trim only the order constraints, never the
// witness. A tile must drop through the final board minus itself. Two
// passing tiles cannot share a column: the upper one would block the
// lower. Their original supports therefore belong to the fixed prefix
// or floor. Every intermediate union is a subset of the line-free final
// board, so no ordering changes a clear or a B2B preservation decision.
pub(super) fn constrained_order(
    condition: ForwardGuarantee,
    path: &[ForwardPathStep],
) -> &[ForwardPathStep] {
    if condition.kind != Kind::Build || !condition.all_locks || path.len() < 2 {
        return path;
    }
    let final_board = path.last().unwrap().board_after();
    let mut n = path.len();
    for step in path.iter().rev() {
        if step.cleared_lines() != 0 || !drops_through(final_board, step.placement_mask()) {
            break;
        }
        n -= 1;
    }
    &path[..n]
}

#[inline]
fn drops_through([a, b, c, d]: [u64; 4], [x, y, z, w]: [u64; 4]) -> bool {
    let before = u128::from(a ^ x) | (u128::from(b ^ y) << 64);
    let mask = u128::from(x) | (u128::from(y) << 64);
    if c | d == 0 {
        return crate::reachability::drop_shadow(before) & mask == 0;
    }
    // The 128-bit boundary bisects a row. Scan real ten-cell rows
    // when the final field extends past that boundary.
    let board = ForwardBoard::from_words([a ^ x, b ^ y, c ^ z, d ^ w]);
    let tile = ForwardBoard::from_words([x, y, z, w]);
    let mut shadow = 0;
    for row in (0..crate::FORWARD_BOARD_HEIGHT).rev() {
        shadow |= board.row_10(row);
        if shadow & tile.row_10(row) != 0 {
            return false;
        }
    }
    true
}

#[test]
fn drop_certificate_checks_every_column_across_board_words() {
    for y in 0..crate::FORWARD_BOARD_HEIGHT {
        let mut tile = ForwardBoard::EMPTY;
        for x in 2..6 {
            tile.insert(10 * u16::from(y) + x);
        }
        for r in 0..crate::FORWARD_BOARD_HEIGHT {
            for x in [0, 2, 4, 5, 6, 9] {
                let same_column = (2..6).contains(&x);
                if y == r && same_column {
                    continue;
                }
                let mut board = tile;
                board.insert(10 * u16::from(r) + x);
                assert_eq!(
                    drops_through(board.words(), tile.words()),
                    !same_column || r < y
                );
            }
        }
    }
}

// Factorized ranks are mixed-radix numbers. Fixing each observed draw
// divides the aligned block by its number of remaining choices. Alternatives
// have explicit ranks and no corresponding block-size guarantee.
fn block_size(source: &ForwardPieceSource, mut draws: usize) -> usize {
    let ForwardPieceSource::Pattern(expr) = source else {
        return 1;
    };
    let Some(shape) = expr.factorized_shape() else {
        return 1;
    };
    let mut block = shape.pattern_count();
    for atom in shape.atoms() {
        let used = atom.draw_count().min(draws);
        for i in 0..used {
            block /= atom.choices().len() - i;
        }
        draws -= used;
        if draws == 0 {
            break;
        }
    }
    block
}

// The streaming verifier processes ranks backwards. A successful k-lock
// path depends on at most k+h observed draws. All lower ranks down to the
// aligned block boundary can immediately replay the same locks.
pub(super) fn covered_backwards(
    source: &ForwardPieceSource,
    rank: usize,
    locks: usize,
    hold: bool,
) -> usize {
    let observed = locks.saturating_add(usize::from(hold));
    let draws = observed.min(source.sequence_len() - 1);
    1 + rank % block_size(source, draws)
}

pub(super) const MAX_RANKS: usize = 65_536;

// Compare two actual inputs, X^k Y tail and X^r Y X^(k-r) tail (r < k).
// Empty hold forces the first k-1 locks of the former to be X. The latter
// can replay them, storing Y if necessary. Both then offer {X,Y} and the
// identical unread tail. Every successful lock order for the former proves
// the latter too, including a stop before the join. We only reduce universal
// obligations: discovery still emits the original seed's complete witness.
fn implied_by_run(q: &[PieceKind], explicit: &[Vec<PieceKind>]) -> bool {
    let [a, b, c, ..] = q else {
        return false;
    };
    // k=1 is already handled by the unordered first pair. For k>=2
    // the repeated kind is the unique majority of the first three draws.
    let x = if a == b || a == c {
        a
    } else if b == c {
        b
    } else {
        return false;
    };
    let Some(r) = q.iter().position(|p| p != x) else {
        return false;
    };
    for k in (r + 1).max(2)..q.len() {
        if q[k] != *x {
            break;
        }
        // A union can omit intervening variants. Test the full input
        // including the suffix, on either side of this source ordinal.
        if explicit
            .binary_search_by(|p| {
                p.iter().cmp(
                    std::iter::repeat_n(x, k)
                        .chain(std::iter::once(&q[r]))
                        .chain(&q[k + 1..]),
                )
            })
            .is_ok()
        {
            return true;
        }
    }
    false
}

struct OpeningBlock {
    suffix: usize,
    radix: usize,
    repeated: Option<usize>,
}

impl OpeningBlock {
    // Fixed inventory makes every visible atom a complete permutation.
    // A displaced Y can only trade places with X inside the same atom.
    // Without replacement the only strict case is a fixed run of X
    // followed by a permutation beginning YX. Its XY sibling always exists.
    fn compile(source: &ForwardPieceSource) -> Option<Self> {
        let ForwardPieceSource::Pattern(expr) = source else {
            return None;
        };
        let mut run = None;
        for (i, atom) in expr.factorized_shape()?.atoms().enumerate() {
            if i + 2 > source.sequence_len() {
                break;
            }
            if atom.draw_count() >= 2 {
                return Some(Self {
                    suffix: block_size(source, i + 2),
                    radix: atom.choices().len() - 1,
                    repeated: match run {
                        Some(x) => Some(atom.choices().iter().position(|&p| p == x)?),
                        None => None,
                    },
                });
            }
            let x = atom.choices()[0];
            if run.is_some_and(|p| p != x) {
                break;
            }
            run = Some(x);
        }
        None
    }

    fn keeps(&self, rank: usize) -> bool {
        let head = rank / self.suffix;
        let first = head / self.radix;
        let reduced = head % self.radix;
        let second = reduced + usize::from(reduced >= first);
        match self.repeated {
            Some(x) => second != x,
            None => first < second,
        }
    }
}

pub(super) struct Orders {
    // (step, occurrence slot) -> queues with that occurrence already available.
    ready: Vec<u64>,
    offsets: [usize; 7],
    width: usize,
    steps: usize,
    words: usize,
    ranks: Vec<usize>,
}

impl Orders {
    pub(super) fn compile(
        plan: Plan,
        source: &ForwardPieceSource,
        first: &mut FirstLocks,
        control: &ExecutionControl,
    ) -> Result<Option<Self>, ForwardSearchError> {
        let ForwardPieceSource::Pattern(expr) = source else {
            return Ok(None);
        };
        let width = source.sequence_len();
        let hold = plan.config.hold_enabled;
        let lookahead = usize::from(hold);
        // At this point all draws are visible. The remaining multiset
        // determines the last piece, or the last two in either order.
        let steps = width.saturating_sub(1 + lookahead);
        let stride = block_size(source, width);
        let count = plan.total / stride;
        // Preserve the source ordinals. Exchanging the first two draws with
        // empty hold preserves every playable order, including short stops.
        // Only omit a rank when its representative is present in this input.
        let pair = hold && width >= 2;
        let opening = if pair {
            OpeningBlock::compile(source)
        } else {
            None
        };
        let capacity = match &opening {
            Some(block) if block.repeated.is_some() => count - count / (block.radix + 1),
            Some(_) => count / 2,
            None => count,
        };
        // Bound the rank vector before filtering. Larger products retain
        // the streaming verifier, never a sampled input universe.
        let table_size = |n: usize| steps.saturating_mul(width).saturating_mul(n.div_ceil(64));
        if capacity > MAX_RANKS
            || table_size(1) > 262_144
            || expr.is_factorized() && table_size(capacity) > 262_144
        {
            return Ok(None);
        }
        let mut ranks = Vec::new();
        if ranks.try_reserve_exact(capacity).is_err() {
            return Ok(None);
        }
        if let Some(explicit) = expr.explicit_sequences() {
            // Single products and explicit unions both have lexicographic
            // rank order. A projection may repeat a visible sequence.
            for (i, q) in explicit.iter().enumerate() {
                if control.is_cancelled() {
                    return Err(ForwardSearchError::Cancelled);
                }
                if i > 0 && q == &explicit[i - 1] {
                    continue;
                }
                if pair
                    && q[0] > q[1]
                    && explicit[..i]
                        .binary_search_by(|p| (p[0], p[1], &p[2..]).cmp(&(q[1], q[0], &q[2..])))
                        .is_ok()
                {
                    continue;
                }
                if !pair || !implied_by_run(q, explicit) {
                    ranks.push(i);
                }
            }
        } else if let Some(block) = opening {
            ranks.extend((0..count).map(|i| i * stride).filter(|&i| block.keeps(i)));
        } else {
            ranks.extend((0..count).map(|i| i * stride));
        }
        let words = ranks.len().div_ceil(64);
        let slots = table_size(ranks.len());
        if slots > 262_144 {
            return Ok(None);
        }
        let mut offsets = [0; 7];
        for &piece in expr.first_sequence().iter() {
            offsets[piece as usize] += 1;
        }
        let mut start = 0;
        for offset in &mut offsets {
            let size = *offset;
            *offset = start;
            start += size;
        }

        ranks.sort_unstable_by_key(|&i| (i as u32).wrapping_mul(0x9e37_79b9));
        let mut ready = Vec::new();
        if ready.try_reserve_exact(slots).is_err() {
            return Ok(None);
        }
        ready.resize(slots, 0u64);
        for (bit, &index) in ranks.iter().enumerate() {
            if control.is_cancelled() {
                return Err(ForwardSearchError::Cancelled);
            }
            let q = expr.sequence_at(index);
            first.add_input(&q, hold);
            let mut next = offsets;
            for (draw, &piece) in q.iter().enumerate() {
                let occurrence = &mut next[piece as usize];
                for step in draw.saturating_sub(lookahead)..steps {
                    ready[(step * width + *occurrence) * words + bit / 64] |= 1 << (bit % 64);
                }
                *occurrence += 1;
            }
        }
        Ok(Some(Self {
            ready,
            offsets,
            width,
            steps,
            words,
            ranks,
        }))
    }

    pub(super) fn reset(&self, missing: &mut Vec<u64>) {
        missing.clear();
        missing.resize(self.words, u64::MAX);
        if let Some(last) = missing.last_mut() {
            *last >>= self.words * 64 - self.ranks.len();
        }
    }

    // After i successful locks exactly i pieces have been used from the
    // first i+1 (+1 for hold) draws. Any requested occurrence left in that
    // prefix can be taken next. Intersect the requirements of this witness
    // only, and union the completed proofs by removing their bits.
    pub(super) fn prove(
        &self,
        missing: &mut [u64],
        pieces: impl Iterator<Item = PieceKind>,
        scratch: &mut Vec<usize>,
    ) {
        scratch.clear();
        let mut next = self.offsets;
        for (step, piece) in pieces.take(self.steps).enumerate() {
            let occurrence = &mut next[piece as usize];
            scratch.push((step * self.width + *occurrence) * self.words);
            *occurrence += 1;
        }
        for (i, bits) in missing.iter_mut().enumerate() {
            let mut covered = *bits;
            for &row in scratch.iter() {
                if covered == 0 {
                    break;
                }
                covered &= self.ready[row + i];
            }
            *bits ^= covered;
        }
    }

    pub(super) fn next(&self, missing: &mut Vec<u64>) -> Option<usize> {
        // Covered bits never return. Drop exhausted words so later
        // witnesses never revisit them, even on a long no-hold proof.
        while missing.last() == Some(&0) {
            missing.pop();
        }
        let last = missing.last()?;
        Some(self.ranks[(missing.len() - 1) * 64 + last.trailing_zeros() as usize])
    }
}

#[cfg(test)]
mod supply_proof;

#[cfg(test)]
mod tests {
    use super::*;
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

    // Independently enumerate concrete hold choices, including duplicates.
    fn playable(queue: &[PieceKind], path: &[PieceKind], hold: bool) -> bool {
        let Some((&want, tail)) = path.split_first() else {
            return true;
        };
        let mut remaining = queue.to_vec();
        for (i, &piece) in queue.iter().take(1 + usize::from(hold)).enumerate() {
            if piece == want {
                remaining.remove(i);
                return playable(&remaining, tail, hold);
            }
        }
        false
    }

    #[test]
    fn occurrence_masks_cover_exactly_the_replayable_inputs() {
        let ctl = ExecutionControl::default();
        for pattern in ["[IOSZ]!", "I[IO]![OT]!", "[IOT]![IOT]!", "[IOTSZ]!"] {
            for hold in [false, true] {
                let source =
                    ForwardPieceSource::pattern(QueuePatternExpression::parse(pattern, 0).unwrap());
                let query = ForwardSearchQuery::new_with_source(
                    Board256Mask::from_words([0; 4]),
                    24,
                    source,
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
                let plan = Plan::new(&query, &ctl).unwrap();
                let source = query.piece_source();
                let table = Orders::compile(plan, source, &mut FirstLocks::default(), &ctl)
                    .unwrap()
                    .unwrap();
                let mut missing = Vec::new();
                let mut scratch = Vec::new();
                for i in 0..plan.total {
                    let path = source.sequence_at(i);
                    for depth in 1..=path.len() {
                        table.reset(&mut missing);
                        table.prove(&mut missing, path[..depth].iter().copied(), &mut scratch);
                        for (bit, &rank) in table.ranks.iter().enumerate() {
                            assert_eq!(
                                missing[bit / 64] & (1 << (bit % 64)) == 0,
                                playable(&source.sequence_at(rank), &path[..depth], hold),
                                "{pattern} hold={hold} depth={depth} rank={rank}"
                            );
                        }
                    }
                }
                // Exercise tail-word removal and reuse the same vector on
                // a later target. Each witness must discharge its own rank.
                for _ in 0..2 {
                    table.reset(&mut missing);
                    let mut seen = HashSet::new();
                    while let Some(rank) = table.next(&mut missing) {
                        assert!(seen.insert(rank));
                        table.prove(
                            &mut missing,
                            source.sequence_at(rank).into_iter(),
                            &mut scratch,
                        );
                    }
                    assert!(!seen.is_empty());
                    assert!(missing.is_empty());
                }
            }
        }
    }

    #[test]
    fn hidden_and_unread_suffixes_share_proof_blocks() {
        let bags = QueuePatternExpression::parse("P7P7", 0).unwrap();
        let source = ForwardPieceSource::pattern(bags.clone());
        let end = source.pattern_count() - 1;
        assert_eq!(covered_backwards(&source, end, 6, true), 5040);
        assert_eq!(covered_backwards(&source, end, 3, false), 24 * 5040);
        assert_eq!(covered_backwards(&source, end, 3, true), 6 * 5040);
        assert_eq!(covered_backwards(&source, end, 14, true), 1);
        let projected = ForwardPieceSource::pattern(bags.prefix(7));
        assert_eq!(block_size(&projected, 7), 5040);
        assert_eq!(covered_backwards(&projected, 5044, 7, true), 5);
    }
}
