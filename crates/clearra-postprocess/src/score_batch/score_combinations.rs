//! Compile the score of a placed subset independently of queue membership.
//! Each suffix is a function of the combo on entry and two B2B intercepts.
//! Its support is a union of conjunctions of occurrence deadlines. At query
//! time only bit operations and first-winning assignments remain.
use super::{
    score_deadlines::{key, Deadlines},
    ExactScoreCellMaterializationError as Error, ExactScoringExecutionBatch,
    ExactScoringExecutionGraph, ExecutionControl, ScoreModelEvaluator, ScoreProfile, ScoreState,
    ScoringExecutionEdge, SpinDetector,
};
use clearra_scoring::event::SpinEvent;
use clearra_supply::execution_automaton::piece_tag;
use std::cmp::Reverse;

// A bounded optimization. If a graph has too many distinct expressions,
// retain the exact word evaluator rather than enumerating candidate orders.
const MAX_NODES: usize = 512;
const FORMS_PER_NODE: usize = 20;
const GATES_PER_NODE: usize = 32;
const _: () = assert!(MAX_NODES * GATES_PER_NODE < u16::MAX as usize);

#[derive(Clone, Copy, Default)]
struct Node {
    // Four bits per piece. Every path to this physical node must agree.
    counts: u32,
    spins: SpinMasks,
    depth: u8,
    reachable: bool,
    first: u16,
    end: u16,
}

// Coordinates are edge positions within one source board. A legal pose
// without either flag remains a normal placement. No flag is global to
// a piece or a footprint, and only actual pre-clear witnesses set bits.
#[derive(Clone, Copy, Default)]
struct SpinMasks {
    mini: u64,
    regular: u64,
}

impl SpinMasks {
    fn record(&mut self, index: usize, spin: Option<SpinEvent>) {
        if let Some(spin) = spin {
            if spin.is_mini() {
                self.mini |= 1 << index;
            } else {
                self.regular |= 1 << index;
            }
        }
    }

    fn event(self, index: usize, edge: ScoringExecutionEdge) -> Option<SpinEvent> {
        let bit = 1u64 << index;
        ((self.mini | self.regular) & bit != 0).then(|| {
            SpinEvent::new(
                edge.piece().as_ascii(),
                self.mini & bit != 0,
                edge.cleared_lines(),
            )
        })
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Gain {
    score: u64,
    attack: u32,
}

impl Gain {
    fn plus(self, rhs: Self) -> Self {
        Self {
            score: self.score.saturating_add(rhs.score),
            attack: self.attack.saturating_add(rhs.attack),
        }
    }

    fn times(self, count: u8) -> Self {
        Self {
            score: self.score.saturating_mul(u64::from(count)),
            attack: self.attack.saturating_mul(u32::from(count)),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Form {
    base: [Gain; 2],
    run: u8,
}

impl Form {
    // For equal support this earlier term wins ties, including those
    // caused by score saturation. Attack never breaks a score tie.
    fn dominates(self, later: Self) -> bool {
        self.run >= later.run && (0..2).all(|b| self.base[b].score >= later.base[b].score)
    }
}

#[derive(Clone, Copy)]
struct Lock {
    gain: [Gain; 2],
    next: [usize; 2],
    clear: bool,
}

impl Lock {
    fn new(
        profile: &ScoreProfile,
        depth: usize,
        edge: ScoringExecutionEdge,
        spin: Option<SpinEvent>,
    ) -> Self {
        // The real model accounts for PC replacement, B2B adjustment,
        // mini/regular awards and its own attack policy. No copied tables.
        let values = [false, true].map(|active| {
            ScoreModelEvaluator::evaluate_classified_lock(
                profile,
                ScoreState::default().with_b2b_active(active),
                depth,
                edge.cleared_lines(),
                edge.perfect_clear(),
                spin,
            )
        });
        Self {
            gain: values.map(|v| Gain {
                score: v.score(),
                attack: v.attack(),
            }),
            next: values.map(|v| usize::from(v.b2b_active())),
            clear: edge.cleared_lines() != 0,
        }
    }

    fn prepend(&self, tail: Form, bonus: Gain) -> Form {
        // Entering with combo c adds exactly c*run bonuses up to the
        // first non-clear. With <=15 locks the combo counter never clips.
        let carry = if self.clear {
            bonus.times(tail.run)
        } else {
            Gain::default()
        };
        Form {
            base: [0, 1].map(|b| self.gain[b].plus(tail.base[self.next[b]]).plus(carry)),
            run: if self.clear { tail.run + 1 } else { 0 },
        }
    }
}

struct Term {
    value: Form,
    first: u16,
    end: u16,
    // Compile-time map from original term to compact Boolean support.
    support: u16,
    lanes: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Gate {
    requirement: u16,
    child: u16,
}

pub(super) struct Combinations {
    nodes: Vec<Node>,
    terms: Vec<Term>,
    gates: Vec<Gate>,
    supports: Vec<u16>,
    deadlines: Deadlines,
    locks: usize,
    // Necessary supply conditions shared by every suffix expression.
    // An empty opening also marks graphs without a validated topology.
    opening: u8,
    final_counts: u32,
    roots: std::ops::Range<usize>,
    b2b: usize,
}

// One word evaluates each suffix just once. Factoring would add
// another pass without any subsequent words to amortize it over.
fn support_slots(nodes: usize, patterns: usize) -> usize {
    if patterns <= 64 || nodes == 0 {
        0
    } else {
        nodes.next_power_of_two() * 2
    }
}

fn reserved<T>(count: usize) -> Result<Vec<T>, Error> {
    let mut v = Vec::new();
    v.try_reserve_exact(count)
        .map_err(|_| Error::AllocationFailed)?;
    Ok(v)
}

impl Combinations {
    pub(super) fn scratch_bytes(nodes: usize, patterns: usize) -> u128 {
        let n = nodes.min(MAX_NODES);
        let bytes = n
            * (size_of::<Node>()
                + FORMS_PER_NODE * size_of::<Term>()
                + GATES_PER_NODE * size_of::<Gate>())
            + support_slots(n, patterns) * size_of::<u16>();
        bytes as u128 + Deadlines::scratch_bytes(n, patterns)
    }

    pub(super) fn try_new(nodes: usize, patterns: usize) -> Result<Self, Error> {
        let n = nodes.min(MAX_NODES);
        Ok(Self {
            nodes: reserved(n)?,
            terms: reserved(n * FORMS_PER_NODE)?,
            gates: reserved(n * GATES_PER_NODE)?,
            supports: reserved(support_slots(n, patterns))?,
            deadlines: Deadlines::try_new(n, patterns)?,
            locks: 0,
            opening: 0,
            final_counts: 0,
            roots: 0..0,
            b2b: 0,
        })
    }

    // Only strictly topological graphs with a common terminal depth are
    // admitted. Structural misses and malformed evidence go through the
    // checked evaluator, preserving its error and completeness semantics.
    pub(super) fn compile(
        &mut self,
        batch: &ExactScoringExecutionBatch,
        graph: &ExactScoringExecutionGraph,
        profile: &ScoreProfile,
        initial: ScoreState,
        control: &ExecutionControl,
    ) -> Result<bool, Error> {
        let n = graph.node_count();
        let root = graph.root() as usize;
        self.locks = 0;
        self.opening = 0;
        let mut opening = 0_u8;
        let mut terminal_counts = None;
        if root >= n
            || initial != ScoreState::default().with_b2b_chain(initial.b2b_chain())
            || n > MAX_NODES
            || n > self.nodes.capacity()
            || (!batch.hold_enabled() && batch.initial_hold().is_some())
            || batch.initial_cursor().checked_add(16).is_none()
        {
            return Ok(false);
        }
        // For one queue, prefix feasibility is known at compile time.
        // Validate the hint against the actual common terminal depth below.
        let fixed = batch.patterns().len() == 1;
        let hint = graph.identity().placement_count();
        if fixed {
            if !(1..=15).contains(&hint) || hint >= n {
                return Ok(false);
            }
            self.deadlines.prepare(batch, 0, 1, hint);
        }
        self.nodes.clear();
        self.nodes.resize(n, Node::default());
        self.nodes[root].reachable = true;
        for i in root..n {
            if control.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let parent = self.nodes[i];
            if i != root && parent.depth == 0 {
                continue;
            }
            let Some(node) = graph.node(i as u32) else {
                return Ok(false);
            };
            if node.accepting() {
                let depth = usize::from(parent.depth);
                if depth == 0 || (self.locks != 0 && self.locks != depth) {
                    return Ok(false);
                }
                self.locks = depth;
                // Multiple accepting nodes need not consume the same pieces.
                // Disable the final test on disagreement, never use a union
                // of demands from mutually exclusive accepting paths.
                terminal_counts = Some(match terminal_counts {
                    Some(previous) if previous != parent.counts => 0,
                    _ => parent.counts,
                });
                continue;
            }
            let Some(edges) = graph.checked_edges(node) else {
                return Ok(false);
            };
            if parent.depth >= 15
                || edges.len() > 64
                || (fixed && usize::from(parent.depth) >= hint)
            {
                return Ok(false);
            }
            let mut spins = SpinMasks::default();
            for (index, &edge) in edges.iter().enumerate() {
                let child = edge.to() as usize;
                if child <= i || child >= n {
                    return Ok(false);
                }
                let dest = &mut self.nodes[child];
                let code = piece_tag(edge.piece());
                if i == root {
                    opening |= 1 << code;
                }
                let counts = parent.counts + (1 << (4 * code));
                if dest.depth != 0 && dest.counts != counts {
                    return Ok(false);
                }
                dest.depth = parent.depth + 1;
                dest.counts = counts;
                if !parent.reachable {
                    continue;
                }
                if fixed && !dest.reachable {
                    let occurrence = ((counts >> (4 * code)) & 15) as usize;
                    if self
                        .deadlines
                        .mask(key(usize::from(dest.depth), code, occurrence))
                        == 0
                    {
                        continue;
                    }
                }
                // All prefixes to a child have the same multiset. Once
                // feasible, its final count inequalities hold on every
                // incoming edge from a feasible parent.
                dest.reachable = true;
                spins.record(
                    index,
                    SpinDetector::detect_scoring_edge_with_profile(edge, profile.spin_profile()),
                );
            }
            self.nodes[i].spins = spins;
        }
        if self.locks == 0 || (fixed && self.locks != hint) {
            return Ok(false);
        }
        // Publish only after the whole topology has passed validation.
        // An expression budget miss can still reuse these conditions.
        self.opening = opening;
        self.final_counts = terminal_counts.unwrap_or_default();
        self.b2b = usize::from(initial.b2b_active());
        let combo = profile.combo_policy();
        let bonus = if combo.enabled() {
            Gain {
                score: combo.score_bonus_per_combo(),
                attack: combo.attack_bonus_per_combo(),
            }
        } else {
            Gain::default()
        };
        self.gates.clear();
        self.terms.clear();
        self.terms.push(Term {
            value: Form::default(),
            first: 0,
            end: 0,
            support: 0,
            lanes: 0,
        });
        // Reuse the two real B2B evaluations for equal classified locks
        // within this profile. Each slot verifies the complete input key.
        let mut awards = [None; 5];
        for i in (root..n).rev() {
            if control.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let depth = usize::from(self.nodes[i].depth);
            if !self.nodes[i].reachable {
                continue;
            }
            let node = graph.node(i as u32).expect("checked topology");
            if node.accepting() {
                self.nodes[i].end = 1;
                continue;
            }
            let first = self.terms.len();
            let mut edges = graph.edges(node);
            let mut index = 0;
            while let Some(&edge) = edges.first() {
                let child = self.nodes[edge.to() as usize];
                let code = piece_tag(edge.piece());
                let occurrence = ((child.counts >> (4 * code)) & 15) as usize;
                let requirement = key(depth + 1, code, occurrence) as u16;
                // Legality comes from the immutable parent/child relation.
                // The spin mask is separate and valid only at this source
                // board, with its own line deletion history and kick proofs.
                let feasible = child.first < child.end;
                let mut seen_classes = 0_u8;
                while let Some(&pose) = edges.first() {
                    if pose.to() != edge.to()
                        || pose.piece() != edge.piece()
                        || pose.cleared_lines() != edge.cleared_lines()
                        || pose.perfect_clear() != edge.perfect_clear()
                    {
                        break;
                    }
                    edges = &edges[1..];
                    index += 1;
                    if !feasible {
                        continue;
                    }
                    let spin = self.nodes[i].spins.event(index - 1, pose);
                    let bit = spin.map_or(1, |v| if v.is_mini() { 2 } else { 4 });
                    if seen_classes & bit != 0 {
                        continue;
                    }
                    seen_classes |= bit;
                    let signature = (depth, pose.cleared_lines(), pose.perfect_clear(), spin);
                    let slot = &mut awards[usize::from(pose.cleared_lines()).min(4)];
                    let action = match *slot {
                        Some((key, value)) if key == signature => value,
                        _ => {
                            let value = Lock::new(profile, depth, pose, spin);
                            *slot = Some((signature, value));
                            value
                        }
                    };
                    for j in child.first..child.end {
                        let mut value = action.prepend(self.terms[usize::from(j)].value, bonus);
                        if i == root {
                            // Incoming combo is zero and the B2B flag is known.
                            // Collapse equal rewards even when the runs differ.
                            value = Form {
                                base: [value.base[self.b2b]; 2],
                                run: 0,
                            };
                        }
                        if fixed
                            && self.terms[first..]
                                .iter()
                                .any(|prev| prev.value.dominates(value))
                        {
                            continue;
                        }
                        if !self.push(
                            first,
                            value,
                            Gate {
                                requirement,
                                child: j,
                            },
                        ) {
                            return Ok(false);
                        }
                    }
                }
            }
            self.nodes[i].first = first as u16;
            self.nodes[i].end = self.terms.len() as u16;
        }
        self.roots = usize::from(self.nodes[root].first)..self.terms.len();
        let slots = support_slots(n, batch.patterns().len());
        if slots != 0 && slots <= self.supports.capacity() {
            self.factor_supports(slots);
        }
        // Root terms cannot be children. Order by score, then original DFS
        // position, never by attack. Keep the first success for each bit.
        self.terms[self.roots.clone()]
            .sort_unstable_by_key(|t| (Reverse(t.value.base[self.b2b].score), t.first));
        Ok(true)
    }

    // Once the rewards have propagated to the roots, the interior terms
    // carry only Boolean languages. Identical ordered lists of (deadline,
    // child language) agree on every queue. A table collision misses a
    // merge and cannot change any result.
    fn factor_supports(&mut self, slots: usize) {
        self.supports.clear();
        self.supports.resize(slots, 0);
        let mut next = 1;
        for i in 1..self.roots.start {
            let (first, end) = (self.terms[i].first, self.terms[i].end);
            let range = usize::from(first)..usize::from(end);
            let mut hash = 0_u32;
            for gate in &mut self.gates[range.clone()] {
                gate.child = self.terms[usize::from(gate.child)].support;
                let pair = (u32::from(gate.requirement) << 16) | u32::from(gate.child);
                hash = (hash.rotate_left(7) ^ pair).wrapping_mul(0x9e37_79b9);
            }
            let slot = &mut self.supports[(hash >> (32 - slots.trailing_zeros())) as usize];
            let prev = &self.terms[usize::from(*slot)];
            if *slot == 0
                || self.gates[usize::from(prev.first)..usize::from(prev.end)] != self.gates[range]
            {
                // Only rewrite gate bounds in the compact prefix. Original
                // support IDs there are still needed by later parents.
                self.terms[next].first = first;
                self.terms[next].end = end;
                *slot = next as u16;
                next += 1;
            }
            self.terms[i].support = *slot;
        }
        // Keep every root and its DFS position, including ties with
        // different attacks. Only its continuation IDs can change.
        for root in &self.terms[self.roots.clone()] {
            for gate in &mut self.gates[usize::from(root.first)..usize::from(root.end)] {
                gate.child = self.terms[usize::from(gate.child)].support;
            }
        }
        self.terms.drain(next..self.roots.start);
        self.roots = next..self.terms.len();
    }

    fn push(&mut self, first: usize, value: Form, gate: Gate) -> bool {
        if self.terms.len() > first {
            let prev = self.terms.last_mut().unwrap();
            // Contiguous equal functions can union their supports without
            // changing the relative order of any equal-score witness.
            if prev.value == value {
                if self.gates.last() != Some(&gate) {
                    if self.gates.len() == self.gates.capacity() {
                        return false;
                    }
                    self.gates.push(gate);
                    prev.end += 1;
                }
                return true;
            }
            // A common gate and no smaller intercepts or initial run imply
            // weak dominance for every incoming combo, even on saturation.
            if self.gates.last() == Some(&gate) && prev.value.dominates(value) {
                return true;
            }
        }
        if self.terms.len() == self.terms.capacity() || self.gates.len() == self.gates.capacity() {
            return false;
        }
        let first = self.gates.len() as u16;
        self.gates.push(gate);
        self.terms.push(Term {
            value,
            first,
            end: first + 1,
            support: 0,
            lanes: 0,
        });
        true
    }

    /// A surviving lane must be able to play some root edge at lock one
    /// and supply the common terminal multiset by the last lock. Both tests
    /// use the same deadline table as the exact prefix gates. Passing them
    /// is necessary only. The original order still selects every winner.
    pub(super) fn eligible(
        &mut self,
        batch: &ExactScoringExecutionBatch,
        start: usize,
        count: usize,
    ) -> u64 {
        if self.opening == 0 {
            return u64::MAX >> (64 - count);
        }
        let valid = self.deadlines.prepare(batch, start, count, self.locks);
        let mut opening = self.opening;
        let mut lanes = 0;
        while opening != 0 {
            let piece = opening.trailing_zeros() as u8;
            opening &= opening - 1;
            lanes |= self.deadlines.mask(key(1, piece, 1));
            if lanes == valid {
                break;
            }
        }
        let mut counts = self.final_counts;
        while lanes != 0 && counts != 0 {
            let piece = (counts.trailing_zeros() / 4) as u8;
            let shift = 4 * piece;
            let occurrence = ((counts >> shift) & 15) as usize;
            counts &= !(15 << shift);
            lanes &= self.deadlines.mask(key(self.locks, piece, occurrence));
        }
        lanes
    }

    /// Emit disjoint first-winning masks in descending score order.
    /// A successful zero-score lane still belongs to a band.
    pub(super) fn apply_bands(&mut self, eligible: u64, mut emit: impl FnMut(u64, u64, u32)) {
        let mut remaining = eligible;
        if remaining == 0 {
            return;
        }
        self.terms[0].lanes = remaining;
        for i in 1..self.terms.len() {
            let term = &self.terms[i];
            let mut lanes = 0;
            for gate in &self.gates[usize::from(term.first)..usize::from(term.end)] {
                lanes |= self.terms[usize::from(gate.child)].lanes
                    & self.deadlines.mask(usize::from(gate.requirement));
            }
            if i < self.roots.start {
                self.terms[i].lanes = lanes;
            } else {
                lanes &= remaining;
                if lanes == 0 {
                    continue;
                }
                remaining &= !lanes;
                let gain = term.value.base[self.b2b];
                emit(lanes, gain.score, gain.attack);
                if remaining == 0 {
                    break;
                }
            }
        }
    }
}

#[test]
fn support_factoring_remaps_nested_languages_and_preserves_root_witnesses() {
    let mut plan = Combinations::try_new(8, 65).unwrap();
    plan.terms.push(Term {
        value: Form::default(),
        first: 0,
        end: 0,
        support: 0,
        lanes: 0,
    });
    // Terms 1 and 2 have identical supply. Terms 3 and 4 become equal
    // only once their children are remapped. Term 5 differs by deadline.
    for (requirement, child) in [
        (7, 0),
        (7, 0),
        (5, 1),
        (5, 2),
        (6, 2),
        (1, 3),
        (1, 4),
        (1, 5),
    ] {
        let first = plan.terms.len();
        let mut value = Form::default();
        value.base[0].attack = first as u32;
        assert!(plan.push(first, value, Gate { requirement, child }));
    }
    plan.roots = 6..9;
    plan.factor_supports(2);
    assert_eq!(plan.roots, 4..7);
    let roots: Vec<_> = plan.terms[plan.roots.clone()]
        .iter()
        .map(|t| {
            (
                plan.gates[usize::from(t.first)].child,
                t.value.base[0].attack,
            )
        })
        .collect();
    assert_eq!(roots, [(2, 6), (2, 7), (3, 8)]);
}
