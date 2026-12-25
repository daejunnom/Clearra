//! Prefix-count form of the one-Hold supply language, for a fixed number
//! of locks. A bit is a source queue, not a distinct Hold history.
use super::{ExactScoreCellMaterializationError, ExactScoringExecutionBatch};
use crate::score_batch::execution_supply::available_piece;
use clearra_supply::execution_automaton::piece_tag;

const PIECES: usize = 7;
const MAX_LOCKS: usize = 15;

fn slots(locks: usize) -> usize {
    locks * (locks + 1) / 2 * PIECES
}

/// Depth, piece tag and occurrence number are all one-based. Only the
/// newly demanded piece changes the prefix inequalities at this depth.
#[inline]
pub(super) fn key(depth: usize, piece: u8, occurrence: usize) -> usize {
    debug_assert!((1..=MAX_LOCKS).contains(&depth));
    debug_assert!((1..=depth).contains(&occurrence));
    debug_assert!((1..=7).contains(&piece));
    slots(depth - 1) + (occurrence - 1) * PIECES + usize::from(piece - 1)
}

/// Owned by one worker for one immutable batch. Consecutive candidate
/// graphs can reuse the same word if they require the same lock count.
pub(super) struct Deadlines {
    masks: Vec<u64>,
    locks: usize,
    offset: usize,
}

// Each cached word has a (start, length, eligible bits) header. Constrain
// the total transpose, even when the source spans millions of patterns.
const HEADER: usize = 3;
const MAX_SLOTS: usize = 128 * 1024 / size_of::<u64>();

impl Deadlines {
    fn capacity(max_nodes: usize, patterns: usize) -> usize {
        let stride = slots(max_nodes.saturating_sub(1).min(MAX_LOCKS)) + HEADER;
        stride
            .saturating_mul(patterns.div_ceil(64).max(1))
            .min(MAX_SLOTS)
    }

    pub(super) fn tile_words(locks: usize) -> usize {
        MAX_SLOTS / (slots(locks.min(MAX_LOCKS)) + HEADER)
    }

    pub(super) fn scratch_bytes(max_nodes: usize, patterns: usize) -> u128 {
        (Self::capacity(max_nodes, patterns) * size_of::<u64>()) as u128
    }

    pub(super) fn try_new(
        max_nodes: usize,
        patterns: usize,
    ) -> Result<Self, ExactScoreCellMaterializationError> {
        let mut masks = Vec::new();
        masks
            .try_reserve_exact(Self::capacity(max_nodes, patterns))
            .map_err(|_| ExactScoreCellMaterializationError::AllocationFailed)?;
        Ok(Self {
            masks,
            locks: 0,
            offset: 0,
        })
    }

    #[inline]
    pub(super) fn mask(&self, key: usize) -> u64 {
        self.masks[self.offset + key]
    }

    /// With one spare piece, the first d demands must fit in the first
    /// d+1 tokens. This is sufficient by induction: the sole surplus after
    /// d-1 locks is available as Hold (or the current draw if Store was
    /// deferred), and token d+1 is the other choice. With no spare, the
    /// first d tokens must fit exactly. The initially held piece, if any,
    /// is token one. A projected final release adds no drawable token.
    pub(super) fn prepare(
        &mut self,
        batch: &ExactScoringExecutionBatch,
        start: usize,
        count: usize,
        locks: usize,
    ) -> u64 {
        debug_assert!((1..=MAX_LOCKS).contains(&locks));
        debug_assert!((1..=64).contains(&count));
        debug_assert!(batch.hold_enabled() || batch.initial_hold().is_none());
        let stride = slots(locks) + HEADER;
        let words = self.masks.capacity() / stride;
        if self.locks != locks {
            self.masks.clear();
            self.masks.resize(words * stride, 0);
            self.locks = locks;
        }
        let base = (start / 64 % words) * stride;
        self.offset = base + HEADER;
        let (meta, masks) = self.masks[base..base + stride].split_at_mut(HEADER);
        if meta[0] == start as u64 && meta[1] == count as u64 {
            return meta[2];
        }
        meta[0] = start as u64;
        meta[1] = count as u64;
        let mut eligible = 0;
        masks.fill(0);
        let cursor = usize::from(batch.initial_cursor());
        let held = usize::from(batch.initial_hold().is_some());
        let projected = batch.projects_unplaced_lookahead();
        let end = cursor + locks;
        for (lane, sequence) in batch.patterns()[start..start + count].iter().enumerate() {
            // With projection the terminal cursor must be len (empty Hold)
            // or len+1 (filled). Without projection, Store uses an extra
            // actual draw and no terminal release is available.
            let valid_length = if projected {
                sequence.len() == end - held
            } else {
                sequence.len() >= end
            };
            if !valid_length {
                continue;
            }
            let bit = 1u64 << lane;
            eligible |= bit;
            let spare = usize::from(
                batch.hold_enabled() && (projected || held != 0 || sequence.len() > end),
            );
            let mut seen = [0usize; PIECES + 1];
            let draws = (cursor..end + spare - held)
                .filter_map(|position| available_piece(batch, sequence, position));
            // All positions before the last are actual draws. Only the last
            // can be absent or inferred from six unique standard-bag draws.
            for (index, piece) in batch.initial_hold().into_iter().chain(draws).enumerate() {
                let code = piece_tag(piece);
                let occurrence = &mut seen[usize::from(code)];
                *occurrence += 1;
                // The k-th copy cannot be demanded before lock k, even if
                // two equal copies were both available at the first lock.
                let first = (index + 1 - spare).max(*occurrence);
                if first <= locks {
                    masks[key(first, code, *occurrence)] |= bit;
                }
            }
        }
        // Propagate all earlier deadlines once per word. Adjacent triangular
        // rows share their first (depth-1)*7 columns, in occurrence order.
        for depth in 2..=locks {
            let (earlier, row) = masks.split_at_mut(slots(depth - 1));
            for (mask, previous) in row.iter_mut().zip(&earlier[slots(depth - 2)..]) {
                *mask |= *previous;
            }
        }
        meta[2] = eligible;
        eligible
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score_batch::execution_supply::{
        first_standard_bag_lookahead, for_each_supply_successor, terminal_supply_state_is_accepted,
        SupplyState,
    };
    use clearra_core_domain::piece::piece_kind::PieceKind::{self, I, J, L, O, S, T, Z};
    use clearra_geometry::layout::board64_layout::Board64Layout;

    fn accepts(
        batch: &ExactScoringExecutionBatch,
        sequence: &[PieceKind],
        state: SupplyState,
        demands: &[PieceKind],
    ) -> bool {
        let Some((&required, rest)) = demands.split_first() else {
            return terminal_supply_state_is_accepted(batch, sequence, state);
        };
        let mut accepted = rest.is_empty()
            && batch.hold_enabled()
            && batch.projects_unplaced_lookahead()
            && usize::from(state.cursor) == sequence.len()
            && state.hold == Some(required)
            && (!batch.projects_standard_bag_lookahead()
                || first_standard_bag_lookahead(sequence).is_none());
        for_each_supply_successor(batch, sequence, state, required, |_, next| {
            accepted |= accepts(batch, sequence, next, rest);
            Ok(())
        })
        .unwrap();
        accepted
    }

    fn compare(
        index: &mut Deadlines,
        batch: &ExactScoringExecutionBatch,
        start: usize,
        count: usize,
        demands: &[PieceKind],
    ) {
        let mut actual = index.prepare(batch, start, count, demands.len());
        let mut counts = [0; PIECES + 1];
        for (d, &piece) in demands.iter().enumerate() {
            let code = piece_tag(piece);
            counts[usize::from(code)] += 1;
            actual &= index.mask(key(d + 1, code, counts[usize::from(code)]));
        }
        let state = SupplyState {
            node: 0,
            cursor: batch.initial_cursor(),
            hold: batch.initial_hold(),
        };
        let mut expected = 0;
        for (lane, sequence) in batch.patterns()[start..start + count].iter().enumerate() {
            if accepts(batch, sequence, state, demands) {
                expected |= 1u64 << lane;
            }
        }
        assert_eq!(
            actual, expected,
            "{state:?} {demands:?} start={start} count={count}"
        );
    }

    #[test]
    fn deadlines_match_scalar_supply_for_duplicates_hold_and_terminal_release() {
        let binary = |length| {
            (0..1usize << length).map(move |word| {
                (0..length)
                    .map(|i| if word & (1usize << i) == 0 { I } else { O })
                    .collect::<Vec<_>>()
            })
        };
        let mut patterns: Vec<_> = (0..=5).flat_map(binary).collect();
        patterns.push(vec![I; 6]);
        for cursor in [0, 1] {
            for (hold, held) in [(false, None), (true, None), (true, Some(I))] {
                for projected in [false, true] {
                    let batch = ExactScoringExecutionBatch::new(
                        Board64Layout::standard_10_by_lines(4).unwrap(),
                        0,
                        patterns.clone(),
                        cursor,
                        held,
                        hold,
                        projected,
                        false,
                        1,
                        1,
                        Vec::new(),
                        true,
                    );
                    let mut index = Deadlines::try_new(5, 64).unwrap();
                    for demands in (1..=4).flat_map(binary) {
                        compare(&mut index, &batch, 0, 64, &demands);
                    }
                    compare(&mut index, &batch, 3, 13, &[O, I, I]);
                    compare(&mut index, &batch, 0, 64, &[O, I, I]);
                }
            }
        }
    }

    #[test]
    fn cached_word_rechecks_both_start_and_length_after_eviction() {
        let patterns = (0..128)
            .map(|i| if i < 64 { vec![I, O] } else { vec![O, I] })
            .collect();
        let batch = ExactScoringExecutionBatch::new(
            Board64Layout::standard_10_by_lines(4).unwrap(),
            0,
            patterns,
            0,
            None,
            false,
            false,
            false,
            1,
            1,
            Vec::new(),
            true,
        );
        let mut index = Deadlines::try_new(3, 64).unwrap();
        for (start, count) in [
            (0, 64),
            (64, 64),
            (0, 64),
            (0, 12),
            (0, 64),
            (53, 60),
            (0, 64),
        ] {
            compare(&mut index, &batch, start, count, &[I, O]);
        }
    }

    #[test]
    fn deadlines_match_inferred_draws_and_maximum_multiplicity() {
        let patterns = vec![
            vec![I, O, T, S, Z, J],
            vec![I, O, T, S, Z, I],
            vec![L, I, O, T, S, Z],
            vec![I; 15],
        ];
        for (cursor, held) in [(0, None), (1, Some(I))] {
            let batch = ExactScoringExecutionBatch::new(
                Board64Layout::standard_10_by_lines(4).unwrap(),
                0,
                patterns.clone(),
                cursor,
                held,
                true,
                true,
                true,
                1,
                1,
                Vec::new(),
                true,
            );
            let mut index = Deadlines::try_new(16, 64).unwrap();
            compare(&mut index, &batch, 0, 4, &[I, O, T, S, Z, L]);
            compare(&mut index, &batch, 0, 4, &[I, O, T, S, Z, J]);
            compare(&mut index, &batch, 0, 4, &[I; 15]);
            assert_eq!(index.masks.len(), HEADER + 7 * 120);
            assert_eq!(
                Deadlines::scratch_bytes(usize::MAX, 64),
                ((7 * 120 + HEADER) * 8) as u128
            );
        }
    }
}
