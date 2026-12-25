use crate::{
    args::{ParsedCliCommand, PercentArgs},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PercentCommand;

impl PercentCommand {
    pub fn run(args: &PercentArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::Percent(args.clone()), format)
    }
}

#[cfg(test)]
#[path = "percent_command_tests.rs"]
mod tests;
