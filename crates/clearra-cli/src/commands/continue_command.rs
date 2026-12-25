use crate::{
    args::{ContinueArgs, ParsedCliCommand},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ContinueCommand;

impl ContinueCommand {
    pub fn run(args: &ContinueArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::Continue(args.clone()), format)
    }
}

#[cfg(test)]
#[path = "continue_command_tests.rs"]
mod tests;
