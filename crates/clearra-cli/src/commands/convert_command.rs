use crate::{
    args::{ConvertArgs, ParsedCliCommand},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ConvertCommand;

impl ConvertCommand {
    pub fn run(args: &ConvertArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::Convert(args.clone()), format)
    }
}

#[cfg(test)]
#[path = "convert_command_tests.rs"]
mod tests;
