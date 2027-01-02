use clearra_naga_eyes::*;
mod order_report;
use std::{fs, path::Path};
use clearra_core_domain::execution_cancellation::CancellationToken;
use chain::{Outcome, Search};
use std::{env, io::{self, Read}, process::ExitCode};

const HELP: &str = "clearra-naga-eyes replay PIECE INPUTS
clearra-naga-eyes verify PROGRESS LINES [--entry E|H|both] [--exit E|H|both] [--queue IOTSZJL] [--spin-orders] [--audit]
clearra-naga-eyes verify-field PROGRESS LINES [--entry E|H|both] [--exit E|H|both] [--spin-orders] [--audit]
clearra-naga-eyes generate PROGRESS [--fixed] [--entry E|H|both] [--lines 1|2|3] [--steps N] [--limit N] [--workers N] [--audit]
clearra-naga-eyes search PROGRESS [--branch|--mixed|--bfs|--fixed|--dfs|--hybrid] [--list-fields] [--reuse PATH] [--until-bags N] [--entry E|H|both] [--lines 1|2|3] [--workers N] [--steps N] [--checkpoint PATH] [--save-every N] [--proof PATH]
clearra-naga-eyes resume PATH [--branch [--reuse PATH]|--mixed] [--list-fields] [--until-bags N] [--workers N] [--steps N] [--save-every N] [--proof PATH]
clearra-naga-eyes tree CHECKPOINT
clearra-naga-eyes check < proof.txt
Read ten-column rows from stdin, top first. Use . for empty, # for occupied,
and IOTSZJL for optional pins. For verify-field separate the start and final
boards by a line containing ---. The final board accepts only # and dots.
Generate and search require a common final board. Use --fixed to require
one placement diagram per bag. Verify always checks one fixed diagram.
A single unpinned board, including an empty board (..........), defaults
to --branch. Each worker owns its node and tries 3 singles before 2.
A single is allowed only at progress 0 or 39. After a completed goal,
workers take the deepest confirmed field, preferring higher spin counts
at equal depth. They backtrack without waiting for other workers.
Other inputs default to --mixed, which descends on 2s after a full 3 pass.
--bfs drains the entire 2 tier. --list-fields prints verified children.
Resume detects the saved strategy. To switch to --branch, pass a copy
of a verified MIXED1 opening from the empty board with no pins or guides.
Import requires the completed 3/2 passes at the 1/2/1 boundary. It keeps
the first two bags and reopens the first bag for more candidates.
Only this import accepts --reuse on resume.
resume --mixed upgrades BFS1. tree prints the active empty-root checkpoint tree.
--hybrid preserves spin-word DFS, --dfs requests ordered traversal.
--reuse PATH accepts prior end fields separated by --- as untrusted hints.
--until-bags N pauses at a nonterminal bag boundary and returns code 3.
Defaults are entry E, goal 40 singles, unlimited steps, one result.
See tools/naga-eyes/README.md.";

fn piece(ch: u8) -> Result<usize, String> {
    PIECES.iter().position(|&c| c == ch).ok_or_else(|| "expected IOTSZJL".into())
}

fn queue(s: &str) -> Result<Queue, String> {
    let mut result = [0; KINDS];
    let mut used = 0usize;
    if s.len() == KINDS {
        for (idx, ch) in s.bytes().enumerate() {
            result[idx] = piece(ch)?;
            used |= 1 << result[idx];
        }
    }
    if used != ALL {
        return Err("expected a permutation of IOTSZJL".into());
    }
    Ok(result)
}

fn show(q: &Queue) -> String {
    q.iter().map(|&p| PIECES[p] as char).collect()
}

fn read_input() -> Result<String, String> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).map_err(|e| e.to_string())?;
    Ok(input)
}

fn read_plan(with_slots: bool) -> Result<Plan, String> {
    parse_plan(&read_input()?, with_slots)
}

fn read_field() -> Result<(Plan, Board), String> {
    let input = read_input()?.replace("\r\n", "\n");
    let (start, end) = input.split_once("\n---\n").ok_or("expected start, ---, final board")?;
    if end.is_empty() {
        return Err("expected an explicit final board".into());
    }
    let target = parse_plan(end, false)?.start;
    validate_board(&target)?;
    Ok((parse_plan(start, true)?, target))
}

fn parse_plan(input: &str, with_slots: bool) -> Result<Plan, String> {
    let rows: Vec<_> = input.lines().collect();
    if with_slots && rows.is_empty() {
        return Err("use .......... as an explicit empty field on stdin".into());
    }
    let max = if with_slots { HEIGHT + 3 } else { HEIGHT };
    if rows.len() > max {
        return Err(format!("expected at most {max} rows"));
    }
    let mut plan = Plan::default();
    let mut sizes = [0; KINDS];
    for (y, row) in rows.iter().rev().enumerate() {
        if row.len() != 10 {
            return Err("expected exactly ten columns per row".into());
        }
        for (x, ch) in row.bytes().enumerate() {
            match ch {
                b'.' => (),
                b'#' if y < HEIGHT => plan.start[y] |= 1 << x,
                b'#' => return Err("starting block above ceiling".into()),
                _ if with_slots => {
                    let p = piece(ch)?;
                    if sizes[p] == 4 {
                        return Err("more than four cells for a piece".into());
                    }
                    let cells = plan.slots[p].get_or_insert([(0, 0); 4]);
                    cells[sizes[p]] = (x as i8, y as i8);
                    sizes[p] += 1;
                }
                _ => return Err("board accepts only . and #".into()),
            }
        }
    }
    if sizes.iter().any(|&n| n != 0 && n != 4) {
        return Err("a target must contain four cells".into());
    }
    Ok(plan)
}

fn modes(s: &str) -> Result<Modes, String> {
    match s {
        "E" => Ok(Modes::Empty),
        "H" => Ok(Modes::Held),
        "both" => Ok(Modes::Both),
        _ => Err("expected E, H or both".into()),
    }
}

fn mode(m: usize) -> char {
    ['E', 'H'][m]
}

fn print_lock(p: usize, lock: &Lock) {
    let spin = if lock.mini { "mini" } else if lock.spin { "full" } else { "none" };
    let value = |n: Option<usize>| n.map_or_else(|| "-".to_owned(), |x| x.to_string());
    println!("piece={} inputs={} rotation={} kick={} spin={} cleared={} cells={:?}",
             PIECES[p] as char, lock.inputs, lock.rotation, value(lock.kick),
             spin, value(lock.cleared), lock.cells);
}

fn print_paths(plan: &Plan, g: &Graph, q: &Queue, entry: usize, exits: Modes) -> Result<(), String> {
    let paths = direct(g, q, entry)?;
    for &exit in exits.indices() {
        let Some(route) = &paths[exit] else {
            println!("queue={} entry={} exit={} unreachable", show(q), mode(entry), mode(exit));
            continue;
        };
        check_route(plan, g, q, entry, exit, route)?;
        println!("queue={} entry={} exit={} locks={}", show(q), mode(entry), mode(exit), route.len());
        let mut used = 0;
        for step in route {
            let p = step.piece;
            print!("action={} ", step.action);
            print_lock(p, g[used].edges[p].as_ref().unwrap());
            used |= 1 << p;
        }
        println!("after={:?}", g[used].board);
    }
    Ok(())
}

fn print_counts(c: &Coverage, entry: usize, exits: Modes) {
    let hits = accepted(&c[entry], exits);
    let first = first_missing(&hits);
    println!("entry={} to_E={} to_H={} selected={} first_missing={}",
             mode(entry), count(&c[entry][E]), count(&c[entry][H]), count(&hits),
             first.map_or_else(|| "-".into(), |r| show(&permutations()[r])));
}

fn print_audit(plan: &Plan, graph: &Graph, coverage: &Coverage) -> Result<(), String> {
    let replayed = audit(plan, graph, coverage)?;
    println!("audit_bits={} replayed={replayed}", 4 * RANKS);
    Ok(())
}

fn verify_command(field: bool, progress: &str, lines: &str, flags: &[String]) -> Result<ExitCode, String> {
    let mut entries = Modes::Empty;
    let mut exits = Modes::Both;
    let mut sample = None;
    let mut spin_orders = false;
    let mut cross_check = false;
    let mut args = flags.iter();
    while let Some(arg) = args.next() {
        if arg == "--spin-orders" {
            spin_orders = true;
            continue;
        }
        if arg == "--audit" {
            cross_check = true;
            continue;
        }
        let val = args.next().ok_or(HELP)?;
        match arg.as_str() {
            "--entry" => entries = modes(val)?,
            "--exit" => exits = modes(val)?,
            "--queue" if !field => sample = Some(queue(val)?),
            _ => return Err(HELP.into()),
        }
    }
    let (mut plan, target) = if field {
        let (template, end) = read_field()?;
        (template, Some(end))
    } else {
        (read_plan(true)?, None)
    };
    plan.progress = progress.parse().map_err(|_| "invalid progress")?;
    plan.lines = lines.parse().map_err(|_| "invalid lines")?;
    if plan.terminal() && exits != Modes::Both {
        return Err("there is no next bag after the fortieth single".into());
    }
    if spin_orders && (plan.lines != 3 || plan.terminal()) {
        return Err("--spin-orders requires three singles in a nonterminal bag".into());
    }
    let c = if let Some(end) = target {
        let (coverage, variants) = if spin_orders {
            let (coverage, plans) = field_layouts(&plan, end)?;
            order_report::field(&plans, &coverage, entries, exits, cross_check)?;
            (coverage, plans)
        } else {
            field_coverage(&plan, end)?
        };
        if cross_check {
            print_field_audit(&variants, end, &coverage)?;
        }
        println!("terminal={} ranks={RANKS} mode=field variants={}", plan.terminal(), variants.len());
        println!("end_board={end:?}");
        coverage
    } else {
        let graph = compile(&plan)?;
        let coverage = verify(&graph);
        if spin_orders {
            order_report::fixed(&plan, &graph, &coverage, entries, exits, cross_check)?;
        }
        if cross_check {
            print_audit(&plan, &graph, &coverage)?;
        }
        println!("terminal={} ranks={RANKS} nodes={} edges={}", plan.terminal(),
                 graph.iter().filter(|n| n.present).count(),
                 graph.iter().flat_map(|n| &n.edges).flatten().count());
        if let Some(q) = sample {
            for &m in entries.indices() {
                print_paths(&plan, &graph, &q, m, exits)?;
            }
        }
        if !plan.terminal() && graph[ALL].accepting {
            println!("end_board={:?}", graph[ALL].board);
        }
        coverage
    };
    for &m in entries.indices() {
        print_counts(&c, m, exits);
    }
    if !plan.terminal() {
        println!("minimal_exits={:?}", minimal_exits(&c, entries));
    }
    let ok = universal(&c, entries, exits);
    println!("universal={ok}");
    Ok(if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

// Keep the diagram between the delimiters directly readable by verify.
fn print_plan(plan: &Plan) {
    let mut rows = [[b'.'; 10]; HEIGHT + 3];
    for (row, bits) in rows.iter_mut().zip(plan.start) {
        for (x, cell) in row.iter_mut().enumerate() {
            if bits & (1 << x) != 0 {
                *cell = b'#';
            }
        }
    }
    for (p, slot) in plan.slots.iter().enumerate() {
        if let Some(cells) = slot {
            for &(x, y) in cells {
                rows[y as usize][x as usize] = PIECES[p];
            }
        }
    }
    println!("plan_begin");
    for row in rows.iter().rev().skip_while(|r| **r == [b'.'; 10]) {
        println!("{}", std::str::from_utf8(row).expect("ASCII diagram"));
    }
    println!("plan_end");
}

fn print_field_audit(plans: &[Plan], end: Board, coverage: &Coverage) -> Result<(), String> {
    let replayed = audit_field(plans, end, coverage)?;
    println!("audit_bits={} replayed={replayed}", 4 * RANKS);
    Ok(())
}

fn print_variants(plans: &[Plan]) {
    println!("mode=field variants={}", plans.len());
    for (i, plan) in plans.iter().enumerate() {
        println!("variant={}", i + 1);
        print_plan(plan);
    }
}

fn print_candidate(
    index: usize, candidate: &Candidate, entries: Modes, cross_check: bool,
) -> Result<(), String> {
    let plan = &candidate.plan;
    if cross_check && !candidate.variants.is_empty() {
        let end = candidate.end_board.ok_or("field candidate missing target")?;
        let exits = if plan.terminal() { Vec::new() } else {
            minimal_exits(&candidate.coverage, entries)
        };
        if candidate.variants.first() != Some(plan) || candidate.exits != exits
            || !universal(&candidate.coverage, entries, Modes::Both)
        {
            return Err("invalid field candidate".into());
        }
        print_field_audit(&candidate.variants, end, &candidate.coverage)?;
    } else if cross_check {
        let graph = compile(plan)?;
        let coverage = verify(&graph);
        let (exits, end) = if plan.terminal() {
            (Vec::new(), None)
        } else {
            (minimal_exits(&coverage, entries), Some(graph[ALL].board))
        };
        if coverage != candidate.coverage
            || !universal(&coverage, entries, Modes::Both)
            || candidate.exits != exits
            || candidate.end_board != end
        {
            return Err("generated candidate disagrees with fixed-plan verification".into());
        }
        if let Some(stops) = &candidate.stops {
            for (r, q) in permutations().iter().enumerate() {
                for entry in [E, H] {
                    if direct_stops(&graph, q, entry)? != stops[entry][r] {
                        return Err(format!("terminal depth mismatch at rank {r}"));
                    }
                }
            }
        }
        print_audit(plan, &graph, &coverage)?;
    }
    println!("candidate={index} progress={} lines={} terminal={}",
             plan.progress, plan.lines, plan.terminal());
    if candidate.variants.is_empty() {
        print_plan(plan);
    } else {
        print_variants(&candidate.variants);
    }
    for &m in entries.indices() {
        print_counts(&candidate.coverage, m, Modes::Both);
        if let Some(stops) = &candidate.stops {
            let shortest = stops[m].iter().map(|v| v.trailing_zeros() + 1);
            println!("entry={} min_locks={} worst_min_locks={} max_locks={}",
                     mode(m), shortest.clone().min().unwrap(), shortest.max().unwrap(),
                     stops[m].iter().map(|v| 8 - v.leading_zeros()).max().unwrap());
        }
    }
    if let Some(end) = candidate.end_board {
        if plan.terminal() {
            println!("minimal_exits=-");
        } else {
            println!("minimal_exits={:?}", candidate.exits);
        }
        println!("end_board={end:?}");
    } else {
        println!("minimal_exits=- end_board=-");
    }
    Ok(())
}

fn generate_command(progress: &str, flags: &[String]) -> Result<ExitCode, String> {
    let progress = progress.parse().map_err(|_| "invalid progress")?;
    let mut entries = Modes::Empty;
    let mut lines = None;
    let mut steps: Option<u64> = None;
    let mut limit = 1usize;
    let mut fixed = false;
    let mut workers = chain::default_workers();
    let mut cross_check = false;
    let mut args = flags.iter();
    while let Some(arg) = args.next() {
        if arg == "--fixed" {
            fixed = true;
            continue;
        }
        if arg == "--audit" {
            cross_check = true;
            continue;
        }
        let val = args.next().ok_or(HELP)?;
        match arg.as_str() {
            "--entry" => entries = modes(val)?,
            "--lines" => lines = Some(val.parse().map_err(|_| "invalid lines")?),
            "--steps" => steps = Some(val.parse().map_err(|_| "invalid step budget")?),
            "--workers" => workers = val.parse().map_err(|_| "invalid worker count")?,
            "--limit" => {
                limit = val.parse().map_err(|_| "invalid result limit")?;
                if limit == 0 {
                    return Err("expected a positive result limit".into());
                }
            }
            _ => return Err(HELP.into()),
        }
    }
    let mut pins = read_plan(true)?;
    pins.progress = progress;
    if lines == Some(0) { return Err("invalid lines".into()); }
    pins.lines = lines.unwrap_or(0);
    let mut found = 0;
    let enumerate = if fixed { chain::enumerate } else { chain::enumerate_fields };
    let (result, metrics) = enumerate(pins, entries, workers, steps, &mut |hit| {
        found += 1;
        print_candidate(found, hit, entries, cross_check)?;
        Ok(found == limit)
    })?;
    let (status, code) = match result {
        Outcome::Limit => ("limit", ExitCode::SUCCESS),
        Outcome::Pending => ("incomplete", ExitCode::from(3)),
        Outcome::Exhausted if found == 0 => ("exhausted", ExitCode::FAILURE),
        Outcome::Exhausted => ("exhausted", ExitCode::SUCCESS),
        Outcome::Solved(_) => unreachable!(),
    };
    println!("status={status} found={found} stats={metrics:?}");
    Ok(code)
}

fn report_chain(plans: &[Plan], entries: &[Modes], variants: &[Vec<Plan>]) {
    let start = &plans[0];
    let scope = if start.start == [0; HEIGHT] && start.progress == 0
        && entries[0].indices().contains(&E) { "full" } else { "suffix" };
    println!("status=certified scope={scope} start={} end={GOAL} bags={} ranks={RANKS}",
             start.progress, plans.len());
    for (i, (plan, entry)) in plans.iter().zip(entries).enumerate() {
        println!("bag={} entry={entry:?} progress={} lines={}", i + 1, plan.progress, plan.lines);
        if variants.is_empty() {
            print_plan(plan);
        } else {
            print_variants(&variants[i]);
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Strategy { Branch, Mixed, Bfs, Hybrid, Dfs, Fixed }

enum ChainSearch {
    Branch(chain::Branch),
    Breadth(chain::Bfs),
    Hybrid(chain::Hybrid),
    Ordered(Search),
}

impl ChainSearch {
    fn view(&self) -> Option<(&'static str, &chain::Hybrid)> {
        match self {
            Self::Branch(s) => Some(("branch", s.view())),
            Self::Breadth(s) => Some((s.mode(), s.view())),
            Self::Hybrid(s) => Some(("hybrid", s)),
            Self::Ordered(_) => None,
        }
    }
}

fn read_examples(reuse: Option<&Path>) -> Result<Vec<Board>, String> {
    let Some(file) = reuse else { return Ok(Vec::new()) };
    fs::read_to_string(file).map_err(|e|e.to_string())?
        .replace("\r\n","\n").split("\n---\n")
        .map(|text| parse_plan(text, false).map(|p| p.start)).collect()
}

fn chain_command(resume: bool, initial: &str, flags: &[String]) -> Result<ExitCode, String> {
    let mut workers = chain::default_workers();
    let mut entries = Modes::Empty;
    let mut lines = 0;
    let mut budget = None;
    let mut path = resume.then(|| Path::new(initial));
    let mut interval = None;
    let mut output = None;
    let mut strategy = None;
    let mut list = false;
    let mut until = None;
    let mut reuse = None;
    let mut args = flags.iter();
    while let Some(arg) = args.next() {
        let choice = match arg.as_str() {
            "--branch" => Some(Strategy::Branch),
            "--mixed" => Some(Strategy::Mixed),
            "--bfs" if !resume => Some(Strategy::Bfs),
            "--hybrid" if !resume => Some(Strategy::Hybrid),
            "--fixed" if !resume => Some(Strategy::Fixed),
            "--dfs" if !resume => Some(Strategy::Dfs),
            "--list-fields" => { list = true; continue; }
            _ => None,
        };
        if let Some(choice) = choice {
            if strategy.is_some_and(|old| old != choice) {
                return Err("incompatible strategies".into());
            }
            strategy = Some(choice);
            continue;
        }
        let val = args.next().ok_or(HELP)?;
        match arg.as_str() {
            "--until-bags" => {
                let n = val.parse().map_err(|_| "invalid depth")?;
                if !(1..=GOAL).contains(&n) { return Err("invalid depth".into()); }
                until = Some(n);
            }
            "--reuse" => reuse = Some(Path::new(val)),
            "--entry" if !resume => entries = modes(val)?,
            "--lines" if !resume => {
                lines = val.parse().map_err(|_| "invalid lines")?;
                if !(1..=3).contains(&lines) { return Err("invalid lines".into()); }
            }
            "--steps" => budget = Some(val.parse().map_err(|_| "invalid budget")?),
            "--workers" => workers = val.parse().map_err(|_| "invalid workers")?,
            "--checkpoint" if !resume => path = Some(Path::new(val)),
            "--save-every" => interval = Some(val.parse().map_err(|_| "invalid interval")?),
            "--proof" => output = Some(Path::new(val)),
            _ => return Err(HELP.into()),
        }
    }
    if path.is_none() && interval.is_some() {
        return Err("--save-every requires a checkpoint path".into());
    }
    if output.is_some() && path == output { return Err("proof and checkpoint need separate files".into()) }
    if reuse.is_some() && matches!(strategy, Some(Strategy::Fixed | Strategy::Dfs)) {
        return Err("incompatible strategies".into());
    }
    let mut search = if resume {
        let data = fs::read(initial).map_err(|e|e.to_string())?;
        let breadth = chain::Bfs::matches(&data);
        let import = strategy == Some(Strategy::Branch) && breadth;
        if reuse.is_some() && !import {
            return Err("resume --reuse requires a branch import".into());
        }
        if strategy == Some(Strategy::Mixed) && !breadth {
            return Err("mixed resume needs a BFS or mixed checkpoint".into());
        }
        if import {
            let samples = read_examples(reuse)?;
            ChainSearch::Branch(chain::Branch::from_completed_opening(&data, &samples)?)
        } else if chain::Branch::matches(&data) {
            ChainSearch::Branch(chain::Branch::restore(&data)?)
        } else if strategy == Some(Strategy::Branch) {
            return Err("incompatible branch checkpoint".into());
        } else if breadth {
            let mut s = chain::Bfs::restore(&data)?;
            if strategy == Some(Strategy::Mixed) { s.enable_mixed(); }
            ChainSearch::Breadth(s)
        } else if chain::Hybrid::matches(&data) {
            ChainSearch::Hybrid(chain::Hybrid::restore(&data)?)
        } else {
            ChainSearch::Ordered(Search::restore(&data)?)
        }
    } else {
        let mut guides = read_input()?.replace("\r\n", "\n").split("\n---\n")
            .map(|diagram| parse_plan(diagram, true)).collect::<Result<Vec<_>, _>>()?;
        let progress = initial.parse().map_err(|_| "invalid progress")?;
        let unpinned = guides.len() == 1 && guides[0].slots.iter().all(Option::is_none);
        let choice = strategy.unwrap_or(if unpinned { Strategy::Branch } else { Strategy::Mixed });
        if choice == Strategy::Branch && lines == 1 && progress != 0 && progress != GOAL-1 {
            return Err("--branch allows one single only at progress 0 or 39".into());
        }
        guides[0].lines = lines;
        let samples = read_examples(reuse)?;
        match choice {
            Strategy::Branch => ChainSearch::Branch(chain::Branch::new(progress,entries,guides,&samples)?),
            Strategy::Fixed => ChainSearch::Ordered(Search::new(progress,entries,guides)?),
            Strategy::Dfs => ChainSearch::Ordered(Search::fields(progress,entries,guides)?),
            Strategy::Hybrid => ChainSearch::Hybrid(chain::Hybrid::new(progress,entries,guides,&samples)?),
            Strategy::Mixed | Strategy::Bfs => {
                let mut s = chain::Bfs::new(progress,entries,guides,&samples)?;
                if choice == Strategy::Mixed { s.enable_mixed(); }
                ChainSearch::Breadth(s)
            }
        }
    };
    match &mut search {
        ChainSearch::Branch(s) => s.list_fields(list),
        ChainSearch::Breadth(s) => s.list_fields(list),
        _ if list => return Err("--list-fields requires branch, mixed or BFS".into()),
        _ => (),
    }
    let checkpoint = path.map(|p| (p, interval.unwrap_or(1_000_000)));
    let before = search.view().map(|(mode, s)| {
        eprintln!("mode={mode} workers={workers} coordinator=separate");
        s.stats.steps
    });
    let cancel = CancellationToken::new();
    let result = match &mut search {
        ChainSearch::Branch(s) => s.run(workers,budget,cancel,checkpoint,until)?,
        ChainSearch::Breadth(s) => s.run(workers,budget,cancel,checkpoint,until)?,
        ChainSearch::Hybrid(s) => s.run(workers,budget,cancel,checkpoint,until)?,
        ChainSearch::Ordered(state) => {
            if let Some(n) = until { state.until_bags(n); }
            let previous = state.metrics().steps;
            let result = state.run(workers, budget, cancel, checkpoint)?;
            if until.is_some() && result == Outcome::Pending {
                if let Some(p) = path { state.save(p)?; }
            }
            eprintln!("workers={workers} new_steps={} stats={:?}", state.metrics().steps - previous, state.metrics());
            result
        }
    };
    if let (Some(steps), Some((mode, s))) = (before, search.view()) {
        let key = if mode == "mixed" { "bfs" } else { mode };
        eprintln!("workers={workers} new_steps={} {key}={:?}", s.stats.steps-steps,s.stats);
    }
    match result {
        Outcome::Solved(solution) => {
            let cert = if solution.variants.is_empty() {
                let cert = proof::certify(&solution.plans, &solution.entries)?;
                let (plans, entries) = proof::check(&cert)?;
                if plans != solution.plans || entries != solution.entries {
                    return Err("certificate changed the solution".into());
                }
                cert
            } else {
                let cert = field_proof::certify(&solution.variants, &solution.entries)?;
                let (variants, entries) = field_proof::check(&cert)?;
                if variants != solution.variants || entries != solution.entries
                    || variants.len() != solution.plans.len()
                    || variants.iter().zip(&solution.plans).any(|(bag, rep)| bag.first() != Some(rep))
                {
                    return Err("certificate changed the field solution".into());
                }
                cert
            };
            if let Some(path) = output { chain::save_atomic(path, cert.as_bytes())?; }
            report_chain(&solution.plans, &solution.entries, &solution.variants);
            Ok(ExitCode::SUCCESS)
        }
        Outcome::Pending => {
            let prefix;
            let visits:Vec<_> = if let Some((mode, state)) = search.view() {
                prefix = state.prefix_with_workers(workers)?;
                println!("status=incomplete progress={} mode={mode} bags={}",state.progress(),prefix.len());
                prefix.iter().map(|(hit,a,b)|(hit,*a,*b)).collect()
            } else {
                let ChainSearch::Ordered(state) = &search else { unreachable!() };
                let (reached,goal) = state.current_goal().expect("live frontier");
                if goal == 0 { println!("status=incomplete progress={reached} next_lines=auto"); }
                else { println!("status=incomplete progress={reached} next_lines={goal}"); }
                state.current_candidates().collect()
            };
            for (i, (hit, entry, exit)) in visits.into_iter().enumerate() {
                let plan = &hit.plan;
                println!("bag={} entry={entry:?} exit={exit:?} progress={} lines={}",
                         i + 1, plan.progress, plan.lines);
                if hit.variants.is_empty() {
                    print_plan(plan);
                } else {
                    println!("end_board={:?}", hit.end_board.expect("resolved nonterminal field"));
                    print_variants(&hit.variants);
                }
            }
            Ok(ExitCode::from(3))
        }
        Outcome::Exhausted => {
            match &search {
                ChainSearch::Branch(_) => println!("status=stalled mode=branch"),
                ChainSearch::Breadth(s) => println!("status=stalled mode={}", s.mode()),
                _ => println!("status=exhausted"),
            }
            Ok(ExitCode::FAILURE)
        }
        Outcome::Limit => unreachable!(),
    }
}

fn run(args: &[String]) -> Result<ExitCode, String> {
    match args {
        [command] if command == "--help" => println!("{HELP}"),
        [command, file] if command == "tree" => {
            let data = fs::read(file).map_err(|e|e.to_string())?;
            if chain::Branch::matches(&data) { chain::Branch::restore(&data)?.print_tree()?; }
            else { chain::Bfs::restore(&data)?.print_tree()?; }
        }
        [command] if command == "check" => {
            let text = read_input()?;
            if text.starts_with("NAGA/FIELD") {
                let (variants, entries) = field_proof::check(&text)?;
                let plans: Vec<_> = variants.iter().map(|bag| bag[0].clone()).collect();
                report_chain(&plans, &entries, &variants);
            } else {
                let (plans, entries) = proof::check(&text)?;
                report_chain(&plans, &entries, &[]);
            }
        }
        [command, first, flags @ ..] if command == "search" || command == "resume" => {
            return chain_command(command == "resume", first, flags);
        }
        [command, name, inputs] if command == "replay" && name.len() == 1 => {
            let p = piece(name.as_bytes()[0])?;
            let lock = replay(&read_plan(false)?.start, p, inputs)?;
            print_lock(p, &lock);
            println!("after={:?}", lock.after);
        }
        [command, progress, lines, flags @ ..] if command == "verify" || command == "verify-field" => {
            return verify_command(command == "verify-field", progress, lines, flags);
        }
        [command, progress, flags @ ..] if command == "generate" => {
            return generate_command(progress, flags);
        }
        _ => return Err(HELP.into()),
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
