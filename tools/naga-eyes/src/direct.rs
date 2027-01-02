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
    all_depths: bool,
    stops: u8,
    // Within this concrete permutation, the consumed prefix minus the
    // exact held piece fixes both the used set and the lock depth.
    seen: [u8; KINDS + 1],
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
            if depth > 0 {
                self.stops |= 1 << (depth - 1);
            }
            if !self.found[mode] {
                if let Some(paths) = &mut self.paths {
                    paths[mode] = Some(self.trail[..depth].to_vec());
                }
                self.found[mode] = true;
            }
            return Ok(()); // no spawn after the fortieth single
        }
        // Once occupied, the hold can be exchanged but never becomes empty.
        if depth == KINDS || (!self.all_depths && self.found[H] && (mode == H || self.found[E])) {
            return Ok(());
        }
        // Cursor advances strictly, so a repeated state has already been
        // explored to completion. Keep the original first path per exit.
        let visited = &mut self.seen[usize::from(state.cursor)];
        let held = 1u8 << state.hold_piece.map_or(0, piece_tag);
        if *visited & held != 0 {
            return Ok(());
        }
        *visited |= held;
        for (action, step) in turns(&self.draws, state, node.spawns)?.into_iter().flatten() {
            self.play(used, depth, action, step)?;
            if !self.all_depths && self.found[H] {
                break;
            }
        }
        Ok(())
    }
}

// Both discovery and concrete verification start at a real bag boundary.
// check_route still consumes actual draws independently of this automaton.
pub(crate) fn initial(draws: &[PieceKind; KINDS], entry: usize) -> HoldAutomatonState {
    HoldAutomatonState::new(
        PieceSourceId::new(1),
        u16::from(entry == H),
        (entry == H).then_some(draws[0]),
        0,
        0,
        SupplyProvenanceId(1),
    )
}

type Turns = [Option<(char, SupplyExecutionStep)>; 2];

pub(crate) fn turns(
    draws: &[PieceKind; KINDS],
    state: HoldAutomatonState,
    spawns: usize,
) -> Result<Turns, String> {
    let apply = |branch, current, next| {
        state.apply(branch, current, next)
            .map_err(|e| format!("hold transition failed: {e:?}"))
    };
    let mut out = [None, None];
    let i = usize::from(state.cursor);
    if i == KINDS {
        if let Some(held) = state.hold_piece {
            if spawns == ALL {
                // Equal-kind boundary exchange still locks the old held piece.
                out[0] = Some(('B', apply(HoldTransition::SwapHeld, held, None)?));
            }
        }
        return Ok(out);
    }
    let current = draws[i];
    if spawns & (1 << (piece_tag(current) - 1)) == 0 {
        return Ok(out);
    }
    out[0] = Some(('P', apply(HoldTransition::UseCurrent, current, None)?));
    if !state.hold_empty {
        out[1] = Some(('X', apply(HoldTransition::SwapHeld, current, None)?));
    } else if let Some(&next) = draws.get(i + 1) {
        out[1] = Some(('S', apply(HoldTransition::StoreCurrentThenUseNext, current, Some(next))?));
    }
    Ok(out)
}

fn walk(
    g: &Graph,
    q: &Queue,
    entry: usize,
    paths: Option<&mut Paths>,
    all_depths: bool,
) -> Result<([bool; 2], u8), String> {
    validate_queue(q, entry)?;
    let draws = q.map(kind);
    let state = initial(&draws, entry);
    let mut walk = Walk {
        graph: g,
        draws,
        trail: [Step { piece: 0, action: 'P' }; KINDS],
        paths,
        found: [false; 2],
        all_depths,
        stops: 0,
        seen: [0; KINDS + 1],
    };
    walk.visit(0, 0, state)?;
    Ok((walk.found, walk.stops))
}

pub fn direct(g: &Graph, q: &Queue, entry: usize) -> Result<Paths, String> {
    let mut paths = [None, None];
    walk(g, q, entry, Some(&mut paths), false)?;
    Ok(paths)
}

/// Concrete depth oracle for checking all terminal alternatives.
pub fn direct_stops(g: &Graph, q: &Queue, entry: usize) -> Result<u8, String> {
    Ok(walk(g, q, entry, None, true)?.1)
}

pub fn reference(g: &Graph) -> Coverage {
    let mut result = [[[0u64; WORDS]; 2]; 2];
    for (rank, q) in permutations().iter().enumerate() {
        for entry in [E, H] {
            // The internal permutation index supplies valid draws. A transition
            // error here is a verifier bug, never a failed queue.
            let (found, _) = walk(g, q, entry, None, false).expect("valid standard bag transitions");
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
    let mut checked = RouteAudit::new(plan, g);
    for (rank, q) in permutations().iter().enumerate() {
        for entry in [E, H] {
            let paths = direct(g, q, entry)?;
            for exit in [E, H] {
                if contains(&coverage[entry][exit], rank) != paths[exit].is_some() {
                    return Err(format!("coverage mismatch at rank {rank}, {entry} -> {exit}"));
                }
                if let Some(route) = &paths[exit] {
                    checked.check(q, entry, exit, route)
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
    checked: &mut u8,
    draws: &mut impl Iterator<Item = usize>,
    held: &mut Option<usize>,
    action: char,
) -> Result<usize, String> {
    const NEXT_BAG: usize = KINDS;
    let mut spawn = |p: usize| {
        if *checked & (1u8 << p) == 0 {
            if node.spawns & (1usize << p) == 0 || !can_spawn(&node.board, p) {
                return Err("blocked spawn or missing graph spawn");
            }
            *checked |= 1 << p;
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
    RouteAudit::new(plan, g).check(q, entry, exit, route)
}

/// A single immutable diagram and graph own all these proofs. An edge
/// depends only on its board, the fixed slot and the exact input string.
/// Draw consumption, hold selection, row labels and stopping remain specific
/// to each route. A changed graph or plan must start with an empty audit.
pub(crate) struct RouteAudit<'a> {
    plan: &'a Plan,
    graph: &'a Graph,
    spawns: [u8; ALL + 1],
    locks: [u8; ALL + 1],
}

impl<'a> RouteAudit<'a> {
    pub(crate) fn new(plan: &'a Plan, graph: &'a Graph) -> Self {
        Self { plan, graph, spawns: [0; ALL + 1], locks: [0; ALL + 1] }
    }

    pub(crate) fn check(
        &mut self,
        q: &Queue,
        entry: usize,
        exit: usize,
        route: &[Step],
    ) -> Result<(), String> {
        let plan = self.plan;
        let g = self.graph;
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
            let p = select(node, &mut self.spawns[used], &mut draws, &mut held, step.action)?;
            if p != step.piece || used & (1 << p) != 0 {
                return Err("wrong or repeated locked piece".into());
            }
            let lock = node.edges[p].as_ref().ok_or("missing lock evidence")?;
            if self.locks[used] & (1 << p) == 0 {
                let mut target = plan.slots[p].ok_or("missing logical slot")?;
                if replay(&board, p, &lock.inputs)? != *lock {
                    return Err("lock evidence disagrees with replay".into());
                }
                // The graph's deletion mask was checked on entry. Equal masks
                // imply equal physical-to-logical maps regardless of order.
                let mut logical = lock.cells.map(|(x, y)| (x, physical_to_logical[y as usize]));
                target.sort_unstable();
                logical.sort_unstable();
                if logical != target {
                    return Err("lock violates the fixed logical slot".into());
                }
                self.locks[used] |= 1 << p;
            }

            // A clear reveals one previously invisible row at the ceiling.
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_audit_still_consumes_each_draw_and_checks_the_exit() {
        let t = 2;
        let mut plan = Plan { progress: 39, lines: 1, ..Plan::default() };
        plan.start[..3].copy_from_slice(&[1007, 71, 15]);
        plan.slots[t] = Some([(4, 0), (4, 1), (3, 1), (5, 1)]);
        let g = compile(&plan).unwrap();
        let mut checked = RouteAudit::new(&plan, &g);
        let mut queue = [t, 0, 1, 3, 4, 5, 6];
        let play = [Step { action: 'P', piece: t }];
        let hold = [Step { action: 'S', piece: t }];
        checked.check(&queue, E, E, &play).unwrap();
        assert_eq!(checked.locks[0], 1 << t);
        queue.swap(0, 1);
        assert!(checked.check(&queue, E, E, &play).is_err());
        assert!(checked.check(&queue, E, E, &hold).is_err());
        checked.check(&queue, E, H, &hold).unwrap();
        checked.check(&queue, H, H, &play).unwrap();
        assert_eq!(checked.locks[0], 1 << t);
    }
}
