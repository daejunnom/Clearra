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

#[derive(Clone, Default)]
pub struct Columns {
    // Each class expands to either one actual draw order or four choices
    // of the unused kind in the second bag.
    pub ranks: [[u16; 4]; COLS],
    pub copies: usize,
    by_depth: [[u32; 7]; 4],
}
pub struct Split {
    pub first: Vec<[usize; 2]>,
    prefixes: Vec<[u16; 32]>,
    pub columns: Vec<Columns>,
}
fn index(p: PieceKind) -> usize {
    usize::from(piece_tag(p) - 1)
}

impl Split {
    pub fn new(problem: &SearchProblem) -> Self {
        let u = problem.piece_source().materialized_universe().unwrap();
        assert_eq!(u.canonical_bag_permutations(), Some((11, 0)));
        assert_eq!(u.pattern_count(), 5040 * SECOND);
        assert!(problem.supply().hold_enabled() && problem.initial_hold().hold_empty());
        assert!(
            !problem.supply().projects_unplaced_lookahead()
                && !problem.supply().projects_standard_bag_lookahead()
        );
        // Pairs (x,y) and (y,x) have exactly the same prefixes from lock 1 on.
        let mut first = Vec::new();
        let mut prefixes = vec![[u16::MAX; 32]; 7usize.pow(6)];
        let mut sizes = vec![0usize; prefixes.len()];
        for a in 0..5040 {
            let queue = u.sequence_at(a * SECOND);
            let x = index(queue[0]);
            let y = index(queue[1]);
            if x >= y {
                continue;
            }
            let other = (6 * y + x) * 120 + a % 120;
            let reverse = u.sequence_at(other * SECOND);
            assert!(
                reverse[0] == queue[1] && reverse[1] == queue[0] && queue[2..7] == reverse[2..7]
            );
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
                prefixes[key][sizes[key]] = first.len() as u16;
                sizes[key] += 1;
            }
            first.push([a, other]);
        }
        assert_eq!(first.len(), ROWS);
        assert_eq!(sizes.iter().filter(|&&s| s == 32).count(), 5040);
        let mut columns = vec![Columns::default(); 128];
        for (d, col) in columns.iter_mut().enumerate() {
            if !(3..=4).contains(&d.count_ones()) {
                continue;
            }
            let mut classes = Vec::new();
            let mut sizes = [0; COLS];
            for b in 0..SECOND {
                let q = u.sequence_at(b);
                let k: [usize; 4] = std::array::from_fn(|j| index(q[7 + j]));
                if k.iter().fold(0, |s, &p| s | (1 << p)) & d != d {
                    continue;
                }
                let key = k.map(|p| if d & (1 << p) == 0 { 7 } else { p });
                let lane = classes.iter().position(|q| q == &key).unwrap_or_else(|| {
                    classes.push(key);
                    classes.len() - 1
                });
                col.ranks[lane][sizes[lane]] = b as u16;
                sizes[lane] += 1;
                for (j, &p) in key.iter().enumerate() {
                    if p != 7 {
                        for row in &mut col.by_depth[j..] {
                            row[p] |= 1 << lane;
                        }
                    }
                }
            }
            col.copies = if d.count_ones() == 3 { 4 } else { 1 };
            assert_eq!(sizes, [col.copies; COLS]);
        }
        Self {
            first,
            prefixes,
            columns,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Value {
    pub score: u16,
    pub attack: u16,
}
impl Value {
    fn from_state(s: ScoreState) -> Self {
        // Zero denotes failure even in the presence of a legal zero score.
        Self {
            score: u16::try_from(s.score() + 1).unwrap(),
            attack: u16::try_from(s.attack()).unwrap(),
        }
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
impl Board {
    pub fn new() -> Self {
        Self {
            scores: vec![[Value::default(); COLS]; ROWS],
            active: vec![0; ROWS],
            touched: Vec::with_capacity(ROWS),
            doubles: 0,
            tails: vec![None; 1024],
        }
    }
    pub fn solve(
        &mut self,
        split: &Split,
        graph: &Graph,
        profile: &ScoreProfile,
        control: &ExecutionControl,
    ) -> Result<(), &'static str> {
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
            let bit = 1 << index(graph.identity().placement(i).unwrap().piece());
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
        self.prefix(&ctx, graph.root(), 0, 0, 0, ScoreState::default())?;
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
            let slot = &mut self.tails[node as usize];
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
            for &a in &c.split.prefixes[key] {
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
            let v = Value::from_state(state);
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
