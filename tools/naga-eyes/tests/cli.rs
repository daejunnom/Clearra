use std::io::Write;
use std::process::{Command, Stdio};

const PLAN: &str = include_str!("../fixtures/one.txt");

fn invoke(args: &str, input: &str, code: i32) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_clearra-naga-eyes"))
        .args(args.split_whitespace())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(e) = child.stdin.take().unwrap().write_all(input.as_bytes()) {
        assert!(code == 2 && e.kind() == std::io::ErrorKind::BrokenPipe, "{e}");
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn replay_from_stdin() {
    let field = "####......\n###...#...\n####.#####\n";
    let result = invoke("replay T CSCH", field, 0);
    assert!(result.contains("spin=full cleared=0"));
    assert!(result.contains("after=[127, 15, 0"));
    invoke("replay T CH", "...#......\n..........\n####.#####\n", 2);
    invoke("replay O H", PLAN, 2);
}

#[test]
fn all_queues_with_a_sample_trace() {
    let out = invoke("verify 0 1 --entry both --audit --queue IOTSZJL", PLAN, 0);
    for line in [
        "audit_bits=20160 replayed=12600",
        "entry=E to_E=2520 to_H=5040 selected=5040 first_missing=-",
        "entry=H to_E=0 to_H=5040 selected=5040 first_missing=-",
        "queue=IOTSZJL entry=E exit=H locks=7",
        "action=B piece=O",
        "minimal_exits=[Held]",
        "universal=true",
    ] {
        assert!(out.contains(line), "{out}");
    }
    let failed = invoke("verify 0 1 --exit E", PLAN, 1);
    assert!(failed.contains("selected=2520 first_missing=IOTSZJL"));
    assert!(failed.contains("universal=false"));
}

#[test]
fn terminal_and_bad_inputs() {
    let last = PLAN.replace('O', ".");
    let out = invoke("verify 39 1 --entry both --audit --queue TOISZJL", &last, 0);
    assert!(out.contains("terminal=true"));
    assert!(out.contains("entry=E exit=E locks=1"));
    assert!(!out.contains("minimal_exits"));
    invoke("verify 39 1 --exit E", &last, 2);
    invoke("verify 39 1", &last.replace('I', "."), 1);
    invoke("verify 0 1", &last, 2);
    invoke("verify 0 1", &PLAN.replacen('L', ".", 1), 2);
    invoke("verify 0 1", &PLAN.replace("..LL", ".LL"), 2);
    invoke("verify 0 1", &"..#.......\n".repeat(25), 2);
    invoke("verify 0 1 --queue IITSZJL", PLAN, 2);
    invoke("verify 39 2", PLAN, 2);
}

#[test]
fn generate_one_slot_and_verify_the_printed_plan() {
    let pins = PLAN.replace('O', ".");
    let out = invoke(
        "generate 0 --fixed --lines 1 --entry both --steps 50000 --audit --limit 1",
        &pins,
        0,
    );
    for text in [
        "candidate=1 progress=0 lines=1 terminal=false",
        "audit_bits=20160 replayed=",
        "minimal_exits=[Held]",
        "end_board=[",
        "status=limit found=1 stats=",
    ] {
        assert!(out.contains(text), "{out}");
    }
    assert_eq!(out.matches("selected=5040 first_missing=-").count(), 2);
    let (_, tail) = out.split_once("plan_begin\n").unwrap();
    let (diagram, _) = tail.split_once("plan_end\n").unwrap();
    assert_eq!(diagram.matches('O').count(), 4);
    assert_eq!(
        diagram.replace('O', ".").trim_start_matches("..........\n"),
        pins.trim_start_matches("..........\n"),
    );
    let checked = invoke("verify 0 1 --entry both", diagram, 0);
    assert!(checked.contains("universal=true"));
}

#[test]
fn generation_distinguishes_budget_and_exhaustion() {
    let pending = invoke("generate 0 --fixed --steps 0", PLAN, 3);
    assert!(pending.contains("status=incomplete found=0"));
    let pins = PLAN.replace('O', ".");
    let pending = invoke("generate 0 --fixed --lines 1 --steps 1", &pins, 3);
    assert!(pending.contains("status=incomplete found=0"), "{pending}");
    let none = invoke("generate 0 --fixed --lines 2 --steps 50000", PLAN, 1);
    assert!(none.contains("status=exhausted found=0"));
    // Different orders of the seven pinned slots are still one candidate.
    let one = invoke("generate 0 --fixed --steps 50000 --limit 2", PLAN, 0);
    assert!(one.contains("status=exhausted found=1"), "{one}");
    let exact = invoke("generate 0 --fixed --lines 1 --steps 2 --limit 2", PLAN, 0);
    assert!(exact.contains("status=exhausted found=1"), "{exact}");
    let terminal = invoke("generate 39 --fixed --entry both --steps 50000 --audit", PLAN, 0);
    assert!(terminal.contains("lines=1 terminal=true"));
    assert!(terminal.contains("minimal_exits=- end_board=-"));
    assert!(terminal.contains("status=limit found=1"));
}

#[test]
fn generation_rejects_invalid_options() {
    for args in [
        "generate 0 --fixed --steps 0 --limit 0",
        "generate 0 --fixed --steps 0 --lines 0",
        "generate 0 --fixed --steps 0 --lines 4",
        "generate 39 --fixed --steps 0 --lines 2",
        "generate 0 --fixed --steps 0 --entry unknown",
        "generate 0 --fixed --steps -1",
        "generate 0 --fixed --steps 0 --exit E",
    ] {
        invoke(args, PLAN, 2);
    }
}

#[test]
fn unpinned_fixture_and_closed_stdin() {
    invoke("generate 0 --fixed --lines 1 --steps 10", "", 2);
    let start: String = PLAN.chars().map(|c| if c.is_ascii_uppercase() { '.' } else { c }).collect();
    let result = invoke("generate 0 --fixed --entry both --lines 1 --steps 25000 --audit", &start, 0);
    assert!(result.contains("audit_bits=20160"));
    let layout = result.split_once("plan_begin\n").unwrap().1.split_once("plan_end").unwrap().0;
    let occupied: String = layout.chars().map(|c| if c.is_ascii_uppercase() { '.' } else { c }).collect();
    assert_eq!(occupied.trim_start_matches("..........\n"), start.trim_start_matches("..........\n"));
    let check = invoke("verify 0 1 --entry both", layout, 0);
    assert!(check.contains("universal=true"));
    invoke("generate 0 --fixed --lines 3 --steps 1", "..........\n", 1);
}

#[test]
fn two_separate_singles_with_no_pins() {
    let start = include_str!("../fixtures/start.txt");
    let out = invoke("generate 0 --fixed --entry both --lines 2 --steps 25000 --audit", start, 0);
    assert_eq!(out.matches("selected=5040 first_missing=-").count(), 2);
    let diagram = out.split_once("plan_begin\n").unwrap().1.split_once("plan_end").unwrap().0;
    for layout in [diagram, include_str!("../fixtures/two.txt")] {
        let board: String = layout.chars().map(|c| if c.is_ascii_uppercase() { '.' } else { c }).collect();
        assert_eq!(board.trim_start_matches("..........\n"), start);
        let result = invoke("verify 0 2 --entry both --exit H --queue IOTSZJL", layout, 0);
        assert!(result.contains("universal=true"));
        assert_eq!(result.matches("exit=H locks=7").count(), 2);
        let clears: Vec<_> = result.lines()
            .filter(|l| l.starts_with("action=") && !l.contains("cleared=-"))
            .collect();
        assert_eq!(clears.len(), 4);
        assert!(clears.iter().all(|l| !l.contains("spin=none")));
    }
}

#[test]
fn chain_cli_certifies_only_the_input_scope() {
    let first = include_str!("../fixtures/first.txt");
    let last = include_str!("../fixtures/last.txt");
    let input = format!("{first}---\n{last}");
    let out = invoke("search 38 --fixed --entry both --workers 3 --steps 5000", &input, 0);
    assert!(out.contains("status=certified scope=suffix start=38 end=40 bags=2"));
    assert!(out.contains("bag=2 entry=Held progress=39 lines=1"));
    invoke("search 38 --fixed --steps 0", first, 3);
    invoke("search 38 --fixed --workers 0", first, 2);
    invoke("search 38 --fixed --save-every 1", first, 2);
    invoke("search 38 --fixed --lines 3", first, 2);
    invoke("search 38 --fixed --lines 1", &format!("{first}---\n{first}"), 1);
    invoke("check", last, 2);
}

#[test]
fn durable_resume_and_recheck_from_another_process() {
    // Test artifacts stay under the same managed Cargo output slot.
    let root = std::path::Path::new(env!("CARGO_BIN_EXE_clearra-naga-eyes"))
        .parent().unwrap().join(format!("naga-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let chk = root.join("frontier");
    let proof = root.join("proof");
    let call = |args: &[&str], data: &[u8], code: i32| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_clearra-naga-eyes"))
            .current_dir(&root)
            .args(args)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().unwrap();
        child.stdin.take().unwrap().write_all(data).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        out.stdout
    };
    let first = include_bytes!("../fixtures/first.txt");
    call(&["search", "38", "--fixed", "--entry", "both", "--workers", "1", "--checkpoint",
           "frontier", "--steps", "3", "--save-every", "1"], first, 3);
    let initial = std::fs::read(&chk).unwrap();
    // Refuse a conflicting staging file without replacing the good snapshot.
    let partial = root.join(format!("frontier.{}.partial", std::process::id()));
    std::fs::write(&partial, b"interrupted").unwrap();
    assert!(clearra_naga_eyes::chain::save_atomic(&chk, b"incomplete").is_err());
    assert_eq!(std::fs::read(&chk).unwrap(), initial);
    let out = call(&["resume", "frontier", "--workers", "4", "--steps", "5000",
                     "--save-every", "7", "--proof", "proof"], &[], 0);
    let accepted = call(&["check"], &std::fs::read(&proof).unwrap(), 0);
    assert_eq!(accepted, out);
    std::fs::write(&chk, &initial[..initial.len() / 2]).unwrap();
    call(&["resume", "frontier", "--steps", "1"], &[], 2);
    // Checkpoints choose the field engine even after changing worker count.
    let two = include_bytes!("../fixtures/two.txt");
    call(&["search", "38", "--entry", "both", "--lines", "2", "--workers", "1",
           "--checkpoint", "field", "--steps", "0"], two, 3);
    let resumed = call(&["resume", "field", "--workers", "3", "--steps", "5000",
                         "--proof", "field-proof"], &[], 0);
    let cert = std::fs::read(root.join("field-proof")).unwrap();
    assert!(cert.starts_with(b"NAGA/FIELD"));
    assert_eq!(call(&["check"], &cert, 0), resumed);
    assert!(std::str::from_utf8(&resumed).unwrap().contains("mode=field variants=1"));
    call(&["check"], &cert[..cert.len() / 2], 2);
    // A suffix checkpoint cannot establish completed opener layers.
    let saved = std::fs::read(root.join("field")).unwrap();
    call(&["resume", "field", "--branch", "--steps", "0"], &[], 2);
    assert_eq!(std::fs::read(root.join("field")).unwrap(), saved);

    // Use the first verified opening as an untrusted proposal. A native
    // branch resume must keep its cursor, even at a different width.
    let (hint, _) = include_str!("../fixtures/field-prefix.txt").split_once("---").unwrap();
    std::fs::write(root.join("hint"), hint).unwrap();
    let opening = call(&["search", "0", "--lines", "1", "--reuse", "hint", "--list-fields",
        "--workers", "1", "--checkpoint", "opener", "--steps", "1000", "--until-bags", "1"],
        b"..........\n", 3);
    assert!(std::str::from_utf8(&opening).unwrap().contains("mode=branch bags=1"));
    let tree = call(&["tree", "opener"], &[], 0);
    assert!(std::str::from_utf8(&tree).unwrap().contains("candidate bag=1 "));
    for args in [
        &["resume", "opener", "--workers", "3", "--steps", "0"][..],
        &["resume", "opener", "--branch", "--steps", "0"],
    ] {
        let restored = call(args, &[], 3);
        assert!(std::str::from_utf8(&restored).unwrap().contains("mode=branch bags=1"));
        assert_eq!(tree, call(&["tree", "opener"], &[], 0));
    }
    for args in [
        &["resume", "opener", "--mixed", "--steps", "0"][..],
        &["resume", "opener", "--reuse", "hint", "--steps", "0"],
        &["resume", "opener", "--branch", "--reuse", "hint", "--steps", "0"],
    ] {
        call(args, &[], 2);
    }
    assert_eq!(tree, call(&["tree", "opener"], &[], 0));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn field_mode_is_default_and_fixed_placements_can_be_pinned() {
    let target: String = PLAN.lines()
        .filter(|row| row.contains('.'))
        .map(|row| row.chars().map(|c| if c == '.' { '.' } else { '#' })
            .chain(['\n']).collect::<String>())
        .collect();
    let input = format!("{PLAN}---\n{target}");
    let out = invoke("verify-field 0 1 --entry both --audit", &input, 0);
    assert!(out.contains("mode=field variants=1"), "{out}");
    assert!(out.contains("audit_bits=20160 replayed=12600"));
    assert!(out.contains("minimal_exits=[Held]"));
    assert!(out.contains("universal=true"));
    let failed = invoke("verify-field 0 1 --exit E", &input.replace('\n', "\r\n"), 1);
    assert!(failed.contains("selected=2520 first_missing=IOTSZJL"));
    let hit = invoke("generate 0 --lines 1 --entry both --workers 2 --audit", PLAN, 0);
    assert!(hit.contains("mode=field variants=1"), "{hit}");
    assert_eq!(out.lines().find(|l| l.starts_with("end_board=")),
               hit.lines().find(|l| l.starts_with("end_board=")));
    invoke("search 0 --steps 0", PLAN, 3);
    invoke("verify-field 0 1", PLAN, 2);
    invoke("verify-field 0 1", &format!("{PLAN}---\n"), 2);
    invoke("verify-field 0 1", &format!("{PLAN}---\n{PLAN}"), 2);
    invoke("verify-field 0 1 --queue IOTSZJL", &input, 2);
    invoke("verify-field 39 1 --exit H", &input, 2);
}

#[test]
fn field_verification_excludes_spin_doubles_and_other_terminal_boards() {
    // This field covers all queues under an unrelated rule allowing spin doubles.
    let out = invoke("verify-field 0 2 --audit", "..........\n---\n#.......#.\n#..##..###\n", 1);
    assert!(out.contains("selected=1440 "), "{out}");
    // Clearing immediately with T reaches the requested field, but queues
    // without T in either opening slot must first add a different piece.
    let out = invoke("verify-field 39 1 --audit", "####......\n###...#...\n####.#####\n---\n####......\n#######...\n", 1);
    assert!(out.contains("selected=1440 "), "{out}");
    assert!(out.contains("terminal=true"));
    assert!(!out.contains("minimal_exits"));
}

#[test]
fn hybrid_stops_at_a_verified_boundary_and_preserves_dfs_modes() {
    let input = ".#########\n#####.####\n";
    let args = "search 1 --hybrid --entry H --lines 2 --workers 9 --steps 18 --until-bags 1";
    let out = invoke(args, input, 3);
    assert!(out.contains("status=incomplete progress=3 mode=hybrid bags=1"));
    assert!(out.contains("bag=1 entry=Held exit=Held progress=1 lines=2"));
    assert!(out.contains("mode=field variants="));
    assert!(!out.contains("status=certified"));
    invoke("search 0 --until-bags 0", input, 2);
    invoke("search 0 --hybrid --fixed", input, 2);
    invoke("search 0 --dfs --hybrid", input, 2);
    invoke("search 0 --dfs --reuse ignored", input, 2);
    let old = invoke("search 0 --dfs --lines 1 --until-bags 1 --steps 10000 --workers 1",PLAN,3);
    assert!(old.contains("status=incomplete progress=1 next_lines=auto"));
    assert!(old.contains("bag=1 entry=Empty exit=Held"));
}

#[test]
fn recorded_hybrid_prefix_requires_a_valid_transition_at_every_bag() {
    let data = include_str!("../fixtures/hybrid-prefix.txt");
    let input = format!("..........\n---\n{data}");
    let out = invoke("search 0 --hybrid --until-bags 5 --steps 32 --workers 2", &input, 3);
    assert!(out.contains("status=incomplete progress=6 mode=hybrid bags=5"), "{out}");
    assert_eq!(out.matches("exit=Held").count(), 5);
    assert!(out.contains("bag=3 entry=Held exit=Held progress=2 lines=2"));
    // Removing one cell makes the first required successor impossible.
    invoke("search 0 --hybrid --steps 32", &input.replacen('#', ".", 1), 1);
}

#[test]
fn seven_bag_path_replays_from_empty_with_one_required_target_per_bag() {
    let data = include_str!("../fixtures/hybrid-seven.txt");
    let input = format!("..........\n---\n{data}");
    let out = invoke("search 0 --hybrid --until-bags 7 --steps 7 --workers 1", &input, 3);
    assert!(out.contains("status=incomplete progress=8 mode=hybrid bags=7"), "{out}");
    assert_eq!(out, invoke("search 0 --hybrid --until-bags 7 --steps 7 --workers 9", &input, 3));
    assert!(out.contains("bag=1 entry=Empty exit=Held progress=0 lines=1"));
    assert!(out.contains("bag=3 entry=Held exit=Held progress=2 lines=2"));
    assert!(out.contains("bag=7 entry=Held exit=Held progress=7 lines=1"));
    assert_eq!(out.matches("exit=Held").count(), 7);
}

#[test]
fn one_fixed_diagram_needs_two_different_last_spinners() {
    let p = include_str!("../fixtures/spin-cycle.txt");
    let out = invoke("verify 5 3 --entry both --exit H --spin-orders --audit", p, 0);
    assert_eq!(out.lines().filter(|l| l.starts_with("order=")).count(), 4);
    for entry in ["E", "H"] {
        for (order, missing) in [("TLI", "IOSZJLT"), ("LIT", "IOTSZJL")] {
            assert!(out.lines().any(|l| l.starts_with(&format!("order={order} entry={entry} "))
                && l.ends_with(&format!("selected=3360 first_missing={missing}"))));
        }
        assert!(out.lines().any(|l| l.starts_with(&format!("triple=ILT last=any entry={entry} "))
            && l.ends_with("selected=5040 first_missing=-")));
    }
    for fixed in ["", "--fixed"] {
        let args = format!("generate 5 --lines 3 --entry both --workers 2 --audit {fixed}");
        let out = invoke(&args, p, 0);
        assert!(out.contains("entry=H to_E=0 to_H=5040 selected=5040"), "{out}");
    }
    invoke("verify 37 3 --spin-orders", p, 2);
    invoke("verify 0 1 --spin-orders", PLAN, 2);
}

#[test]
fn one_fixed_diagram_can_even_change_the_identity_of_a_clearer() {
    let p = include_str!("../fixtures/spin-flexible.txt");
    let out = invoke("verify 5 3 --entry H --exit H --spin-orders --audit", p, 0);
    for (group, n) in [
        ("IJZ last=Z", 4200), ("IJZ last=J", 1896), ("IJZ last=I", 2016),
        ("IJZ last=any", 5040), ("IJT last=any", 4398),
    ] {
        assert!(out.contains(&format!("triple={group} entry=H to_E=0 to_H={n} selected={n} ")));
    }
}

#[test]
fn three_single_field_can_require_multiple_fixed_diagrams() {
    let p = include_str!("../fixtures/spin-union.txt");
    let out = invoke("verify-field 8 3 --entry H --exit H --spin-orders --audit", p, 0);
    assert!(out.contains("scope=field layouts=2"), "{out}");
    let counts: Vec<_> = out.lines().filter(|l| l.starts_with("all_orders "))
        .map(|l| l.split("selected=").nth(1).unwrap().split_whitespace().next().unwrap())
        .collect();
    assert_eq!(counts, ["3600", "3360", "5040"]);
    let hit = invoke("search 8 --entry H --lines 3 --workers 2 --steps 500 --until-bags 1", p, 3);
    assert!(hit.contains("mode=field variants=2"));
    assert!(hit.contains("bag=1 entry=Held exit=Held progress=8 lines=3"));
}

#[test]
fn guided_search_keeps_mixed_and_rejects_conflicting_strategies() {
    let input = format!("..........\n---\n{}", include_str!("../fixtures/hybrid-seven.txt"));
    let out = invoke("search 0 --until-bags 7 --steps 7 --workers 1 --list-fields", &input, 3);
    assert_eq!(out, invoke("search 0 --mixed --until-bags 7 --steps 7 --workers 9 --list-fields", &input, 3));
    assert_eq!(out.lines().filter(|s|s.starts_with("candidate ")).count(), 7);
    assert!(out.contains("status=incomplete progress=8 mode=mixed bags=7"));
    invoke("search 0 --bfs --dfs", &input, 2);
    invoke("search 0 --hybrid --list-fields", &input, 2);
    invoke("search 0 --bfs --workers 0", &input, 2);
}

#[test]
fn branch_owns_unpinned_inputs_and_excludes_nonterminal_middle_singles() {
    let empty = "..........\n";
    let suffix = ".#########\n#####.####\n";
    for (progress, entry, input) in [(0, "E", empty), (1, "H", suffix)] {
        let command = format!("search {progress} --steps 0 --entry {entry}");
        let default = invoke(&command, input, 3);
        assert!(default.contains("mode=branch bags=0"));
        assert_eq!(default, invoke(&format!("{command} --branch"), input, 3));
        assert!(invoke(&format!("{command} --mixed"), input, 3).contains("mode=mixed"));
        assert!(invoke(&format!("{command} --bfs"), input, 3).contains("mode=bfs"));
    }
    assert!(invoke("search 0 --steps 0", PLAN, 3).contains("mode=mixed"));
    invoke("search 1 --entry H --lines 1 --steps 0", suffix, 2);
    invoke("search 38 --branch --lines 1 --steps 0", PLAN, 2);
    for other in ["--mixed", "--bfs", "--dfs", "--hybrid", "--fixed"] {
        invoke(&format!("search 0 --branch {other} --steps 0"), empty, 2);
    }
    // The last single is allowed, but this fixed plan cannot guarantee a common end board.
    let end = PLAN.replace('O', ".");
    let terminal = invoke("search 39 --branch --lines 1 --entry H --workers 1 --steps 5000", &end, 1);
    assert!(terminal.contains("status=stalled mode=branch"));
    let two = include_str!("../fixtures/two.txt");
    let cert = invoke("search 38 --branch --lines 2 --entry H --workers 1 --steps 5000", two, 0);
    assert!(cert.contains("status=certified scope=suffix start=38 end=40 bags=1"));
    let stalled = invoke("search 1 --branch --lines 3 --steps 1000", empty, 1);
    assert!(stalled.contains("status=stalled mode=branch"));
}

#[test]
fn explicit_branch_accepts_guided_one_then_two() {
    let data = include_str!("../fixtures/field-prefix.txt");
    let (two_bags, _) = data.rsplit_once("---").unwrap();
    let input = format!("..........\n---\n{two_bags}");
    let out = invoke("search 0 --branch --workers 2 --until-bags 2 --steps 1000", &input, 3);
    assert!(out.contains("status=incomplete progress=3 mode=branch bags=2"), "{out}");
    assert!(out.contains("bag=1 entry=Empty exit=Held progress=0 lines=1"));
    assert!(out.contains("bag=2 entry=Held exit=Held progress=1 lines=2"));
}
