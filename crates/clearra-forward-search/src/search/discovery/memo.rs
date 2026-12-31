//! A target's verdict depends on the complete request and its canonical
//! post-clear board. The representative depends on the packet's DFS order.
//! Share verdicts and the prior existence of a better-ranked witness.
//! Only the ordinary rank reduction decides which witness to publish.
use super::{cells, ForwardBoard, Kind, Plan};
use std::sync::{Mutex, OnceLock};

const BUCKET_BITS: usize = 12;
const BUCKETS: usize = 1 << BUCKET_BITS;

#[derive(Default)]
pub(super) struct Memo {
    // Multi-queue builds always admit PC. Other keys need enough cells
    // for two deletions to fit this request's cell budget.
    largest: Option<usize>,
    pc: Mutex<Entry>,
    other: OnceLock<Vec<Mutex<Entry>>>,
}

#[derive(Default)]
enum Entry {
    #[default]
    Vacant,
    Checking(ForwardBoard, usize),
    Done(ForwardBoard, bool),
    RetiredBefore(ForwardBoard, usize),
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Decision {
    Check(Ticket),
    EarlierPacket,
    Known(bool),
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Ticket(usize);

impl Memo {
    pub(super) fn new(plan: Plan, len: usize) -> Self {
        // Reuse proofs when multiple deletions may cause different
        // placements to coalesce. Keep the hot shallow geometry path
        // free of synchronization. An overestimate only admits more keys.
        let largest = if plan.condition.kind == Kind::Build {
            Some(
                cells(plan.config.board)
                    .saturating_add(len.saturating_mul(4))
                    .saturating_sub(20),
            )
        } else {
            None
        };
        Self {
            largest,
            ..Self::default()
        }
    }

    #[inline]
    pub(super) fn admits(&self, count: usize) -> bool {
        self.largest.is_some_and(|limit| count <= limit)
    }

    fn bucket(board: ForwardBoard) -> usize {
        if board.is_empty() {
            return BUCKETS;
        }
        let [a, b, c, d] = board.words();
        let hash = a ^ b.rotate_left(13) ^ c.rotate_left(29) ^ d.rotate_left(47);
        (hash.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - BUCKET_BITS)) as usize
    }

    fn slot(&self, index: usize) -> &Mutex<Entry> {
        if index == BUCKETS {
            return &self.pc;
        }
        &self
            .other
            .get_or_init(|| (0..BUCKETS).map(|_| Mutex::default()).collect())[index]
    }

    // A worker may receive a delayed lower-ranked task after seeing the
    // hint. It can reuse the proof, but must emit its own witness then.
    pub(super) fn retired_before(&self, board: ForwardBoard, rank: usize) {
        *self.slot(Self::bucket(board)).lock().unwrap() = Entry::RetiredBefore(board, rank);
    }

    // The lock protects one table entry, never the search itself. A later
    // native packet can pass an earlier owner's stop: either that owner
    // supplies a better witness, it refutes the field, or the whole request
    // aborts. An earlier packet cannot yield its witness to a later one.
    pub(super) fn lookup(&self, board: ForwardBoard, rank: usize) -> Decision {
        let index = Self::bucket(board);
        let mut slot = self.slot(index).lock().unwrap();
        match *slot {
            Entry::Done(key, verdict) if key == board => Decision::Known(verdict),
            Entry::RetiredBefore(key, cutoff) if key == board => {
                if rank >= cutoff {
                    Decision::EarlierPacket
                } else {
                    Decision::Known(true)
                }
            }
            Entry::Checking(key, owner) if key == board && owner < rank => Decision::EarlierPacket,
            _ => {
                *slot = Entry::Checking(board, rank);
                Decision::Check(Ticket(index))
            }
        }
    }

    // A collision evicts a hint, never the ongoing proof. Compare all 240
    // board bits before consuming or replacing a verdict. If the owner's
    // slot was reclaimed the packet still produces its ordinary result.
    pub(super) fn finish(&self, Ticket(index): Ticket, board: ForwardBoard, verdict: bool) {
        let mut slot = self.slot(index).lock().unwrap();
        if let Entry::Checking(key, _) = *slot {
            if key == board {
                *slot = Entry::Done(board, verdict);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Discovery, ForwardGuarantee, ForwardPieceSource, ForwardSearchMode, ForwardSearchQuery,
        RuleProfileId, SpinProfileId,
    };
    use super::*;
    use clearra_core_domain::{
        board::standard_pc_board::Board256Mask,
        execution_cancellation::{CancellationToken, ExecutionControl},
    };
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

    fn check(memo: &Memo, key: ForwardBoard, rank: usize) -> Ticket {
        let Decision::Check(ticket) = memo.lookup(key, rank) else {
            panic!("a new proof is required");
        };
        ticket
    }

    #[test]
    fn pending_only_dominates_later_ranks_and_empty_target_is_retained() {
        let memo = Memo::default();
        let pc = ForwardBoard::EMPTY;
        let late = check(&memo, pc, 7);
        assert_eq!(memo.lookup(pc, 8), Decision::EarlierPacket);
        let early = check(&memo, pc, 2);
        assert_eq!(memo.lookup(pc, 4), Decision::EarlierPacket);
        memo.finish(late, pc, true);
        assert_eq!(memo.lookup(pc, 1), Decision::Known(true));
        memo.finish(early, pc, true);
        assert!(memo.other.get().is_none());
        for field in 1..=BUCKETS as u64 + 1 {
            let key = ForwardBoard::from_words([field, 0, 0, 0]);
            memo.finish(check(&memo, key, 0), key, false);
        }
        assert_eq!(memo.other.get().unwrap().len(), BUCKETS);
        assert_eq!(memo.lookup(pc, 0), Decision::Known(true));
    }

    #[test]
    fn retired_witness_does_not_hide_a_delayed_earlier_rank_or_a_colliding_board() {
        let memo = Memo::default();
        let low = ForwardBoard::from_words([1 << 47, 0, 0, 0]);
        let high = ForwardBoard::from_words([0, 0, 0, 1]);
        memo.retired_before(low, 42);
        assert_eq!(memo.lookup(low, 42), Decision::EarlierPacket);
        assert_eq!(memo.lookup(low, 43), Decision::EarlierPacket);
        assert_eq!(memo.lookup(low, 41), Decision::Known(true));
        check(&memo, high, 43);
        check(&memo, low, 44);
    }

    #[test]
    fn stale_owner_cannot_overwrite_a_colliding_wide_target() {
        let memo = Memo::default();
        let low = ForwardBoard::from_words([1 << 47, 0, 0, 0]);
        let high = ForwardBoard::from_words([0, 0, 0, 1]);
        assert_eq!(Memo::bucket(low), Memo::bucket(high));
        let stale = check(&memo, low, 0);
        let current = check(&memo, high, 1);
        memo.finish(stale, low, true);
        memo.finish(current, high, false);
        assert_eq!(memo.lookup(high, 0), Decision::Known(false));
        let next = check(&memo, low, 1);
        memo.finish(next, low, true);
        assert_eq!(memo.lookup(low, 0), Decision::Known(true));
        check(&memo, high, 2);
    }

    fn query() -> ForwardSearchQuery {
        // I fills the gap above a supported bottom, O fills both right
        // gaps. O first deletes the bottom, then I clears the survivor.
        ForwardSearchQuery::new_with_source(
            Board256Mask::from_words([0xff | (0xf0 << 10), 0, 0, 0]),
            4,
            ForwardPieceSource::pattern(QueuePatternExpression::parse("[IO]!", 2).unwrap()),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            ForwardSearchMode::MaximumDamage,
        )
        .with_guarantee(ForwardGuarantee {
            kind: Kind::Build,
            all_locks: false,
        })
    }

    #[test]
    fn replaying_a_packet_reuses_the_verdict_and_rebuilds_the_witness() {
        let query = query();
        let control = ExecutionControl::default();
        let mut job = Discovery::new(&query, &control).unwrap();
        job.packet_rank = Some(0);
        assert!(job.proof.memo.admits(0));
        assert!(!job.proof.memo.admits(1));
        while !job.tick(&query, &control).unwrap() {}
        assert!(job.fields.contains_key(&ForwardBoard::EMPTY));
        assert_eq!(
            job.proof.memo.lookup(ForwardBoard::EMPTY, 1),
            Decision::Known(true)
        );
        let expected = std::mem::take(&mut job.fields);
        let first = std::mem::take(&mut job.engine.metrics);
        job.failed.clear();
        let plan = job.plan;
        job.seed
            .start(
                query.piece_source().sequence_at(plan.seed_index),
                None,
                plan,
                &mut job.engine,
                &control,
            )
            .unwrap();
        while !job.tick(&query, &control).unwrap() {}
        assert_eq!(expected, job.fields);
        assert!(job.engine.metrics.visited < first.visited);
    }

    #[test]
    fn cancelled_request_never_exports_a_pending_decision_to_a_new_request() {
        let query = query();
        let token = CancellationToken::new();
        let handle = token.handle();
        let control = ExecutionControl::new(token);
        let mut job = Discovery::new(&query, &control).unwrap();
        job.packet_rank = Some(1);
        while job.claim.is_none() {
            assert!(!job.tick(&query, &control).unwrap());
        }
        handle.cancel();
        assert_eq!(
            job.tick(&query, &control),
            Err(super::super::ForwardSearchError::Cancelled)
        );
        let fresh = Discovery::new(&query, &ExecutionControl::default()).unwrap();
        check(&fresh.proof.memo, ForwardBoard::EMPTY, 2);
    }
}
