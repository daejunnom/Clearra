pub mod continue_command;
pub mod convert_command;
pub mod cover_command;
pub mod path_command;
pub mod pc_command;
pub mod pc_scenario_command;
pub mod percent_command;
pub mod rules_command;
pub mod scoring_command;
pub mod setup_command;
pub mod unsupported_command;
pub mod verify_command;

pub use continue_command::ContinueCommand;
pub use convert_command::ConvertCommand;
pub use cover_command::CoverCommand;
pub use path_command::PathCommand;
pub use pc_command::PcCommand;
pub use pc_scenario_command::PcScenarioCommand;
pub use percent_command::PercentCommand;
pub use rules_command::RulesCommand;
pub use scoring_command::ScoringCommand;
pub use setup_command::SetupCommand;
pub use unsupported_command::UnsupportedCommand;
pub use verify_command::VerifyCommand;

use crate::{
    args::{ParsedCliCommand, ParsedCliInvocation},
    cli_routing::route_invocation,
    output::{CliOutput, OutputVerbosity, RenderFormat},
};
use clearra_i18n::LanguageId;

// Direct Rust callers supply the text profile in the render format. The CLI
// normally gets it from global flags and reapplies it during dispatch.
fn run_typed(command: ParsedCliCommand, format: RenderFormat) -> CliOutput {
    let verbosity = match format {
        RenderFormat::TextVerbose => OutputVerbosity::Verbose,
        RenderFormat::TextDiagnostics => OutputVerbosity::Diagnostics,
        _ => OutputVerbosity::Default,
    };
    route_invocation(
        ParsedCliInvocation::new(format, LanguageId::En, command).with_output_verbosity(verbosity),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        args::{RulesAction, RulesArgs, ScoringAction, ScoringArgs},
        exit::ExitCode,
        run_with_args,
    };

    #[test]
    fn typed_profiles_match_argv_for_each_output_mode_and_invalid_input() {
        let rules = RulesArgs::new(RulesAction::Inspect).with_profile(Some("srs".into()));
        let scoring = ScoringArgs::new(ScoringAction::Import).with_input(Some("{".into()));
        for (format, options) in [
            (RenderFormat::Text, &[][..]),
            (RenderFormat::TextVerbose, &["--verbose"][..]),
            (RenderFormat::TextDiagnostics, &["--diagnostics"][..]),
            (RenderFormat::Json, &["--format", "json"][..]),
        ] {
            let invoke = |args: [&str; 4]| {
                run_with_args(
                    ["clearra", "--lang", "en"]
                        .into_iter()
                        .chain(options.iter().copied())
                        .chain(args),
                )
            };
            let success = RulesCommand::run(&rules, format);
            assert_eq!(success.exit_code(), ExitCode::Success);
            assert_eq!(success, invoke(["rules", "inspect", "--profile", "srs"]));
            let invalid = ScoringCommand::run(&scoring, format);
            assert_eq!(invalid.exit_code(), ExitCode::ValidationFailed);
            assert_eq!(invalid, invoke(["scoring", "import", "--input", "{"]));
        }
    }
}
