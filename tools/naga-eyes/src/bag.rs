use crate::*;
use clearra_supply::{
    execution_automaton::{piece_tag, SupplyWord},
    queue::queue_pattern_expression::QueuePatternExpression,
};
use std::sync::OnceLock;

const LOGICAL_ROWS: usize = HEIGHT + 3;

pub(crate) fn validate(plan: &Plan, partial: bool) -> Result<(), String> {
    validate_board(&plan.start)?;
    if plan.progress >= GOAL || !(1..=3).contains(&plan.lines) || plan.progress + plan.lines > GOAL {
        return Err("expected 0..39 previous singles and 1..3 new singles up to 40".into());
    }
    let mut occupied = [0u16; LOGICAL_ROWS];
    occupied[..HEIGHT].copy_from_slice(&plan.start);
    if !partial && plan.slots.iter().all(Option::is_none) {
        return Err("expected at least one slot".into());
    }
    for slot in &plan.slots {
        let Some(cells) = slot else {
            if !partial && !plan.terminal() {
                return Err("missing nonterminal slot".into());
            }
            continue;
        };
        for &(x, y) in cells {
            if !(0..10).contains(&x) || !(0..LOGICAL_ROWS as i8).contains(&y) {
                return Err("slot outside logical board".into());
            }
            let row = &mut occupied[y as usize];
            if *row & (1 << x) != 0 {
                return Err("overlapping slots or starting board".into());
            }
            *row |= 1 << x;
        }
    }
    Ok(())
}

pub(crate) fn project(mut cells: Cells, deleted: u32) -> Option<Cells> {
    for (_, y) in &mut cells {
        let bit = 1u32 << *y;
        if deleted & bit != 0 {
            return None;
        }
        *y -= (deleted & (bit - 1)).count_ones() as i8;
        if *y >= HEIGHT as i8 {
            return None;
        }
    }
    Some(cells)
}

pub(crate) fn erase_row(deleted: u32, row: usize) -> u32 {
    let label = (0..LOGICAL_ROWS)
        .filter(|y| deleted & (1 << y) == 0)
        .nth(row)
        .expect("a physical row has a live logical label");
    deleted | (1 << label)
}

/// Every edge adds a bit. With disjoint slots, full logical rows and the
/// compacted board depend only on the set of used pieces, not on their order.
pub fn compile(plan: &Plan) -> Result<Graph, String> {
    compile_with(plan, witness)
}

pub(crate) fn compile_with(
    plan: &Plan,
    mut find: impl FnMut(&Board, usize, Cells) -> Option<Lock>,
) -> Result<Graph, String> {
    validate(plan, false)?;
    let mut g: Graph = std::array::from_fn(|_| Node::default());
    g[0].present = true;
    g[0].board = plan.start;
    for used in 0..=ALL {
        if !g[used].present {
            continue;
        }
        let board = g[used].board;
        let deleted = g[used].deleted;
        let done = deleted.count_ones() as usize;
        if done == plan.lines && (used == ALL || plan.terminal()) {
            g[used].accepting = true;
            continue; // no spawn after the fortieth single
        }
        for p in 0..KINDS {
            let bit = 1 << p;
            if !can_spawn(&board, p) {
                continue;
            }
            g[used].spawns |= bit; // even a draw to be held has to spawn
            if used & bit != 0 {
                continue;
            }
            let Some(cells) = plan.slots[p].and_then(|slot| project(slot, deleted)) else {
                continue;
            };
            let Some(lock) = find(&board, p, cells) else {
                continue;
            };
            if done == plan.lines && lock.cleared.is_some() {
                continue;
            }
            let next = lock.cleared.map_or(deleted, |row| erase_row(deleted, row));
            let child = &mut g[used | bit];
            assert!(!child.present || (child.board == lock.after && child.deleted == next),
                    "inconsistent fixed-slot subset");
            child.present = true;
            child.board = lock.after;
            child.deleted = next;
            g[used].edges[p] = Some(lock);
        }
    }
    Ok(g)
}

struct Index {
    queues: Vec<Queue>,
    at: [[Mask; KINDS]; KINDS],
    prefix: [[Mask; KINDS]; KINDS],
    full: Mask,
}

fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        let source = QueuePatternExpression::parse("P7", RANKS).expect("Clearra P7 pattern");
        assert_eq!(source.pattern_count(), RANKS);
        let mut queues = Vec::with_capacity(RANKS);
        let mut draws = Vec::with_capacity(KINDS);
        for rank in 0..RANKS {
            source.write_sequence_at(rank, &mut draws);
            let q: Queue = std::array::from_fn(|i| usize::from(piece_tag(draws[i])) - 1);
            assert_eq!(q.iter().fold(0usize, |s, p| s | (1 << p)), ALL);
            queues.push(q);
        }
        queues.sort_unstable(); // stable certificate order I,O,T,S,Z,J,L
        assert!(queues.windows(2).all(|w| w[0] != w[1]));
        let mut at = [[[0u64; WORDS]; KINDS]; KINDS];
        let mut full = [0u64; WORDS];
        for (r, q) in queues.iter().enumerate() {
            full[r / 64] |= 1 << (r % 64);
            for (i, &p) in q.iter().enumerate() {
                at[i][p][r / 64] |= 1 << (r % 64);
            }
        }
        let mut prefix = at;
        for i in 1..KINDS {
            for p in 0..KINDS {
                for w in 0..WORDS {
                    prefix[i][p][w] |= prefix[i - 1][p][w];
                }
            }
        }
        Index { queues, at, prefix, full }
    })
}

pub fn permutations() -> &'static [Queue] {
    &index().queues
}

/// For each entry, propagate only ranks that can reach (used, hold mode).
/// The 16 padding bits in the last word are never set.
pub fn verify(g: &Graph) -> Coverage {
    propagate(g, None)
}

pub(crate) type StopMasks = [[Mask; KINDS]; 2];

pub(crate) fn propagate(g: &Graph, mut stops: Option<&mut StopMasks>) -> Coverage {
    let idx = index();
    let mut out = [[[0; WORDS]; 2]; 2];
    for entry in [E, H] {
        let mut reached = vec![[[0u64; WORDS]; 2]; ALL + 1];
        reached[0][entry] = idx.full;
        for (used, node) in g.iter().enumerate() {
            if !node.present {
                continue;
            }
            let k = used.count_ones() as usize;
            for mode in [E, H] {
                let mut active = reached[used][mode];
                if active.iter().all(|&word| word == 0) {
                    continue;
                }
                if node.accepting {
                    if let Some(ref mut masks) = stops {
                        for (dst, src) in masks[entry][k - 1].iter_mut().zip(active) {
                            *dst |= src;
                        }
                    }
                    for (dst, src) in out[entry][mode].iter_mut().zip(active) {
                        *dst |= src;
                    }
                    continue;
                }
                if k == KINDS {
                    continue;
                }
                let cursor = k + usize::from(mode == H);
                if node.spawns != ALL {
                    // At the boundary all seven possible next draws must spawn.
                    if cursor == KINDS {
                        continue;
                    }
                    for p in 0..KINDS {
                        if node.spawns & (1 << p) == 0 {
                            for (word, blocked) in active.iter_mut().zip(idx.at[cursor][p]) {
                                *word &= !blocked;
                            }
                        }
                    }
                }
                for p in 0..KINDS {
                    let bit = 1 << p;
                    if used & bit != 0 || node.spawns & bit == 0 || node.edges[p].is_none() {
                        continue;
                    }
                    let dst = &mut reached[used | bit];
                    for (w, &word) in active.iter().enumerate() {
                        if mode == E {
                            let matched = SupplyWord::matching(
                                word, piece_tag(kind(p)), 0, k + 1 < KINDS, idx.at[k][p][w],
                                || idx.at[k + 1][p][w],
                            );
                            dst[E][w] |= matched.current;
                            dst[H][w] |= matched.exchange;
                        } else if cursor == KINDS {
                            dst[H][w] |= word; // only the held piece remains
                        } else {
                            // Among the first k+2 draws only held and active are unused.
                            dst[H][w] |= word & idx.prefix[cursor][p][w];
                        }
                    }
                }
            }
        }
    }
    out
}
