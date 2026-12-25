//! Normalize only direct PC invocations. Compatibility translators may generate
//! the same flags internally for a different (generic) result contract.
use super::{
    invalid_web, WebCommandError, PC_SCORE_MAX_ARGUMENT_BYTES, PC_SCORE_MAX_ARGUMENT_TOKENS,
};

/// Returns canonical argv (including `clearra pc`) if this
/// option-style request selects a named PC product. Native dispatch needs the
/// same selection for help and tie handling before it assembles an AppRequest.
pub fn canonical_pc_alias(args: &[String]) -> Result<Option<Vec<String>>, WebCommandError> {
    if !args.first().is_some_and(|arg| arg.starts_with('-')) {
        return Ok(None);
    }
    let score = args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--score" | "--score-profile"));
    let tiling = args.iter().any(|arg| arg == "--tiling-only");
    let mut objectives = args
        .iter()
        .enumerate()
        .filter(|(_, arg)| matches!(arg.as_str(), "--objective" | "-o"));
    let objective = objectives.next().map(|(i, _)| i);
    if objectives.next().is_some() {
        return Err(invalid_web("pc --objective may be specified only once"));
    }
    // An explicit objective WITH scoring asks for that search's score
    // matrix (including constrained searches), not the field-average product.
    if score && objective.is_some() && !tiling {
        return Ok(None);
    }
    let name = match objective
        .and_then(|i| args.get(i + 1))
        .map(|v| v.trim().to_ascii_lowercase().replace('_', "-"))
        .as_deref()
    {
        Some("tiling") if !tiling && !score => "tiling",
        Some("minimum-cover" | "min-cover") if !tiling && !score => "minimals",
        None if score && !tiling && objective.is_none() => "score",
        None if tiling && !score && objective.is_none() => "tiling",
        _ if tiling => {
            return Err(invalid_web(
                "--tiling-only conflicts with another PC selector",
            ))
        }
        _ => return Ok(None),
    };
    if score {
        // Bound the original input before allocating or dropping any aliases.
        // A single --score selector takes the position of the subcommand.
        let selector = usize::from(args.iter().any(|arg| arg == "--score"));
        if args.len() > PC_SCORE_MAX_ARGUMENT_TOKENS + selector
            || args.iter().map(String::len).sum::<usize>()
                > PC_SCORE_MAX_ARGUMENT_BYTES + selector * "--score".len()
        {
            return Err(invalid_web(
                "pc score exceeds the argument token or byte limit",
            ));
        }
    }
    let mut out = Vec::with_capacity(args.len() + 3);
    out.extend(["clearra".to_owned(), "pc".to_owned(), name.to_owned()]);
    let mut selected = false;
    let mut fixed = false;
    let mut counted = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let next = args.get(i + 1).map(String::as_str);
        // Removing a selector must not join a missing option value to a
        // later positional token, e.g. --queue --score IIOOO.
        if matches!(
            arg,
            "--score" | "--tiling-only" | "--fixed" | "--fixed-queue"
        ) && next.is_some_and(|s| !s.starts_with('-'))
        {
            return Err(invalid_web(format!("{arg} does not take a value")));
        }
        match arg {
            "--score" | "--tiling-only" => {
                if selected {
                    return Err(invalid_web(format!("duplicate pc selector {arg}")));
                }
                selected = true;
            }
            "--objective" | "-o" => i += 1,
            "--fixed" | "--fixed-queue" => {
                if fixed
                    || !args
                        .iter()
                        .any(|arg| matches!(arg.as_str(), "--queue" | "-q"))
                    || args
                        .iter()
                        .any(|arg| matches!(arg.as_str(), "--pattern" | "--patterns"))
                {
                    return Err(invalid_web("pc --fixed requires a single fixed queue"));
                }
                fixed = true;
            }
            // The old score reducer always forced CountAll, even when the
            // GUI supplied its ordinary --count unique default. The named
            // reducer also scores all executions and groups by field.
            "--count" if score => {
                if counted || !matches!(next, Some("all" | "count-all" | "unique" | "count-unique"))
                {
                    return Err(invalid_web("invalid or repeated pc score --count"));
                }
                counted = true;
                i += 1;
            }
            "-l" => out.push("--lines".to_owned()),
            "-q" => out.push("--queue".to_owned()),
            "--cpu-threads" => out.push("--workers".to_owned()),
            _ => out.push(arg.to_owned()),
        }
        i += 1;
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliCommandParser;

    #[test]
    fn aliases_never_silently_retry_a_conflicting_request_as_generic_pc() {
        for source in [
            "pc --score --score",
            "pc --score --fixed",
            "pc --queue --score IIOOO",
            "pc --score --patterns P7 --fixed",
            "pc --score --hold --no-hold",
            "pc --score --count unique --count all",
            "pc --score --observed --queue IIOOO",
            "pc --score --max-memory-mib 64",
            "pc --score --score-profile guideline --score-profile tetrio",
            "pc --score --preserve-b2b",
            "pc --score --solution-probabilities",
            "pc --tiling-only --score",
            "pc --objective min-cover --objective all",
            "pc --objective tiling --rule srs",
            "pc minimals --score-profile tetrio",
            "pc path --score-profile guideline",
            "pc score --score",
            "pc score --count all",
            "pc chance --score",
        ] {
            assert!(CliCommandParser::parse(source).is_err(), "{source}");
        }
    }

    #[test]
    fn score_limits_apply_before_and_after_alias_expansion() {
        let mut args = vec!["pc".to_owned(), "--score".to_owned()];
        args.extend(vec![
            "--no-hold".to_owned();
            PC_SCORE_MAX_ARGUMENT_TOKENS + 1
        ]);
        assert!(CliCommandParser::parse_tokens(&args)
            .unwrap_err()
            .message()
            .contains("limit"));
        for prefix in [
            "clearra pc --score",
            "pc --score-profile tetrio",
            "pc --queue I --score",
        ] {
            let text = format!("{prefix} {}", " ".repeat(PC_SCORE_MAX_ARGUMENT_BYTES + 128));
            assert!(CliCommandParser::parse(&text)
                .unwrap_err()
                .message()
                .contains("ingress limit"));
        }
        for score in ["pc score", "pc --score"] {
            assert!(CliCommandParser::parse(&format!("{score} --patterns P7;P7")).is_err());
        }
    }

    #[test]
    fn fixed_placement_scoring_defaults_to_a_single_replay_without_overriding_workers() {
        let command = "finesse score --initial-mask 0 --height 4 --placements O:spawn:4:0 --queue O --no-hold";
        for (suffix, expected) in [("", 1), (" --workers 2", 2), (" --auto-workers 3", 3)] {
            let request =
                CliCommandParser::parse_with_worker_limit(&format!("{command}{suffix}"), 8)
                    .unwrap()
                    .to_app_request()
                    .unwrap();
            assert_eq!(request.resource_budget().workers(), expected);
        }
    }
}
