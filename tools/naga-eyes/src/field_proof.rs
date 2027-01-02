//! Compact certificates for a common physical field per bag. Only logical
//! slots are supplied. Reconstruct the lock graph and replay a concrete
//! witness for every required (entry, permutation), independent of discovery.
use crate::direct::RouteAudit;
use crate::*;
use std::fmt::Write;

const VERSION: &str = concat!(
    "NAGA/FIELD/1 clearra-naga-eyes/", env!("CARGO_PKG_VERSION"),
    " SRS+/Sonic/AllMini+/10x24/v1 P7/IOTSZJL/lex/v1 target=40"
);

fn header(plan: &Plan, entry: Modes) -> String {
    let mode = match entry {
        Modes::Empty => "E",
        Modes::Held => "H",
        Modes::Both => "EH",
    };
    let rows = plan.start.map(|n| n.to_string()).join(",");
    format!("BAG {} {} {mode} {rows}", plan.progress, plan.lines)
}

fn diagram(plan: &Plan) -> String {
    let mut line = String::from("SLOTS");
    for slot in &plan.slots {
        match slot {
            None => line.push_str(" -"),
            Some(cells) => {
                let ids = cells.map(|(x, y)| (10 * i16::from(y) + i16::from(x)).to_string());
                write!(line, " {}", ids.join(",")).unwrap();
            }
        }
    }
    line
}

/// Serialize a candidate strategy. Always call check before accepting it.
pub fn certify(variants: &[Vec<Plan>], entries: &[Modes]) -> Result<String, String> {
    if variants.is_empty() || variants.len() > GOAL || entries.len() != variants.len() {
        return Err("expected one entry set per bag".into());
    }
    let mut text = format!("{VERSION}\n");
    for (index, (plans, &entry)) in variants.iter().zip(entries).enumerate() {
        let first = plans.first().ok_or("empty field strategy")?;
        writeln!(text, "{}", header(first, entry)).unwrap();
        for plan in plans {
            bag::validate(plan, false)?;
            if plan.progress != first.progress || plan.start != first.start || plan.lines != first.lines {
                return Err("variants disagree about the bag".into());
            }
            if plan.terminal() != (index + 1 == entries.len()) {
                return Err("expected the fortieth single in the last bag".into());
            }
            writeln!(text, "{}", diagram(plan)).unwrap();
        }
    }
    Ok(text)
}

fn parse_header(line: &str) -> Result<(Plan, Modes), String> {
    let mut fields = line.split_ascii_whitespace();
    if fields.next() != Some("BAG") {
        return Err("expected bag header".into());
    }
    let mut next = || fields.next().ok_or("missing bag field");
    let mut plan = Plan {
        progress: next()?.parse().map_err(|_| "invalid progress")?,
        lines: next()?.parse().map_err(|_| "invalid lines")?,
        ..Plan::default()
    };
    let entry = match next()? {
        "E" => Modes::Empty,
        "H" => Modes::Held,
        "EH" => Modes::Both,
        _ => return Err("invalid entry mode".into()),
    };
    for (row, n) in plan.start.iter_mut().zip(next()?.split(',')) {
        *row = n.parse().map_err(|_| "invalid row")?;
    }
    bag::validate(&plan, true)?;
    if line != header(&plan, entry) {
        return Err("noncanonical bag header".into());
    }
    Ok((plan, entry))
}

fn parse_diagram(line: &str, mut plan: Plan) -> Result<Plan, String> {
    for (slot, token) in plan.slots.iter_mut().zip(line.split_ascii_whitespace().skip(1)) {
        if token == "-" {
            continue;
        }
        let mut cells = [(0, 0); 4];
        for (cell, value) in cells.iter_mut().zip(token.split(',')) {
            let id: usize = value.parse().map_err(|_| "invalid logical cell")?;
            if id >= (HEIGHT + 3) * 10 {
                return Err("logical cell out of bounds".into());
            }
            *cell = ((id % 10) as i8, (id / 10) as i8);
        }
        *slot = Some(cells);
    }
    if line != diagram(&plan) {
        return Err("noncanonical field diagram".into());
    }
    Ok(plan)
}

pub(crate) fn check_bag(plans: &[Plan], entries: Modes, exits: Modes) -> Result<Board, String> {
    let base = plans.first().ok_or("empty field strategy")?;
    let mut end = None;
    let mut seen = [[0_u64; WORDS]; 2];
    for plan in plans {
        if (plan.start, plan.progress, plan.lines) != (base.start, base.progress, base.lines) {
            return Err("variants disagree about the bag".into());
        }
        let mut graph = compile(plan)?;
        let mut used = 0;
        for (piece, slot) in plan.slots.iter().enumerate() {
            if slot.is_some() {
                used |= 1usize << piece;
            }
        }
        if !graph[used].accepting {
            return Err("unreachable field at the declared stop".into());
        }
        let board = graph[used].board;
        if end.replace(board).is_some_and(|expected| expected != board) {
            return Err("variants reach different physical fields".into());
        }
        // compile stops at the fortieth single even when slots remain.
        // Such a prefix is a dead end for this diagram. Never continue
        // past it or count its coverage towards a different final field.
        if plan.terminal() {
            for (subset, node) in graph.iter_mut().enumerate() {
                if subset != used && node.accepting {
                    node.accepting = false;
                    node.present = false;
                }
            }
        }
        let coverage = verify(&graph);
        let mut audit = RouteAudit::new(plan, &graph);
        for &entry in entries.indices() {
            let possible = accepted(&coverage[entry], exits);
            for (word, &bits) in possible.iter().enumerate() {
                let mut new = bits & !seen[entry][word];
                while new != 0 {
                    let rank = word * 64 + new.trailing_zeros() as usize;
                    let q = permutations().get(rank).ok_or("invalid rank")?;
                    let paths = direct(&graph, q, entry)?;
                    let (out, route) = exits.indices().iter()
                        .find_map(|&m| paths[m].as_deref().map(|r| (m, r)))
                        .ok_or("coverage has no concrete witness")?;
                    audit.check(q, entry, out, route)?;
                    new &= new - 1;
                }
                seen[entry][word] |= bits;
            }
        }
    }
    for &entry in entries.indices() {
        if let Some(rank) = first_missing(&seen[entry]) {
            return Err(format!("missing supply at entry {entry}, rank {rank}"));
        }
    }
    end.ok_or_else(|| "empty field strategy".into())
}

/// A nonzero progress or a supplied start field proves only that suffix.
pub fn check(text: &str) -> Result<(Vec<Vec<Plan>>, Vec<Modes>), String> {
    let mut lines = text.lines().peekable();
    if lines.next() != Some(VERSION) {
        return Err("unsupported field proof version or rules".into());
    }
    let mut variants = Vec::new();
    let mut entries = Vec::new();
    let mut next = parse_header(lines.next().ok_or("missing bag")?)?;
    loop {
        let (base, entry) = next;
        let mut plans = Vec::new();
        while let Some(line) = lines.next_if(|s| s.starts_with("SLOTS ")) {
            plans.push(parse_diagram(line, base.clone())?);
        }
        let child = lines.next().map(parse_header).transpose()?;
        if base.terminal() != child.is_none() {
            return Err("expected the fortieth single in the last bag".into());
        }
        let exits = child.as_ref().map_or(Modes::Both, |(_, mode)| *mode);
        let board = check_bag(&plans, entry, exits)
            .map_err(|e| format!("bag {}: {e}", entries.len() + 1))?;
        variants.push(plans);
        entries.push(entry);
        let Some((plan, mode)) = child else {
            return Ok((variants, entries));
        };
        if plan.start != board || plan.progress != base.progress + base.lines {
            return Err("disconnected board or progress".into());
        }
        next = (plan, mode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(text: &str, progress: usize) -> Plan {
        let mut plan = Plan { progress, lines: 1, ..Plan::default() };
        let mut sizes = [0; KINDS];
        for (y, row) in text.lines().rev().enumerate() {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    plan.start[y] |= 1 << x;
                } else if ch != b'.' {
                    let p = PIECES.iter().position(|&piece| piece == ch).unwrap();
                    let cells = plan.slots[p].get_or_insert([(0, 0); 4]);
                    cells[sizes[p]] = (x as i8, y as i8);
                    sizes[p] += 1;
                }
            }
        }
        plan
    }

    #[test]
    fn strategy_round_trip_replays_every_entry_and_rank() {
        let mut final_bag = fixture(include_str!("../fixtures/two.txt"), 38);
        final_bag.lines = 2;
        let variants = vec![vec![final_bag]];
        let entries = vec![Modes::Both];
        let proof = certify(&variants, &entries).unwrap();
        assert_eq!(check(&proof).unwrap(), (variants, entries));
    }

    #[test]
    fn a_partial_coloring_can_supply_some_ranks_of_a_common_field() {
        let partial = fixture(
            ".....S....\n.....SS...\n.....JS...\n.ZZ..JT...\nOOZZJJTT.L\nOOIIIITLLL", 39,
        );
        let alternate = fixture(
            include_str!("../fixtures/bootstrap.txt").split("---").next().unwrap().trim(), 39,
        );
        let entries = vec![Modes::Both];
        let mut variants = vec![vec![partial]];
        let incomplete = certify(&variants, &entries).unwrap();
        assert!(check(&incomplete).unwrap_err().contains("missing supply"));
        variants[0].push(alternate);
        let proof = certify(&variants, &entries).unwrap();
        assert_eq!(check(&proof).unwrap(), (variants, entries));
    }

    #[test]
    fn all_ranks_with_an_admitted_exit_and_connected_board() {
        let first = fixture(include_str!("../fixtures/first.txt"), 38);
        let last = fixture(include_str!("../fixtures/last.txt"), 39);
        let plans = vec![vec![first], vec![last]];
        let entries = [Modes::Both, Modes::Held];
        let proof = certify(&plans, &entries).unwrap();
        assert_eq!(check_bag(&plans[0], entries[0], entries[1]).unwrap(), plans[1][0].start);
        assert!(check_bag(&plans[0], entries[0], Modes::Empty).is_err());
        // A legacy last-bag dictionary allows several different stopping
        // fields. Its six-piece endpoint is not itself universal.
        assert!(check(&proof).unwrap_err().contains("bag 2: missing supply"));
        let mut altered = plans;
        altered[1][0].start[18] = 1;
        let bad = certify(&altered, &entries).unwrap();
        assert!(check(&bad).unwrap_err().contains("disconnected"));
    }

    #[test]
    fn exact_terminal_slots_and_consistent_endpoint_required() {
        let plan = fixture(include_str!("../fixtures/one.txt"), 39);
        let mut prefix = plan.clone();
        prefix.slots[1] = None;
        let proof = certify(&[vec![plan.clone(), prefix]], &[Modes::Both]).unwrap();
        assert!(check(&proof).unwrap_err().contains("different physical fields"));
        let proof = certify(&[vec![plan]], &[Modes::Empty]).unwrap();
        assert!(check(&proof).unwrap_err().contains("missing supply"));
        assert!(check(&proof.replace("SRS+", "SRS")).is_err());
        assert!(check(&proof.replace("SLOTS ", "SLOTS - ")).is_err());
        assert!(check(&proof.replace("BAG 39", "BAG 38")).is_err());
        assert!(check(&format!("{proof}{proof}")).is_err());
        assert!(certify(&[Vec::new()], &[Modes::Empty]).is_err());
    }
}
