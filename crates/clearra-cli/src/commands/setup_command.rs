use crate::{
    args::{ParsedCliCommand, SetupArgs},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SetupCommand;

impl SetupCommand {
    pub fn run(args: &SetupArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::Setup(args.clone()), format)
    }
}

#[cfg(test)]
#[path = "setup_command_tests.rs"]
mod tests;
