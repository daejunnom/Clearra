//! Discover common post-clear fields. Every universal field has a witness
//! in any chosen seed sequence. Stream those witnesses and try to refute each
//! one; never reject the descendants of a refuted intermediate board.
pub(crate) mod distributed;
mod one_bag;
mod spin_sequence;
use spin_sequence::Need;
pub(super) use spin_sequence::PendingSpin;
#[cfg(test)]
mod p7_profile;
use super::discovery_target::{cells, FirstLocks, Target};
use super::*;
use crate::{
    ForwardGuarantee, ForwardGuaranteeKind as Kind, ForwardGuaranteeReport, ForwardPieceSource,
};
use clearra_core_domain::{
    board::standard_pc_board::Board256Mask,
    parallel_work::{try_for_each_chunk, ParallelWorkError},
};
use one_bag::OneBag;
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
    // Only the full one-bag proof may use these geometric tests. Actual
    // movement always uses the request's kick profile. A no-clear path
    // cannot break B2B, irrespective of the line-clear policy.
    fn empty_symmetric(self) -> bool {
        self.mirror && self.config.board.is_empty()
    }
    fn reverse(self, board: ForwardBoard) -> ForwardBoard {
        ForwardBoard::from_mask(
            Board256Mask::from_words(board.words())
                .mirrored_horizontally(10, self.config.height.into())
                .expect("validated field"),
        )
    }
    fn orientations(self, board: ForwardBoard) -> [ForwardBoard; 2] {
        let other = if self.mirror {
            self.reverse(board)
        } else {
            board
        };
        [board.min(other), board.max(other)]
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

// After t locks, exactly d=(|B|+4t-|F|)/10 rows were deleted.
// Each old row is either removed or survives intact inside a target row.
// Bit k says that exactly k of the rows already scanned were removed.
fn embeds(board: ForwardBoard, target: ForwardBoard, remaining: usize, all: bool) -> bool {
    let b = cells(board);
    let f = cells(target);
    if b + 4 * remaining < f || !(b + 4 * remaining - f).is_multiple_of(2) {
        return false;
    }
    let mut t = remaining;
    // All feasible depths differ by five. More deletions only relax
    // this subsequence condition; freshly added rows can also disappear.
    while !(b + 4 * t - f).is_multiple_of(10) {
        if all || t <= 1 || b + 4 * (t - 1) < f {
            return false;
        }
        t -= 1;
    }
    let d = (b + 4 * t - f) / 10;
    if d == 0 {
        return board
            .words()
            .into_iter()
            .zip(target.words())
            .all(|(x, y)| x & !y == 0);
    }
    let height = board.occupied_height_10();
    if d >= usize::from(height) {
        return true;
    }
    let mask = (1u32 << (d + 1)) - 1;
    let mut states = 1u32;
    for y in 0..height {
        let r = board.row_10(y);
        let mut next = (states << 1) & mask;
        while states != 0 {
            let bit = states.isolate_lowest_one();
            states ^= bit;
            if r & !target.row_10(y - bit.trailing_zeros() as u8) == 0 {
                next |= bit;
            }
        }
        if next == 0 {
            return false;
        }
        states = next;
    }
    true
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
    #[cfg(test)]
    skip_spin_bounds: bool,
    sequence: Arc<[Need]>,
    metrics: Metrics,
}
impl Engine {
    fn new(plan: Plan) -> Result<Self, ForwardSearchError> {
        Ok(Self {
            reach: ReachabilityWorkspace::new(plan.config.height, plan.config.rule_profile)
                .map_err(ForwardSearchError::UnsupportedRuleProfile)?,
            locks: Default::default(),
            suffix: None,
            #[cfg(test)]
            skip_spin_bounds: false,
            sequence: Arc::default(),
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
        matched: usize,
    ) -> Result<(), ForwardSearchError> {
        self.metrics.visited += 1;
        actions.clear();
        let mut config = plan.config;
        let pending = self.sequence.get(matched);
        #[cfg(test)]
        let pending = pending.filter(|_| !self.skip_spin_bounds);
        let needed = self.sequence.len() - matched;
        if pending.is_some_and(|goal| {
            !goal.possible(config, q, key, needed)
                || (!config.hold_enabled
                    && q.len() <= 10
                    && !spin_sequence::ordered_supply(
                        &self.sequence[matched..],
                        &q[key.cursor as usize - 1..],
                        cells(key.board),
                    ))
        }) {
            return Ok(());
        }
        // A zero threshold keeps *every* legal lock, including no-clear
        // moves. Test the event before folding equal child states.
        if plan.condition.kind == Kind::Build {
            config.mode = ForwardSearchMode::DamageAtLeast(0);
        }
        // Five locks without a clear leave exactly the active piece
        // and either the held piece or the last draw. Plan both orders.
        // With six locks use the matching row of the same plan.
        let mut allowed = None;
        // The opening planner only rejects no-clear finishes. When a
        // clear is still required, the spin preimage is stronger.
        if target.is_none() && key.cursor >= 6 && pending.is_none_or(|s| s.rows == 0) {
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
            pending.map(|goal| PendingSpin {
                step: goal.step,
                forced: q.len() - key.cursor as usize + 1 + usize::from(key.hold.is_some())
                    == needed,
            }),
        )?;
        actions.reverse();
        Ok(())
    }
}

#[derive(Default)]
struct Walk {
    queue: Vec<PieceKind>,
    stack: Vec<Vec<ExpandedAction>>,
    free: Vec<Vec<ExpandedAction>>,
    path: Vec<ForwardPathStep>,
    progress: Vec<usize>,
    seen: HashSet<(StateKey, u32)>,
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
        self.path.clear();
        self.progress.clear();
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
        engine.expand(plan, &self.queue, key, state, control, &mut a, target, 0)?;
        self.pending = a.len();
        self.stack.push(a);
        Ok(())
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
        let matched = if engine.sequence.is_empty() {
            0
        } else {
            self.progress.truncate(self.path.len());
            let mut pos = self.progress.last().copied().unwrap_or(0);
            if let (Some(need), Some((piece, mini))) = (engine.sequence.get(pos), step.spin()) {
                pos += usize::from(need.step.matches(SpinEvent::new(
                    piece,
                    mini,
                    step.cleared_lines(),
                )));
            }
            self.progress.push(pos);
            pos
        };
        let hit = matched == engine.sequence.len()
            && plan.accepts(&step, self.path.len() + 1 == self.queue.len())
            && target.is_none_or(|t| t.pair.contains(&board));
        self.path.push(step);
        if hit && (target.is_some() || plan.config.representative_per_queue) {
            return Ok(Step::Found(board));
        }
        if let Some((key, state)) = child {
            let left = self.queue.len() - self.path.len();
            let plausible = target.is_none_or(|t| {
                if t.compiled() {
                    return true;
                }
                let [a, b] = t.pair;
                embeds(board, a, left, plan.condition.all_locks)
                    || (a != b && embeds(board, b, left, plan.condition.all_locks))
            });
            // Eviction only causes recomputation. No later event can
            // distinguish equal damage histories, or equal build prefixes.
            // The objectives are mutually exclusive, so reuse this key slot.
            if self.seen.len() >= 65536 {
                self.seen.clear();
            }
            let score = if plan.condition.kind == Kind::Damage {
                state.total_damage()
            } else {
                matched as u32
            };
            if plausible && self.seen.insert((key, score)) {
                let mut a = self.free.pop().unwrap_or_default();
                engine.expand(
                    plan,
                    &self.queue,
                    key,
                    state,
                    control,
                    &mut a,
                    target,
                    matched,
                )?;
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
    next: usize,
}

// Every member can play the projected order by storing the first T and
// emptying hold at the end. A successful prefix of that order is a proof
// for the entire group. A different witness proves only its own input.
struct GroupEntry {
    index: usize,
    end: usize,
    projected: [PieceKind; 7],
}
#[derive(Default)]
struct Proof {
    sequence: Arc<[Need]>,
    bag: Option<OneBag>,
    order: Vec<GroupEntry>,
    first: FirstLocks,
}
fn compile_proof(
    plan: Plan,
    query: &ForwardSearchQuery,
    sequence: Arc<[Need]>,
    control: &ExecutionControl,
    reach: &mut ReachabilityWorkspace,
) -> Result<Arc<Proof>, ForwardSearchError> {
    let source = query.piece_source();
    let len = source.sequence_len();
    if len > 7 || !(3..=65536).contains(&plan.total) {
        return Ok(Arc::new(Proof {
            sequence,
            ..Proof::default()
        }));
    }
    let mut first = FirstLocks::default();
    if let Some(mut bag) = OneBag::compile(plan, source, &mut first, control)? {
        bag.sequence = Arc::clone(&sequence);
        first.compile(plan.config, reach);
        return Ok(Arc::new(Proof {
            sequence,
            bag: Some(bag),
            first,
            order: Vec::new(),
        }));
    }
    let mut order = Vec::new();
    for index in 0..plan.total {
        if index == plan.seed_index {
            continue;
        }
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled);
        }
        let q = source.sequence_at(index);
        first.add_input(&q, plan.config.hold_enabled);
        if !plan.config.hold_enabled {
            continue;
        }
        let mut projected = [PieceKind::I; 7];
        projected[..len].copy_from_slice(&q);
        let pos = q.iter().position(|&p| p == PieceKind::T).unwrap_or(len);
        projected[pos..len].rotate_left(usize::from(pos < len));
        // Try disparate prefixes early. This is a permutation only:
        // always compare all projected pieces before skipping an input.
        let rank = projected
            .iter()
            .fold(0u32, |n, &p| n * 7 + u32::from(p.as_ascii() as u8));
        order.push((rank.wrapping_mul(0x9e3779b9), projected, pos, index));
    }
    order.sort_unstable();
    let mut entries = Vec::with_capacity(order.len());
    for group in order.chunk_by(|a, b| a.1 == b.1) {
        let end = entries.len() + group.len();
        entries.extend(group.iter().map(|&(_, projected, _, index)| GroupEntry {
            index,
            end,
            projected,
        }));
    }
    first.compile(plan.config, reach);
    Ok(Arc::new(Proof {
        sequence,
        bag: None,
        order: entries,
        first,
    }))
}
pub(super) struct Discovery {
    plan: Plan,
    engine: Engine,
    seed: Walk,
    probe: Walk,
    proof: Arc<Proof>,
    missing: one_bag::Missing,
    solver: Option<Box<one_bag::tiling::Solver>>,
    check: Option<Check>,
    failed: HashSet<ForwardBoard>,
    fields: Fields,
    completed: Option<ForwardSearchReport>,
}
impl Discovery {
    fn prepare(
        query: &ForwardSearchQuery,
        control: &ExecutionControl,
    ) -> Result<Self, ForwardSearchError> {
        let mut plan = Plan::new(query, control)?;
        let sequence = spin_sequence::compile(query);
        spin_sequence::choose_seed(&mut plan, query.piece_source(), &sequence, control)?;
        let mut engine = Engine::new(plan)?;
        let proof = compile_proof(plan, query, sequence, control, &mut engine.reach)?;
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
        engine.sequence = Arc::clone(&proof.sequence);
        if proof.bag.is_some() && plan.empty_symmetric() {
            engine.suffix = Some(one_bag::opening::Suffix::new());
        }
        Self {
            plan,
            engine,
            seed: Walk::default(),
            probe: Walk::default(),
            proof,
            missing: OneBag::missing(),
            solver: None,
            check: None,
            failed: HashSet::new(),
            fields: Fields::new(),
            completed: None,
        }
    }
    fn refuted(&mut self, key: ForwardBoard) {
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
                    if let Some(bag) = &self.proof.bag {
                        bag.prove(&mut self.missing, &self.probe.path);
                    } else if let Some(entry) = self.proof.order.get(check.next) {
                        let path = &self.probe.path;
                        if path
                            .iter()
                            .map(ForwardPathStep::piece)
                            .eq(entry.projected[..path.len()].iter().copied())
                        {
                            check.next = entry.end;
                        } else {
                            check.next += 1;
                        }
                    } else {
                        check.next += 1;
                    }
                }
            }
        } else {
            match self.seed.step(self.plan, None, &mut self.engine, control)? {
                Step::End => return Ok(true),
                Step::Pending => return Ok(false),
                Step::Found(b) => {
                    let count = cells(b);
                    if self.proof.bag.is_some()
                        && self.plan.config.board.is_empty()
                        && one_bag::impossible(count)
                    {
                        return Ok(false);
                    }
                    let pair = self.plan.orientations(b);
                    if self.failed.contains(&pair[0]) || self.fields.contains_key(&pair[0]) {
                        return Ok(false);
                    }
                    let frame = if self.proof.bag.is_some() && self.plan.empty_symmetric() {
                        one_bag::tiling::frame(b, count)
                    } else {
                        None
                    };
                    // A prefix may have bypassed suffix pruning. In that
                    // case stop() computes the necessary condition directly.
                    if let (Some(bits), Some(suffix)) = (frame, &self.engine.suffix) {
                        if count == 24 && !suffix.stop(bits) {
                            self.refuted(pair[0]);
                            return Ok(false);
                        }
                    }
                    let target = Target::new(
                        pair,
                        self.plan.config,
                        self.seed.queue.len(),
                        self.plan.condition.kind == Kind::Damage,
                    );
                    // The exact tiling proof already checks first locks.
                    if frame.is_none() && !self.proof.first.possible(&target) {
                        return Ok(false);
                    }
                    if let Some(bag) = &self.proof.bag {
                        // The seed path retains every original score event.
                        if let Some(bits) = frame {
                            let solver = self
                                .solver
                                .get_or_insert_with(|| Box::new(one_bag::tiling::Solver::new()));
                            let accepted =
                                solver.accepts(bag, &mut self.engine.reach, bits, control)?;
                            self.engine
                                .metrics
                                .merge(std::mem::take(&mut solver.metrics));
                            if !accepted {
                                self.refuted(pair[0]);
                                return Ok(false);
                            }
                            self.missing.fill(0);
                        } else {
                            self.missing = OneBag::missing();
                            bag.prove(&mut self.missing, &self.seed.path);
                        }
                    }
                    self.check = Some(Check { target, next: 0 });
                }
            }
        }
        let check = self.check.as_ref().unwrap();
        let next = if let Some(bag) = &self.proof.bag {
            bag.next(&self.missing)
        } else if check.next < self.plan.total - 1 {
            Some(if let Some(entry) = self.proof.order.get(check.next) {
                entry.index
            } else {
                let offset = check.next + 1;
                self.plan
                    .seed_index
                    .checked_sub(offset)
                    .unwrap_or_else(|| self.plan.total - (offset - self.plan.seed_index))
            })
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
            let step = self.seed.path.last().unwrap();
            let spin = step.spin();
            let group =
                spin.map(|_| spin_group(self.plan.config.spin_profile, step.piece().as_ascii()));
            let mut out = ForwardSearchOutcome::new(
                0,
                self.plan.seed_index as u32,
                self.seed.queue.clone(),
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
            self.fields.insert(check.target.pair[0], out);
            self.check = None;
        }
        Ok(false)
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

/// Each task owns one seed lock. The first worker prepares the plan and
/// reduces completed partitions. The caller never performs search work.
pub fn discover_guaranteed_fields(
    query: ForwardSearchQuery,
    control: &ExecutionControl,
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
            let roots: Vec<_> = d
                .seed
                .stack
                .pop()
                .unwrap()
                .into_iter()
                .rev()
                .map(|a| Mutex::new(Some(a)))
                .collect();
            let gathered = Mutex::new((
                Metrics::default(),
                BTreeMap::<ForwardBoard, (usize, ForwardSearchOutcome)>::new(),
            ));
            // One private job per actual participant, reused across root
            // claims. Sample active roots independently of possible capacity.
            let activity = Mutex::new((0usize, 0usize));
            try_for_each_chunk(
                control,
                roots.len(),
                1,
                || Discovery::empty(d.plan, Arc::clone(&d.proof)),
                |job, range| {
                    for i in range {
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
                        job.run_root(&query, a, control)?;
                        let mut g = gathered.lock().unwrap();
                        g.0.merge(std::mem::take(&mut job.engine.metrics));
                        for (k, v) in std::mem::take(&mut job.fields) {
                            use std::collections::btree_map::Entry;
                            match g.1.entry(k) {
                                Entry::Vacant(e) => {
                                    e.insert((i, v));
                                }
                                Entry::Occupied(mut e) if i < e.get().0 => {
                                    e.insert((i, v));
                                }
                                _ => {}
                            }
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
            let values = fields.into_values().map(|(_, outcome)| outcome);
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
                        source.to_vec(),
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
    fn symmetry_requires_both_field_and_entire_queue_universe() {
        for (pattern, b, mirror, found) in [
            ("[JL]", 0, "either", true),
            ("J", 0, "fixed", true),
            ("[JO]", 0, "fixed", false),
            ("[JL]", 1, "fixed", false),
            ("[IO]", 0, "either", false),
        ] {
            let r = compare(request(
                pattern,
                b,
                ForwardSearchMode::MaximumDamage,
                Kind::Build,
                true,
            ));
            assert_eq!(r.guarantee().unwrap().mirror, mirror);
            assert_eq!(!r.outcomes().is_empty(), found, "{pattern} {b}");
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
    fn partial_stops_are_distinct_and_real_double_counts() {
        let mode = ForwardSearchMode::MaximumDamage;
        let within = compare(request("OI;OT", 1, mode, Kind::Build, false));
        assert!(within.outcomes().iter().any(|o| o.path().len() == 1));
        assert!(compare(request("OI;OT", 1, mode, Kind::Build, true))
            .outcomes()
            .iter()
            .all(|o| o.path().len() == 2));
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

#[cfg(test)]
mod spin_tests;
