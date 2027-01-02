//! Necessary supply condition for three spin singles. This projects a
//! physical language onto the three clearers; it cannot certify a field.
//!
//! For a desired order A,B,C the lone hold cannot retain both B and C
//! until A arrives. Conversely, if A is among the first two of the three
//! draws, any earlier B or C can wait until A is played. Then B,C can
//! always be ordered by keeping C in reserve if needed. Unconstrained
//! draws can pass through. Thus a queue defeats this order exactly when
//! it draws both B and C before A, ignoring placement constraints.
//! This uses a held exit. Restricting exits, spawns or placements can only
//! remove executions, so a missing queue remains a valid negative witness.

use crate::{Queue, ALL, KINDS};

/// Accumulate every possible three-clear order for one target. Merge
/// variants here even if the identities of the clearing pieces differ.
#[derive(Default, Clone, Copy)]
pub(crate) struct SpinOrders {
    // after[b] contains all first clearers that must follow b in a
    // queue defeating *every* known order that clears later with b.
    after: [u8; KINDS],
}

impl SpinOrders {
    /// Add one possible order of three distinct P7 kinds (IOTSZJL indices).
    #[cfg(test)]
    fn add(&mut self, [a, b, c]: [usize; 3]) {
        assert!(a < KINDS && b < KINDS && c < KINDS && a != b && b != c && a != c);
        self.after[b] |= 1 << a;
        self.after[c] |= 1 << a;
    }

    /// Fold one full-bag geometry relation. Edges are supplied by a
    /// backward pass: every retained edge already has a suffix to ALL.
    /// Unreachable prefixes must still be ignored. An overapproximation
    /// of the physical order language is safe for the negative test.
    pub(crate) fn include_suffix(&mut self, edges: &[u8; ALL + 1], cuts: &[u8; ALL + 1]) {
        debug_assert_eq!(cuts[ALL], 3);
        const START: u8 = (ALL + 1) as u8;
        let mut first = [0u8; ALL + 1];
        first[0] = START;
        for used in 0..ALL {
            let origins = first[used];
            if origins == 0 || cuts[used] == 3 {
                continue;
            }
            let mut choices = edges[used];
            while choices != 0 {
                let p = choices.trailing_zeros() as usize;
                choices &= choices - 1;
                let bit = 1u8 << p;
                let next = used | bit as usize;
                if cuts[used] == cuts[next] {
                    first[next] |= origins;
                } else if origins == START {
                    first[next] |= bit;
                } else {
                    self.after[p] |= origins;
                    first[next] |= origins;
                }
            }
        }
    }

    /// Return a concrete queue that defeats the accumulated orders. Only
    /// reject a field after adding all variants or a proven superset.
    /// A cycle means the projection passes, not that the field is universal.
    pub(crate) fn missing_queue(&self) -> Option<Queue> {
        let mut remaining = ALL as u8;
        let mut queue = [0; KINDS];
        for next in queue.iter_mut().rev() {
            let p = (0..KINDS).find(|&p| {
                remaining & (1 << p) != 0 && self.after[p] & remaining == 0
            })?;
            *next = p;
            remaining &= !(1 << p);
        }
        Some(queue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{direct, kind, permutations, E, H};
    use clearra_core_domain::piece::piece_kind::PieceKind;
    use clearra_supply::{execution_automaton::piece_tag, hold_automaton::HoldAutomatonState};

    const TRIPLES: usize = KINDS * (KINDS - 1) * (KINDS - 2) / 6;

    // Independent oracle. Keep the order of every lock, including visits
    // to the same hold state with different histories. Triple labels A,B,C
    // here refer to draw order, not piece indices or the clearing order.
    fn walk(
        draws: &[PieceKind; KINDS],
        state: HoldAutomatonState,
        depth: usize,
        positions: &mut Queue,
        triples: &[[usize; 3]],
        masks: &mut [[u8; TRIPLES]; 2],
    ) {
        if depth == KINDS {
            let exit = if state.hold_empty { E } else { H };
            for (mask, &[a, b, c]) in masks[exit].iter_mut().zip(triples) {
                let (x, y, z) = (positions[a], positions[b], positions[c]);
                // ABC, ACB, BAC, BCA, CAB, CBA
                let rank = if x < y && x < z {
                    usize::from(z < y)
                } else if y < z {
                    2 + usize::from(z < x)
                } else {
                    4 + usize::from(y < x)
                };
                *mask |= 1 << rank;
            }
            return;
        }
        for (_, step) in direct::turns(draws, state, ALL).unwrap().into_iter().flatten() {
            let p = usize::from(piece_tag(step.used_piece)) - 1;
            positions[p] = depth;
            walk(draws, step.next_state, depth + 1, positions, triples, masks);
        }
    }

    #[test]
    fn every_p7_draw_and_named_triple_agrees_with_the_hold_projection() {
        let mut triples = Vec::with_capacity(TRIPLES);
        for q in permutations() {
            triples.clear();
            for i in 0..KINDS {
                for j in i + 1..KINDS {
                    for k in j + 1..KINDS {
                        triples.push([q[i], q[j], q[k]]);
                    }
                }
            }
            let draws = q.map(kind);
            for entry in [E, H] {
                let mut masks = [[0; TRIPLES]; 2];
                walk(
                    &draws, direct::initial(&draws, entry), 0,
                    &mut [0; KINDS], &triples, &mut masks,
                );
                assert_eq!(masks[E], [u8::from(entry == E); TRIPLES]);
                assert_eq!(masks[H], [0b001111; TRIPLES]);
            }
        }
    }

    #[test]
    fn a_common_last_clearer_is_sufficient_but_not_required_by_hold() {
        // Abstract supply examples only. A physical solution still needs
        // proof of every lock and queue at a common endpoint.
        let [a, b, c, d] = [2, 3, 4, 5];
        let mut v = SpinOrders::default();
        v.add([a, b, c]);
        v.add([b, a, c]);
        assert!(v.missing_queue().is_none());
        let mut rotated = SpinOrders::default();
        rotated.add([a, b, c]);
        rotated.add([b, c, a]);
        assert!(rotated.missing_queue().is_none());

        // With different spin identities two first choices can still
        // both be blocked. B,C before A,D defeats both assignments.
        let mut variants = SpinOrders::default();
        variants.add([a, b, c]);
        variants.add([d, b, c]);
        let bad = variants.missing_queue().unwrap();
        let at = |p| bad.iter().position(|&x| x == p).unwrap();
        assert!(at(b).max(at(c)) < at(a).min(at(d)));
        variants.add([b, a, d]);
        assert!(variants.missing_queue().is_none());
    }

    #[test]
    fn cycle_check_matches_all_fixed_triple_languages_and_mixed_variants() {
        // Compare Kahn's test against direct projection for every subset
        // of the six orders. The first set uses one fixed triple; the
        // second represents alternatives with different clearing kinds.
        let mut fixed_counts = [0; 2];
        for (fixed, universe) in [
            (true, [[2, 3, 4], [2, 4, 3], [3, 2, 4], [3, 4, 2], [4, 2, 3], [4, 3, 2]]),
            (false, [[2, 3, 4], [5, 3, 4], [4, 5, 6], [0, 2, 4], [6, 2, 0], [3, 2, 6]]),
        ] {
            for mask in 0usize..64 {
                let mut orders = SpinOrders::default();
                for (i, &order) in universe.iter().enumerate() {
                    if mask & (1 << i) != 0 {
                        orders.add(order);
                    }
                }
                let defeats_all = |q: &Queue| {
                    let mut at = [0; KINDS];
                    for (i, &p) in q.iter().enumerate() {
                        at[p] = i;
                    }
                    universe.iter().enumerate().all(|(i, &[a, b, c])| {
                        mask & (1 << i) == 0 || at[a] > at[b].max(at[c])
                    })
                };
                let bad = orders.missing_queue();
                assert_eq!(bad.is_some(), permutations().iter().any(defeats_all));
                if let Some(q) = bad {
                    assert!(defeats_all(&q));
                } else if fixed {
                    // ABC+BAC, ACB+CAB or BCA+CBA.
                    let has_v = [0b000101, 0b010010, 0b101000]
                        .iter().any(|&pair| mask & pair == pair);
                    fixed_counts[usize::from(has_v)] += 1;
                }
            }
        }
        assert_eq!(fixed_counts, [17, 37]);
    }

    #[test]
    fn suffix_projection_tracks_both_first_spinners_at_a_join() {
        let mut edges = [0u8; ALL + 1];
        let mut cuts = [0u8; ALL + 1];
        // First two clearers can be exchanged; non-clears occur
        // before, between, and after the three designated locks.
        for path in [[0, 2, 1, 3, 4, 5, 6], [0, 3, 1, 2, 4, 5, 6]] {
            let mut used = 0;
            for p in path {
                edges[used] |= 1 << p;
                used |= 1 << p;
                cuts[used] = (used & 0b101100usize).count_ones() as u8;
            }
        }
        let mut orders = SpinOrders::default();
        orders.include_suffix(&edges, &cuts);
        assert_eq!(orders.after[5], (1 << 2) | (1 << 3));
        assert!(orders.missing_queue().is_none());
        edges[1] &= !(1 << 3);
        let mut one_path = SpinOrders::default();
        one_path.include_suffix(&edges, &cuts);
        assert_eq!(one_path.after[5], 1 << 2);
        assert!(one_path.missing_queue().is_some());
    }
}
