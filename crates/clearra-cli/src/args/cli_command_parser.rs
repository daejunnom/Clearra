use super::{
    parse_continue_args::parse_continue, parse_convert_args::parse_convert,
    parse_cover_args::parse_cover, parse_failed_queue_args::parse_failed_queue,
    parse_path_args::parse_path, parse_pc_args::parse_pc,
    parse_pc_scenario_args::parse_pc_scenario, parse_percent_args::parse_percent,
    parse_rules_args::parse_rules, parse_scoring_args::parse_scoring,
    parse_setup_args::parse_setup, parse_verify_args::parse_verify, CliHelpTopic, CliParseError,
    ParsedCliCommand,
};

pub(crate) fn parse_command(
    command: &str,
    command_args: &[String],
) -> Result<ParsedCliCommand, CliParseError> {
    use super::ProductHelpTopic::*;
    let alias = if command == "pc" {
        clearra_cli_command::web_command_parser::canonical_pc_alias(command_args).map_err(
            |error| CliParseError::InvalidValue {
                option: "pc",
                value: error.message().to_owned(),
            },
        )?
    } else {
        None
    };
    let command_args = alias.as_deref().map_or(command_args, |argv| &argv[2..]);
    let first = command_args.first().map(String::as_str);
    // A single inventory determines both execution and help. In particular,
    // help can never advertise an unregistered compatibility mapping.
    let topic = match (command, first) {
        ("pc", _) => pc_product_help_topic(command_args).map(CliHelpTopic::Product),
        ("setup", Some("score")) => Some(CliHelpTopic::Product(SetupScore)),
        ("setup", Some("joint" | "pc" | "build")) => Some(CliHelpTopic::Setup),
        ("recovery", Some("build")) => Some(CliHelpTopic::Product(RecoveryBuild)),
        ("recovery", Some("boundary")) => Some(CliHelpTopic::Product(BoundaryRecovery)),
        ("spin-structure", _) => Some(CliHelpTopic::SpinStructure),
        ("build", _) => Some(CliHelpTopic::Product(BuildV2)),
        ("build-probability", _) => Some(CliHelpTopic::Product(BuildProbability)),
        ("finesse", _) => Some(CliHelpTopic::Product(Finesse)),
        ("damage", _) => Some(CliHelpTopic::Product(Damage)),
        ("spin-finder", _) => Some(CliHelpTopic::Product(SpinFinder)),
        ("ren", _) => Some(CliHelpTopic::Product(Ren)),
        ("utility", _) => Some(CliHelpTopic::Product(Utility)),
        ("score" | "chance", _) => Some(CliHelpTopic::Sfinder),
        _ => None,
    };
    if let Some(topic) = topic {
        return Ok(if super::has_help(command_args) {
            ParsedCliCommand::Help(topic)
        } else {
            ParsedCliCommand::Product(match alias {
                Some(argv) => argv,
                None => product_tokens(command, command_args),
            })
        });
    }
    match command {
        "legal-board" => Ok(ParsedCliCommand::LegalBoard(command_args.to_vec())),
        "reachability-pack" => Ok(ParsedCliCommand::ReachabilityPack(command_args.to_vec())),
        "tablebase" => Ok(ParsedCliCommand::Tablebase(command_args.to_vec())),
        "pc" if first == Some("failed_queue")
            || (uses_shared_pc_command_boundary(command_args)
                && !super::has_help(command_args)) =>
        {
            Ok(ParsedCliCommand::Product(product_tokens(
                command,
                command_args,
            )))
        }
        "pc" => parse_pc(command_args),
        "pc-scenario" => parse_pc_scenario(command_args),
        "pc-replay" | "path" => parse_path(command_args),
        "percent" => parse_percent(command_args),
        "failed-queue" | "failed_queue" => parse_failed_queue(command_args),
        "setup-finder" | "setup" => parse_setup(command_args),
        "build-coverage" | "cover" => parse_cover(command_args),
        "rules" => parse_rules(command_args),
        "scoring" => parse_scoring(command_args),
        "convert" => parse_convert(command_args),
        "continue" => parse_continue(command_args),
        "verify" => parse_verify(command_args),
        "sfinder"
            if command_args
                .first()
                .is_some_and(|arg| matches!(arg.as_str(), "--help" | "-h")) =>
        {
            Ok(ParsedCliCommand::Help(CliHelpTopic::Sfinder))
        }
        "sfinder" => Ok(ParsedCliCommand::Product(product_tokens(
            command,
            command_args,
        ))),
        "help" | "--help" | "-h" => Ok(ParsedCliCommand::Help(CliHelpTopic::TopLevel)),
        "inspect" => Ok(ParsedCliCommand::Unsupported(command.to_owned())),
        _ => Err(CliParseError::UnknownCommand {
            command: command.to_owned(),
        }),
    }
}

fn pc_product_help_topic(command_args: &[String]) -> Option<super::ProductHelpTopic> {
    use super::ProductHelpTopic;

    match command_args.first().map(String::as_str) {
        Some("tiling") => Some(ProductHelpTopic::PcTiling),
        Some("minimals") => Some(ProductHelpTopic::PcMinimals),
        Some("pinned-minimals") => Some(ProductHelpTopic::PcMinimals),
        Some("path") => Some(ProductHelpTopic::PcPath),
        Some("chance") => Some(ProductHelpTopic::PcChance),
        Some("score") => Some(ProductHelpTopic::PcScore),
        Some("score-finder") => Some(ProductHelpTopic::PcScoreFinder),
        Some("score-minimals") => Some(ProductHelpTopic::PcScoreMinimals),
        Some("saves") => Some(ProductHelpTopic::PcSaves),
        Some("best-save") => Some(ProductHelpTopic::PcBestSave),
        Some("failed-queue") => Some(ProductHelpTopic::PcFailedQueue),
        Some("allspin-sol") => Some(ProductHelpTopic::PcAllSpinSolution),
        Some("allspin-pres-chance") => Some(ProductHelpTopic::PcAllSpinPreservationChance),
        _ => None,
    }
}

// These options belong to the canonical Web/Desktop PC grammar and are not
// part of the v0.7.4 native compatibility grammar. Preserve that legacy parser
// for legacy-only invocations while sending complete GUI/native argv envelopes
// through the same CLI compiler that owns Web lowering and validation.
fn uses_shared_pc_command_boundary(command_args: &[String]) -> bool {
    command_args.iter().any(|argument| {
        matches!(
            argument.as_str(),
            "--count" | "--patterns" | "--pattern" | "--board-mask" | "--height" | "--pieces"
        )
    })
}

fn product_tokens(command: &str, command_args: &[String]) -> Vec<String> {
    let mut tokens = Vec::with_capacity(command_args.len() + 2);
    tokens.push("clearra".to_owned());
    tokens.push(command.to_owned());
    tokens.extend_from_slice(command_args);
    tokens
}

#[cfg(test)]
mod recovery_build_dispatch_tests {
    use super::*;
    #[test]
    fn paired_recovery_is_routed_without_reinterpreting_its_supply_tokens() {
        let args = ["build", "--first-supply", "P7", "--second-supply", "P7"]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert!(matches!(
            parse_command("recovery", &args).unwrap(),
            ParsedCliCommand::Product(_)
        ));
        assert!(matches!(
            parse_command("recovery", &["build".into(), "--help".into()]).unwrap(),
            ParsedCliCommand::Help(CliHelpTopic::Product(
                super::super::ProductHelpTopic::RecoveryBuild
            ))
        ));
    }
}
