#[cfg(not(feature = "gui-only"))]
use super::{
    parse_continue_args::parse_continue, parse_convert_args::parse_convert,
    parse_cover_args::parse_cover, parse_failed_queue_args::parse_failed_queue,
    parse_path_args::parse_path, parse_pc_args::parse_pc,
    parse_pc_scenario_args::parse_pc_scenario, parse_percent_args::parse_percent,
    parse_rules_args::parse_rules, parse_scoring_args::parse_scoring,
    parse_setup_args::parse_setup, parse_verify_args::parse_verify, CliHelpTopic, CliParseError,
    ParsedCliCommand,
};
#[cfg(feature = "gui-only")]
use super::{CliHelpTopic, CliParseError, ParsedCliCommand};

#[cfg(feature = "gui-only")]
pub(crate) fn parse_command(
    command: &str,
    args: &[String],
) -> Result<ParsedCliCommand, CliParseError> {
    // The same two signed stores are also managed by the desktop host. The
    // service provisions them at startup, outside user command dispatch.
    match command {
        "--help" if args.is_empty() => Ok(ParsedCliCommand::Help(CliHelpTopic::TopLevel)),
        "build-100" if args == ["--help"] => Ok(ParsedCliCommand::Help(CliHelpTopic::Product(
            super::ProductHelpTopic::Build100,
        ))),
        "legal-board" => Ok(ParsedCliCommand::LegalBoard(args.to_vec())),
        "reachability-pack" => Ok(ParsedCliCommand::ReachabilityPack(args.to_vec())),
        _ => {
            // File-backed document arguments must be lowered before validating
            // GUI argv. The assembler checks the normalized request in all cases.
            let tokens = product_tokens(command, args);
            if crate::typed_document_utility_cli::typed_document_subcommand(&tokens[1..]).is_none()
            {
                clearra_cli_command::web_command_parser::validate_gui_scope(command, args)
                    .map_err(|_| CliParseError::UnknownCommand {
                        command: command.to_owned(),
                    })?;
            }
            Ok(ParsedCliCommand::Product(tokens))
        }
    }
}

#[cfg(not(feature = "gui-only"))]
pub(crate) fn parse_command(
    command: &str,
    command_args: &[String],
) -> Result<ParsedCliCommand, CliParseError> {
    use super::ProductHelpTopic::*;
    let first = command_args.first().map(String::as_str);
    if command == "pc"
        && first.is_some_and(|s| s.starts_with('-'))
        && (command_args.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "--score" | "--score-profile" | "--tiling-only"
            )
        }) || command_args.windows(2).any(|p| {
            matches!(p[0].as_str(), "--objective" | "-o")
                && matches!(
                    p[1].to_ascii_lowercase().replace('_', "-").as_str(),
                    "tiling" | "tiling-only" | "min-cover" | "minimum-cover"
                )
        }))
    {
        return Err(CliParseError::InvalidValue {
            option: "pc",
            value: "use pc score, pc tiling or pc minimals".into(),
        });
    }
    // A single inventory determines both execution and help. In particular,
    // help can never advertise an unregistered compatibility mapping.
    let topic = match (command, first) {
        ("pc", _) => pc_product_help_topic(command_args).map(CliHelpTopic::Product),
        ("setup", Some("score")) => Some(CliHelpTopic::Product(SetupScore)),
        ("setup", Some("joint" | "pc" | "build")) => Some(CliHelpTopic::Setup),
        ("recovery", Some("build")) => Some(CliHelpTopic::Product(RecoveryBuild)),
        #[cfg(feature = "native-tools")]
        ("recovery", Some("boundary")) => Some(CliHelpTopic::Product(BoundaryRecovery)),
        ("spin-structure", _) => Some(CliHelpTopic::SpinStructure),
        ("build", _) => Some(CliHelpTopic::Product(BuildV2)),
        ("build-probability", _) => Some(CliHelpTopic::Product(BuildProbability)),
        #[cfg(feature = "native-tools")]
        ("finesse", _) => Some(CliHelpTopic::Product(Finesse)),
        ("build-100", _) => Some(CliHelpTopic::Product(Build100)),
        ("damage", _) => Some(CliHelpTopic::Product(Damage)),
        ("spin-finder", _) => Some(CliHelpTopic::Product(SpinFinder)),
        ("ren", _) => Some(CliHelpTopic::Product(Ren)),
        ("utility", _) => Some(CliHelpTopic::Product(Utility)),

        _ => None,
    };
    if let Some(topic) = topic {
        return Ok(if super::has_help(command_args) {
            ParsedCliCommand::Help(topic)
        } else {
            ParsedCliCommand::Product(product_tokens(command, command_args))
        });
    }
    match command {
        "legal-board" => Ok(ParsedCliCommand::LegalBoard(command_args.to_vec())),
        "reachability-pack" => Ok(ParsedCliCommand::ReachabilityPack(command_args.to_vec())),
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
        "help" | "--help" | "-h" => Ok(ParsedCliCommand::Help(CliHelpTopic::TopLevel)),
        "inspect" => Ok(ParsedCliCommand::Unsupported(command.to_owned())),
        _ => Err(CliParseError::UnknownCommand {
            command: command.to_owned(),
        }),
    }
}

#[cfg(not(feature = "gui-only"))]
fn pc_product_help_topic(command_args: &[String]) -> Option<super::ProductHelpTopic> {
    use super::ProductHelpTopic;

    match command_args.first().map(String::as_str) {
        Some("tiling") => Some(ProductHelpTopic::PcTiling),
        Some("minimals") => Some(ProductHelpTopic::PcMinimals),
        Some("pinned-minimals") => Some(ProductHelpTopic::PcMinimals),
        Some("path") => Some(ProductHelpTopic::PcPath),
        #[cfg(feature = "native-tools")]
        Some("chance") => Some(ProductHelpTopic::PcChance),
        Some("score") => Some(ProductHelpTopic::PcScore),
        Some("score-finder") => Some(ProductHelpTopic::PcScoreFinder),
        Some("score-minimals") => Some(ProductHelpTopic::PcScoreMinimals),
        #[cfg(feature = "native-tools")]
        Some("saves") => Some(ProductHelpTopic::PcSaves),
        #[cfg(feature = "native-tools")]
        Some("best-save") => Some(ProductHelpTopic::PcBestSave),
        Some("failed-queue") => Some(ProductHelpTopic::PcFailedQueue),
        #[cfg(feature = "native-tools")]
        Some("allspin-sol") => Some(ProductHelpTopic::PcAllSpinSolution),
        #[cfg(feature = "native-tools")]
        Some("allspin-pres-chance") => Some(ProductHelpTopic::PcAllSpinPreservationChance),
        _ => None,
    }
}

// These options belong to the canonical Web/Desktop PC grammar and are not
// part of the v0.7.4 native compatibility grammar. Preserve that legacy parser
// for legacy-only invocations while sending complete GUI/native argv envelopes
// through the same CLI compiler that owns Web lowering and validation.
#[cfg(not(feature = "gui-only"))]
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
        #[cfg(not(feature = "gui-only"))]
        assert!(matches!(
            parse_command("recovery", &["build".into(), "--help".into()]).unwrap(),
            ParsedCliCommand::Help(CliHelpTopic::Product(
                super::super::ProductHelpTopic::RecoveryBuild
            ))
        ));
    }
}

#[cfg(all(test, feature = "gui-only"))]
mod gui_product_tests {
    use super::*;

    #[test]
    fn service_rejects_off_menu_actions_before_execution() {
        for command in [
            "sfinder path",
            "sfinder setup",
            "path",
            "cover",
            "percent",
            "pc saves",
            "pc best-save",
            "pc chance",
            "pc allspin-sol",
            "pc allspin-pres-chance",
            "finesse search",
            "finesse score",
            "setup-finder --remaining IOT",
            "recovery boundary",
            "rules export",
            "verify",
        ] {
            let mut tokens = command.split_whitespace();
            let root = tokens.next().unwrap();
            let args = tokens.map(str::to_owned).collect::<Vec<_>>();
            assert!(parse_command(root, &args).is_err(), "{command}");
        }
    }

    #[test]
    fn build_100_help_and_retired_product_controls() {
        for lang in ["en", "ko", "ja"] {
            let help = crate::run_with_args(["clearra", "--lang", lang, "build-100", "--help"]);
            assert!(help.stdout().contains("[IOSZ]!"));
            assert!(help.stdout().contains("--lines 2+"));
            assert!(!help.stdout().contains("--height"));
            assert!(!help.stdout().contains("--guarantee"));
        }
        for flag in [
            "--ties",
            "--tie-snapshot",
            "--tie-cursor",
            "--verbose-paths",
            "--diagnostics",
            "--verbose",
        ] {
            assert!(
                crate::args::CliParser::parse(["clearra", "pc", "--queue", "I", flag]).is_err()
            );
        }
    }

    #[test]
    fn gui_help_and_command_scope_match() {
        let help = crate::run_with_args(["clearra", "--help"]);
        for root in [
            "pc",
            "build",
            "build-probability",
            "damage",
            "build-100",
            "ren",
            "spin-finder",
            "utility",
        ] {
            assert!(help.stdout().split_whitespace().any(|name| name == root));
            assert!(matches!(
                parse_command(
                    root,
                    &match root {
                        "build" => vec!["cover".into()],
                        "utility" => vec!["parity".into()],
                        _ => vec![],
                    }
                )
                .unwrap(),
                ParsedCliCommand::Product(_)
            ));
        }
        for retired in [
            "sfinder", "finesse", "saves", "allspin", "chance", "boundary",
        ] {
            assert!(!help.stdout().contains(retired));
        }
    }
}
