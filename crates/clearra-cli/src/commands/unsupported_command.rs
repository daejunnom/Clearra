use crate::{
    args::ParsedCliCommand,
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UnsupportedCommand;

impl UnsupportedCommand {
    pub fn run(command: &str) -> CliOutput {
        super::run_typed(
            ParsedCliCommand::Unsupported(command.to_owned()),
            RenderFormat::Text,
        )
    }
}
