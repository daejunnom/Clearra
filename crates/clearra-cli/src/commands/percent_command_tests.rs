use crate::args::PercentQueueMode;
use crate::assemble::PercentQueryAssembler;
use crate::exit::ExitCode;

use super::*;

#[test]
fn percent_command_expands_observed_queue_probability() {
    let args = PercentArgs::new("IOT")
        .with_mode(PercentQueueMode::Observed)
        .with_minimum_len(Some(5))
        .with_max_patterns(16);
    let assembly = PercentQueryAssembler::assemble(&args).expect("observed queue");
    assert_eq!(assembly.query().remaining_queue().mode(), "observed");
    let output = PercentCommand::run(&args, RenderFormat::TextVerbose);

    assert_eq!(output.exit_code(), ExitCode::Success);
    assert!(output.stdout().contains("kind: percent"));
    assert!(output.stdout().contains("materialized_pattern_count: 16"));
    assert!(output.stdout().contains("materialized_probability_mass:"));
}

#[test]
fn percent_command_reports_bag_aligned_pattern_as_certain_single_pattern() {
    let args = PercentArgs::new("IOT").with_mode(PercentQueueMode::BagAligned);
    let assembly = PercentQueryAssembler::assemble(&args).expect("bag-aligned pattern");
    assert_eq!(
        assembly.query().remaining_queue().mode(),
        "bag-aligned-pattern"
    );
    let output = PercentCommand::run(&args, RenderFormat::TextVerbose);

    assert_eq!(output.exit_code(), ExitCode::Success);
    assert!(output.stdout().contains("materialized_pattern_count: 1"));
    assert!(output
        .stdout()
        .contains("materialized_probability_mass: 100%"));
}
