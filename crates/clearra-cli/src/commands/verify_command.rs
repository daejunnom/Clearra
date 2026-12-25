use crate::{
    args::{ParsedCliCommand, VerifyArgs},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VerifyCommand;

impl VerifyCommand {
    pub fn run(args: &VerifyArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::Verify(args.clone()), format)
    }
}

#[cfg(test)]
#[path = "verify_command_tests.rs"]
mod tests;
