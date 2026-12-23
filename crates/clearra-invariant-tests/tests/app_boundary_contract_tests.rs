use crate::support::{read_workspace_directory, read_workspace_file};

#[test]
fn host_contract_exposes_stable_command_set() {
    let text = read_workspace_directory("crates/clearra-host-contract/src");

    for marker in [
        "pub enum AppCommandKind",
        "Pc",
        "Path",
        "Percent",
        "Setup",
        "Cover",
        "Continue",
        "Rules",
        "Scoring",
        "Convert",
        "InspectUnsupported",
        "Verify",
        "VerifyKicks",
        "pub enum QueryEnvelope",
        "pub struct BackendPolicy",
        "pub struct ResourceBudget",
        "pub struct BackendReport",
        "pub struct CapabilityReport",
    ] {
        assert_contains(&text, marker);
    }

    // Both maintenance commands must exist without appearing in the public list.
    let docs = read_workspace_file("docs/app-boundary.md");
    assert!(
        !docs.contains("- `Verify`") && !docs.contains("- `VerifyKicks`"),
        "hidden diagnostic commands must not be described in public app-boundary docs"
    );
}

#[test]
fn cli_verify_command_uses_app_request_boundary() {
    let text = read_workspace_file("crates/clearra-cli/src/commands/verify_command.rs");

    assert_contains(&text, "AppRequest::new");
    assert_contains(&text, "AppResponseRenderer::render");
    assert!(!text.contains("PcCommand::run"));
    assert!(!text.contains("SetupCommand::run"));
    assert!(!text.contains("CoverCommand::run"));
    assert!(!text.contains("KickContractReport::verify_builtin_contracts"));
}

fn assert_contains(text: &str, needle: &str) {
    assert!(
        text.contains(needle),
        "expected app boundary contract text to contain {needle:?}"
    );
}
