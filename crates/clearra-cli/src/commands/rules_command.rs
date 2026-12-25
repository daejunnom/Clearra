use crate::{
    args::{ParsedCliCommand, RulesArgs},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RulesCommand;

impl RulesCommand {
    pub fn run(args: &RulesArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::Rules(args.clone()), format)
    }
}

#[cfg(test)]
#[path = "rules_command_tests.rs"]
mod tests;
