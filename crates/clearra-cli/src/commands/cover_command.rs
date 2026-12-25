use crate::{
    args::{CoverArgs, ParsedCliCommand},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CoverCommand;

impl CoverCommand {
    pub fn run(args: &CoverArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::Cover(args.clone()), format)
    }
}

#[cfg(test)]
#[path = "cover_command_tests.rs"]
mod tests;
