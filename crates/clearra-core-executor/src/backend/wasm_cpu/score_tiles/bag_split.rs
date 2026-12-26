//! Exact 7+4 split for an empty Hold, ten locks, no projected draws.
//! First-bag prefix supports never depend on any draw from the second bag.
use clearra_core_domain::{execution_cancellation::ExecutionControl, piece::piece_kind::PieceKind};
use clearra_problem::SearchProblem;
use clearra_replay::ExactScoringExecutionGraph as Graph;
use clearra_scoring::{
    event::SpinDetector, model::ScoreModelEvaluator, profile::ScoreProfile, state::ScoreState,
};
use clearra_supply::execution_automaton::piece_tag;

pub const ROWS: usize = 2520;
pub const COLS: usize = 24;
pub const SECOND: usize = 840;
const ALL: u32 = (1 << COLS) - 1;

const FIRST: usize = ROWS * 2;
const COUNT: usize = FIRST * SECOND;
const EXPRESSION_ENDS: u64 = (1 << 6) | (1 << 10);
const INVALID: &str = "invalid_score_split_supply";
const ALLOCATION: &str = "score_split_allocation_failed";

fn reserved<T>(n: usize) -> Result<Vec<T>, &'static str> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| ALLOCATION)?;
    Ok(v)
}

fn filled<T: Clone>(n: usize, item: T) -> Result<Vec<T>, &'static str> {
    let mut v = reserved(n)?;
    v.resize(n, item);
    Ok(v)
}

#[derive(Clone, Default)]
pub struct Columns {
    // Each class expands to either one actual draw order or four choices
    // of the unused kind in the second bag.
    pub ranks: [[u16; 4]; COLS],
    pub copies: usize,
    by_depth: [[u32; 7]; 4],
    // A bit per feasible suffix, in ascending original rank. The copies
    // for one class may be interleaved with those of another class.
    positions: [u128; COLS],
    ordered: Vec<(u16, u8)>,
}

impl Columns {
    /// Visit (second bag rank, score lane) in original rank order. Preserve
    /// every copy so weighted floating-point accumulation is reproducible.
    #[inline]
    pub fn ranked_lanes(&self, mask: u32) -> impl Iterator<Item = (usize, usize)> + '_ {
        let mut lanes = mask & ALL;
        let mut positions = if self.copies == 1 {
            // Singleton classes were inserted in second-bag rank order.
            u128::from(lanes)
        } else {
            let mut bits = 0;
            while lanes != 0 {
                let j = lanes.trailing_zeros() as usize;
                lanes &= lanes - 1;
                bits |= self.positions[j];
            }
            bits
        };
        std::iter::from_fn(move || {
            if positions == 0 {
                return None;
            }
            let k = positions.trailing_zeros() as usize;
            positions &= positions - 1;
            let (rank, lane) = self.ordered[k];
            Some((usize::from(rank), usize::from(lane)))
        })
    }

    #[inline]
    pub fn lanes(&self, mask: u32) -> impl Iterator<Item = usize> + '_ {
        self.ranked_lanes(mask).map(|(_, lane)| lane)
    }
}

pub struct Split {
    pub first: Vec<[usize; 2]>,
    pub first_index: Vec<usize>,
    prefix_index: Vec<u16>,
    prefixes: Vec<[u16; 32]>,
    pub columns: Vec<Columns>,
    initial: ScoreState,
}

fn index(p: PieceKind) -> usize {
    usize::from(piece_tag(p) - 1)
}

impl Split {
    pub fn supports(problem: &SearchProblem) -> bool {
        let Some(u) = problem.piece_source().materialized_universe() else {
            return false;
        };
        let hold = problem.initial_hold();
        let supply = problem.supply();
        // A finite *p7*p4 expression ends at draw eleven. Its observable
        // prefixes coincide with the fresh seven-bag stream because no
        // terminal release, implicit draw or observation is projected.
        problem.exact_pieces() == Some(10)
            && problem.objective().score().requested()
            && !problem.objective().execution_constraints().requested()
            && !problem.solution_probability_policy().requested()
            && !problem
                .queue_observation_policy()
                .requires_observation_policy()
            && problem.rule_profile().verified_kick_profile().is_none()
            && hold.hold_empty()
            && hold.hold_piece().is_none()
            && hold.cursor() == 0
            && supply.hold_enabled()
            && !supply.projects_unplaced_lookahead()
            && !supply.projects_standard_bag_lookahead()
            && u.complete()
            && u.pattern_count() == COUNT
            && u.total_possible_pattern_count() == COUNT as u128
            && u.uniform_compact_source().is_some()
            && matches!(
                u.canonical_bag_permutations(),
                Some((11, 0 | EXPRESSION_ENDS))
            )
    }

    /// For examples with a statically selected 7+4 input. Product callers
    /// use try_new after checking supports and admitting the workspace.
    pub fn new(problem: &SearchProblem) -> Self {
        Self::try_new(problem).expect("valid 7+4 score problem")
    }

    pub fn try_new(problem: &SearchProblem) -> Result<Self, &'static str> {
        if !Self::supports(problem) {
            return Err(INVALID);
        }
        let u = problem
            .piece_source()
            .materialized_universe()
            .ok_or(INVALID)?;
        // Pairs (x,y) and (y,x) have exactly the same prefixes from lock 1 on.
        let mut first = reserved(ROWS)?;
        let mut first_index = filled(FIRST, usize::MAX)?;
        // Only 7! of the 7^6 base-seven keys have distinct digits.
        let mut prefix_index = filled(7usize.pow(6), u16::MAX)?;
        let mut prefixes = reserved(FIRST)?;
        let mut sizes = filled(FIRST, 0usize)?;
        let mut queue = reserved(11)?;
        let mut reverse = reserved(11)?;
        for a in 0..FIRST {
            u.write_sequence_at(a * SECOND, &mut queue);
            let x = index(queue[0]);
            let y = index(queue[1]);
            if x >= y {
                continue;
            }
            let other = (6 * y + x) * 120 + a % 120;
            u.write_sequence_at(other * SECOND, &mut reverse);
            if reverse[0] != queue[1] || reverse[1] != queue[0] || queue[2..7] != reverse[2..7] {
                return Err(INVALID);
            }
            first_index[a] = first.len();
            first_index[other] = first.len();
            // Pick one of the two available tokens at each step. With
            // distinct tokens every one of the 64 demand orders is unique.
            for choices in 0..64 {
                let mut spare = x;
                let mut key = 0;
                for i in 0..6 {
                    let draw = index(queue[i + 1]);
                    let played = if choices & (1 << i) == 0 {
                        std::mem::replace(&mut spare, draw)
                    } else {
                        draw
                    };
                    key = key * 7 + played;
                }
                if prefix_index[key] == u16::MAX {
                    if prefixes.len() == FIRST {
                        return Err(INVALID);
                    }
                    prefix_index[key] = prefixes.len() as u16;
                    prefixes.push([u16::MAX; 32]);
                }
                let slot = usize::from(prefix_index[key]);
                *prefixes[slot].get_mut(sizes[slot]).ok_or(INVALID)? = first.len() as u16;
                sizes[slot] += 1;
            }
            first.push([a, other]);
        }
        if first.len() != ROWS
            || first_index.iter().any(|&x| x >= ROWS)
            || sizes.iter().any(|&n| n != 32)
        {
            return Err(INVALID);
        }
        let mut suffixes = reserved(SECOND)?;
        for b in 0..SECOND {
            u.write_sequence_at(b, &mut queue);
            let kinds: [usize; 4] = std::array::from_fn(|j| index(queue[7 + j]));
            let supplied = kinds.iter().fold(0usize, |s, &p| s | (1 << p));
            suffixes.push((kinds, supplied));
        }
        let mut columns = filled(128, Columns::default())?;
        for (d, col) in columns.iter_mut().enumerate() {
            if !(3..=4).contains(&d.count_ones()) {
                continue;
            }
            col.copies = if d.count_ones() == 3 { 4 } else { 1 };
            col.ordered = reserved(COLS * col.copies)?;
            let mut classes = reserved(COLS)?;
            let mut sizes = [0; COLS];
            for (b, &(k, supplied)) in suffixes.iter().enumerate() {
                if supplied & d != d {
                    continue;
                }
                let key = k.map(|p| if d & (1 << p) == 0 { 7 } else { p });
                let lane = if let Some(lane) = classes.iter().position(|q| q == &key) {
                    lane
                } else {
                    let lane = classes.len();
                    if lane == COLS {
                        return Err(INVALID);
                    }
                    classes.push(key);
                    for (j, &p) in key.iter().enumerate() {
                        if p != 7 {
                            for row in &mut col.by_depth[j..] {
                                row[p] |= 1 << lane;
                            }
                        }
                    }
                    lane
                };
                if sizes[lane] >= col.copies {
                    return Err(INVALID);
                }
                col.ranks[lane][sizes[lane]] = b as u16;
                col.positions[lane] |= 1u128 << col.ordered.len();
                col.ordered.push((b as u16, lane as u8));
                sizes[lane] += 1;
            }
            if sizes != [col.copies; COLS] {
                return Err(INVALID);
            }
        }
        Ok(Self {
            first,
            first_index,
            prefix_index,
            prefixes,
            columns,
            initial: ScoreState::default()
                .with_b2b_chain(problem.objective().score().initial_b2b()),
        })
    }
}

#[derive(Clone, Copy, Default)]
pub struct Value {
    pub score: u16,
    pub attack: u16,
}
impl Value {
    fn from_state(s: ScoreState) -> Result<Self, &'static str> {
        // Zero denotes failure even in the presence of a legal zero score.
        Ok(Self {
            score: u16::try_from(s.score())
                .ok()
                .and_then(|s| s.checked_add(1))
                .ok_or("score overflow")?,
            attack: u16::try_from(s.attack()).map_err(|_| "attack overflow")?,
        })
    }
}
type Row = [Value; COLS];
#[derive(Clone, Copy)]
struct Tail {
    node: u32,
    combo: u16,
    b2b: bool,
    values: Row,
    active: u32,
}

pub struct Board {
    pub scores: Vec<Row>,
    pub active: Vec<u32>,
    pub touched: Vec<usize>,
    pub doubles: usize,
    tails: Vec<Option<Tail>>,
}
impl Default for Board {
    fn default() -> Self {
        Self::new()
    }
}
impl Board {
    pub fn new() -> Self {
        Self::try_new().expect("7+4 score board workspace")
    }

    pub fn try_new() -> Result<Self, &'static str> {
        Ok(Self {
            scores: filled(ROWS, [Value::default(); COLS])?,
            active: filled(ROWS, 0)?,
            touched: reserved(ROWS)?,
            doubles: 0,
            tails: filled(1024, None)?,
        })
    }
    pub fn solve(
        &mut self,
        split: &Split,
        graph: &Graph,
        profile: &ScoreProfile,
        control: &ExecutionControl,
    ) -> Result<(), &'static str> {
        if control.is_cancelled() {
            return Err("cancelled");
        }
        for a in self.touched.drain(..) {
            self.scores[a].fill(Value::default());
            self.active[a] = 0;
        }
        if graph.node_count() > 1024 || graph.identity().placement_count() != 10 {
            return Err("unexpected P7P4 graph size");
        }
        self.tails[..graph.node_count()].fill(None);
        let mut seen = 0;
        let mut d = 0;
        for i in 0..10 {
            let piece = graph
                .identity()
                .placement(i)
                .ok_or("missing score placement")?
                .piece();
            let bit = 1 << index(piece);
            if d & bit != 0 {
                return Err("third copy in P7P4");
            }
            d |= seen & bit;
            seen |= bit;
        }
        self.doubles = d;
        let ctx = Context {
            graph,
            profile,
            split,
            control,
            col: &split.columns[d],
        };
        if ctx.col.copies == 0 {
            return Err("incompatible bag inventory");
        }
        self.prefix(&ctx, graph.root(), 0, 0, 0, split.initial)?;
        if self.touched.is_empty() {
            return Err("verified identity without successful score");
        }
        Ok(())
    }
    fn prefix(
        &mut self,
        c: &Context<'_>,
        node: u32,
        depth: usize,
        seen: usize,
        key: usize,
        state: ScoreState,
    ) -> Result<(), &'static str> {
        if depth == 6 {
            if c.control.is_cancelled() {
                return Err("cancelled");
            }
            // At the cut the unused kind is fixed by the subset. Scoring
            // increments only depend on the node, combo and B2B activity.
            let slot = self
                .tails
                .get_mut(node as usize)
                .filter(|_| (node as usize) < c.graph.node_count())
                .ok_or("invalid score node")?;
            let combo = state.combo().combo();
            let b2b = state.b2b_active();
            if slot.is_none_or(|t| (t.node, t.combo, t.b2b) != (node, combo, b2b)) {
                let mut tail = Tail {
                    node,
                    combo,
                    b2b,
                    values: [Value::default(); COLS],
                    active: 0,
                };
                let initial = ScoreState::default()
                    .with_combo(state.combo())
                    .with_b2b_active(b2b);
                c.suffix(node, 6, seen, initial, ALL, &mut tail)?;
                *slot = Some(tail);
            }
            let t = slot.as_ref().unwrap();
            if t.active == 0 {
                return Ok(());
            }
            let add = u16::try_from(state.score()).map_err(|_| "score overflow")?;
            let attack = u16::try_from(state.attack()).map_err(|_| "attack overflow")?;
            let slot = usize::from(c.split.prefix_index[key]);
            for &a in &c.split.prefixes[slot] {
                let a = usize::from(a);
                if self.active[a] == 0 {
                    self.touched.push(a)
                }
                self.active[a] |= t.active;
                let row = &mut self.scores[a];
                let mut bits = t.active;
                while bits != 0 {
                    let j = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let score = add.checked_add(t.values[j].score).ok_or("score overflow")?;
                    // Traversal follows the graph's original edge order. The
                    // first equal score supplies the informational attack.
                    if score > row[j].score {
                        row[j] = Value {
                            score,
                            attack: attack
                                .checked_add(t.values[j].attack)
                                .ok_or("attack overflow")?,
                        };
                    }
                }
            }
            return Ok(());
        }
        let mut prev = None;
        for &e in c.edges(node)? {
            let p = index(e.piece());
            if seen & (1 << p) != 0 {
                continue;
            }
            let next = c.step(e, state, depth);
            if prev.replace((e.to(), next)) == Some((e.to(), next)) {
                continue;
            }
            self.prefix(c, e.to(), depth + 1, seen | (1 << p), key * 7 + p, next)?;
        }
        Ok(())
    }
}

struct Context<'a> {
    graph: &'a Graph,
    profile: &'a ScoreProfile,
    split: &'a Split,
    control: &'a ExecutionControl,
    col: &'a Columns,
}
impl Context<'_> {
    fn edges(&self, node: u32) -> Result<&[clearra_replay::ScoringExecutionEdge], &'static str> {
        let n = self.graph.node(node).ok_or("missing scoring node")?;
        if n.accepting() {
            return Err("early terminal");
        }
        self.graph
            .checked_edges(n)
            .ok_or("invalid scoring edge range")
    }
    fn step(
        &self,
        e: clearra_replay::ScoringExecutionEdge,
        state: ScoreState,
        depth: usize,
    ) -> ScoreState {
        ScoreModelEvaluator::evaluate_classified_lock(
            self.profile,
            state,
            depth,
            e.cleared_lines(),
            e.perfect_clear(),
            SpinDetector::detect_scoring_edge_with_profile(e, self.profile.spin_profile()),
        )
    }
    fn suffix(
        &self,
        node: u32,
        depth: usize,
        seen: usize,
        state: ScoreState,
        mask: u32,
        out: &mut Tail,
    ) -> Result<(), &'static str> {
        if depth == 10 {
            if !self.graph.node(node).is_some_and(|n| n.accepting()) {
                return Err("invalid depth");
            }
            let v = Value::from_state(state)?;
            let mut bits = mask;
            out.active |= bits;
            while bits != 0 {
                let j = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if v.score > out.values[j].score {
                    out.values[j] = v
                }
            }
            return Ok(());
        }
        let mut prev = None;
        for &e in self.edges(node)? {
            let p = index(e.piece());
            // The first copy was present in the complete first bag. A
            // repeated kind requires its second draw by this very lock.
            let bits = if seen & (1 << p) == 0 {
                mask
            } else {
                mask & self.col.by_depth[depth - 6][p]
            };
            if bits == 0 {
                continue;
            }
            let next = self.step(e, state, depth);
            if prev.replace((e.to(), next)) == Some((e.to(), next)) {
                continue;
            }
            self.suffix(e.to(), depth + 1, seen | (1 << p), next, bits, out)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clearra_objectives::policy::objective_policy::ObjectivePolicy;
    use clearra_pc_graph::request::{
        PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow, SupplyWindowSize,
    };
    use clearra_problem::ProblemCompiler;
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

    fn scenario(queue: PcQueueInput) -> PcScenarioQuery {
        PcScenarioQuery::new(
            PcScenarioBoard::standard_10(4, 0),
            queue,
            PieceWindow::new(10),
        )
        .with_allow_hold(true)
        .with_exact_pieces(Some(10))
        .with_supply_window_size(SupplyWindowSize::new(11))
        .with_min_remaining_queue(0)
        .with_retained_trace_limit(1)
        .with_objective(
            ObjectivePolicy::all()
                .with_score_summary()
                .with_initial_b2b(7),
        )
    }

    #[test]
    fn score_split_accepts_equivalent_bag_sources_and_restores_rank_order() {
        let canonical = scenario(PcQueueInput::standard_7_bag());
        let expression = scenario(PcQueueInput::pattern_expression(
            QueuePatternExpression::parse("P7P4", COUNT).unwrap(),
        ));
        for query in [canonical, expression] {
            let problem = ProblemCompiler::compile_scenario_pc(&query).unwrap();
            let split = Split::try_new(&problem).unwrap();
            assert_eq!(split.initial.b2b_chain(), 7);
            assert_eq!(split.first_index.len(), FIRST);
            for rank in 0..FIRST {
                assert!(split.first[split.first_index[rank]].contains(&rank));
            }
            for col in split.columns.iter().filter(|c| c.copies != 0) {
                for mask in [0, 1, 1 << (COLS - 1), 0x55_aa_55, ALL] {
                    let mut expected = Vec::new();
                    for (lane, ranks) in col.ranks.iter().enumerate() {
                        if mask & (1 << lane) != 0 {
                            expected.extend(
                                ranks[..col.copies]
                                    .iter()
                                    .map(|&rank| (usize::from(rank), lane)),
                            );
                        }
                    }
                    expected.sort_unstable();
                    assert_eq!(col.ranked_lanes(mask).collect::<Vec<_>>(), expected);
                    assert!(col.lanes(mask).eq(expected.iter().map(|&(_, lane)| lane)));
                }
            }
        }
    }

    #[test]
    fn score_split_requires_empty_enabled_hold_and_an_actual_eleventh_draw() {
        let base = scenario(PcQueueInput::standard_7_bag());
        for query in [
            base.clone().with_allow_hold(false),
            base.clone().with_hold_piece(Some(PieceKind::I)),
            base.with_supply_window_size(SupplyWindowSize::new(10)),
        ] {
            let problem = ProblemCompiler::compile_scenario_pc(&query).unwrap();
            assert!(!Split::supports(&problem));
            assert!(matches!(Split::try_new(&problem), Err(INVALID)));
        }
    }
}
