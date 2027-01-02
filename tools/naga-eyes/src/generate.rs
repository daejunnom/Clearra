//! Single-bag adaptation of clearra-forward-search/search/discovery.rs.
//! One representative supply suffices for generating a complete plan. When
//! the fortieth single stops a witness early, probe the dictionary and extend
//! it on one *missing* supply. Field mode instead verifies all assignments
//! for each physical endpoint, independently of the seed diagram.
use crate::*;
use clearra_supply::{execution_automaton::piece_tag, hold_automaton::HoldAutomatonState};
use std::collections::HashSet;

pub mod chain;
mod physical;
mod blocks;
mod restore;
mod field;
pub use field::{field_coverage, field_layouts, audit_field};
use std::sync::{Arc, Mutex};
use std::collections::HashMap;
use physical::{Cache, Openings, Placement, Position, Prefix};

type Slots = [Option<Cells>; KINDS];

fn bits(mut set: usize) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if set == 0 {
            return None;
        }
        let bit = set.trailing_zeros() as usize;
        set &= set - 1;
        Some(bit)
    })
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub plan: Plan,
    /// Nonempty only for a field proof. The first plan is a display example.
    pub variants: Vec<Plan>,
    pub coverage: Coverage,
    /// Minimal possible sets of child entries. Empty for a terminal plan.
    pub exits: Vec<Modes>,
    pub end_board: Option<Board>,
    /// For terminal plans, bit k-1 records a real stop after k locks, by
    /// entry and permutation rank. No padding locks beyond the fortieth.
    pub stops: Option<[Vec<u8>; 2]>,
}

pub enum Advance {
    Found(Box<Candidate>),
    Pending,
    Exhausted,
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Stats {
    pub steps: u64,
    pub goals: [u64; 3],
    pub seeds: u64,
    pub extensions: u64,
    pub list_builds: u64,
    pub list_hits: u64,
    pub witness_queries: u64,
    pub witness_hits: u64,
    pub budget_cuts: u64,
    pub opening_cuts: u64,
    pub row_cuts: u64,
    pub packing_cuts: u64,
    pub wait_cuts: u64,
    pub incidence_cuts: u64,
    pub order_cuts: u64,
    pub spin_order_cuts: u64,
    pub repeated: u64,
    pub replays: u64,
    pub proof_hits: u64,
    pub verified: u64,
    pub emitted: u64,
}

// Each new terminal counterexample binds at least one more piece, and
// each seed takes at most seven turns. Positions are logical DFS ordinals,
// independent of range boundaries, worker count and completion time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Ord, PartialOrd)]
struct Ordinal([u16; KINDS * KINDS]);

impl Default for Ordinal {
    fn default() -> Self { Self([0; KINDS * KINDS]) }
}

impl Ordinal {
    fn descend(&mut self, reverse_index: usize) {
        let i = self.0.iter().position(|&v| v == 0).expect("finite seed depth");
        self.0[i] = u16::MAX - u16::try_from(reverse_index).expect("bounded lock list");
    }
}

#[derive(Default)]
struct Prior {
    prefixes: HashMap<SeedKey, Ordinal>,
    probes: HashMap<Slots, Ordinal>,
    results: HashMap<Slots, Arc<std::sync::OnceLock<Option<Box<Candidate>>>>>,
}

// An earlier expansion either completed or owns all its unvisited work
// ahead of us. Seeing a later expansion must NEVER suppress the earlier one.
fn claim<K: Eq + std::hash::Hash>(map: &mut HashMap<K, Ordinal>, key: K, at: Ordinal) -> bool {
    if map.len() >= 32768 { map.clear(); }
    if let Some(old) = map.get_mut(&key) {
        if *old <= at { return false }
        *old = at;
    } else {
        map.insert(key, at);
    }
    true
}

#[derive(Clone, Copy, Default)]
struct Draft {
    order: Ordinal,
    slots: Slots,
    taken: [u16; HEIGHT + 3],
    prefix: Prefix,
}

impl Draft {
    fn fits(&self, cells: Cells) -> bool {
        cells.iter().all(|&(x, y)| self.taken[y as usize] & (1 << x) == 0)
    }

    fn put(&mut self, p: usize, cells: Cells) {
        self.slots[p] = Some(cells);
        for (x, y) in cells {
            self.taken[y as usize] |= 1 << x;
        }
    }

    // Even an unassigned kind cannot start if all its initial placements
    // overlap already reserved logical cells. Two such kinds refute P7.
    fn extendible(&self, root: &Openings, plan: &Plan, stats: &mut Stats) -> bool {
        if !bounds::possible_wait(plan, self.prefix.skipped) {
            stats.wait_cuts += 1;
            return false;
        }
        let mut missing = self.prefix.needs_starter();
        // A different binding of an unassigned kind can supply at most
        // four cells outside the union of all feasible opening slots.
        let spare = if missing { 0 } else { 4 };
        let full = self.taken.iter().filter(|&&row| row == 1023).count();
        if !plan.terminal() && full > plan.lines {
            stats.row_cuts += 1;
            return false;
        }
        let need = plan.lines.saturating_sub(full);
        let remaining = ALL ^ self.prefix.known;
        let mut options = [0u64; KINDS];
        let mut compact = remaining.count_ones() <= 4;
        let mut possible = self.taken;
        let mut required_floor = 0;
        let mut largest_floor = 0;
        for p in bits(ALL ^ self.prefix.known) {
            let mut min_floor = 5;
            compact &= root.targets[p].len() <= 64;
            for (i, &cells) in root.targets[p].iter().enumerate() {
                if self.fits(cells) {
                    if compact { options[p] |= 1u64 << i; }
                    let floor = cells.iter().filter(|&&(_, y)| y == 0).count();
                    min_floor = min_floor.min(floor);
                    if need == 0 && min_floor == 0 {
                        break;
                    }
                    for (x, y) in cells {
                        possible[y as usize] |= 1 << x;
                    }
                }
            }
            if min_floor != 5 {
                required_floor += min_floor;
                largest_floor = largest_floor.max(min_floor);
            } else {
                if missing {
                    stats.opening_cuts += 1;
                    return false;
                }
                missing = true;
            }
        }
        // A draw of any two kinds must have a valid first lock. At most
        // one kind can avoid its opening cost, including omitted slots.
        if !missing { required_floor -= largest_floor; }
        if required_floor > 10 - self.taken[0].count_ones() as usize {
            stats.opening_cuts += 1;
            return false;
        }
        if need == 0 {
            return true;
        }
        // A logical row that clears must be full in the final dictionary,
        // even if its other slots are optional at the fortieth single.
        // Count each row at most once. Reusing a slot in several hypothetical
        // rows is an optimistic relaxation and therefore safe for rejection.
        let mut costs = [0usize; 5];
        for (base, union) in self.taken.iter().zip(possible) {
            if *base == 1023 { continue; }
            let gaps = !union & 1023;
            if gaps == 0 {
                costs[0] += 1;
            } else if spare != 0 {
                // Only one non-opening piece could span the gaps. All
                // tetromino sections are contiguous even after row lifting.
                let x = gaps.trailing_zeros();
                let width = u16::BITS - gaps.leading_zeros() - x;
                if width <= 4 && *base & (((1 << width) - 1) << x) == 0 {
                    costs[width as usize] += 1;
                }
            }
        }
        let mut left = need;
        let mut spent = 0;
        for (cost, n) in costs.into_iter().enumerate() {
            let take = n.min(left);
            spent += take * cost;
            left -= take;
            if left == 0 && spent <= spare {
                if !compact || packing(root, plan, &options, remaining, spare != 0,
                                      0, self.taken, &mut 96) {
                    return true;
                }
                stats.packing_cuts += 1;
                return false;
            }
        }
        stats.row_cuts += 1;
        false
    }
}

// Necessary relaxation on small residual dictionaries. Jointly place all
// remaining opening slots without overlap. Defer at most one kind to a
// horizontal-section test. Running out of local work ALWAYS keeps the branch.
fn packing(
    root: &Openings, plan: &Plan, options: &[u64; KINDS], remaining: usize,
    spare: bool, deferred: usize, taken: [u16; HEIGHT + 3], fuel: &mut usize,
) -> bool {
    if remaining == 0 || (spare && remaining.is_power_of_two()) {
        return bounds::one_left(&taken, remaining | deferred, plan.lines, plan.terminal());
    }
    let p = bits(remaining).min_by_key(|&p| options[p].count_ones()).unwrap();
    let rest = remaining ^ (1 << p);
    let mut mask = options[p];
    while mask != 0 {
        if *fuel == 0 { return true; }
        *fuel -= 1;
        let cells = root.targets[p][mask.trailing_zeros() as usize];
        mask &= mask - 1;
        if cells.iter().any(|&(x, y)| taken[y as usize] & (1 << x) != 0) { continue; }
        let mut rows = taken;
        for (x, y) in cells { rows[y as usize] |= 1 << x; }
        if packing(root, plan, options, rest, spare, deferred, rows, fuel) { return true; }
    }
    spare && packing(root, plan, options, rest, false, 1 << p, taken, fuel)
}

#[derive(Clone, Copy)]
struct State {
    draft: Draft,
    pos: Position,
    used: usize,
    queue: Queue,
    supply: HoldAutomatonState,
}

struct Action {
    piece: usize,
    next: HoldAutomatonState,
    placement: Placement,
    priority: (bool, bool),
}

enum Task {
    Visit(State),
    Next(State, Vec<Action>, usize),
    Probe(Draft),
}

// Same assignment + used set fixes deleted labels and board. For a given
// permutation these bits and the hold mode also fix the cursor and reserve.
type SeedKey = (Slots, usize, Queue, bool);

/// Resumable serial DFS. Only completed work from the current line goal
/// can eliminate another prefix. Physical caches survive goal changes.
pub struct Generator {
    template: Plan,
    fields: Option<Arc<field::Memo>>,
    legacy: bool,
    proof_seed: bool,
    // Only hybrid discovery consumes exits without ordered coverage.
    exits_only: bool,
    entries: Modes,
    goals: Vec<usize>,
    root: Option<Arc<Openings>>,
    cache: Cache,
    stack: Vec<Task>,
    free: Vec<Vec<Action>>,
    seen: HashSet<SeedKey>,
    probed: HashSet<Slots>,
    emitted: HashSet<Slots>,
    shared: Option<Arc<Mutex<Prior>>>,
}

impl Generator {
    /// Optional pinned slots use logical rows in the initial bag frame.
    /// With no explicit goal, try 3, 2, 1 singles in that order.
    pub fn new(
        start: Board,
        mut pins: Slots,
        progress: usize,
        entries: Modes,
        lines: Option<usize>,
    ) -> Result<Self, String> {
        for cells in pins.iter_mut().flatten() {
            cells.sort_unstable();
        }
        let template = Plan { start, slots: pins, progress, lines: lines.unwrap_or(1) };
        bag::validate(&template, true)?;
        let goals = match lines {
            Some(d) => vec![d],
            None => (1..=3.min(GOAL - progress)).collect(),
        };
        Ok(Self {
            template,
            fields: None,
            legacy: false,
            proof_seed: false,
            exits_only: false,
            entries,
            goals,
            root: None,
            cache: Cache::default(),
            stack: Vec::new(),
            free: Vec::new(),
            seen: HashSet::new(),
            probed: HashSet::new(),
            emitted: HashSet::new(),
            shared: None,
        })
    }

    pub fn stats(&self) -> &Stats {
        &self.cache.stats
    }

    /// Each tick owns one goal, one expansion, one edge or one fixed-plan
    /// probe. Pausing preserves sibling order and never implies exhaustion.
    pub fn advance(&mut self, steps: usize) -> Advance {
        for _ in 0..steps {
            if self.stack.is_empty() && self.goals.is_empty() {
                return Advance::Exhausted;
            }
            self.cache.stats.steps += 1;
            match self.stack.pop() {
                None => self.start_goal(),
                Some(Task::Visit(state)) => self.visit(state),
                Some(Task::Next(mut state, mut actions, offset)) => {
                    let action = actions.pop().expect("pending action");
                    let reverse_index = offset + actions.len();
                    if actions.is_empty() {
                        self.free.push(actions);
                    } else {
                        self.stack.push(Task::Next(state, actions, offset));
                    }
                    state.draft.order.descend(reverse_index);
                    self.follow(state, action);
                }
                Some(Task::Probe(draft)) => {
                    if let Some(candidate) = self.probe(draft) {
                        return Advance::Found(Box::new(candidate));
                    }
                }
            }
        }
        if self.stack.is_empty() && self.goals.is_empty() {
            Advance::Exhausted
        } else {
            Advance::Pending
        }
    }

    fn start_goal(&mut self) {
        let lines = self.goals.pop().expect("remaining goal");
        self.template.lines = lines;
        self.cache.stats.goals[lines - 1] += 1;
        self.seen.clear();
        self.probed.clear();
        self.emitted.clear();
        let plan = &self.template;
        if !bounds::feasible(&plan.start, ALL, lines, plan.terminal()) {
            self.cache.stats.budget_cuts += 1;
            return;
        }
        // Pinned diagrams can expose the contradiction before any BFS.
        let skipped = plan.slots.iter().flatten().fold(0, |rows, &s| rows | bounds::skipped(s));
        if self.fields.is_none() && !bounds::possible_wait(plan, skipped) {
            self.cache.stats.wait_cuts += 1;
            return;
        }
        // Every kind occurs as the initially active piece, also for H.
        if physics::spawn_mask(&plan.start) != ALL {
            self.cache.stats.opening_cuts += 1;
            return;
        }
        let root = self.root.get_or_insert_with(|| Arc::new(Openings::new(plan.start, plan.slots, &mut self.cache)));
        let mut draft = Draft::default();
        draft.taken[..HEIGHT].copy_from_slice(&plan.start);
        if self.fields.is_some() {
            // Only the seed supply binds its own physical locks. Other
            // permutations may need entirely different first or last pieces.
            self.seed(draft, None);
            return;
        }
        for (p, &slot) in plan.slots.iter().enumerate() {
            if let Some(cells) = slot {
                draft.put(p, cells);
                if !draft.prefix.add(plan, p, root, &mut self.cache) {
                    self.cache.stats.opening_cuts += 1;
                    return;
                }
            }
        }
        if !draft.extendible(root, plan, &mut self.cache.stats) {
            return;
        }
        if plan.terminal() || draft.prefix.known == ALL {
            self.stack.push(Task::Probe(draft));
        } else {
            self.seed(draft, None);
        }
    }

    fn seed(&mut self, draft: Draft, missing: Option<(usize, Queue)>) {
        let root = self.root.as_ref().unwrap();
        let (entry, queue) = missing.unwrap_or_else(|| {
            let mut q: Queue = std::array::from_fn(|i| i);
            // A narrow real supply first. A pinned kind has at most one lock.
            if self.proof_seed {
                // Every universal endpoint must also work for this real P7.
                // Try the two-orientation kinds first, leave T and the
                // non-spinning O late. Pins still take precedence.
                q = [0, 3, 4, 5, 6, 2, 1]; // ISZJLTO
                q.sort_by_key(|&p| self.template.slots[p].is_none());
            } else if self.fields.is_some() {
                q.sort_unstable_by_key(|&p| {
                    let pin = self.template.slots[p];
                    (pin.is_none(), root.seed_key(p, pin))
                });
            } else {
                q.sort_unstable_by_key(|&p| root.seed_key(p, draft.slots[p]));
            }
            (self.entries.indices()[0], q)
        });
        self.cache.stats.seeds += 1;
        self.stack.push(Task::Visit(State {
            draft,
            pos: root.base,
            used: 0,
            queue,
            supply: direct::initial(&queue.map(kind), entry),
        }));
    }

    fn visit(&mut self, s: State) {
        if let Some(fields) = &self.fields {
            let labels = if self.template.slots.iter().any(Option::is_some) {
                s.pos.deleted
            } else { 0 };
            if !fields.prefix(&s, labels, self.exits_only) {
                self.cache.stats.repeated += 1;
                return;
            }
            self.expand(s);
            return;
        }
        let key = (s.draft.slots, s.used, s.queue, s.supply.hold_empty);
        let fresh = match &self.shared {
            Some(shared) => claim(&mut shared.lock().unwrap().prefixes, key, s.draft.order),
            None => remember(&mut self.seen, key),
        };
        if !fresh {
            self.cache.stats.repeated += 1;
            return;
        }
        self.expand(s);
    }

    fn expand(&mut self, s: State) {
        let mut actions = self.free.pop().unwrap_or_default();
        let board = s.pos.board;
        let spawns = physics::spawn_mask(&board);
        let root = self.root.as_ref().unwrap();
        let field = self.fields.is_some();
        let left = ALL ^ s.used;
        let need = self.template.lines - s.pos.done();
        let forced = field && need == left.count_ones() as usize;
        let pins = field && !self.template.terminal() && self.template.slots.iter().any(Option::is_some);
        let mut reserved = [0u16; HEIGHT + 3];
        if pins {
            for i in bits(left) {
                if let Some(pin) = self.template.slots[i] {
                    for (x, y) in pin { reserved[y as usize] |= 1 << x; }
                }
            }
        }
        let turns = direct::turns(&s.queue.map(kind), s.supply, spawns)
            .expect("valid generator supply state");
        for (_, step) in turns.into_iter().flatten() {
            let p = usize::from(piece_tag(step.used_piece)) - 1;
            if spawns & (1 << p) == 0 {
                continue;
            }
            let free = self.template.slots[p].is_none();
            let mut cuts = 0;
            let mut push = |placement: Placement| {
                if forced && placement.1.is_none() { return; }
                let slot = s.pos.lift(placement.0);
                if pins && free && slot.iter().any(|&(x,y)| reserved[y as usize] & (1 << x) != 0) {
                    return;
                }
                // Most speculative landings cannot pay for the remaining
                // required singles. Reject them before sorting/splitting.
                if field {
                    let Some(d) = need.checked_sub(usize::from(placement.1.is_some())) else { return; };
                    if !bounds::affordable(&s.pos.after(placement).board, left ^ (1 << p), d, !self.legacy,
                                         self.template.terminal()) {
                        cuts += 1;
                        return;
                    }
                }
                actions.push(Action {
                    priority: (placement.1.is_none(), !root.by_kind[p].contains_key(&slot)),
                    piece: p,
                    next: step.next_state,
                    placement,
                });
            };
            if let Some(slot) = self.template.slots[p].or(s.draft.slots[p]) {
                if let Some(c) = bag::project(slot, s.pos.deleted) {
                    if let Some(lock) = self.cache.lock(&board, p, c) {
                        push((c, lock.cleared));
                    }
                }
            } else if self.fields.is_some() && s.pos.done() < self.template.lines {
                physics::potential(&board, p, &mut push);
            } else if self.fields.is_none() && s.draft.prefix.needs_starter() {
                // One nonstarter is already fixed. Project only compatible
                // initial slots. Do not expand an unrestricted lock list.
                let mut valid = root.targets[p].iter().copied()
                    .filter(|&slot| s.draft.fits(slot))
                    .filter_map(|slot| bag::project(slot, s.pos.deleted));
                let Some(first) = valid.next() else {
                    self.cache.stats.opening_cuts += 1;
                    continue;
                };
                if valid.next().is_none() {
                    if let Some(lock) = self.cache.lock(&board, p, first) {
                        push((first, lock.cleared));
                    }
                } else {
                    // Several destinations share one traversal. Checking
                    // each with a fresh targeted BFS loses that sharing.
                    for &m in self.cache.options(board, p).iter() {
                        let slot = s.pos.lift(m.0);
                        if s.draft.fits(slot) && root.by_kind[p].contains_key(&slot) {
                            push(m);
                        }
                    }
                }
            } else {
                for &m in self.cache.options(board, p).iter() {
                    push(m);
                }
            }
            self.cache.stats.budget_cuts += cuts;
        }
        if actions.is_empty() {
            self.free.push(actions);
        } else {
            // Keep deterministic source and BFS order within a class.
            actions.sort_by_key(|a| a.priority);
            actions.reverse();
            self.stack.push(Task::Next(s, actions, 0));
        }
    }

    fn follow(&mut self, mut s: State, action: Action) {
        let p = action.piece;
        let before = s.pos;
        s.pos = before.after(action.placement);
        let Some(need) = self.template.lines.checked_sub(s.pos.done()) else {
            return;
        };
        s.used |= 1 << p;
        let terminal = self.template.terminal();
        if self.fields.is_none() && !bounds::feasible(&s.pos.board, ALL ^ s.used, need, terminal) {
            self.cache.stats.budget_cuts += 1;
            return;
        }
        if self.fields.is_some() {
            let cells = before.lift(action.placement.0);
            // Retain the seed for checkpoint replay. No slot from this
            // history can constrain an alternative tiling of the endpoint.
            s.draft.put(p, cells);
            s.draft.prefix.known = s.used;
        } else if s.draft.slots[p].is_none() {
            let cells = before.lift(action.placement.0);
            if !s.draft.fits(cells) {
                return;
            }
            s.draft.put(p, cells);
            let plan = Plan { slots: s.draft.slots, ..self.template };
            let root = self.root.as_ref().unwrap();
            if !s.draft.prefix.add(&plan, p, root, &mut self.cache) {
                self.cache.stats.opening_cuts += 1;
                return;
            }
            if !s.draft.extendible(root, &plan, &mut self.cache.stats) {
                return;
            }
        }
        if need == 0 && (terminal || s.used == ALL) {
            self.stack.push(Task::Probe(s.draft));
        } else if s.used != ALL {
            s.supply = action.next;
            self.stack.push(Task::Visit(s));
        }
    }

    fn probe(&mut self, draft: Draft) -> Option<Candidate> {
        if self.fields.is_some() {
            return self.probe_field(draft);
        }
        let fresh = match &self.shared {
            Some(shared) => claim(&mut shared.lock().unwrap().probes, draft.slots, draft.order),
            None => !self.emitted.contains(&draft.slots) && remember(&mut self.probed, draft.slots),
        };
        if !fresh {
            self.cache.stats.repeated += 1;
            return None;
        }
        // A later worker may have finished the same complete diagram
        // first. Its *position* never wins, but its verified result is
        // independent of which prefix reached it. Partial terminal probes
        // also schedule extensions and therefore never enter this cache.
        if let Some(shared) = &self.shared {
            if draft.prefix.known == ALL {
                let cell = {
                    let mut shared = shared.lock().unwrap();
                    if shared.results.len() >= 2048 { shared.results.clear(); }
                    shared.results.entry(draft.slots).or_default().clone()
                };
                let mut reused = true;
                let result = cell.get_or_init(|| {
                    reused = false;
                    self.evaluate(draft).map(Box::new)
                });
                self.cache.stats.proof_hits += u64::from(reused);
                return result.as_deref().cloned();
            }
        }
        self.evaluate(draft)
    }

    fn evaluate(&mut self, draft: Draft) -> Option<Candidate> {
        let plan = Plan { slots: draft.slots, ..self.template };
        if plan.terminal() && draft.prefix.known.count_ones() < 6 {
            // An opening pair of two unassigned kinds is a concrete
            // counterexample. No graph is needed to select this extension.
            let mut q: Queue = std::array::from_fn(|p| p);
            let root = self.root.as_ref().unwrap();
            q.sort_unstable_by_key(|&p| {
                (plan.slots[p].is_some(), root.seed_key(p, plan.slots[p]))
            });
            self.cache.stats.extensions += 1;
            self.seed(draft, Some((self.entries.indices()[0], q)));
            return None;
        }
        if !bounds::incidence(&plan) {
            self.cache.stats.incidence_cuts += 1;
            return None;
        }
        if !plan.terminal() && !draft.prefix.possible_orders(&plan, &mut self.cache) {
            self.cache.stats.order_cuts += 1;
            return None;
        }
        let g = if plan.lines == 3 && !plan.terminal() {
            // Here the requested object really is just this one diagram.
            // In field mode this same test must include every assignment.
            let mut orders = spin_order::SpinOrders::default();
            let allowed = field::suffix(&plan, Some(&mut orders));
            if orders.missing_queue().is_some() {
                self.cache.stats.spin_order_cuts += 1;
                return None;
            }
            bag::compile_allowed(&plan, &allowed, |b, p, c| self.cache.lock(b, p, c))
        } else {
            bag::compile_with(&plan, |b, p, c| self.cache.lock(b, p, c))
        }.expect("generated disjoint slots");
        let mut masks = plan.terminal().then(|| Box::new([[[0; WORDS]; KINDS]; 2]));
        let coverage = bag::propagate(&g, masks.as_deref_mut());
        self.cache.stats.verified += 1;
        for &entry in self.entries.indices() {
            let hits = accepted(&coverage[entry], Modes::Both);
            if let Some(r) = first_missing(&hits) {
                if plan.terminal() && draft.prefix.known != ALL {
                    self.cache.stats.extensions += 1;
                    self.seed(draft, Some((entry, permutations()[r])));
                }
                return None;
            }
        }
        let (exits, end_board) = if plan.terminal() {
            (Vec::new(), None)
        } else {
            (minimal_exits(&coverage, self.entries), Some(g[ALL].board))
        };
        if self.shared.is_none() { self.emitted.insert(plan.slots); }
        self.cache.stats.emitted += 1;
        let stops = masks.map(|m| std::array::from_fn(|entry| {
            let mut depths = vec![0; RANKS];
            for (i, layer) in m[entry].iter().enumerate() {
                for (w, &word) in layer.iter().enumerate() {
                    let mut rest = word;
                    while rest != 0 {
                        depths[w * 64 + rest.trailing_zeros() as usize] |= 1 << i;
                        rest &= rest - 1;
                    }
                }
            }
            depths
        }));
        Some(Candidate { plan, variants: Vec::new(), coverage, exits, end_board, stops })
    }
}

// As in discovery::SeedSuffixes, an evicted memo only loses an optimization.
// Exact equality includes every slot. Accepted results are kept separately.
fn remember<T: std::hash::Hash + Eq>(set: &mut HashSet<T>, key: T) -> bool {
    if set.len() >= 32768 {
        set.clear();
    }
    set.insert(key)
}
