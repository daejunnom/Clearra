use clearra_naga_eyes::*;
use std::{env, io::{self, Read}, process::ExitCode};

const HELP: &str = "clearra-naga-eyes replay PIECE INPUTS
clearra-naga-eyes verify PROGRESS LINES [--entry E|H|both] [--exit E|H|both] [--queue IOTSZJL] [--audit]
Read ten-column rows from stdin, top first. Use . for empty, # for occupied,
and IOTSZJL for logical targets. See tools/naga-eyes/README.md.";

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

fn read_plan(with_slots: bool) -> Result<Plan, String> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).map_err(|e| e.to_string())?;
    let rows: Vec<_> = input.lines().collect();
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
                _ => return Err("replay board accepts only . and #".into()),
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

fn verify_command(progress: &str, lines: &str, flags: &[String]) -> Result<bool, String> {
    let mut entries = Modes::Empty;
    let mut exits = Modes::Both;
    let mut sample = None;
    let mut cross_check = false;
    let mut args = flags.iter();
    while let Some(arg) = args.next() {
        if arg == "--audit" {
            cross_check = true;
            continue;
        }
        let val = args.next().ok_or(HELP)?;
        match arg.as_str() {
            "--entry" => entries = modes(val)?,
            "--exit" => exits = modes(val)?,
            "--queue" => sample = Some(queue(val)?),
            _ => return Err(HELP.into()),
        }
    }
    let mut plan = read_plan(true)?;
    plan.progress = progress.parse().map_err(|_| "invalid progress")?;
    plan.lines = lines.parse().map_err(|_| "invalid lines")?;
    if plan.terminal() && exits != Modes::Both {
        return Err("there is no next bag after the fortieth single".into());
    }
    let graph = compile(&plan)?;
    let c = verify(&graph);
    if cross_check {
        let replayed = audit(&plan, &graph, &c)?;
        println!("audit_bits={} replayed={replayed}", 4 * RANKS);
    }
    println!("terminal={} ranks={RANKS} nodes={} edges={}", plan.terminal(),
             graph.iter().filter(|n| n.present).count(),
             graph.iter().flat_map(|n| &n.edges).flatten().count());
    for &m in entries.indices() {
        let hits = accepted(&c[m], exits);
        let first = (0..RANKS).find(|&r| !contains(&hits, r));
        println!("entry={} to_E={} to_H={} selected={} first_missing={}",
                 mode(m), count(&c[m][E]), count(&c[m][H]), count(&hits),
                 first.map_or_else(|| "-".into(), |r| show(&permutations()[r])));
        if let Some(q) = sample {
            print_paths(&plan, &graph, &q, m, exits)?;
        }
    }
    if !plan.terminal() {
        println!("minimal_exits={:?}", minimal_exits(&c, entries));
        if graph[ALL].accepting {
            println!("end_board={:?}", graph[ALL].board);
        }
    }
    let ok = universal(&c, entries, exits);
    println!("universal={ok}");
    Ok(ok)
}

fn run(args: &[String]) -> Result<bool, String> {
    match args {
        [command] if command == "--help" => println!("{HELP}"),
        [command, name, inputs] if command == "replay" && name.len() == 1 => {
            let p = piece(name.as_bytes()[0])?;
            let lock = replay(&read_plan(false)?.start, p, inputs)?;
            print_lock(p, &lock);
            println!("after={:?}", lock.after);
        }
        [command, progress, lines, flags @ ..] if command == "verify" => {
            return verify_command(progress, lines, flags);
        }
        _ => return Err(HELP.into()),
    }
    Ok(true)
}

fn main() -> ExitCode {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
