//! Discover common post-clear fields. Every universal field has a witness
//! in any chosen seed sequence. Stream those witnesses and try to refute each
//! one; never reject the descendants of a refuted intermediate board.
pub(crate) mod distributed;
mod line_budget;
mod memo;
mod one_bag;
mod orders;
#[cfg(test)]
mod p7_profile;
use super::discovery_target::{cells, FirstLocks, Target};
use super::*;
use crate::{
    ForwardGuarantee, ForwardGuaranteeKind as Kind, ForwardGuaranteeReport, ForwardPieceSource,
};
#[cfg(test)]
use clearra_core_domain::board::standard_pc_board::Board256Mask;
use clearra_core_domain::parallel_work::{try_for_each_chunk, ParallelWorkError};
use line_budget::LineBudget;
pub(super) use line_budget::LockFilter;
use one_bag::OneBag;
use orders::Orders;
use std::sync::{Arc, Mutex};

fn closed(
    source: &ForwardPieceSource,
    control: &ExecutionControl,
) -> Result<bool, ForwardSearchError> {
    match source {
        ForwardPieceSource::FixedQueue(q) => Ok(
            clearra_supply::queue::queue_pattern_expression::fixed_sequence_is_mirror_symmetric(q),
        ),
        ForwardPieceSource::Pattern(expr) => expr
            .try_is_mirror_closed(|| control.is_cancelled())
            .ok_or(ForwardSearchError::Cancelled),
    }
}

#[derive(Clone, Copy)]
struct Plan {
    config: ForwardSearchConfig,
    condition: ForwardGuarantee,
    mirror: bool,
    total: usize,
    seed_index: usize,
    budget: LineBudget,
}
impl Plan {
    fn new(
        query: &ForwardSearchQuery,
        control: &ExecutionControl,
    ) -> Result<Self, ForwardSearchError> {
        validate_query(query)?;
        let mut config = ForwardSearchConfig::from_query(query);
        config.representative_per_queue = false;
        let Some(condition) = query.guarantee() else {
            return Err(ForwardSearchError::UnsupportedRuleProfile(
                "missing field guarantee",
            ));
        };
        if !matches!(
            (condition.kind, config.mode),
            (
                Kind::Build,
                ForwardSearchMode::MaximumDamage
                    | ForwardSearchMode::DamageAtLeast(_)
                    | ForwardSearchMode::SpinFinder(_)
            ) | (Kind::Damage, ForwardSearchMode::DamageAtLeast(1..))
                | (Kind::Spin, ForwardSearchMode::SpinFinder(_))
        ) {
            return Err(ForwardSearchError::UnsupportedRuleProfile(
                "incompatible field guarantee",
            ));
        }
        let mut plan = Self {
            config,
            condition,
            mirror: false,
            total: query.piece_source().pattern_count(),
            budget: LineBudget::new(query, config.board),
            seed_index: 0,
        };
        plan.mirror =
            plan.reverse(config.board) == config.board && closed(query.piece_source(), control)?;
        // A T-leading input constrains when hold can be used. Selecting
        // any actual input as seed is sound, even for a partial universe.
        let source = query.piece_source();
        if (2..=65536).contains(&plan.total)
            && source.sequence_len() <= 7
            && matches!(
                (condition.kind, config.mode),
                (Kind::Spin, ForwardSearchMode::SpinFinder(_))
                    | (Kind::Damage, ForwardSearchMode::DamageAtLeast(2..))
            )
            && bag::Bag::compile(config, &source.sequence_at(0), 0).is_some()
        {
            for i in 0..plan.total {
                if control.is_cancelled() {
                    return Err(ForwardSearchError::Cancelled);
                }
                if source.sequence_at(i).first() == Some(&PieceKind::T) {
                    plan.seed_index = i;
                    break;
                }
            }
        }
        Ok(plan)
    }
    fn reverse(self, board: ForwardBoard) -> ForwardBoard {
        debug_assert!(board.occupied_height_10() <= self.config.height);
        board.reflected_10()
    }
    fn orientations(self, board: ForwardBoard) -> [ForwardBoard; 2] {
        let other = if self.mirror {
            self.reverse(board)
        } else {
            board
        };
        [board.min(other), board.max(other)]
    }
    // Never discover targets here. Only prove an already witnessed PC
    // when the compact engine represents the entire stopping language.
    fn inverse_pc(
        self,
        source: &ForwardPieceSource,
        metrics: &mut Metrics,
        control: &ExecutionControl,
    ) -> Result<Option<bool>, ForwardSearchError> {
        // Projected products can have a small order table but millions
        // of raw ranks. Do not re-materialize their hidden suffixes.
        if self.condition.kind != Kind::Build
            || self.config.height != crate::FORWARD_BOARD_HEIGHT
            || self.total > orders::MAX_RANKS
        {
            return Ok(None);
        }
        let ForwardPieceSource::Pattern(supply) = source else {
            return Ok(None);
        };
        let preserve = (self.config.line_clear_policy
            == ForwardLineClearPolicy::PreserveBackToBack)
            .then_some(self.config.spin_profile);
        let proof = clearra_core_executor::prove_compact_pc(
            self.config.board.words(),
            supply,
            self.config.hold_enabled,
            self.config.rule_profile,
            preserve,
            control,
        );
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled);
        }
        Ok(proof.map(|(accepted, nodes, locks)| {
            metrics.visited += nodes;
            metrics.locks += locks;
            accepted
        }))
    }
    fn accepts(self, s: &ForwardPathStep, done: bool) -> bool {
        if self.condition.all_locks && !done {
            return false;
        }
        match (self.condition.kind, self.config.mode) {
            (Kind::Build, _) => true,
            (Kind::Damage, ForwardSearchMode::DamageAtLeast(goal)) => s.total_damage() >= goal,
            (Kind::Spin, ForwardSearchMode::SpinFinder(target)) => {
                s.spin().is_some_and(|(piece, mini)| {
                    spin_matches(target, SpinEvent::new(piece, mini, s.cleared_lines()))
                })
            }
            _ => false,
        }
    }
}

#[derive(Default)]
struct Metrics {
    visited: u64,
    locks: u64,
    peak: usize,
}
impl Metrics {
    fn merge(&mut self, m: Self) {
        self.visited += m.visited;
        self.locks += m.locks;
        self.peak = self.peak.max(m.peak);
    }
}
struct Engine {
    reach: ReachabilityWorkspace,
    locks: SeenLockOutcomes,
    // Enabled only after proving the full one-bag universe and rules.
    suffix: Option<one_bag::opening::Suffix>,
    metrics: Metrics,
}
impl Engine {
    fn new(plan: Plan) -> Result<Self, ForwardSearchError> {
        Ok(Self {
            reach: ReachabilityWorkspace::new(plan.config.height, plan.config.rule_profile)
                .map_err(ForwardSearchError::UnsupportedRuleProfile)?,
            locks: Default::default(),
            suffix: None,
            metrics: Default::default(),
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn expand(
        &mut self,
        plan: Plan,
        q: &[PieceKind],
        key: StateKey,
        state: TetrioDamageState,
        control: &ExecutionControl,
        actions: &mut Vec<ExpandedAction>,
        target: Option<&Target>,
    ) -> Result<(), ForwardSearchError> {
        self.metrics.visited += 1;
        actions.clear();
        let mut config = plan.config;
        // A zero threshold keeps *every* legal lock, including no-clear
        // moves. Test the event before folding equal child states.
        if plan.condition.kind == Kind::Build {
            config.mode = ForwardSearchMode::DamageAtLeast(0);
        }
        let mut allowed = None;
        let mut needs_lines = false;
        let mut line_filter = None;
        if target.is_none() && !matches!(plan.budget, LineBudget::Any) {
            let left = q.len() - key.cursor as usize + 1 + usize::from(key.hold.is_some());
            let Some(need) = plan.budget.remaining(key.board, left) else {
                return Ok(());
            };
            needs_lines = need > 0;
            let filter = LockFilter::new(plan, left, need);
            // A non-root final lock was already proved geometrically by
            // its parent's LockFilter::admits on the compacted board.
            // Keep the physical lock and spin check on this actual edge.
            if needs_lines && (left != 1 || q.len() == 1) && !filter.possible(key, q) {
                return Ok(());
            }
            line_filter = filter.for_locks();
        }
        // The no-clear suffix table cannot certify outstanding lines.
        // Once the budget is met we can reuse its normal two-lock plan.
        if target.is_none() && !needs_lines && key.cursor >= 6 {
            if let Some(suffix) = self.suffix.as_mut() {
                allowed = suffix.allowed(
                    key.board,
                    cells(key.board),
                    [key.active, key.hold.unwrap_or(q[6])],
                    !plan.condition.all_locks,
                );
                if allowed.is_some_and(|masks| masks.is_empty()) {
                    return Ok(());
                }
            }
        }
        self.metrics.locks += expand_locks::<true>(
            config,
            q,
            key,
            state,
            control,
            &mut self.reach,
            actions,
            &mut self.locks,
            target,
            allowed,
            line_filter,
        )?;
        actions.reverse();
        Ok(())
    }
}

// In a fixed seed after k locks, k+1 draws have supplied k pieces and
// exactly one survivor. The next draw (if present) is fixed by k. The
// survivor is the reserve after a store/swap, or the active piece when
// hold is empty, including the final automatic release. Either playable
// choice leaves the other piece as the next survivor. By induction the
// entire continuation language is determined by (field, k, survivor).
// This key is for pure build only: B2B preservation is an edge predicate.
// The first witness keeps its actual hold decisions and score counters.
#[derive(Default)]
struct SeedSuffixes {
    keys: HashSet<u128>,
    rank: Option<usize>,
}

impl SeedSuffixes {
    fn partition(&mut self, rank: Option<usize>) {
        // A worker may resume a different packet after a gap. Only fully
        // drained, strictly earlier packets can own a preferred witness.
        if !matches!((self.rank, rank), (Some(old), Some(new)) if old < new) {
            self.keys.clear();
        }
        self.rank = rank;
    }

    #[inline]
    fn insert(&mut self, state: StateKey, depth: usize) -> Option<bool> {
        // A first lock can be split between multiple packets. Only the
        // children of the second and later locks own their full suffix.
        let [lo, hi, c, d] = state.board.words();
        if depth < 2 || depth >= 8192 || c | d | (hi >> 48) != 0 {
            return None;
        }
        let survivor = state.hold.unwrap_or(state.active);
        let tag = (depth << 3) | crate::reachability::piece_index(survivor);
        let key = u128::from(lo) | (u128::from(hi) << 64) | ((tag as u128) << 112);
        if self.keys.len() >= 65536 {
            self.keys.clear();
        }
        Some(self.keys.insert(key))
    }
}

#[derive(Default)]
struct Walk {
    queue: Vec<PieceKind>,
    stack: Vec<Vec<ExpandedAction>>,
    free: Vec<Vec<ExpandedAction>>,
    path: Vec<ForwardPathStep>,
    seen: HashSet<(StateKey, u32)>,
    suffixes: SeedSuffixes,
    // Only the seed of a complete common-build traversal may discard
    // work owned by an earlier root (possibly on a different worker).
    commute_hold: bool,
    pending: usize,
}
enum Step {
    Pending,
    Found(ForwardBoard),
    End,
}
impl Walk {
    fn start(
        &mut self,
        q: Vec<PieceKind>,
        target: Option<&Target>,
        plan: Plan,
        engine: &mut Engine,
        control: &ExecutionControl,
    ) -> Result<(), ForwardSearchError> {
        self.free.append(&mut self.stack);
        self.seen.clear();
        self.suffixes.partition(None);
        self.path.clear();
        self.queue = q;
        let c = plan.config;
        let state = TetrioDamageState::new(c.initial_combo, c.initial_back_to_back);
        let key = StateKey {
            board: c.board,
            active: self.queue[0],
            cursor: 1,
            hold: None,
            combo: state.combo(),
            back_to_back: state.back_to_back(),
        };
        let mut a = self.free.pop().unwrap_or_default();
        engine.expand(plan, &self.queue, key, state, control, &mut a, target)?;
        self.pending = a.len();
        self.stack.push(a);
        Ok(())
    }
    // A was stored when B was played. Intervening non-hold locks leave
    // A in reserve until this swap. Try playing A before B instead.
    // After an initial store, the earlier order plays straight through.
    // After a swap it takes the old reserve, then swaps down the chain.
    // Identical choices can always use the active copy. At the join the
    // unread suffix and the two available pieces are identical.
    fn earlier_hold_order(
        &self,
        initial: ForwardBoard,
        step: &ForwardPathStep,
        reach: &mut ReachabilityWorkspace,
    ) -> bool {
        if step.hold_decision() != "swap"
            || step.cleared_lines() != 0
            || self.queue.len() - self.path.len() < 3
        {
            return false;
        }
        let Some(i) = self.path.iter().rposition(|s| s.hold_decision() != "none") else {
            return false;
        };
        let interval = &self.path[i..];
        if interval.iter().any(|s| s.cleared_lines() != 0) {
            return false;
        }
        let mut before = if i == 0 {
            initial
        } else {
            ForwardBoard::from_words(self.path[i - 1].board_after())
        };
        // The final union has no full row, so its subsets cannot clear
        // either. Check the actual kick table, including for the moved A.
        // No-clear edges cannot break B2B. An active source precedes every
        // hold source in DFS order, including across partition boundaries.
        for lock in std::iter::once(step).chain(interval) {
            let mask = ForwardBoard::from_words(lock.placement_mask());
            if !reach.can_replay_lock(before, lock.piece(), mask) {
                return false;
            }
            before = before.union(mask);
        }
        debug_assert_eq!(before.words(), step.board_after());
        true
    }

    fn step(
        &mut self,
        plan: Plan,
        target: Option<&Target>,
        engine: &mut Engine,
        control: &ExecutionControl,
    ) -> Result<Step, ForwardSearchError> {
        engine.metrics.peak = engine.metrics.peak.max(self.pending);
        let Some(top) = self.stack.last_mut() else {
            return Ok(Step::End);
        };
        let Some(action) = top.pop() else {
            self.free.push(self.stack.pop().unwrap());
            return Ok(Step::Pending);
        };
        self.pending -= 1;
        self.path.truncate(self.stack.len() - 1);
        let (board, step, child) = match action {
            ExpandedAction::Child {
                key,
                damage_state,
                step,
            } => (key.board, step, Some((key, damage_state))),
            ExpandedAction::DamageTerminal { board, step, .. }
            | ExpandedAction::Spin { board, step, .. } => (board, step, None),
            _ => unreachable!("discovery consumes raw legal locks"),
        };
        if self.commute_hold
            && target.is_none()
            && self.earlier_hold_order(plan.config.board, &step, &mut engine.reach)
        {
            return Ok(Step::Pending);
        }
        let hit = plan.accepts(&step, self.path.len() + 1 == self.queue.len())
            && plan.budget.accepts(board)
            && target.is_none_or(|t| t.pair.contains(&board));
        self.path.push(step);
        if hit && (target.is_some() || plan.config.representative_per_queue) {
            return Ok(Step::Found(board));
        }
        if let Some((key, state)) = child {
            let left = self.queue.len() - self.path.len();
            let plausible = target.is_none_or(|t| {
                // A no-clear continuation cannot add attack. A spin target
                // needs at least its requested lines on a single future lock.
                let required = match (plan.condition.kind, plan.config.mode) {
                    (Kind::Damage, ForwardSearchMode::DamageAtLeast(goal)) => {
                        usize::from(state.total_damage() < goal)
                    }
                    (Kind::Spin, ForwardSearchMode::SpinFinder(spin)) => {
                        usize::from(spin.lines().unwrap_or(0))
                    }
                    _ => 0,
                };
                if t.compiled() || plan.condition.kind == Kind::Build {
                    // The inverse-row filter already validated this lock.
                    // Avoid another popcount for pure build continuations.
                    return t.has_locks(left)
                        && (required == 0 || required == 1 && !t.no_more_clears(board));
                }
                let Some(d) = t.clear_budget(board, left) else {
                    return false;
                };
                if d < required {
                    return false;
                }
                // More deletions only relax the row embedding condition.
                t.embeds(board, d)
            });
            if !plausible {
                return Ok(Step::Pending);
            }
            // Eviction only causes recomputation. No later event can
            // distinguish histories with this same state and cumulative damage.
            if self.seen.len() >= 65536 {
                self.seen.clear();
            }
            let score = if plan.condition.kind == Kind::Damage {
                state.total_damage()
            } else {
                0
            };
            // Build viability, including B2B preservation, is a predicate on
            // the current edge. Keep the original counters on the witness.
            let mut identity = key;
            if plan.condition.kind == Kind::Build && !plan.config.representative_per_queue {
                identity.combo = None;
                identity.back_to_back = None;
                // With an empty hold, active A plus next draw B can play
                // exactly the same future orders as active B, held A
                // with B already drawn. Either choice leaves the other
                // available alongside the next draw. Only canonicalize
                // the visited key, never the actual hold transcript.
                if plan.config.hold_enabled {
                    if identity.hold.is_none() {
                        if let Some(&next) = self.queue.get(identity.cursor as usize) {
                            identity.hold = Some(next);
                            identity.cursor += 1;
                        }
                    }
                    if let Some(held) = identity.hold.as_mut() {
                        if *held < identity.active {
                            std::mem::swap(held, &mut identity.active);
                        }
                    }
                }
            }
            let fresh = if self.commute_hold && target.is_none() {
                self.suffixes.insert(key, self.path.len())
            } else {
                None
            };
            if fresh.unwrap_or_else(|| self.seen.insert((identity, score))) {
                let mut a = self.free.pop().unwrap_or_default();
                engine.expand(plan, &self.queue, key, state, control, &mut a, target)?;
                self.pending += a.len();
                self.stack.push(a);
            }
        }
        Ok(if hit {
            Step::Found(board)
        } else {
            Step::Pending
        })
    }
}

type Fields = BTreeMap<ForwardBoard, ForwardSearchOutcome>;
struct Check {
    target: Target,
    // Streaming fallback only. Count ranks already proved, excluding seed.
    next: usize,
}

impl Check {
    fn rank(&self, plan: Plan) -> usize {
        let offset = self.next + 1;
        plan.seed_index
            .checked_sub(offset)
            .unwrap_or_else(|| plan.total - (offset - plan.seed_index))
    }
}

#[derive(Default)]
struct Proof {
    bag: Option<OneBag>,
    orders: Option<Orders>,
    first: FirstLocks,
    pc_lines: Option<usize>,
    memo: memo::Memo,
}

fn compile_proof(
    plan: Plan,
    source: &ForwardPieceSource,
    control: &ExecutionControl,
    reach: &mut ReachabilityWorkspace,
) -> Result<Arc<Proof>, ForwardSearchError> {
    if plan.total <= 1 {
        let mut proof = Proof::default();
        proof.pc_lines = proof
            .first
            .pc_lines(plan.config.board, source.sequence_len());
        return Ok(Arc::new(proof));
    }
    let mut first = FirstLocks::default();
    let bag = OneBag::compile(plan, source, &mut first, control)?;
    let orders = if bag.is_none() {
        Orders::compile(plan, source, &mut first, control)?
    } else {
        None
    };
    first.compile(plan.config, reach);
    let pc_lines = first.pc_lines(plan.config.board, source.sequence_len());
    let memo = memo::Memo::new(plan, source.sequence_len());
    Ok(Arc::new(Proof {
        bag,
        orders,
        first,
        pc_lines,
        memo,
    }))
}

pub(super) struct Discovery {
    plan: Plan,
    engine: Engine,
    seed: Walk,
    probe: Walk,
    proof: Arc<Proof>,
    missing: one_bag::Missing,
    uncovered: Vec<u64>,
    requirements: Vec<usize>,
    solver: Option<Box<one_bag::tiling::Solver>>,
    check: Option<Check>,
    packet_rank: Option<usize>,
    second_locks: Option<distributed::SecondLocks>,
    claim: Option<memo::Ticket>,
    failed: HashSet<ForwardBoard>,
    fields: Fields,
    // The seed is fixed across every partition handled by this job.
    report_queue: Option<Arc<[PieceKind]>>,
    completed: Option<ForwardSearchReport>,
}
impl Discovery {
    fn prepare(
        query: &ForwardSearchQuery,
        control: &ExecutionControl,
    ) -> Result<Self, ForwardSearchError> {
        let plan = Plan::new(query, control)?;
        let mut engine = Engine::new(plan)?;
        let proof = compile_proof(plan, query.piece_source(), control, &mut engine.reach)?;
        Ok(Self::with_engine(plan, proof, engine))
    }
    pub(super) fn new(
        query: &ForwardSearchQuery,
        control: &ExecutionControl,
    ) -> Result<Self, ForwardSearchError> {
        let mut d = Self::prepare(query, control)?;
        let plan = d.plan;
        d.seed.start(
            query.piece_source().sequence_at(plan.seed_index),
            None,
            plan,
            &mut d.engine,
            control,
        )?;
        Ok(d)
    }
    fn empty(plan: Plan, proof: Arc<Proof>) -> Result<Self, ForwardSearchError> {
        Ok(Self::with_engine(plan, proof, Engine::new(plan)?))
    }
    fn with_engine(plan: Plan, proof: Arc<Proof>, mut engine: Engine) -> Self {
        if let Some(bag) = &proof.bag {
            engine.suffix = bag.suffix();
        }
        Self {
            plan,
            engine,
            seed: Walk {
                commute_hold: plan.condition.kind == Kind::Build && plan.config.hold_enabled,
                ..Walk::default()
            },
            probe: Walk::default(),
            proof,
            missing: OneBag::missing(),
            uncovered: Vec::new(),
            requirements: Vec::new(),
            solver: None,
            check: None,
            packet_rank: None,
            second_locks: None,
            claim: None,
            failed: HashSet::new(),
            fields: Fields::new(),
            report_queue: None,
            completed: None,
        }
    }
    fn refuted(&mut self, key: ForwardBoard) {
        if let Some(ticket) = self.claim.take() {
            self.proof.memo.finish(ticket, key, false);
        }
        if self.failed.len() >= 65536 {
            self.failed.clear();
        }
        self.failed.insert(key);
    }
    fn tick(
        &mut self,
        query: &ForwardSearchQuery,
        control: &ExecutionControl,
    ) -> Result<bool, ForwardSearchError> {
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled);
        }
        if let Some(check) = &mut self.check {
            let key = check.target.pair[0];
            match self
                .probe
                .step(self.plan, Some(&check.target), &mut self.engine, control)?
            {
                Step::Pending => return Ok(false),
                Step::End => {
                    self.refuted(key);
                    self.check = None;
                    return Ok(false);
                }
                Step::Found(_) => {
                    let order = orders::constrained_order(self.plan.condition, &self.probe.path);
                    if let Some(bag) = &self.proof.bag {
                        bag.prove(&mut self.missing, order);
                    } else if let Some(orders) = &self.proof.orders {
                        orders.prove(
                            &mut self.uncovered,
                            order.iter().map(ForwardPathStep::piece),
                            &mut self.requirements,
                        );
                    } else {
                        let covered = orders::covered_backwards(
                            query.piece_source(),
                            check.rank(self.plan),
                            order.len(),
                            self.plan.config.hold_enabled,
                        );
                        check.next = check.next.saturating_add(covered);
                    }
                }
            }
        } else {
            match self.seed.step(self.plan, None, &mut self.engine, control)? {
                Step::End => return Ok(true),
                Step::Pending => return Ok(false),
                Step::Found(b) => {
                    let count = cells(b);
                    // This test only concerns the final empty field. A PC
                    // inside the queue is an ordinary state in Walk::step.
                    if count == 0
                        && self.plan.condition.kind == Kind::Build
                        && self.proof.pc_lines.is_none()
                    {
                        return Ok(false);
                    }
                    if self
                        .proof
                        .bag
                        .as_ref()
                        .is_some_and(|bag| bag.impossible_size(count))
                    {
                        return Ok(false);
                    }
                    let pair = self.plan.orientations(b);
                    if self.failed.contains(&pair[0]) || self.fields.contains_key(&pair[0]) {
                        return Ok(false);
                    }
                    // step() has already scheduled the descendants. Sharing
                    // this stop must never prune a continuation of the seed.
                    if let Some(rank) = self.packet_rank.filter(|_| self.proof.memo.admits(count)) {
                        debug_assert!(self.claim.is_none());
                        match self.proof.memo.lookup(pair[0], rank) {
                            memo::Decision::Check(ticket) => self.claim = Some(ticket),
                            memo::Decision::EarlierPacket => return Ok(false),
                            memo::Decision::Known(accepted) => {
                                if accepted {
                                    self.record(pair[0]);
                                } else {
                                    self.refuted(pair[0]);
                                }
                                return Ok(false);
                            }
                        }
                    }
                    let frame = self.proof.bag.as_ref().and_then(|bag| bag.frame(b, count));
                    // A prefix may have bypassed suffix pruning. In that
                    // case stop() computes the necessary condition directly.
                    if let (Some(bits), Some(suffix)) = (frame, &self.engine.suffix) {
                        if suffix.at_six(count) && !suffix.stop(bits) {
                            self.refuted(pair[0]);
                            return Ok(false);
                        }
                    }
                    if let (Some(bag), Some(bits)) = (&self.proof.bag, frame) {
                        // Every opening pair in the actual supply must have a
                        // legal first lock whose surviving rows fit one target
                        // orientation. Multi-clear covers used to bypass this
                        // necessary condition in the compact inverse solver.
                        if self.proof.first.needs_multi_check(
                            cells(self.plan.config.board),
                            count,
                            self.seed.queue.len(),
                        ) && !self.proof.first.possible(&Target::new(
                            pair,
                            self.plan.config,
                            self.seed.queue.len(),
                            false,
                        )) {
                            self.refuted(pair[0]);
                            return Ok(false);
                        }
                        // A successful exact cover has already proved every
                        // input. Never build a second target or start a probe.
                        let solver = self
                            .solver
                            .get_or_insert_with(|| Box::new(one_bag::tiling::Solver::new()));
                        let accepted = solver.accepts_or(
                            bag,
                            &mut self.engine.reach,
                            bits,
                            control,
                            self.proof.pc_lines,
                            |metrics| self.plan.inverse_pc(query.piece_source(), metrics, control),
                        )?;
                        self.engine
                            .metrics
                            .merge(std::mem::take(&mut solver.metrics));
                        if !accepted {
                            self.refuted(pair[0]);
                            return Ok(false);
                        }
                        self.record(pair[0]);
                        return Ok(false);
                    }
                    if self
                        .proof
                        .bag
                        .as_ref()
                        .is_some_and(|b1| !b1.possible_above_frame(b, count))
                    {
                        self.refuted(pair[0]);
                        return Ok(false);
                    }
                    let target = Target::new(
                        pair,
                        self.plan.config,
                        self.seed.queue.len(),
                        self.plan.condition.kind == Kind::Damage,
                    );
                    if !self.proof.first.possible(&target) {
                        if self.claim.is_some() {
                            self.refuted(pair[0]);
                        }
                        return Ok(false);
                    }
                    if let Some(bag) = &self.proof.bag {
                        if target
                            .one_clear_frames(self.plan.config.height)
                            .is_some_and(|frames| {
                                !one_bag::opening::single_cut_possible(
                                    self.plan.config.board,
                                    frames,
                                )
                            })
                        {
                            self.refuted(pair[0]);
                            return Ok(false);
                        }
                        self.missing = OneBag::missing();
                        bag.prove(
                            &mut self.missing,
                            orders::constrained_order(self.plan.condition, &self.seed.path),
                        );
                    } else if let Some(orders) = &self.proof.orders {
                        orders.reset(&mut self.uncovered);
                        orders.prove(
                            &mut self.uncovered,
                            orders::constrained_order(self.plan.condition, &self.seed.path)
                                .iter()
                                .map(ForwardPathStep::piece),
                            &mut self.requirements,
                        );
                        // A single supply word is cheaper to probe. Amortize
                        // PC compilation only over a larger residual set.
                        if count == 0
                            && self.proof.pc_lines.is_some()
                            && self.uncovered.iter().map(|w| w.count_ones()).sum::<u32>()
                                > u64::BITS
                        {
                            if let Some(accepted) = self.plan.inverse_pc(
                                query.piece_source(),
                                &mut self.engine.metrics,
                                control,
                            )? {
                                if accepted {
                                    self.record(pair[0]);
                                } else {
                                    self.refuted(pair[0]);
                                }
                                return Ok(false);
                            }
                        }
                    }
                    self.check = Some(Check { target, next: 0 });
                }
            }
        }
        let check = self.check.as_ref().unwrap();
        let next = if let Some(bag) = &self.proof.bag {
            bag.next(&self.missing)
        } else if let Some(orders) = &self.proof.orders {
            orders.next(&mut self.uncovered)
        } else if check.next < self.plan.total - 1 {
            Some(check.rank(self.plan))
        } else {
            None
        };
        if let Some(idx) = next {
            self.probe.start(
                query.piece_source().sequence_at(idx),
                Some(&check.target),
                self.plan,
                &mut self.engine,
                control,
            )?;
        } else {
            self.record(check.target.pair[0]);
            self.check = None;
        }
        Ok(false)
    }

    fn record(&mut self, field: ForwardBoard) {
        if let Some(ticket) = self.claim.take() {
            self.proof.memo.finish(ticket, field, true);
        }
        let step = self.seed.path.last().unwrap();
        let spin = step.spin();
        let group =
            spin.map(|_| spin_group(self.plan.config.spin_profile, step.piece().as_ascii()));
        let queue = self
            .report_queue
            .get_or_insert_with(|| Arc::from(self.seed.queue.as_slice()));
        let mut out = ForwardSearchOutcome::new(
            0,
            self.plan.seed_index as u32,
            Arc::clone(queue),
            group,
            step.board_after(),
            spin.map(|_| step.piece()),
            spin.is_some_and(|(_, mini)| mini),
            if spin.is_some() {
                step.cleared_lines()
            } else {
                0
            },
            None,
            step.total_damage(),
            self.seed.path.clone(),
        );
        out.mark_representative();
        self.fields.insert(field, out);
    }
    fn report(
        &self,
        workers: usize,
        fields: impl ExactSizeIterator<Item = ForwardSearchOutcome>,
    ) -> ForwardSearchReport {
        let covered_fields = fields.len();
        let mut outcomes = Vec::with_capacity(covered_fields);
        for (i, mut o) in fields.enumerate() {
            o.assign_id(i as u64 + 1);
            outcomes.push(o);
        }
        let m = &self.engine.metrics;
        let mut r = ForwardSearchReport::new(
            true,
            self.plan.config.board.words(),
            workers,
            m.visited,
            m.locks,
            m.peak,
            outcomes,
        );
        r.guarantee = Some(ForwardGuaranteeReport {
            kind: self.plan.condition.kind.as_str(),
            depth: if self.plan.condition.all_locks {
                "all"
            } else {
                "within"
            },
            mirror: if self.plan.mirror { "either" } else { "fixed" },
            total_patterns: self.plan.total,
            covered_fields,
        });
        r
    }
    pub(super) fn advance(
        &mut self,
        query: &ForwardSearchQuery,
        budget: usize,
        control: &ExecutionControl,
    ) -> Result<ForwardSearchAdvance, ForwardSearchError> {
        if let Some(report) = &self.completed {
            return Ok(ForwardSearchAdvance::Completed(report.clone()));
        }
        for _ in 0..budget.max(1) {
            match self.tick(query, control) {
                Ok(true) => {
                    let fields = std::mem::take(&mut self.fields);
                    let report = self.report(1, fields.into_values());
                    self.completed = Some(report.clone());
                    return Ok(ForwardSearchAdvance::Completed(report));
                }
                Ok(false) => {}
                Err(ForwardSearchError::Cancelled) => return Ok(ForwardSearchAdvance::Cancelled),
                Err(e) => return Err(e),
            }
        }
        control.report_progress("forward-search", self.engine.metrics.visited, None);
        Ok(ForwardSearchAdvance::Pending)
    }
}

fn parallel_error(e: ParallelWorkError<ForwardSearchError>) -> ForwardSearchError {
    match e {
        ParallelWorkError::Worker(err) => err,
        ParallelWorkError::Cancelled => ForwardSearchError::Cancelled,
        ParallelWorkError::ThreadSpawnFailed => {
            ForwardSearchError::UnsupportedRuleProfile("field worker spawn failed")
        }
        ParallelWorkError::WorkerPanicked => {
            ForwardSearchError::UnsupportedRuleProfile("field worker panicked")
        }
    }
}

/// Dispatch canonical DFS intervals. The caller never performs search work.
pub fn discover_guaranteed_fields(
    query: ForwardSearchQuery,
    control: &ExecutionControl,
) -> Result<ForwardSearchReport, ForwardSearchError> {
    dispatch_fields(
        query,
        control,
        #[cfg(test)]
        None,
    )
}

fn dispatch_fields(
    query: ForwardSearchQuery,
    control: &ExecutionControl,
    #[cfg(test)] window: Option<p7_profile::Window>,
) -> Result<ForwardSearchReport, ForwardSearchError> {
    let result = Mutex::new(None);
    try_for_each_chunk(
        control,
        1,
        1,
        || Ok(()),
        |_, _| {
            let sample = |active: usize| {
                control.report_progress(
                    "forward-search-workers",
                    active as u64,
                    Some(control.parallelism() as u64),
                );
            };
            sample(1);
            let mut d = Discovery::new(&query, control)?;
            let roots: Vec<_> = distributed::field_tasks(
                d.seed.stack.pop().unwrap(),
                d.seed.queue.len(),
                control.parallelism(),
            )
            .into_iter()
            .map(|a| Mutex::new(Some(a)))
            .collect();
            let gathered = Mutex::new((Metrics::default(), Fields::new()));
            let count = roots.len();
            #[cfg(test)]
            let count = window.map_or(count, |w| w.count);
            // One private job per actual participant, reused across root
            // claims. Sample active roots independently of possible capacity.
            let activity = Mutex::new((0usize, 0usize));
            try_for_each_chunk(
                control,
                count,
                1,
                || Discovery::empty(d.plan, Arc::clone(&d.proof)),
                |job, range| {
                    for i in range {
                        #[cfg(test)]
                        let i = window.map_or(i, |w| i * w.stride);
                        let a = roots[i].lock().unwrap().take().unwrap();
                        {
                            let mut counts = activity.lock().unwrap();
                            if job.seed.queue.is_empty() {
                                counts.1 += 1;
                                job.seed.queue.clone_from(&d.seed.queue);
                            }
                            counts.0 += 1;
                            sample(counts.0);
                        }
                        job.packet_rank = Some(i);
                        job.run_root(
                            &query,
                            a,
                            control,
                            #[cfg(test)]
                            window,
                        )?;
                        let mut g = gathered.lock().unwrap();
                        g.0.merge(std::mem::take(&mut job.engine.metrics));
                        for (k, v) in std::mem::take(&mut job.fields) {
                            distributed::merge_field(&mut g.1, i as u64, k, v);
                        }
                        control.report_progress("forward-search", g.0.visited, None);
                        drop(g);
                        let mut counts = activity.lock().unwrap();
                        counts.0 -= 1;
                        sample(counts.0);
                    }
                    Ok(())
                },
            )
            .map_err(parallel_error)?;
            sample(1);
            let workers = activity.into_inner().unwrap().1.max(1);
            let (m, fields) = gathered.into_inner().unwrap();
            d.engine.metrics.merge(m);
            // The merged map already has canonical field order. Move each
            // witness straight into the report without a second tree.
            let values = fields.into_values();
            result.lock().unwrap().replace(d.report(workers, values));
            sample(0);
            Ok(())
        },
    )
    .map_err(parallel_error)?;
    Ok(result.into_inner().unwrap().unwrap())
}

// At most 6! entries, scoped to a single request. Only proven four-point
// witnesses are shared. Never share misses or a queue's hold transcript.
pub(crate) type BagCache = std::sync::Arc<Mutex<BTreeMap<Vec<PieceKind>, Vec<ForwardPathStep>>>>;
pub(crate) fn bag_cache(c: ForwardSearchConfig) -> Option<BagCache> {
    (c.hold_enabled && c.representative_per_queue && c.board.is_empty() && !c.mode.is_ren())
        .then(BagCache::default)
}

// A representative request can stop as soon as a witness reaches a
// proved upper bound. Use the same resumable walk as field membership.
// Failure of the four-point probe never discards mini or non-T spins.
pub(super) struct Probe {
    walk: Walk,
    engine: Engine,
    plan: Plan,
    mode: ForwardSearchMode,
    goal: u32,
    deferred: Option<BagCache>,
    reused: bool,
}
impl Probe {
    pub(super) fn new(
        config: ForwardSearchConfig,
        queue: &[PieceKind],
        cache: Option<BagCache>,
        control: &ExecutionControl,
    ) -> Result<Option<Box<Self>>, ForwardSearchError> {
        if queue.len() != 7 || bag::Bag::compile(config, queue, 0).is_none() {
            return Ok(None);
        }
        let mode = config.mode;
        let pos = queue
            .iter()
            .position(|&p| p == PieceKind::T)
            .expect("distinct full bag");
        let cap = if config.hold_enabled || pos >= 5 {
            4
        } else if pos >= 3 {
            3
        } else {
            1
        };
        let (goal, all_locks) = match mode {
            ForwardSearchMode::MaximumDamage => (cap, false),
            ForwardSearchMode::DamageAtLeast(n) if n <= 4 => (cap.max(n), true),
            ForwardSearchMode::SpinFinder(s)
                if cap == 4 && s.matches_lines(2) && s.category() != ForwardSpinCategory::Other =>
            {
                (4, false)
            }
            _ => return Ok(None),
        };
        // Moving T to the end preserves the other six draws. It is a
        // legal subset of hold play, with at most one store and no swaps.
        let mut ordered = queue.to_vec();
        if cache.is_some() {
            ordered[pos..].rotate_left(1);
        }
        let plan = Plan {
            config: ForwardSearchConfig {
                hold_enabled: config.hold_enabled && cache.is_none(),
                mode: ForwardSearchMode::DamageAtLeast(goal),
                damage_floor: 0,
                ..config
            },
            condition: ForwardGuarantee {
                kind: Kind::Damage,
                all_locks,
            },
            mirror: false,
            total: 1,
            budget: LineBudget::Any,
            seed_index: 0,
        };
        let mut probe = Box::new(Self {
            walk: Walk::default(),
            engine: Engine::new(plan)?,
            plan,
            mode,
            goal,
            deferred: cache,
            reused: false,
        });
        if let Some(path) = probe
            .deferred
            .as_ref()
            .and_then(|cache| cache.lock().unwrap().get(&ordered).cloned())
        {
            probe.walk.path = path;
            probe.walk.queue = ordered;
            probe.reused = true;
        } else {
            probe
                .walk
                .start(ordered, None, plan, &mut probe.engine, control)?;
        }
        Ok(Some(probe))
    }
    pub(super) fn advance(
        &mut self,
        budget: usize,
        index: u32,
        source: &[PieceKind],
        control: &ExecutionControl,
    ) -> Result<Option<ForwardSearchAdvance>, ForwardSearchError> {
        for _ in 0..budget.max(1) {
            if control.is_cancelled() {
                return Ok(Some(ForwardSearchAdvance::Cancelled));
            }
            let step = if self.reused {
                Step::Found(ForwardBoard::from_words(
                    self.walk.path.last().unwrap().board_after(),
                ))
            } else {
                self.walk.step(self.plan, None, &mut self.engine, control)?
            };
            match step {
                Step::Pending => continue,
                Step::End => {
                    if self.deferred.take().is_some() {
                        // Failure in the subset proves nothing for general hold.
                        self.plan.config.hold_enabled = true;
                        self.walk.start(
                            source.to_vec(),
                            None,
                            self.plan,
                            &mut self.engine,
                            control,
                        )?;
                        continue;
                    }
                    let floor = match self.mode {
                        ForwardSearchMode::MaximumDamage => 1,
                        ForwardSearchMode::DamageAtLeast(n) => n,
                        _ => return Ok(None),
                    };
                    if self.goal <= floor {
                        return Ok(None);
                    }
                    self.goal -= 1;
                    self.plan.config.mode = ForwardSearchMode::DamageAtLeast(self.goal);
                    let queue = std::mem::take(&mut self.walk.queue);
                    self.walk
                        .start(queue, None, self.plan, &mut self.engine, control)?;
                }
                Step::Found(b) => {
                    if let Some(cache) = &self.deferred {
                        if !self.reused {
                            cache
                                .lock()
                                .unwrap()
                                .entry(self.walk.queue.clone())
                                .or_insert_with(|| self.walk.path.clone());
                        }
                        let pos = source.iter().position(|&p| p == PieceKind::T).unwrap();
                        if pos < 6 {
                            self.walk.path[pos].store_active();
                        }
                    }
                    let step = self.walk.path.last().unwrap();
                    let spin = matches!(self.mode, ForwardSearchMode::SpinFinder(_));
                    if spin && (step.spin() != Some(('T', false)) || step.cleared_lines() != 2) {
                        return Ok(None);
                    }
                    let mut out = ForwardSearchOutcome::new(
                        1,
                        index,
                        Arc::from(source),
                        spin.then(|| spin_group(self.plan.config.spin_profile, 'T')),
                        b.words(),
                        spin.then_some(PieceKind::T),
                        false,
                        if spin { 2 } else { 0 },
                        None,
                        step.total_damage(),
                        self.walk.path.clone(),
                    );
                    out.mark_representative();
                    let m = &self.engine.metrics;
                    return Ok(Some(ForwardSearchAdvance::Completed(
                        ForwardSearchReport::new(
                            true,
                            self.plan.config.board.words(),
                            1,
                            m.visited,
                            m.locks,
                            m.peak,
                            vec![out],
                        ),
                    )));
                }
            }
        }
        Ok(Some(ForwardSearchAdvance::Pending))
    }
    pub(super) fn work(&self) -> (u64, u64, usize) {
        let m = &self.engine.metrics;
        (m.visited, m.locks, m.peak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
    fn request(
        pattern: &str,
        board: u64,
        mode: ForwardSearchMode,
        kind: Kind,
        all_locks: bool,
    ) -> ForwardSearchQuery {
        ForwardSearchQuery::new_with_source(
            Board256Mask::from_words([board, 0, 0, 0]),
            4,
            ForwardPieceSource::pattern(QueuePatternExpression::parse(pattern, 5040).unwrap()),
            false,
            RuleProfileId::SrsPlus,
            SpinProfileId::AllMiniPlus,
            None,
            None,
            mode,
        )
        .with_guarantee(ForwardGuarantee { kind, all_locks })
    }
    fn compare(q: ForwardSearchQuery) -> ForwardSearchReport {
        let control = ExecutionControl::default().with_parallelism(9);
        let mut session = ForwardSearchSession::new(q.clone()).unwrap();
        let serial = loop {
            match session.advance(1, &control).unwrap() {
                ForwardSearchAdvance::Pending => continue,
                ForwardSearchAdvance::Completed(r) => break r,
                _ => panic!("unexpected cancellation"),
            }
        };
        let again = session.advance(1, &control).unwrap();
        assert_eq!(again, ForwardSearchAdvance::Completed(serial.clone()));
        let parallel = discover_guaranteed_fields(q, &control).unwrap();
        assert_eq!(serial.guarantee(), parallel.guarantee());
        assert_eq!(serial.outcomes(), parallel.outcomes());
        serial
    }
    #[test]
    fn guarantee_admission_requires_the_same_inventory_on_every_queue() {
        for (kind, mode) in [
            (Kind::Build, ForwardSearchMode::MaximumDamage),
            (Kind::Damage, ForwardSearchMode::DamageAtLeast(1)),
            (
                Kind::Spin,
                ForwardSearchMode::SpinFinder(ForwardSpinTarget::default()),
            ),
        ] {
            for all in [false, true] {
                for (input, valid) in [
                    ("P5", false),
                    ("P6", false),
                    ("P6I", false),
                    ("P7", true),
                    ("[IOSZ]!", true),
                    ("[IOSZ]3", false),
                    ("[IO]![SZ]!", true),
                    ("OI;OT", false),
                    ("IIO;IOI", true),
                    ("IIO;IOO", false),
                ] {
                    let q = request(input, 0, mode, kind, all);
                    let goal = q.guarantee();
                    assert_eq!(q.clone().with_forward_options(goal, false).is_ok(), valid);
                    assert_eq!(validate_query(&q).is_ok(), valid, "{input}");
                    if !valid {
                        assert!(ForwardSearchSession::new(q.clone()).is_err());
                        assert!(crate::ForwardParallelCoordinator::new(q, 2).is_err());
                    }
                }
            }
        }
    }

    #[test]
    fn symmetry_requires_both_field_and_entire_queue_universe() {
        for (pattern, b, mirror) in [
            ("[JL]!", 0, "either"),
            ("J", 0, "fixed"),
            ("[JO]!", 0, "fixed"),
            ("[JL]!", 1, "fixed"),
            ("[IO]!", 0, "either"),
        ] {
            let r = compare(request(
                pattern,
                b,
                ForwardSearchMode::MaximumDamage,
                Kind::Build,
                true,
            ));
            assert_eq!(r.guarantee().unwrap().mirror, mirror);
            // Both orders can place the two pieces side by side on the floor.
            assert!(!r.outcomes().is_empty(), "{pattern} {b}");
        }
    }
    #[test]
    fn all_queues_must_hit_the_same_post_clear_board_on_a_qualifying_path() {
        let q = request(
            "[IO]!",
            1,
            ForwardSearchMode::MaximumDamage,
            Kind::Build,
            true,
        );
        let fields = compare(q.clone());
        let mut expected = None;
        for i in 0..2 {
            let plain = ForwardSearchQuery::new(
                q.board(),
                q.height(),
                q.piece_source().sequence_at(i),
                false,
                q.rule_profile(),
                q.spin_profile(),
                None,
                None,
                ForwardSearchMode::DamageAtLeast(0),
            );
            let r = ForwardSearchSession::new(plain)
                .unwrap()
                .run_to_completion(&ExecutionControl::default())
                .unwrap();
            let set: HashSet<_> = r.outcomes().iter().map(|o| o.final_board()).collect();
            expected = Some(match expected {
                None => set,
                Some(prev) => &prev & &set,
            });
        }
        assert!(!fields.outcomes().is_empty());
        assert_eq!(
            fields
                .outcomes()
                .iter()
                .map(|o| o.final_board())
                .collect::<HashSet<_>>(),
            expected.unwrap()
        );
        assert!(compare(request(
            "[IO]!",
            1,
            ForwardSearchMode::DamageAtLeast(1),
            Kind::Damage,
            true
        ))
        .outcomes()
        .is_empty());
        let spin = compare(request(
            "T",
            5 | (1 << 20),
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::default()),
            Kind::Spin,
            false,
        ));
        assert!(!spin.outcomes().is_empty());
        assert!(spin
            .outcomes()
            .iter()
            .all(|o| o.path().last().unwrap().spin().is_some()));
    }
    #[test]
    fn partitions_reject_a_stale_prefix_even_with_a_matching_last_board() {
        let q = request("OI", 0, ForwardSearchMode::MaximumDamage, Kind::Build, true);
        let ctl = ExecutionControl::default();
        let mut coordinator = distributed::FieldPartitions::coordinator(&q, 2).unwrap();
        let mut old = Discovery::new(&q, &ctl).unwrap();
        old.plan.condition.all_locks = false;
        while old.fields.is_empty() {
            assert!(!old.tick(&q, &ctl).unwrap());
        }
        let fields = std::mem::take(&mut old.fields);
        let report = old.report(1, fields.into_values());
        assert_eq!(report.outcomes()[0].path().len(), 1);
        assert!(matches!(
            coordinator.merge(0, report, &ctl),
            Err(ForwardSearchError::UnsupportedRuleProfile(
                "field partition witness mismatch"
            ))
        ));
    }

    #[test]
    fn builds_consume_all_draws_and_damage_still_counts_a_real_double() {
        let mode = ForwardSearchMode::MaximumDamage;
        let within = compare(request("OIT;OTI", 1, mode, Kind::Build, false));
        assert_eq!(within.guarantee().unwrap().depth, "all");
        assert!(!within.outcomes().is_empty());
        assert!(within.outcomes().iter().all(|o| o.path().len() == 3));
        assert!(compare(request("OIT;OTI", 1, mode, Kind::Build, true))
            .outcomes()
            .iter()
            .all(|o| o.path().len() == 3));
        let full = 0b1111111100u64;
        let fields = compare(request(
            "O",
            full | (full << 10),
            ForwardSearchMode::DamageAtLeast(1),
            Kind::Damage,
            true,
        ));
        assert!(fields.outcomes().iter().any(|o| o.final_board() == [0; 4]));
    }
}

#[cfg(test)]
mod tests_equivalence;
