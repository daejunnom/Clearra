//! Physical work belongs to one generator, across seed queues and line goals.
//! A cache eviction only redoes a query. No proof is keyed by board alone.
use super::*;
use crate::bag::{erase_row, project};
use std::{cell::OnceCell, collections::HashMap, sync::Arc};

pub(super) type Placement = (Cells, Option<usize>);

#[derive(Default)]
pub(super) struct Cache {
    pub stats: Stats,
    across_waves: bool,
    lists: HashMap<(Board, usize), Arc<[Placement]>>,
    evidence: HashMap<(Board, usize, Cells), Option<Lock>>,
    hints: HashMap<(usize, Cells), String>,
}

impl Cache {
    // One physical cache per worker can survive many unrelated boards.
    // Stop at 7/8 of 4096 and 32768 to avoid an extra table doubling
    // on the measured Rust build. A miss merely recomputes evidence.
    pub(super) fn reusable() -> Self {
        Self { across_waves: true, ..Self::default() }
    }

    pub fn options(&mut self, b: Board, p: usize) -> Arc<[Placement]> {
        if let Some(list) = self.lists.get(&(b, p)) {
            self.stats.list_hits += 1;
            return list.clone();
        }
        self.stats.list_builds += 1;
        let list: Arc<[Placement]> = physics::placements(&b, p).into();
        if self.lists.len() >= (if self.across_waves { 3584 } else { 4096 }) {
            self.lists.clear();
        }
        self.lists.insert((b, p), list.clone());
        list
    }

    pub fn lock(&mut self, board: &Board, p: usize, cells: Cells) -> Option<Lock> {
        let key = (*board, p, cells);
        if let Some(lock) = self.evidence.get(&key) {
            self.stats.witness_hits += 1;
            return lock.clone();
        }
        // A complete list is also a negative witness. Only a hit can
        // require a second traversal to recover the actual input sequence.
        if self.lists.get(&(*board, p)).is_some_and(|list| !list.iter().any(|v| v.0 == cells)) {
            self.stats.list_hits += 1;
            return None;
        }
        // A path to the same physical target on a different board is only
        // a hint. Validate every input against this exact board. The new
        // lock supplies the spin and actual cleared row, never the old one.
        let hint = self.hints.get(&(p, cells))
            .and_then(|path| replay(board, p, path).ok())
            .filter(|l| l.cells == cells);
        let lock = if hint.is_some() {
            self.stats.replays += 1;
            hint
        } else {
            self.stats.witness_queries += 1;
            let result = witness(board, p, cells);
            if let Some(l) = &result {
                self.hints.insert((p, cells), l.inputs.clone());
            }
            result
        };
        if self.evidence.len() >= (if self.across_waves { 28672 } else { 32768 }) {
            self.evidence.clear();
        }
        self.evidence.insert(key, lock.clone());
        lock
    }

    fn legal(&mut self, pos: &Position, p: usize, target: Cells, lines: usize) -> bool {
        let Some(cells) = project(target, pos.deleted) else {
            return false;
        };
        if let Some(list) = self.lists.get(&(pos.board, p)) {
            self.stats.list_hits += 1;
            return list.iter().any(|&(c, row)| c == cells && (row.is_none() || pos.done() < lines));
        }
        self.lock(&pos.board, p, cells)
            .is_some_and(|l| l.cleared.is_none() || pos.done() < lines)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Position {
    pub board: Board,
    pub deleted: u32,
}

impl Position {
    pub fn done(&self) -> usize {
        self.deleted.count_ones() as usize
    }

    // Invert Rows::project before the new row disappears.
    pub fn lift(&self, mut cells: Cells) -> Cells {
        if self.deleted != 0 {
            for (_, y) in &mut cells {
                let mut rows = self.deleted;
                while rows != 0 {
                    if rows.trailing_zeros() > *y as u32 {
                        break;
                    }
                    *y += 1;
                    rows &= rows - 1;
                }
            }
        }
        cells
    }

    pub fn after(mut self, (cells, row): Placement) -> Self {
        for (x, y) in cells {
            self.board[y as usize] |= 1 << x;
        }
        if let Some(y) = row {
            self.deleted = erase_row(self.deleted, y);
            self.board.copy_within(y + 1.., y);
            self.board[HEIGHT - 1] = 0;
        }
        self
    }

    // The product suffix recurrence visits subsets out of order. Reconstruct
    // their logical occupancy without assuming that any incoming edge exists.
    pub(super) fn subset(plan: &Plan, used: usize) -> Option<Self> {
        let mut rows = [0; HEIGHT + 3];
        rows[..HEIGHT].copy_from_slice(&plan.start);
        for p in bits(used) {
            for (x, y) in plan.slots[p]? {
                rows[y as usize] |= 1 << x;
            }
        }
        let mut pos = Self { board: [0; HEIGHT], deleted: 0 };
        let mut dest = 0;
        for (src, row) in rows.into_iter().enumerate() {
            if row == 1023 {
                pos.deleted |= 1 << src;
            } else {
                if dest < HEIGHT {
                    pos.board[dest] = row;
                } else if row != 0 {
                    return None;
                }
                dest += 1;
            }
        }
        (pos.done() <= plan.lines).then_some(pos)
    }
}

// A second lock is determined by the exact first slot and next kind.
// Keep its complete legal list once per bag, across workers and line goals.
// Never cache a decision about whether a particular goal accepts a clear.
pub(super) struct Opening {
    pos: Position,
    next: [std::sync::OnceLock<Arc<[Placement]>>; KINDS],
}

impl Opening {
    pub(super) fn allows(&self, cache: &mut Cache, p: usize, slot: Cells, plan: &Plan, pinned: bool) -> bool {
        let done = self.pos.done();
        if plan.terminal() && done == plan.lines { return true; }
        // A pinned kind has just one possible destination for this first
        // lock. Use targeted evidence and reuse it in the subset graph.
        if pinned { return cache.legal(&self.pos, p, slot, plan.lines); }
        let Some(cells) = project(slot, self.pos.deleted) else { return false; };
        let choices = self.next[p].get_or_init(|| cache.options(self.pos.board, p));
        choices.iter().any(|&(c, row)| c == cells && (row.is_none() || done < plan.lines))
    }
}

pub(super) struct Openings {
    pinned: [bool; KINDS],
    pub base: Position,
    pub by_kind: [HashMap<Cells, Opening>; KINDS],
    pub targets: [Vec<Cells>; KINDS],
}

impl Openings {
    pub fn new(start: Board, pins: Slots, cache: &mut Cache) -> Self {
        let base = Position { board: start, deleted: 0 };
        let mut targets: [Vec<Cells>; KINDS] = std::array::from_fn(|_| Vec::new());
        let by_kind = std::array::from_fn(|p| {
            cache.options(start, p).iter().map(|&m| {
                targets[p].push(m.0);
                (m.0, Opening { pos: base.after(m), next: Default::default() })
            }).collect()
        });
        Self { pinned: pins.map(|s| s.is_some()), base, by_kind, targets }
    }

    // Generalize discovery::Plan's spin-leading seed to every actual
    // opening single in the selected physics. Order only, never a cut.
    pub fn seed_key(&self, p: usize, pin: Option<Cells>) -> (bool, bool, usize, usize) {
        let choices = &self.by_kind[p];
        let spin = match pin {
            Some(cells) => choices.get(&cells).is_some_and(|s| s.pos.done() != 0),
            None => choices.values().any(|s| s.pos.done() != 0),
        };
        (!spin, pin.is_none(), choices.len(), p)
    }
}

/// Adapted from discovery/one_bag/opening.rs::Pairs. Each newly assigned
/// slot changes just one row and column of the directed two-lock relation.
#[derive(Clone, Copy, Default)]
pub(super) struct Prefix {
    pub known: usize,
    pub skipped: u32,
    first: u8,
    second: [u8; KINDS],
}

impl Prefix {
    pub fn add(
        &mut self,
        plan: &Plan,
        p: usize,
        root: &Openings,
        cache: &mut Cache,
    ) -> bool {
        let slot = |i: usize| plan.slots[i].expect("assigned slot");
        let bit = 1 << p;
        if root.by_kind[p].contains_key(&slot(p)) {
            self.first |= bit as u8;
        } else if !plan.terminal() {
            self.skipped |= bounds::skipped(slot(p));
        }
        let old = self.known;
        self.known |= bit;
        if (self.known & !usize::from(self.first)).count_ones() > 1 {
            return false;
        }
        for other in bits(old) {
            for (a, b) in [(p, other), (other, p)] {
                let Some(pos) = root.by_kind[a].get(&slot(a)) else {
                    continue;
                };
                if pos.allows(cache, b, slot(b), plan, root.pinned[b]) {
                    self.second[a] |= 1 << b;
                }
            }
        }
        // For opening a,b followed by c, at least one of ab,ba,ac,bc
        // must work. Quantify only over already assigned slots.
        for a in bits(self.known) {
            for b in bits(self.known & ((1 << a) - 1)) {
                let pair = (1 << a) | (1 << b);
                let moves = usize::from(self.second[a] | self.second[b]);
                if moves & pair == 0 && self.known & !(moves | pair) != 0 {
                    return false;
                }
            }
        }
        true
    }

    pub fn needs_starter(self) -> bool {
        self.known != usize::from(self.first)
    }

    pub fn possible_orders(self, plan: &Plan, cache: &mut Cache) -> bool {
        debug_assert!(self.known == ALL && !plan.terminal());
        let states: [OnceCell<Option<Position>>; 128] = std::array::from_fn(|_| OnceCell::new());
        naga_standard_rules::possible_orders(self.first, &self.second, |used, p| {
            let pos = states[used].get_or_init(|| Position::subset(plan, used));
            pos.as_ref().is_some_and(|pos| {
                cache.legal(pos, p, plan.slots[p].expect("complete plan"), plan.lines)
            })
        })
    }
}
