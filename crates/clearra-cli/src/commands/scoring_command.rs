use crate::{
    args::{ParsedCliCommand, ScoringArgs},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScoringCommand;

impl ScoringCommand {
    pub fn run(args: &ScoringArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::Scoring(args.clone()), format)
    }
}

#[cfg(test)]
#[path = "scoring_command_tests.rs"]
mod tests;
