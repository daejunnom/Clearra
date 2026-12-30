use super::cli_request_parser::desktop_request_builds_app_request;
use clearra_cli_command::CliCommandParser;
use clearra_i18n::LanguageId;
use clearra_pc_graph::request::WorkerPolicy;
use serde_json::json;

#[test]
#[ignore = "cross-language test requires Node 24 with TypeScript support"]
fn live_gui_command_inventory_matches_web_and_desktop_requests() {
    let output = std::process::Command::new("node")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "../../packages/clearra-ui/test/commandInventory.test.mjs",
            "--emit-options",
        ])
        .output()
        .expect("Node 24");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let commands: Vec<(Vec<String>, String)> = serde_json::from_slice(&output.stdout).unwrap();
    assert!(!commands.is_empty());
    let mut errors = Vec::new();
    for (arguments, text) in commands {
        let desktop = desktop_request_builds_app_request(
            &json!({
                "app_request_model":"clearra-cli/CommandRequest",
                "command":"cli", "language":"en", "arguments":arguments,
            })
            .to_string(),
        );
        let web = CliCommandParser::parse_web_with_worker_limit(
            &text,
            WorkerPolicy::hardware_worker_limit(),
        )
        .and_then(|request| request.without_candidate_digest().to_app_request())
        .map(|request| request.with_language(LanguageId::En));
        match (desktop, web) {
            (Ok(a), Ok(b)) => assert_eq!(a, b, "{text}"),
            (a, b) => errors.push(format!("{text} desktop={:?} web={:?}", a.err(), b.err())),
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
