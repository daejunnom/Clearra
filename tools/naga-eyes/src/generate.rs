//! Single-bag adaptation of clearra-forward-search/search/discovery.rs.
//! One representative supply suffices for generating a complete plan. When
//! the fortieth single stops a witness early, probe the dictionary and extend
//! it on one *missing* supply. Never combine different slot assignments.
use crate::*;
use clearra_supply::{execution_automaton::piece_tag, hold_automaton::HoldAutomatonState};
use std::collections::HashSet;

mod physical;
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

#[derive(Debug)]
pub struct Candidate {
    pub plan: Plan,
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
    pub incidence_cuts: u64,
    pub order_cuts: u64,
    pub repeated: u64,
    pub verified: u64,
    pub emitted: u64,
}

#[derive(Clone, Copy, Default)]
struct Draft {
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
        let mut possible = self.taken;
        for p in bits(ALL ^ self.prefix.known) {
            let mut found = false;
            for &cells in &root.targets[p] {
                if self.fits(cells) {
                    found = true;
                    if need == 0 {
                        break;
                    }
                    for (x, y) in cells {
                        possible[y as usize] |= 1 << x;
                    }
                }
            }
            if !found {
                if missing {
                    stats.opening_cuts += 1;
                    return false;
                }
                missing = true;
            }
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
            let cost = 10 - union.count_ones() as usize;
            if *base != 1023 && cost <= spare {
                costs[cost] += 1;
            }
        }
        let mut left = need;
        let mut spent = 0;
        for (cost, n) in costs.into_iter().enumerate() {
            let take = n.min(left);
            spent += take * cost;
            left -= take;
            if left == 0 && spent <= spare {
                return true;
            }
        }
        stats.row_cuts += 1;
        false
    }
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
}

enum Task {
    Visit(State),
    Next(State, Vec<Action>),
    Probe(Draft),
}

// Same assignment + used set fixes deleted labels and board. For a given
// permutation these bits and the hold mode also fix the cursor and reserve.
type SeedKey = (Slots, usize, Queue, bool);

/// Resumable serial DFS. Only completed work from the current line goal
/// can eliminate another prefix. Physical caches survive goal changes.
pub struct Generator {
    template: Plan,
    entries: Modes,
    goals: Vec<usize>,
    root: Option<Openings>,
    cache: Cache,
    stack: Vec<Task>,
    free: Vec<Vec<Action>>,
    seen: HashSet<SeedKey>,
    probed: HashSet<Slots>,
    emitted: HashSet<Slots>,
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
            entries,
            goals,
            root: None,
            cache: Cache::default(),
            stack: Vec::new(),
            free: Vec::new(),
            seen: HashSet::new(),
            probed: HashSet::new(),
            emitted: HashSet::new(),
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
                Some(Task::Next(state, mut actions)) => {
                    let action = actions.pop().expect("pending action");
                    if actions.is_empty() {
                        self.free.push(actions);
                    } else {
                        self.stack.push(Task::Next(state, actions));
                    }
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
        // Every kind occurs as the initially active piece, also for H.
        if !(0..KINDS).all(|p| can_spawn(&plan.start, p)) {
            self.cache.stats.opening_cuts += 1;
            return;
        }
        let root = self.root.get_or_insert_with(|| Openings::new(plan.start, &mut self.cache));
        let mut draft = Draft::default();
        draft.taken[..HEIGHT].copy_from_slice(&plan.start);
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
            q.sort_unstable_by_key(|&p| root.seed_key(p, draft.slots[p]));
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
        let key = (s.draft.slots, s.used, s.queue, s.supply.hold_empty);
        if !remember(&mut self.seen, key) {
            self.cache.stats.repeated += 1;
            return;
        }
        let mut actions = self.free.pop().unwrap_or_default();
        let board = s.pos.board;
        let spawns = (0..KINDS).fold(0, |mask, p| mask | (usize::from(can_spawn(&board, p)) << p));
        let turns = direct::turns(&s.queue.map(kind), s.supply, spawns)
            .expect("valid generator supply state");
        for (_, step) in turns.into_iter().flatten() {
            let p = usize::from(piece_tag(step.used_piece)) - 1;
            if spawns & (1 << p) == 0 {
                continue;
            }
            let mut push = |placement| actions.push(Action {
                piece: p,
                next: step.next_state,
                placement,
            });
            if let Some(slot) = s.draft.slots[p] {
                if let Some(c) = bag::project(slot, s.pos.deleted) {
                    if let Some(lock) = self.cache.lock(&board, p, c) {
                        push((c, lock.cleared));
                    }
                }
            } else if s.draft.prefix.needs_starter() {
                // One nonstarter is already fixed. Project only compatible
                // initial slots. Do not expand an unrestricted lock list.
                let root = self.root.as_ref().unwrap();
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
        }
        if actions.is_empty() {
            self.free.push(actions);
        } else {
            // Keep deterministic source and BFS order within a class.
            let root = self.root.as_ref().unwrap();
            actions.sort_by_key(|a| {
                let (cells, row) = a.placement;
                let starts = root.by_kind[a.piece].contains_key(&s.pos.lift(cells));
                (row.is_none(), !starts)
            });
            actions.reverse();
            self.stack.push(Task::Next(s, actions));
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
        if !bounds::feasible(&s.pos.board, ALL ^ s.used, need, terminal) {
            self.cache.stats.budget_cuts += 1;
            return;
        }
        if s.draft.slots[p].is_none() {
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
        if self.emitted.contains(&draft.slots) || !remember(&mut self.probed, draft.slots) {
            self.cache.stats.repeated += 1;
            return None;
        }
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
        let g = bag::compile_with(&plan, |b, p, c| self.cache.lock(b, p, c))
            .expect("generated disjoint slots");
        let mut masks = plan.terminal().then(|| Box::new([[[0; WORDS]; KINDS]; 2]));
        let coverage = bag::propagate(&g, masks.as_deref_mut());
        self.cache.stats.verified += 1;
        for &entry in self.entries.indices() {
            let hits = accepted(&coverage[entry], Modes::Both);
            if let Some(r) = (0..RANKS).find(|&r| !contains(&hits, r)) {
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
        self.emitted.insert(plan.slots);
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
        Some(Candidate { plan, coverage, exits, end_board, stops })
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
