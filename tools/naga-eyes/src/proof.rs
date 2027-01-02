//! A proof contains one fixed diagram per bag and a rank-indexed strategy.
//! Ranks are lexicographic in IOTSZJL. An entry's nth token is a route
//! (exit followed by action/piece pairs) or @id for a previous literal in
//! this bag. Each step references the lock keyed by (used subset, piece).
//! Checking uses submitted inputs only. It never searches for a replacement
//! lock, supply strategy or child diagram.
use crate::direct::RouteAudit;
use crate::*;
use std::collections::HashMap;
use std::fmt::Write;

const VERSION: &str = concat!(
    "NAGA-CHAIN/1 clearra-naga-eyes/", env!("CARGO_PKG_VERSION"),
    " SRS+/Sonic/AllMini+/10x24/v1 P7/IOTSZJL/lex/v1 target=40"
);

fn mode(m: Modes) -> &'static str {
    match m {
        Modes::Empty => "E",
        Modes::Held => "H",
        Modes::Both => "EH",
    }
}

fn rows(b: &Board) -> String {
    b.iter().map(u16::to_string).collect::<Vec<_>>().join(",")
}

fn bag_header(plan: &Plan, entry: Modes, exit: Option<Modes>) -> String {
    let mut line = format!(
        "BAG {} {} {} {} {}",
        plan.progress, plan.lines, mode(entry), exit.map_or("-", mode), rows(&plan.start)
    );
    // Physical rows run bottom-up. Number logical cells by 10*y+x.
    for slot in &plan.slots {
        match slot {
            None => line.push_str(" -"),
            Some(cells) => {
                let encoded = cells.map(|(x, y)| (10 * i16::from(y) + i16::from(x)).to_string());
                write!(line, " {}", encoded.join(",")).unwrap();
            }
        }
    }
    line
}

fn parse_header(line: &str) -> Result<(Plan, Modes, Option<Modes>), String> {
    let mut tokens = line.split_ascii_whitespace();
    if tokens.next() != Some("BAG") {
        return Err("expected bag header".into());
    }
    let mut field = || tokens.next().ok_or("missing bag field");
    let parse = |s: &str| match s {
        "E" => Ok(Modes::Empty),
        "H" => Ok(Modes::Held),
        "EH" => Ok(Modes::Both),
        _ => Err("invalid boundary mode"),
    };
    let mut plan = Plan {
        progress: field()?.parse().map_err(|_| "invalid progress")?,
        lines: field()?.parse().map_err(|_| "invalid line target")?,
        ..Plan::default()
    };
    let entry = parse(field()?)?;
    let exit = match field()? {
        "-" => None,
        s => Some(parse(s)?),
    };
    for (row, value) in plan.start.iter_mut().zip(field()?.split(',')) {
        *row = value.parse().map_err(|_| "invalid board row")?;
    }
    for slot in &mut plan.slots {
        let s = field()?;
        if s != "-" {
            let mut cells = [(0, 0); 4];
            for (cell, value) in cells.iter_mut().zip(s.split(',')) {
                let i: u16 = value.parse().map_err(|_| "invalid logical cell")?;
                if i as usize >= (HEIGHT + 3) * 10 {
                    return Err("cell outside logical board".into());
                }
                *cell = ((i % 10) as i8, (i / 10) as i8);
            }
            *slot = Some(cells);
        }
    }
    bag::validate(&plan, false)?;
    if plan.terminal() != exit.is_none() || line != bag_header(&plan, entry, exit) {
        return Err("invalid bag header or terminal mode".into());
    }
    Ok((plan, entry, exit))
}

fn edge(used: usize, p: usize, lock: &Lock, progress: usize) -> String {
    let spin = if lock.mini { "mini" } else if lock.spin { "full" } else { "none" };
    let value = |x: Option<usize>| x.map_or_else(|| "-".into(), |i| i.to_string());
    format!(
        "LOCK {used} {} {} {} {} {spin} {} {progress}",
        PIECES[p] as char, lock.inputs, lock.rotation, value(lock.kick), value(lock.cleared)
    )
}

struct Claims {
    locks: [u8; ALL + 1],
    stops: [bool; ALL + 1],
}

impl Claims {
    fn new() -> Self {
        Self { locks: [0; ALL + 1], stops: [false; ALL + 1] }
    }

    fn mark(&mut self, route: &[Step]) {
        let mut used = 0;
        for step in route {
            self.locks[used] |= 1 << step.piece;
            used |= 1 << step.piece;
        }
        self.stops[used] = true;
    }

    fn write(&self, text: &mut String, plan: &Plan, graph: &Graph) {
        for (used, node) in graph.iter().enumerate() {
            let before = plan.progress + node.deleted.count_ones() as usize;
            for p in 0..KINDS {
                if self.locks[used] & (1 << p) != 0 {
                    let lock = node.edges[p].as_ref().expect("replayed step has evidence");
                    let after = before + usize::from(lock.cleared.is_some());
                    writeln!(text, "{}", edge(used, p, lock, after)).unwrap();
                }
            }
            if self.stops[used] {
                writeln!(text, "END {used} {} {before} {}", used.count_ones(), rows(&node.board)).unwrap();
            }
        }
    }
}

fn route_code(exit: usize, route: &[Step]) -> String {
    let mut s = String::with_capacity(1 + 2 * route.len());
    s.push(['E', 'H'][exit]);
    for step in route {
        s.push(step.action);
        s.push(PIECES[step.piece] as char);
    }
    s
}

fn parse_route(s: &str) -> Result<(usize, Route), String> {
    let exit = match s.as_bytes().first() {
        Some(b'E') => E,
        Some(b'H') => H,
        _ => return Err("invalid exit in route".into()),
    };
    if !(3..=1 + 2 * KINDS).contains(&s.len()) || s.len() % 2 == 0 {
        return Err("invalid route length".into());
    }
    let mut route = Vec::with_capacity(s.len() / 2);
    for pair in s.as_bytes()[1..].chunks_exact(2) {
        let piece = PIECES.iter().position(|&p| p == pair[1]).ok_or("invalid route piece")?;
        route.push(Step { piece, action: pair[0] as char });
    }
    Ok((exit, route))
}

/// The next required entry set is this bag's allowed exit set. Each rank
/// chooses a witness using only the current bag; the last bag stops at 40.
pub fn certify(plans: &[Plan], entries: &[Modes]) -> Result<String, String> {
    if plans.is_empty() || plans.len() > GOAL || plans.len() != entries.len() {
        return Err("expected one entry set per bag".into());
    }
    let mut text = format!("{VERSION}\n");
    for (i, plan) in plans.iter().enumerate() {
        let exit = entries.get(i + 1).copied();
        if plan.terminal() != exit.is_none() {
            return Err("the last bag must end at the fortieth single".into());
        }
        let graph = compile(plan)?;
        if let Some(next) = plans.get(i + 1) {
            if plan.progress + plan.lines != next.progress || graph[ALL].board != next.start {
                return Err(format!("disconnected board or progress after bag {i}"));
            }
        }
        writeln!(text, "{}", bag_header(plan, entries[i], exit)).unwrap();
        let mut claims = Claims::new();
        let mut ids = HashMap::new();
        let mut audit = RouteAudit::new(plan, &graph);
        for &entry in entries[i].indices() {
            write!(text, "RANKS {}", ['E', 'H'][entry]).unwrap();
            for (r, q) in permutations().iter().enumerate() {
                let paths = direct(&graph, q, entry)?;
                let (out, route) = exit.unwrap_or(Modes::Both).indices().iter()
                    .find_map(|&m| paths[m].as_deref().map(|steps| (m, steps)))
                    .ok_or_else(|| format!("missing supply in bag {i}, entry {entry}, rank {r}"))?;
                audit.check(q, entry, out, route)?;
                let code = route_code(out, route);
                if let Some(id) = ids.get(&code) {
                    write!(text, " @{id}").unwrap();
                } else {
                    write!(text, " {code}").unwrap();
                    ids.insert(code, ids.len());
                    claims.mark(route);
                }
            }
            text.push('\n');
        }
        claims.write(&mut text, plan, &graph);
    }
    Ok(text)
}

// Only replay edges explicitly listed in the proof. The source boards,
// deleted labels and target states must agree when branches converge.
fn install(node: &mut Node, plan: &Plan, board: Board, deleted: u32, used: usize) -> Result<(), String> {
    if node.present {
        if node.board != board || node.deleted != deleted {
            return Err("conflicting subset states".into());
        }
        return Ok(());
    }
    let n = deleted.count_ones() as usize;
    if n > plan.lines {
        return Err("extra line clear".into());
    }
    node.present = true;
    node.board = board;
    node.deleted = deleted;
    node.accepting = n == plan.lines && (plan.terminal() || used == ALL);
    if !node.accepting {
        for p in 0..KINDS {
            if can_spawn(&board, p) {
                node.spawns |= 1 << p;
            }
        }
    }
    Ok(())
}

fn read_edge(line: &str, plan: &Plan, graph: &mut Graph) -> Result<(), String> {
    let mut fields = line.split_ascii_whitespace().skip(1);
    let used: usize = fields.next().ok_or("missing subset")?.parse().map_err(|_| "bad subset")?;
    let name = fields.next().ok_or("missing piece")?;
    let p = PIECES.iter().position(|&p| name.as_bytes() == [p]).ok_or("invalid lock piece")?;
    let node = graph.get(used).ok_or("invalid subset")?;
    if !node.present || node.accepting || used & (1 << p) != 0 || node.edges[p].is_some() {
        return Err("invalid proof edge".into());
    }
    let lock = replay(&node.board, p, fields.next().ok_or("missing inputs")?)?;
    let deleted = lock.cleared.map_or(node.deleted, |y| bag::erase_row(node.deleted, y));
    let child = used | (1 << p);
    install(&mut graph[child], plan, lock.after, deleted, child)?;
    graph[used].edges[p] = Some(lock);
    Ok(())
}

fn read_ranks(
    ranks: &[&str], plan: &Plan, graph: &Graph, entries: Modes, exits: Modes,
) -> Result<Claims, String> {
    let mut claims = Claims::new();
    let mut routes = Vec::new();
    let mut audit = RouteAudit::new(plan, graph);
    for (&entry, row) in entries.indices().iter().zip(ranks) {
        let mut tokens = row.split_ascii_whitespace();
        if tokens.next() != Some("RANKS") || tokens.next() != Some(["E", "H"][entry]) {
            return Err("missing required entry".into());
        }
        for (rank, q) in permutations().iter().enumerate() {
            let token = tokens.next().ok_or("missing rank")?;
            let &(exit, ref route) = if let Some(id) = token.strip_prefix('@') {
                let index: usize = id.parse().map_err(|_| "invalid path id")?;
                routes.get(index).ok_or("unknown path id")?
            } else {
                let parsed = parse_route(token)?;
                claims.mark(&parsed.1);
                routes.push(parsed);
                routes.last().unwrap()
            };
            if !exits.indices().contains(&exit) {
                return Err("path exit not admitted by child".into());
            }
            audit.check(q, entry, exit, route)
                .map_err(|e| format!("entry {entry}, rank {rank}: {e}"))?;
        }
        if tokens.next().is_some() {
            return Err("unexpected extra rank".into());
        }
    }
    Ok(claims)
}

/// Each successful check validates all required ranks, the complete chain
/// of board/mode boundaries, and the actual fortieth-single stop per path.
/// A proof starting from a supplied midgame position only proves its suffix.
pub fn check(text: &str) -> Result<(Vec<Plan>, Vec<Modes>), String> {
    let mut lines = text.lines().peekable();
    if lines.next() != Some(VERSION) {
        return Err("unsupported proof version or rules".into());
    }
    let (mut plans, mut entries) = (Vec::new(), Vec::new());
    let mut expected = None;
    loop {
        let (plan, entry, exit) = parse_header(lines.next().ok_or("missing bag")?)?;
        if let Some(boundary) = expected {
            if boundary != (plan.start, plan.progress, entry) {
                return Err("disconnected bag boundary".into());
            }
        }
        let mut ranks = Vec::new();
        for _ in entry.indices() {
            ranks.push(lines.next().ok_or("missing rank table")?);
        }
        let mut graph: Graph = std::array::from_fn(|_| Node::default());
        install(&mut graph[0], &plan, plan.start, 0, 0)?;
        let mut evidence = lines.clone();
        while let Some(&line) = lines.peek() {
            if line.starts_with("LOCK ") {
                read_edge(line, &plan, &mut graph)?;
            } else if !line.starts_with("END ") {
                break;
            }
            lines.next();
        }
        let claims = read_ranks(&ranks, &plan, &graph, entry, exit.unwrap_or(Modes::Both))?;
        // Compare every submitted spin, kick, cleared row, cumulative count,
        // stopping depth and board to the replay. Reject unused locks too.
        let mut computed = String::new();
        claims.write(&mut computed, &plan, &graph);
        for line in computed.lines() {
            if evidence.next() != Some(line) {
                return Err("lock or stop evidence mismatch".into());
            }
        }
        if evidence.peek() != lines.peek() {
            return Err("unexpected proof evidence".into());
        }
        expected = exit.map(|m| (graph[ALL].board, plan.progress + plan.lines, m));
        plans.push(plan);
        entries.push(entry);
        if expected.is_none() {
            return if lines.peek().is_none() {
                Ok((plans, entries))
            } else {
                Err("trailing data after goal".into())
            };
        }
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
                match ch {
                    b'#' => plan.start[y] |= 1 << x,
                    b'.' => (),
                    _ => {
                        let p = PIECES.iter().position(|&piece| piece == ch).unwrap();
                        let cells = plan.slots[p].get_or_insert([(0, 0); 4]);
                        cells[sizes[p]] = (x as i8, y as i8);
                        sizes[p] += 1;
                    }
                }
            }
        }
        plan
    }

    fn example() -> Plan {
        fixture(&include_str!("../fixtures/one.txt").replace('O', "."), 39)
    }

    #[test]
    fn two_bag_exchange_and_boundary() {
        let mut plans = [
            fixture(include_str!("../fixtures/first.txt"), 38),
            fixture(include_str!("../fixtures/last.txt"), 39),
        ];
        let entries = [Modes::Both, Modes::Held];
        let text = certify(&plans, &entries).unwrap();
        let (checked, modes) = check(&text).unwrap();
        assert_eq!(modes, entries);
        // A bijection of two valid witnesses preserves every popcount but
        // falsifies the strategy for both supplies. Their opening pairs
        // I,O and L,J are disjoint, even with one hold.
        let row = text.lines().find(|s| s.starts_with("RANKS E ")).unwrap();
        let mut tokens: Vec<_> = row.split_ascii_whitespace().collect();
        tokens.swap(2, RANKS + 1);
        let swapped = text.replacen(row, &tokens.join(" "), 1);
        assert!(check(&swapped).unwrap_err().contains("rank 0"));
        // A final hold exchange must not consume the next bag's first draw.
        let short = row.replacen('B', "P", 1);
        assert_ne!(short, row);
        assert!(check(&text.replacen(row, &short, 1)).is_err());
        for (a, b) in checked.iter().zip(&plans) {
            assert_eq!(a.start, b.start);
            assert_eq!(a.progress, b.progress);
            assert_eq!(a.slots, b.slots);
        }
        let cut = text.find("BAG 39 1 H -").unwrap();
        assert!(check(&text[..cut]).is_err(), "unfulfilled exit");
        let empty_child = text.replacen("BAG 39 1 H -", "BAG 39 1 E -", 1);
        assert!(check(&empty_child).unwrap_err().contains("disconnected"));
        let mut bad = plans[1].clone();
        bad.start[15] = 1;
        let wrong = text.replace(
            &bag_header(&plans[1], Modes::Held, None),
            &bag_header(&bad, Modes::Held, None),
        );
        assert!(check(&wrong).unwrap_err().contains("disconnected"));
        assert!(certify(&plans, &[Modes::Both, Modes::Empty]).is_err());
        plans[1] = bad;
        assert!(certify(&plans, &entries).is_err());
    }

    #[test]
    fn final_prefix_replays_and_rejects_tampering() {
        let plan = example();
        let text = certify(std::slice::from_ref(&plan), &[Modes::Both]).unwrap();
        let (plans, entries) = check(&text).unwrap();
        assert_eq!(entries, [Modes::Both]);
        assert_eq!(plans[0].start, plan.start);
        assert_eq!(plans[0].slots, plan.slots);
        assert_eq!(text, certify(&plans, &entries).unwrap());
        assert!(text.contains("END 4 1 40 "));
        for (from, to) in [
            ("SRS+", "SRS"),
            ("RANKS E ", "RANKS H "),
            ("RANKS H ", "RANKS H @99999 "),
            (" full ", " none "),
            ("END 4 1 40 ", "END 4 2 40 "),
            ("LOCK 0 T ", "LOCK 0 T Q"),
            ("BAG 39 1 EH -", "BAG 38 1 EH -"),
            ("@", "@999999"),
        ] {
            let bad = text.replacen(from, to, 1);
            assert_ne!(text, bad, "{from}");
            assert!(check(&bad).is_err(), "accepted {from} -> {to}");
        }
        assert!(check(&text[..text.len() - 20]).is_err());
        assert!(check(&format!("{text}{text}")).is_err());
        assert!(check(&format!("{VERSION}\n")).is_err());
    }

    #[test]
    fn reject_incomplete_and_uncovered_chains() {
        let mut plan = example();
        assert!(certify(&[], &[]).is_err());
        assert!(certify(&[plan.clone(), plan.clone()], &[Modes::Empty; 2]).is_err());
        plan.progress = 38;
        assert!(certify(std::slice::from_ref(&plan), &[Modes::Empty]).is_err());
        plan.progress = 39;
        plan.slots[0] = None;
        assert!(certify(&[plan], &[Modes::Both]).is_err());
    }
}
