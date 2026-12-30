use clearra_app::{
    encode_ctk3_compact, Ctk3Document, Ctk3Operation, Ctk3Page, Ctk3PageFlags, Ctk3Piece,
    Ctk3Rotation,
};

use super::*;
use crate::exit::ExitCode;

fn one_operation_document() -> String {
    let mut page = Ctk3Page::new(0, Vec::new());
    page.flags = Ctk3PageFlags::default();
    page.operation = Some(Ctk3Operation {
        piece: Ctk3Piece::O,
        rotation: Ctk3Rotation::Spawn,
        x: 0,
        y: 0,
    });
    encode_ctk3_compact(&Ctk3Document::new(10, vec![page])).expect("one-operation CTK3")
}

fn sequence_report(command: &str, document: &str) -> CliOutput {
    let args = [
        "clearra",
        "utility",
        command,
        "--document",
        document,
        "--rule-profile",
        "srs-plus",
        "--kick-profile",
        "srs-plus",
        "--timeout-seconds",
        "900",
    ];
    let brief = run_with_args(args);
    assert_eq!(brief.exit_code(), ExitCode::Success, "{}", brief.stderr());
    assert!(brief.stdout().contains("operation_count: 1"));
    assert!(brief.stdout().contains("complete: true"));
    assert!(!brief.stdout().contains("contract_id:"));
    assert!(!brief.stdout().contains("normalized_trace:"));
    if command == "sequence-dependencies" {
        assert!(brief.stdout().contains("exact_order_count: 1"));
    }
    // Exercise the verbose renderer directly. This is a diagnostic
    // presentation, not a product search switch.
    let output = route_invocation(
        CliParser::parse(args)
            .unwrap()
            .with_output_verbosity(crate::output::OutputVerbosity::Verbose),
    );
    assert_eq!(output.exit_code(), ExitCode::Success, "{}", output.stderr());
    output
}

#[test]
fn cli_sequence_dependencies_executes_the_exact_document_contract() {
    let output = sequence_report("sequence-dependencies", &one_operation_document());
    assert!(output
        .stdout()
        .contains("contract_id: operation-dependency-report.v1"));
    assert!(output.stdout().contains("exact_order_count: 1"));
}

#[test]
fn cli_sequence_losslessly_normalizes_and_replays_the_document_trace() {
    let document = one_operation_document();
    let output = sequence_report("sequence", &document);
    assert!(output
        .stdout()
        .contains("contract_id: operation-sequence.v1"));
    assert!(output.stdout().contains("normalized_trace: 0:O:0:0:0"));
    assert!(output.stdout().contains("operation_count: 1"));

    let tie_output = run_with_args([
        "clearra",
        "utility",
        "sequence",
        "--document",
        document.as_str(),
        "--ties",
    ]);
    assert_eq!(tie_output.exit_code(), ExitCode::ValidationFailed);
}
