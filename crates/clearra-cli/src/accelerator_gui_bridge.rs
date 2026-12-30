//! In-process Desktop adapter for the two explicit native asset lifecycles.
//! Desktop calls the same asset handlers and JSON serializer as the CLI.
//! Its entry point has no dependency on the general search-command router.

use std::sync::atomic::AtomicBool;

use crate::{error::CliErrorCode, output::CliOutput};
use clearra_accelerator_product_host::ProductCatalogKind;

const PROFILES: [&str; 5] = ["srs", "srs-plus", "srs-x", "jstris-180", "no-kick"];
const PRODUCTS: [ProductCatalogKind; 2] = [
    ProductCatalogKind::ExactLegalBoard,
    ProductCatalogKind::BoardConditionedReachability,
];

/// Desktop executes the same exact AppRequest but does not pass through the
/// CLI router. Activate only its selected profile before the GUI job starts;
/// any unavailable or invalid asset remains an exact-search cache miss.
pub fn activate_native_accelerators_for_request(
    request: &clearra_app::AppRequest,
) -> Result<(), &'static str> {
    let selected = request.request_profiles().rule().as_str();
    let (legal_enabled, relation_enabled) = request
        .command()
        .exact_accelerator_policy()
        .unwrap_or((false, false));
    // Desktop lives across jobs, unlike the one-shot CLI. Evict prior
    // profiles before selecting the next immutable asset generation. A live
    // session lease rejects eviction; never begin another job with a stale
    // resident profile or an unaccounted second asset.
    for (kind, enabled) in PRODUCTS.into_iter().zip([legal_enabled, relation_enabled]) {
        for profile in PROFILES {
            if enabled && profile == selected {
                continue;
            }
            clearra_accelerator_runtime::remove(kind, profile)?;
        }
    }
    crate::legal_board_assets::activate_for_request(request);
    crate::conditioned_reachability_assets::activate_for_request(request);
    Ok(())
}

pub fn run_native_accelerator_action(
    product: &str,
    action: &str,
    profile: &str,
    cancelled: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<String, String> {
    if !PROFILES.contains(&profile) {
        return Err("accelerator: unknown kick-table profile".to_owned());
    }
    let execute = match product {
        "exact-legal-board" => crate::legal_board_assets::execute,
        "board-conditioned-reachability" => crate::conditioned_reachability_assets::execute,
        _ => return Err("accelerator: unknown product".to_owned()),
    };
    if !matches!(action, "check" | "status" | "download" | "remove") {
        return Err("accelerator: unsupported lifecycle action".to_owned());
    }
    if action == "download" {
        let value = match product {
            "exact-legal-board" => {
                crate::legal_board_assets::download_observed(profile, cancelled, progress)
            }
            "board-conditioned-reachability" => {
                crate::conditioned_reachability_assets::download_observed(
                    profile, cancelled, progress,
                )
            }
            _ => unreachable!(),
        }
        .map_err(str::to_owned)?;
        return Ok(value.to_string());
    }
    // Profile and action are checked above. JSON is independent of the UI language.
    let args = [
        action.to_owned(),
        "--profile".to_owned(),
        profile.to_owned(),
    ];
    execute(&args)
        .map(|value| value.to_string())
        .map_err(|reason| {
            CliOutput::error(CliErrorCode::CliInvalidValue, reason)
                .stderr()
                .to_owned()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit::ExitCode;

    #[test]
    fn desktop_catalog_check_matches_native_cli_json() {
        let cancelled = AtomicBool::new(false);
        for (product, command) in [
            ("exact-legal-board", "legal-board"),
            ("board-conditioned-reachability", "reachability-pack"),
        ] {
            for profile in PROFILES {
                let direct = run_native_accelerator_action(
                    product,
                    "check",
                    profile,
                    &cancelled,
                    &mut |_, _| {},
                )
                .expect("local catalog");
                let cli = crate::run_with_args([
                    "clearra",
                    "--format",
                    "json",
                    command,
                    "check",
                    "--profile",
                    profile,
                ]);
                assert_eq!(cli.exit_code(), ExitCode::Success);
                assert_eq!(direct, cli.stdout());
            }
        }
    }

    #[test]
    fn desktop_boundary_rejects_unknown_identity_before_io() {
        let cancelled = AtomicBool::new(false);
        let mut progress = |_, _| {};
        assert!(run_native_accelerator_action(
            "exact-legal-board",
            "check",
            "other",
            &cancelled,
            &mut progress
        )
        .is_err());
        assert!(
            run_native_accelerator_action("other", "check", "srs", &cancelled, &mut progress)
                .is_err()
        );
        assert!(run_native_accelerator_action(
            "exact-legal-board",
            "generate",
            "srs",
            &cancelled,
            &mut progress
        )
        .is_err());
    }
}
