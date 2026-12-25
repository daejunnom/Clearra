use super::{WebCommandError, WebCommandErrorCode};

/// Called after structural profiles have been peeled off. The Build and
/// utility parsers already have closed subcommand sets shared by every host.
pub fn validate(root: &str, args: &[String]) -> Result<(), WebCommandError> {
    let first = args.first().map(String::as_str);
    let exposed = match root {
        "pc" => match first {
            None => true,
            Some(
                "tiling" | "path" | "minimals" | "pinned-minimals" | "score" | "score-minimals"
                | "score-finder" | "failed-queue",
            ) => true,
            Some(option) => option.starts_with('-'),
        },
        "build-probability" | "build" | "damage" | "spin-finder" | "ren" | "utility" => true,
        "setup-finder" => {
            args.iter().any(|arg| arg == "--paths-for")
                && args.iter().any(|arg| arg == "--condition")
        }
        "setup" => matches!(first, Some("joint" | "build" | "pc" | "score")),
        "spin-structure" => matches!(first, Some("search" | "cover" | "guaranteed")),
        "recovery" => first == Some("build"),
        _ => false,
    };
    if exposed {
        Ok(())
    } else {
        Err(WebCommandError::new(
            WebCommandErrorCode::UnsupportedCommand,
            format!("GUI does not expose this '{root}' command"),
        ))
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
}
