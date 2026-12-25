use crate::{
    args::{ParsedCliCommand, PcArgs},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PcCommand;

impl PcCommand {
    pub fn run(args: PcArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::Pc(args), format)
    }
}

#[cfg(test)]
#[path = "pc_command_tests.rs"]
mod tests;
