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
