use std::{path::PathBuf, process::Command};

use serde_json::Value;

fn clearra() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_clearra"));
    command.current_dir(workspace_root());
    command
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .expect("workspace root")
        .to_path_buf()
}

fn run_json(args: &[&str]) -> Value {
    let output = clearra()
        .args(["--format", "json"])
        .args(args)
        .output()
        .expect("launch the product CLI");
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{args:?}: {}, stdout={}, stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    serde_json::from_slice(&output.stdout).expect("product CLI JSON")
}

fn assert_rust_cpu(summary: &Value) {
    assert_eq!(summary["actual_backend"], "wasm-cpu", "{summary}");
    for key in ["native_c_core_linked", "native_c_core_executed"] {
        if let Some(flag) = summary.get(key) {
            assert_eq!(flag, &Value::Bool(false), "{key}: {summary}");
        }
    }
}

#[path = "process_e2e/process_e2e_opening.rs"]
mod process_e2e_opening;
#[cfg(not(feature = "gui-only"))]
#[path = "process_e2e/process_e2e_path_percent.rs"]
mod process_e2e_path_percent;
#[path = "process_e2e/process_e2e_routing.rs"]
mod process_e2e_routing;
#[cfg(not(feature = "gui-only"))]
#[path = "process_e2e/process_e2e_scenario.rs"]
mod process_e2e_scenario;
#[cfg(not(feature = "gui-only"))]
#[path = "process_e2e/process_e2e_setup_backend.rs"]
mod process_e2e_setup_backend;
#[cfg(not(feature = "gui-only"))]
#[path = "process_e2e/process_e2e_verify_continue.rs"]
mod process_e2e_verify_continue;

#[cfg(feature = "gui-only")]
#[test]
fn product_dispatch_rejects_retired_entry_points_and_variable_bags() {
    for command in [
        "sfinder path",
        "pc-scenario --fixture test",
        "path --queue IIOOO",
        "percent --patterns P5",
        "cover --template basic",
        "verify",
        "continue old",
        "pc --score --queue IIOOO",
        "setup-finder --remaining IOT",
        "rules list",
        "pc --backend gpu",
        "damage --queue I --guarantee build",
        "spin-finder --queue T --guarantee spin",
        "build-100 --board-mask 0 --patterns P6",
        "build-100 --queue I --height 4",
        "build-100 --queue I --lines 0+",
        "build-100 --board-mask 0",
    ] {
        let result = clearra().args(command.split_whitespace()).output().unwrap();
        assert!(!result.status.success(), "{command}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("E_CLI_"),
            "{command}"
        );
    }
}

#[cfg(feature = "gui-only")]
#[test]
fn build_100_returns_shared_fields_from_the_forward_engine() {
    let value = run_json(&[
        "build-100",
        "--board-mask",
        "0",
        "--patterns",
        "[IO]!",
        "--lines",
        "0",
        "--hold",
        "--preserve-b2b",
        "--workers",
        "1",
    ]);
    let guarantee = &value["summary"]["guarantee"];
    assert_eq!(guarantee["kind"], "build");
    assert_eq!(guarantee["total_patterns"], 2);
    assert!(guarantee["covered_fields"].as_u64().unwrap() > 0);
}

#[cfg(feature = "gui-only")]
#[test]
fn build_100_counts_earlier_clears_and_consumes_the_remaining_queue() {
    let count = |lines: &str| {
        let result = run_json(&[
            "build-100",
            "--board-mask",
            "0x3f",
            "--queue",
            "IO",
            "--no-hold",
            "--lines",
            lines,
            "--workers",
            "1",
        ]);
        result["summary"]["guarantee"]["covered_fields"]
            .as_u64()
            .unwrap()
    };
    // The I can make a PC on the first lock. There are only 14 cells in total.
    let any = count("any");
    let zero = count("0");
    let one = count("1+");
    assert!(zero > 0 && one > 0);
    assert_eq!(any, zero + one);
}
