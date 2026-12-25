use crate::{
    args::{ParsedCliCommand, PathArgs},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PathCommand;

impl PathCommand {
    pub fn run(args: &PathArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::Path(args.clone()), format)
    }
}

#[cfg(test)]
#[path = "path_command_tests.rs"]
mod tests;
