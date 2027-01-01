use crate::*;
use clearra_core_domain::piece::piece_kind::PieceKind;
use clearra_supply::{
    execution_automaton::{piece_tag, HoldTransition, SupplyExecutionStep, SupplyProvenanceId},
    hold_automaton::HoldAutomatonState,
    piece_source::PieceSourceId,
};

fn validate_queue(q: &Queue, entry: usize) -> Result<(), String> {
    if !matches!(entry, E | H) {
        return Err("invalid entry mode".into());
    }
    let mut seen = 0usize;
    for &p in q {
        if p >= KINDS || seen & (1 << p) != 0 {
            return Err("expected a permutation of IOTSZJL".into());
        }
        seen |= 1 << p;
    }
    Ok(())
}

// Follow a concrete queue with the production hold automaton. A rank never
// shares state with another rank, even if their prefixes happen to match.
struct Walk<'a> {
    graph: &'a Graph,
    draws: [PieceKind; KINDS],
    trail: [Step; KINDS],
    paths: Option<&'a mut Paths>,
    found: [bool; 2],
}

impl Walk<'_> {
    fn play(
        &mut self,
        used: usize,
        depth: usize,
        action: char,
        step: SupplyExecutionStep,
    ) -> Result<(), String> {
        let piece = usize::from(piece_tag(step.used_piece)) - 1;
        let bit = 1 << piece;
        let node = &self.graph[used];
        if used & bit != 0 || node.spawns & bit == 0 || node.edges[piece].is_none() {
            return Ok(());
        }
        self.trail[depth] = Step { piece, action };
        self.visit(used | bit, depth + 1, step.next_state)
    }

    fn visit(
        &mut self,
        used: usize,
        depth: usize,
        state: HoldAutomatonState,
    ) -> Result<(), String> {
        let node = &self.graph[used];
        if !node.present {
            return Ok(());
        }
        let mode = if state.hold_empty { E } else { H };
        if node.accepting {
            if !self.found[mode] {
                if let Some(paths) = &mut self.paths {
                    paths[mode] = Some(self.trail[..depth].to_vec());
                }
                self.found[mode] = true;
            }
            return Ok(()); // no spawn after the fortieth single
        }
        // Once occupied, the hold can be exchanged but never becomes empty.
        if depth == KINDS || (self.found[H] && (mode == H || self.found[E])) {
            return Ok(());
        }
        let apply = |branch, current, next| {
            state
                .apply(branch, current, next)
                .map_err(|e| format!("hold transition failed: {e:?}"))
        };
        let i = usize::from(state.cursor);
        if i == KINDS {
            if let Some(held) = state.hold_piece {
                if node.spawns == ALL {
                    // Every next-bag draw spawns here, and every exchange
                    // locks the old hold. Even equal kinds require a real swap.
                    let step = apply(HoldTransition::SwapHeld, held, None)?;
                    self.play(used, depth, 'B', step)?;
                }
            }
            return Ok(());
        }
        let current = self.draws[i];
        if node.spawns & (1 << (piece_tag(current) - 1)) == 0 {
            return Ok(()); // cannot hold past block-out
        }
        let step = apply(HoldTransition::UseCurrent, current, None)?;
        self.play(used, depth, 'P', step)?;
        if self.found[H] {
            return Ok(());
        }
        if mode == H {
            let step = apply(HoldTransition::SwapHeld, current, None)?;
            self.play(used, depth, 'X', step)?;
        } else if let Some(&next) = self.draws.get(i + 1) {
            let step = apply(HoldTransition::StoreCurrentThenUseNext, current, Some(next))?;
            self.play(used, depth, 'S', step)?;
        }
        Ok(())
    }
}

fn walk(
    g: &Graph,
    q: &Queue,
    entry: usize,
    paths: Option<&mut Paths>,
) -> Result<[bool; 2], String> {
    validate_queue(q, entry)?;
    let draws = q.map(kind);
    let state = HoldAutomatonState::new(
        PieceSourceId::new(1),
        u16::from(entry == H),
        (entry == H).then_some(draws[0]),
        0,
        0,
        SupplyProvenanceId(1),
    );
    let mut walk = Walk {
        graph: g,
        draws,
        trail: [Step { piece: 0, action: 'P' }; KINDS],
        paths,
        found: [false; 2],
    };
    walk.visit(0, 0, state)?;
    Ok(walk.found)
}

pub fn direct(g: &Graph, q: &Queue, entry: usize) -> Result<Paths, String> {
    let mut paths = [None, None];
    walk(g, q, entry, Some(&mut paths))?;
    Ok(paths)
}

pub fn reference(g: &Graph) -> Coverage {
    let mut result = [[[0u64; WORDS]; 2]; 2];
    for (rank, q) in permutations().iter().enumerate() {
        for entry in [E, H] {
            // The internal permutation index supplies valid draws. A transition
            // error here is a verifier bug, never a failed queue.
            let found = walk(g, q, entry, None).expect("valid standard bag transitions");
            for exit in [E, H] {
                if found[exit] {
                    result[entry][exit][rank / 64] |= 1 << (rank % 64);
                }
            }
        }
    }
    result
}

pub fn audit(plan: &Plan, g: &Graph, coverage: &Coverage) -> Result<usize, String> {
    // Bits after the last rank would inflate a popcount-based summary.
    let tail = RANKS % u64::BITS as usize;
    if tail != 0 && coverage.iter().flatten().any(|m| m[WORDS - 1] >> tail != 0) {
        return Err("coverage includes nonexistent ranks".into());
    }
    let mut replayed = 0;
    for (rank, q) in permutations().iter().enumerate() {
        for entry in [E, H] {
            let paths = direct(g, q, entry)?;
            for exit in [E, H] {
                if contains(&coverage[entry][exit], rank) != paths[exit].is_some() {
                    return Err(format!("coverage mismatch at rank {rank}, {entry} -> {exit}"));
                }
                if let Some(route) = &paths[exit] {
                    check_route(plan, g, q, entry, exit, route)
                        .map_err(|e| format!("rank {rank}, {entry} -> {exit}: {e}"))?;
                    replayed += 1;
                }
            }
        }
    }
    Ok(replayed)
}

// Consume actual draws, independently of both supply verifiers. The first
// piece of the following bag has a distinct identity, even at equal kind.
fn select(
    node: &Node,
    draws: &mut impl Iterator<Item = usize>,
    held: &mut Option<usize>,
    action: char,
) -> Result<usize, String> {
    const NEXT_BAG: usize = KINDS;
    let spawn = |p| {
        if !can_spawn(&node.board, p) || node.spawns & (1 << p) == 0 {
            return Err("blocked spawn or missing graph spawn");
        }
        Ok(())
    };
    let selected = if let Some(current) = draws.next() {
        spawn(current)?; // also required when holding immediately
        match action {
            'P' => return Ok(current),
            'S' if held.is_none() => {
                *held = Some(current);
                draws.next().ok_or("initial hold would play from the next bag")?
            }
            'X' => held.replace(current).ok_or("empty hold exchange")?,
            _ => return Err("invalid in-bag action".into()),
        }
    } else {
        if action != 'B' {
            return Err("expected boundary swap".into());
        }
        for first in 0..KINDS {
            spawn(first)?;
        }
        held.replace(NEXT_BAG).ok_or("empty hold at boundary")?
    };
    if selected == NEXT_BAG {
        return Err("cannot lock a next-bag piece".into());
    }
    spawn(selected)?;
    Ok(selected)
}

pub fn check_route(
    plan: &Plan,
    g: &Graph,
    q: &Queue,
    entry: usize,
    exit: usize,
    route: &[Step],
) -> Result<(), String> {
    validate_queue(q, entry)?;
    if !matches!(exit, E | H) || !(1..=KINDS).contains(&route.len()) {
        return Err("invalid exit or route length".into());
    }
    if plan.progress >= GOAL || !(1..=3).contains(&plan.lines) || plan.progress + plan.lines > GOAL {
        return Err("invalid line target".into());
    }

    let mut draws = q.iter().copied();
    let mut held = if entry == H { draws.next() } else { None };
    let mut board = plan.start;
    let mut physical_to_logical: [i8; HEIGHT] = std::array::from_fn(|i| i as i8);
    let mut used = 0usize;
    let mut deleted = 0u32;
    let mut steps = route.iter();
    loop {
        let node = &g[used];
        if !node.present || node.board != board || node.deleted != deleted {
            return Err("route board or deleted rows disagree with graph".into());
        }
        let singles = deleted.count_ones() as usize;
        let stop = singles == plan.lines && (plan.terminal() || used == ALL);
        if node.accepting != stop {
            return Err("incorrect graph stop condition".into());
        }
        if stop {
            if steps.next().is_some() {
                return Err("extra lock after completion".into());
            }
            break;
        }

        let step = steps.next().ok_or("route stopped early")?;
        let p = select(node, &mut draws, &mut held, step.action)?;
        if p != step.piece || used & (1 << p) != 0 {
            return Err("wrong or repeated locked piece".into());
        }
        let mut target = plan.slots[p].ok_or("missing logical slot")?;
        let evidence = node.edges[p].as_ref().ok_or("missing lock evidence")?;
        let lock = replay(&board, p, &evidence.inputs)?;
        if lock != *evidence {
            return Err("lock evidence disagrees with replay".into());
        }

        // Map cells back before shifting labels. Deleting a physical row
        // reveals one previously invisible logical row at the ceiling.
        let mut logical = lock.cells.map(|(x, y)| (x, physical_to_logical[y as usize]));
        target.sort_unstable();
        logical.sort_unstable();
        if logical != target {
            return Err("lock violates the fixed logical slot".into());
        }
        if let Some(row) = lock.cleared {
            if !lock.spin || singles >= plan.lines {
                return Err("unexpected line clear".into());
            }
            deleted |= 1 << physical_to_logical[row];
            physical_to_logical.copy_within(row + 1.., row);
            physical_to_logical[HEIGHT - 1] = (HEIGHT + singles) as i8;
        }
        used |= 1 << p;
        board = lock.after;
    }
    if held.is_some() != (exit == H) {
        return Err("incorrect exit hold mode".into());
    }
    Ok(())
}
