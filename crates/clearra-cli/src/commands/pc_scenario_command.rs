use crate::{
    args::{ParsedCliCommand, PcScenarioArgs},
    output::{CliOutput, RenderFormat},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PcScenarioCommand;

impl PcScenarioCommand {
    pub fn run(args: &PcScenarioArgs, format: RenderFormat) -> CliOutput {
        super::run_typed(ParsedCliCommand::PcScenario(args.clone()), format)
    }
}

#[cfg(test)]
#[path = "pc_scenario_command_tests.rs"]
mod pc_scenario_command_tests;
