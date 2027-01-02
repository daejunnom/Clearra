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
    find: impl FnMut(&Board, usize, Cells) -> Option<Lock>,
) -> Result<Graph, String> {
    compile_allowed(plan, &[ALL as u8; ALL + 1], find)
}

pub(crate) fn compile_allowed(
    plan: &Plan, allowed: &[u8; ALL + 1],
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
        let spawns = physics::spawn_mask(&board);
        g[used].spawns = spawns;
        for p in 0..KINDS {
            let bit = 1 << p;
            if spawns & bit == 0 || used & bit != 0 || allowed[used] & bit as u8 == 0 {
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

// In reverse subset order every successor already knows whether it can
// reach an accepting node. Ignoring the incoming supply here gives an upper
// bound only. The forward pass still checks the exact draw and both spawns.
fn useful_edges(g: &Graph) -> [usize; ALL + 1] {
    let mut edges = [0; ALL + 1];
    for (used, node) in g.iter().enumerate().rev() {
        if !node.present || node.accepting {
            continue;
        }
        let mut choices = node.spawns & (ALL ^ used);
        while choices != 0 {
            let p = choices.trailing_zeros() as usize;
            let bit = 1 << p;
            choices &= choices - 1;
            let child = used | bit;
            if node.edges[p].is_some()
                && (edges[child] != 0 || (g[child].present && g[child].accepting))
            {
                edges[used] |= bit;
            }
        }
    }
    edges
}

// A held piece can be exchanged, but hold never becomes empty again.
// The only possible (entry, current mode) pairs are EE, EH, HH.
#[derive(Clone)]
struct Reached {
    ee: Mask,
    eh: Mask,
    hh: Mask,
}

impl Default for Reached {
    fn default() -> Self {
        Self { ee: [0; WORDS], eh: [0; WORDS], hh: [0; WORDS] }
    }
}

pub(crate) fn propagate(g: &Graph, mut stops: Option<&mut StopMasks>) -> Coverage {
    let mut out = [[[0; WORDS]; 2]; 2];
    let moves = useful_edges(g);
    if moves[0] == 0 && !g[0].accepting {
        return out;
    }
    let idx = index();
    // Adding one unused bit advances the numeric subset by at most HALF.
    // The destination at distance HALF reuses the source slot only after
    // the source has been read. Live intervals therefore fit in HALF slots.
    const HALF: usize = 1 << (KINDS - 1);
    let mut reached = vec![Reached::default(); HALF];
    reached[0].ee = idx.full;
    reached[0].hh = idx.full;
    for (used, node) in g.iter().enumerate() {
        let mut pending = moves[used];
        if !node.present || (pending == 0 && !node.accepting) {
            // No incoming bit was issued to a dead node.
            continue;
        }
        let Reached { mut ee, mut eh, mut hh } = std::mem::take(&mut reached[used % HALF]);
        let k = used.count_ones() as usize;
        if node.accepting {
            for w in 0..WORDS {
                out[E][E][w] |= ee[w];
                out[E][H][w] |= eh[w];
                out[H][H][w] |= hh[w];
            }
            if let (Some(masks), Some(layer)) = (stops.as_deref_mut(), k.checked_sub(1)) {
                for w in 0..WORDS {
                    masks[E][layer][w] |= ee[w] | eh[w];
                    masks[H][layer][w] |= hh[w];
                }
            }
            continue;
        }
        if node.spawns != ALL {
            let mut blocked = ALL & !node.spawns;
            while blocked != 0 {
                let piece = blocked.trailing_zeros() as usize;
                blocked &= blocked - 1;
                for w in 0..WORDS {
                    ee[w] &= !idx.at[k][piece][w];
                }
                if k + 1 < KINDS {
                    for w in 0..WORDS {
                        let allowed = !idx.at[k + 1][piece][w];
                        eh[w] &= allowed;
                        hh[w] &= allowed;
                    }
                }
            }
            // A boundary swap requires every possible next draw to spawn.
            if k + 1 == KINDS {
                eh.fill(0);
                hh.fill(0);
            }
        }
        while pending != 0 {
            let p = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            let dst = &mut reached[(used | (1 << p)) % HALF];
            if k + 1 == KINDS {
                // The only unused piece is the remaining draw or reserve.
                for w in 0..WORDS {
                    dst.ee[w] |= ee[w];
                    dst.eh[w] |= eh[w];
                    dst.hh[w] |= hh[w];
                }
            } else {
                // Among the first k+2 draws only held and active are unused.
                let tag = piece_tag(kind(p));
                for w in 0..WORDS {
                    let matched = SupplyWord::matching(
                        ee[w], tag, 0, true, idx.at[k][p][w],
                        || idx.at[k + 1][p][w],
                    );
                    let playable = idx.prefix[k + 1][p][w];
                    dst.ee[w] |= matched.current;
                    dst.eh[w] |= matched.exchange | (eh[w] & playable);
                    dst.hh[w] |= hh[w] & playable;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_frontier_preserves_every_terminal_depth() {
        // Each accepting child reuses the numeric slot of its parent.
        // Reaching one may end play after any of the seven locks.
        let last = 1 << (KINDS - 1);
        let g: Graph = std::array::from_fn(|s| Node {
            present: true,
            spawns: if s == 3 { ALL ^ 4 } else { ALL },
            accepting: s & last != 0,
            edges: std::array::from_fn(|p| (s & (1 << p) == 0).then(Lock::default)),
            ..Node::default()
        });
        let mut masks = [[[0; WORDS]; KINDS]; 2];
        assert_eq!(propagate(&g, Some(&mut masks)), reference(&g));
        for (entry, depths) in masks.iter().enumerate() {
            assert!(depths.iter().all(|m| count(m) != 0 && m[WORDS - 1] >> (RANKS % 64) == 0));
            for (rank, q) in permutations().iter().enumerate() {
                let bits = depths.iter().enumerate().fold(0u8, |bits, (d, mask)| {
                    bits | (u8::from(contains(mask, rank)) << d)
                });
                assert_eq!(bits, direct_stops(&g, q, entry).unwrap(), "rank {rank} entry {entry}");
            }
        }
    }
}
