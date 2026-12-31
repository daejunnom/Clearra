use super::{WebCommandError, WebCommandErrorCode};

/// Restrict the product surface before the shared parser lowers the request.
/// The native tools also use that parser, including experiment and diagnostic
/// options that must never be available via a product's raw argv transport.
/// Keep document/comment values opaque, including text starting with "--".
pub fn validate(root: &str, args: &[String]) -> Result<(), WebCommandError> {
    let first = args.first().map_or("", String::as_str);
    let (mode, tail) = match root {
        "pc" if first.is_empty() || first.starts_with('-') => ("", args),
        "pc" if matches!(
            first,
            "tiling"
                | "path"
                | "minimals"
                | "pinned-minimals"
                | "score"
                | "score-minimals"
                | "score-finder"
                | "failed-queue"
        ) =>
        {
            (first, &args[1..])
        }
        "build" if matches!(first, "cover" | "pinned-minimals") => (first, &args[1..]),
        "build"
            if first == "evaluate"
                && matches!(
                    args.get(1).map(String::as_str),
                    Some("cover" | "minimals" | "score" | "b2b-cover" | "cover-percent")
                ) =>
        {
            (args[1].as_str(), &args[2..])
        }
        "setup" if matches!(first, "joint" | "build" | "pc" | "score") => (first, &args[1..]),
        "spin-structure" if matches!(first, "search" | "cover" | "guaranteed") => {
            (first, &args[1..])
        }
        "recovery" if first == "build" => (first, &args[1..]),
        "utility"
            if first == "fumen"
                && matches!(
                    args.get(1).map(String::as_str),
                    Some(
                        "roundtrip"
                            | "combine"
                            | "split"
                            | "get-page"
                            | "page-shift"
                            | "clean-comments"
                            | "preserve-comments"
                            | "to-gray"
                            | "mirror"
                            | "text-to-fumen"
                    )
                ) =>
        {
            (first, &args[2..])
        }
        "utility"
            if matches!(
                first,
                "sequence" | "sequence-dependencies" | "parity" | "render" | "to-gray" | "mirror"
            ) =>
        {
            (first, &args[1..])
        }
        "build-probability" | "damage" | "spin-finder" | "build-100" | "ren" | "setup-finder" => {
            ("", args)
        }
        _ => return Err(unsupported(root)),
    };
    let mut seen: Vec<(&str, &str)> = Vec::new();
    let mut options = tail.iter();
    while let Some(option) = options.next() {
        let option = option.as_str();
        let repeatable = match root {
            "utility" if mode == "fumen" => matches!(option, "--document" | "--comment"),
            "recovery" => matches!(
                option,
                "--stage-target" | "--stage-supply" | "--required-solution"
            ),
            _ => false,
        };
        let switch = match option {
            "--hold" => !matches!(root, "pc" | "build" | "build-probability"),
            "--no-hold"
            | "--no-backend-fallback"
            | "--use-all-cpu-threads"
            | "--solution-probabilities"
            | "--preserve-b2b"
            | "--no-preserve-b2b"
            | "--allow-post-cycle-borrow"
            | "--representative-per-queue"
            | "--allow-piece-exchange"
            | "--no-piece-exchange"
            | "--all-solutions"
            | "--minimum-solutions"
            | "--dependency-report"
            | "--no-dependency-report" => true,
            _ => false,
        };
        let allowed = match option {
            // Web/Desktop provide a worker count, the service may use an automatic cap.
            "--workers" | "--auto-workers" | "--use-all-cpu-threads" => root != "utility",
            _ => match root {
                "pc" => pc_option(mode, option),
                "build" => build_option(first == "evaluate", mode, option),
                "build-probability" => matches!(
                    option,
                    "--base-mask"
                        | "--target-mask"
                        | "--height"
                        | "--queue"
                        | "--patterns"
                        | "--hold"
                        | "--no-hold"
                        | "--source-pieces"
                        | "--aggregate"
                        | "--rule"
                        | "--spin-profile"
                        | "--preserve-b2b"
                        | "--solution-probabilities"
                        | "--result-mode"
                        | "--score-profile"
                        | "--initial-b2b"
                        | "--failed-count"
                        | "--finesse"
                        | "--pattern-knowledge"
                        | "--backend"
                        | "--no-backend-fallback"
                ),
                "setup" if mode == "score" => matches!(
                    option,
                    "--document-format"
                        | "--document"
                        | "--setup-queue"
                        | "--setup-patterns"
                        | "--solution-queue"
                        | "--solution-patterns"
                        | "--clear"
                        | "--hold"
                        | "--no-hold"
                        | "--score-profile"
                        | "--initial-b2b"
                        | "--rule"
                        | "--max-patterns"
                        | "--backend"
                        | "--no-backend-fallback"
                ),
                "setup" | "setup-finder" => match option {
                    "--priority" | "--paths-for" | "--condition" => root == "setup-finder",
                    "--remaining"
                    | "--allow-post-cycle-borrow"
                    | "--next-cycle-remaining"
                    | "--mode"
                    | "--qb"
                    | "--queue-knowledge"
                    | "--setup-length"
                    | "--max-setup-pieces"
                    | "--rule" => true,
                    _ => false,
                },
                "spin-structure" => match option {
                    "--board-mask" | "--board-mask-v1" | "--height" | "--pieces"
                    | "--spin-profile" | "--lines" | "--fill-bottom" | "--fill-top" | "--rule"
                    | "--max-placements" | "--minimality" => true,
                    "--objective" => mode == "cover",
                    "--max-patterns" => mode != "search",
                    "--final-piece" | "--dependency-report" | "--no-dependency-report" => {
                        mode == "guaranteed"
                    }
                    _ => false,
                },
                "damage" | "spin-finder" | "build-100" | "ren" => match option {
                    "--board-mask" | "--board-mask-v1" | "--queue" | "--patterns" | "--hold"
                    | "--no-hold" | "--rule" => true,
                    "--height" | "--representative-per-queue" => root != "build-100",
                    "--spin-profile" | "--preserve-b2b" => root != "ren",
                    "--initial-combo" | "--initial-b2b" | "--minimum-damage" => root == "damage",
                    "--lines" => matches!(root, "spin-finder" | "build-100"),
                    "--spin-category" => root == "spin-finder",
                    _ => false,
                },
                "recovery" => matches!(
                    option,
                    "--start-mask"
                        | "--middle-mask"
                        | "--result-mask"
                        | "--stage-target"
                        | "--first-supply"
                        | "--second-supply"
                        | "--stage-supply"
                        | "--height"
                        | "--max-early"
                        | "--allow-piece-exchange"
                        | "--no-piece-exchange"
                        | "--hold"
                        | "--no-hold"
                        | "--preserve-b2b"
                        | "--no-preserve-b2b"
                        | "--initial-b2b"
                        | "--rule"
                        | "--spin-profile"
                        | "--all-solutions"
                        | "--minimum-solutions"
                        | "--minimum-source"
                        | "--required-solution"
                ),
                "utility" => match mode {
                    "sequence" | "sequence-dependencies" => matches!(
                        option,
                        "--document" | "--rule-profile" | "--kick-profile" | "--timeout-seconds"
                    ),
                    "render" => matches!(
                        option,
                        "--format" | "--document" | "--artifact-format" | "--page"
                    ),
                    "fumen" => matches!(
                        option,
                        "--format" | "--document" | "--page" | "--offset" | "--comment"
                    ),
                    _ => matches!(option, "--format" | "--document"),
                },
                _ => false,
            },
        };
        if !allowed {
            return Err(WebCommandError::new(
                WebCommandErrorCode::UnsupportedCommand,
                format!("GUI does not expose '{option}' for {root} {mode}"),
            ));
        }
        let value = if switch {
            ""
        } else {
            let value = options.next().ok_or_else(|| {
                WebCommandError::new(
                    WebCommandErrorCode::MissingValue,
                    format!("{option} requires a value"),
                )
            })?;
            if !valid_value(root, mode, first == "evaluate", option, value) {
                return Err(invalid(format!("invalid {root} value for {option}")));
            }
            value.as_str()
        };
        if !repeatable {
            if seen.iter().any(|(key, _)| *key == option) {
                return Err(invalid(format!("duplicate {root} option '{option}'")));
            }
            seen.push((option, value));
        }
    }
    let get = |key: &str| seen.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    if root == "setup-finder" && !(get("--paths-for").is_some() && get("--condition").is_some()) {
        return Err(unsupported(root));
    }
    for (a, b) in [
        ("--hold", "--no-hold"),
        ("--queue", "--patterns"),
        ("--workers", "--auto-workers"),
    ] {
        if get(a).is_some() && get(b).is_some() {
            return Err(invalid(format!("{root} cannot combine {a} with {b}")));
        }
    }
    match root {
        "build-probability" => {
            let result = get("--result-mode").unwrap_or("all-solutions");
            if result != "all-solutions" && get("--solution-probabilities").is_some() {
                return Err(invalid(
                    "--solution-probabilities requires all-solutions".into(),
                ));
            }
            if result == "fixed-queue-maximum-score" && get("--queue").is_none() {
                return Err(invalid("fixed-queue-maximum-score requires --queue".into()));
            }
        }
        "spin-finder"
            if get("--spin-category").is_some_and(|category| category != "any")
                && !get("--spin-profile").is_some_and(|profile| profile.starts_with("all-")) =>
        {
            return Err(invalid(
                "a specific --spin-category requires an all-spin or all-mini profile".into(),
            ));
        }
        "pc" => {
            if let Some((height, lines)) = get("--height").zip(get("--lines")) {
                if height.parse::<u8>() != lines.parse::<u8>() {
                    return Err(invalid("PC --height must match --lines".into()));
                }
            }
            if get("--max-patterns").is_some()
                && get("--patterns").or_else(|| get("--queue")).is_none()
            {
                return Err(invalid(
                    "Player pattern counts require a queue source".into(),
                ));
            }
        }
        _ => (),
    }
    Ok(())
}

fn unsupported(root: &str) -> WebCommandError {
    WebCommandError::new(
        WebCommandErrorCode::UnsupportedCommand,
        format!("GUI does not expose this '{root}' command"),
    )
}

fn invalid(message: String) -> WebCommandError {
    WebCommandError::new(WebCommandErrorCode::InvalidValue, message)
}

fn pc_option(mode: &str, option: &str) -> bool {
    match option {
        "--board-mask" | "--lines" | "--height" | "--pieces" | "--queue" | "--hold"
        | "--no-hold" => true,
        "--patterns" => mode != "score-finder",
        "--backend" | "--no-backend-fallback" => {
            !matches!(mode, "score" | "score-minimals" | "score-finder")
        }
        "--rule" => mode != "tiling",
        "--count" | "--queue-knowledge" => matches!(mode, "" | "failed-queue"),
        // Player's bag-derived PC requests carry their exact pattern count.
        "--max-patterns" => mode.is_empty(),
        "--spin-profile" => !matches!(mode, "path" | "tiling" | "score-finder"),
        "--preserve-b2b" => matches!(mode, "" | "minimals" | "pinned-minimals" | "failed-queue"),
        "--solution-probabilities" => matches!(mode, "" | "minimals" | "pinned-minimals"),
        "--initial-b2b" => matches!(mode, "score" | "score-finder" | "score-minimals"),
        "--score-profile" => matches!(mode, "score" | "score-minimals"),
        "--required-format" | "--required-document" | "--expected-source-set-hash" => {
            mode == "pinned-minimals"
        }
        _ => false,
    }
}

fn build_option(evaluate: bool, mode: &str, option: &str) -> bool {
    match option {
        "--queue"
        | "--patterns"
        | "--hold"
        | "--no-hold"
        | "--queue-knowledge"
        | "--objective"
        | "--rule"
        | "--backend"
        | "--no-backend-fallback" => true,
        "--base-mask" | "--target-mask" | "--height" | "--source-pieces" => !evaluate,
        "--solution-format" | "--solution-document" => evaluate,
        "--pin-solution-format" | "--pin-solution-document" => mode == "minimals",
        "--required-format" | "--required-document" | "--expected-source-set-hash" => {
            mode == "pinned-minimals"
        }
        "--score-profile" | "--initial-b2b" => mode == "score",
        _ => false,
    }
}

fn valid_value(root: &str, mode: &str, evaluate: bool, option: &str, value: &str) -> bool {
    match option {
        "--rule" | "--rule-profile" | "--kick-profile" => match value {
            "srs" | "srs-plus" | "srs-x" | "jstris-180" => true,
            "no-kick" => matches!(
                root,
                "setup" | "setup-finder" | "spin-structure" | "utility"
            ),
            _ => false,
        },
        "--spin-profile" => matches!(
            value,
            "t-spins"
                | "t-spins-plus"
                | "all-spin"
                | "all-spin-plus"
                | "all-mini"
                | "all-mini-plus"
        ),
        "--score-profile" => matches!(value, "tetrio" | "guideline" | "jstris-ultra"),
        "--backend" => value == "cpu",
        "--queue-knowledge" => {
            value == "oracle" || (value == "visible-7" && mode != "failed-queue")
        }
        "--count" => {
            value
                == if mode == "failed-queue" {
                    "all"
                } else {
                    "unique"
                }
        }
        "--spin-category" => matches!(value, "any" | "t" | "other"),
        "--lines" if root == "build-100" => super::forward_lines(root, value).is_some(),
        "--lines" if root != "pc" => matches!(
            value,
            "any" | "0" | "1" | "2" | "3" | "4" | "1+" | "2+" | "3+" | "4+"
        ),
        "--height" | "--lines" => matches!(value.parse::<u8>(), Ok(1..=24)),
        "--hold" if root == "build-probability" => value == "empty",
        "--hold" => matches!(value, "empty" | "I" | "O" | "T" | "S" | "Z" | "J" | "L"),
        "--initial-b2b" if root == "recovery" => value == "1",
        "--initial-b2b" if mode == "score-finder" => matches!(value, "0" | "1"),
        "--initial-b2b" if root != "setup" => value.parse::<u16>().is_ok(),
        "--objective" if root == "spin-structure" => value == "min-cover",
        "--objective" if !evaluate => matches!(value, "min-cover" | "max-probability-minimum"),
        "--objective" => matches!(
            (mode, value),
            ("minimals", "min-cover")
                | ("score", "max-score-cover")
                | ("cover-percent", "unique")
                | ("cover" | "b2b-cover", "all")
        ),
        "--aggregate" => matches!(value, "tiling" | "buildability" | "spin"),
        "--result-mode" => matches!(
            value,
            "all-solutions"
                | "complete-replay-paths"
                | "field-average-score"
                | "fixed-queue-maximum-score"
                | "highest-score-minimum-set"
                | "failed-queues"
        ),
        "--failed-count" => matches!(value.parse::<u16>(), Ok(1..=1000)),
        "--finesse" => value == "inputs",
        "--pattern-knowledge" => matches!(value, "both" | "oracle" | "visible-7"),
        "--minimality" => matches!(value, "minimum-piece-count" | "subset-minimal"),
        "--setup-length" => matches!(value, "auto" | "longer" | "shorter"),
        "--priority" => matches!(value, "build" | "pc"),
        "--mode" => value == "qb",
        "--max-patterns" if root == "pc" => matches!(value.parse::<u32>(), Ok(1..=10_000_000)),
        "--max-patterns" | "--source-pieces" => value.parse::<u32>().is_ok(),
        "--required-format" if root == "pc" => value == "ctk3",
        "--format"
        | "--document-format"
        | "--solution-format"
        | "--pin-solution-format"
        | "--required-format" => matches!(value, "ctk3" | "fumen"),
        "--artifact-format" => matches!(value, "gif" | "png"),
        _ => true, // domain parsing, mask dimensions and supply checks belong to the typed parser
    }
}

#[cfg(test)]
mod tests {
    use crate::CliCommandParser;

    #[test]
    fn every_host_rejects_compatibility_and_unmounted_commands() {
        for source in [
            "sfinder path v115@vhAAgH P7 4",
            "SFiNdEr verify",
            "score v115@vhAAgH P7 4",
            "chance v115@vhAAgH P7 4",
            "pc --lines 2 --queue IIOOO --score",
            "pc --score-profile guideline --lines 2",
            "pc --objective min-cover",
            "pc failed-queue --lines 2 --queue IIOOO --queue-knowledge visible-7",
            "pc failed-queue --lines 2 --queue IIOOO --preserve-b2b",
            "pc --tiling-only",
            "pc --objective tiling",
            "pc chance --lines 2 --queue IIOOO",
            "pc --board-profile standard-10 saves --lines 2 --queue IIOOO",
            "pc best-save",
            "pc allspin-sol",
            "pc allspin-pres-chance",
            "finesse score",
            "recovery boundary",
            "verify kicks",
            "percent --queue I",
            "build-probability --base-mask 0 --target-mask 15 --height 4 --queue I --score",
            "build-probability --base-mask 0 --target-mask 15 --height 4 --queue I --paths",
            "setup-finder --remaining IOT",
            "pc --lines 2 --queue IIOOO --board-profile standard-10",
            "pc --lines 2 --queue IIOOO --piece-profile standard-tetrominoes",
            "pc --lines 2 --queue IIOOO --bag-profile standard-7-bag",
            "pc --lines 2 --queue IIOOO --count all",
            "pc --lines 2 --queue IIOOO --count count-unique",
            "pc --lines 2 --queue IIOOO --backend gpu",
            "pc --lines 2 --queue IIOOO --gpu-device auto",
            "pc --lines 2 --queue IIOOO --cpu-warmup",
            "pc --lines 2 --queue IIOOO --gpu-warmup",
            "pc --lines 2 --queue IIOOO --no-legal-board",
            "pc --lines 2 --queue IIOOO --no-conditioned-reachability",
            "pc --lines 2 --queue IIOOO --build-dependency-dag",
            "pc --lines 2 --queue IIOOO --no-build-dependency-dag",
            "pc --lines 2 --queue IIOOO --allow-backend-fallback",
            "pc --lines 2 --queue IIOOO --max-nodes 1",
            "pc --lines 2 --queue IIOOO --retained-traces 2",
            "pc --lines 2 --queue IIOOO --rule no-kick",
            "pc --lines 2 --queue IIOOO --hold empty --no-hold",
            "pc --lines 2 --queue IIOOO --height 7",
            "pc --lines 2 --queue IIOOO --lines 4",
            "pc failed-queue --queue I --failed-count 4",
            "pc failed-queue --queue I --limit 4",
            "pc failed-queue --queue I --count unique",
            "build-probability --base-mask 0 --target-mask 15 --height 4 --queue I --queue-knowledge oracle",
            "build-probability --base-mask 0 --target-mask 15 --height 4 --queue I --result-mode failed-queues --failed-count 1001",
            "build-probability --base-mask 0 --target-mask 15 --height 4 --queue I --result-mode failed-queues --solution-probabilities",
            "build-probability --base-mask 0 --target-mask 15 --height 4 --queue I --finesse off",
            "pc --pattern P7",
            "pc --lines 25",
            "pc minimals --queue I --pin-key 1",
            "pc path --queue I --preserve-b2b",
            "pc score --queue I --initial-b2b 65536",
            "pc score-finder --queue I --initial-b2b 2",
            "pc tiling --queue I --rule srs-plus",
            "setup joint --queue IOT",
            "setup joint --priority all",
            "setup joint --remaining IOT --paths-for id --condition hold-empty",
            "setup score --clear-height 2",
            "spin-structure search --inventory T",
            "spin-structure search --pieces T --profile t-spins",
            "spin-finder --queue T --spin-profile t-spins --spin-category t",
            "spin-finder --queue T --spin-profile all-mini --spin-category non-t",
            "damage --queue T --spin-profile disabled",
            "ren --queue T --rule no-kick",
            "build cover --base-mask 0 --target-mask 15 --height 4 --queue I --pin-candidate 1",
            "build-probability --base-mask 0 --target-mask 15 --height 4 --patterns P7 --result-mode fixed-queue-maximum-score",
            "utility sequence --document ctk3_w0kCAg8AVOI --kick-profile default",
            "utility mirror --format fumen --document-file foo",
        ] {
            let argv: Vec<_> = source.split_whitespace().map(str::to_owned).collect();
            assert!(
                CliCommandParser::parse_gui_tokens(&argv).is_err(),
                "{source}"
            );
            assert!(
                CliCommandParser::parse_web_with_worker_limit(source, 2).is_err(),
                "{source}"
            );
        }
    }

    #[test]
    fn product_options_preserve_internal_sources_and_result_actions() {
        for source in [
            "pc --lines 1 --height 1 --board-mask 0x3f --pieces 1 --queue I --hold T --queue-knowledge visible-7 --max-patterns 1",
            "pc failed-queue --lines 7 --queue I --count all --preserve-b2b --spin-profile all-mini-plus",
            "pc --lines 4 --patterns P7 --count unique --backend cpu --no-backend-fallback --auto-workers 1",
            "build cover --base-mask 0 --target-mask 15 --height 4 --queue I --hold T --queue-knowledge visible-7 --objective min-cover",
            "setup joint --remaining IOT --queue-knowledge oracle --rule no-kick --auto-workers 1",
            "spin-finder --patterns [TI] --spin-profile all-spin --spin-category t --representative-per-queue",
            "build-100 --queue I --auto-workers 1 --use-all-cpu-threads",
            "recovery build --start-mask 0 --middle-mask 15 --result-mask 240 --first-supply I --second-supply I --all-solutions --minimum-solutions --initial-b2b 1",
            "utility fumen text-to-fumen --format fumen --comment first --comment second",
        ] {
            let argv = source.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
            CliCommandParser::parse_gui_tokens(&argv).unwrap_or_else(|e| panic!("{source}: {e:?}"));
            CliCommandParser::parse_web_with_worker_limit(source, 2).unwrap_or_else(|e| panic!("{source}: {e:?}"));
        }
    }
}
