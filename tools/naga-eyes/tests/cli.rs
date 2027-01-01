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
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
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
        "generate 0 --lines 1 --entry both --steps 50000 --audit --limit 1",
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
    let pending = invoke("generate 0 --steps 0", PLAN, 3);
    assert!(pending.contains("status=incomplete found=0"));
    let pins = PLAN.replace('O', ".");
    let pending = invoke("generate 0 --lines 1 --steps 1", &pins, 3);
    assert!(pending.contains("status=incomplete found=0"), "{pending}");
    let none = invoke("generate 0 --lines 2 --steps 50000", PLAN, 1);
    assert!(none.contains("status=exhausted found=0"));
    // Different orders of the seven pinned slots are still one candidate.
    let one = invoke("generate 0 --steps 50000 --limit 2", PLAN, 0);
    assert!(one.contains("status=exhausted found=1"), "{one}");
    let exact = invoke("generate 0 --lines 1 --steps 2 --limit 2", PLAN, 0);
    assert!(exact.contains("status=exhausted found=1"), "{exact}");
    let terminal = invoke("generate 39 --entry both --steps 50000 --audit", PLAN, 0);
    assert!(terminal.contains("lines=1 terminal=true"));
    assert!(terminal.contains("minimal_exits=- end_board=-"));
    assert!(terminal.contains("status=limit found=1"));
}

#[test]
fn generation_rejects_invalid_options() {
    for args in [
        "generate 0 --steps 0 --limit 0",
        "generate 0 --steps 0 --lines 0",
        "generate 0 --steps 0 --lines 4",
        "generate 39 --steps 0 --lines 2",
        "generate 0 --steps 0 --entry unknown",
        "generate 0 --steps -1",
        "generate 0 --steps 0 --exit E",
    ] {
        invoke(args, PLAN, 2);
    }
}

#[test]
fn unpinned_fixture_and_closed_stdin() {
    invoke("generate 0 --lines 1 --steps 10", "", 2);
    let start: String = PLAN.chars().map(|c| if c.is_ascii_uppercase() { '.' } else { c }).collect();
    let result = invoke("generate 0 --entry both --lines 1 --steps 25000 --audit", &start, 0);
    assert!(result.contains("audit_bits=20160"));
    let layout = result.split_once("plan_begin\n").unwrap().1.split_once("plan_end").unwrap().0;
    let occupied: String = layout.chars().map(|c| if c.is_ascii_uppercase() { '.' } else { c }).collect();
    assert_eq!(occupied.trim_start_matches("..........\n"), start.trim_start_matches("..........\n"));
    let check = invoke("verify 0 1 --entry both", layout, 0);
    assert!(check.contains("universal=true"));
    invoke("generate 0 --lines 3 --steps 1", "..........\n", 1);
}

#[test]
fn two_separate_singles_with_no_pins() {
    let start = include_str!("../fixtures/start.txt");
    let out = invoke("generate 0 --entry both --lines 2 --steps 25000 --audit", start, 0);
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
