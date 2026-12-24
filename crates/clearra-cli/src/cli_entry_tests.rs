// SRP rationale: this test module has one behavior-level change reason: verifying CLI entry orchestration from parsed arguments through effects, output, and exit codes.

use std::path::PathBuf;

use crate::{error::CliErrorCode, exit::ExitCode};

use clearra_output::fumen_like::{FumenLikeReader, FumenLikeTrace, FumenLikeWriter};

use super::*;
use clearra_pc_graph::request::{
    PcContinuationToken, PcContinuationTokenCodec, PcCountPolicy, PcHoldPolicy, PcQueueInput,
};

// The public summary reports the result. Check input semantics directly on
// the assembled query, including repeated pieces and the hold policy.
fn run_fixed_pc<const N: usize>(args: [&str; N], expected_queue: &str) -> CliOutput {
    let crate::args::ParsedCliCommand::Pc(pc) =
        CliParser::parse(args).expect("parse PC").into_command()
    else {
        panic!("expected the fixed PC request");
    };
    let query = crate::assemble::PcQueryAssembler::assemble(&pc).expect("assemble PC");
    assert_eq!(query.target().lines(), 2);
    assert_eq!(query.hold_policy(), PcHoldPolicy::Disabled);
    let PcQueueInput::FixedSequence(queue) = query.queue() else {
        panic!("expected a fixed sequence");
    };
    assert_eq!(
        queue
            .pieces()
            .iter()
            .map(|piece| piece.as_ascii())
            .collect::<String>(),
        expected_queue
    );
    run_with_args(args)
}

fn fixture_path(relative_path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .expect("workspace root")
        .join(relative_path)
}

fn unique_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos()
}

mod case_run_with_args_routes_pc_command_through_validation {
    use super::*;

    #[test]
    fn run_with_args_routes_pc_command_through_validation() {
        let output = run_fixed_pc(
            [
                "clearra",
                "pc",
                "--lines",
                "2",
                "--queue",
                "IJLOO",
                "--fixed",
                "--no-hold",
            ],
            "IJLOO",
        );

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("kind: pc"));
        assert!(output.stdout().contains("unique_solution_count: 3"));
        assert!(output.stdout().contains("count_complete: true"));
        assert!(!output.stdout().contains("executor_flow"));
        assert!(!output.stdout().contains("compact_problem_descriptor"));
        assert!(!output.stdout().contains("gpu_backend_scope"));
        assert!(!output.stdout().contains("hybrid_scheduler"));
        assert!(!output.stdout().contains("score_event_basis"));
        assert!(!output.stdout().contains("coverage_row_view"));
        assert!(output.stdout().lines().count() <= 25);
    }
}

mod case_canonical_pc_tiling_emits_the_typed_family_contract {
    use super::*;

    #[test]
    fn canonical_pc_tiling_emits_the_typed_family_contract() {
        let output = run_with_args([
            "clearra",
            "--format",
            "json",
            "pc",
            "tiling",
            "--lines",
            "2",
            "--queue",
            "IIOOO",
            "--no-hold",
            "--backend",
            "cpu",
            "--max-candidates",
            "5000",
        ]);

        assert_eq!(output.exit_code(), ExitCode::Success, "{}", output.stderr());
        let value: serde_json::Value =
            serde_json::from_str(output.stdout()).expect("typed pc tiling JSON");
        assert_eq!(value["kind"], "pc-tiling-family.v1");
        assert_eq!(value["contract"]["command"]["kind"], "pc-tiling-family.v1");
        assert_eq!(value["contract"]["pc"]["tiling"]["family_complete"], true);
        assert_eq!(
            value["contract"]["pc"]["tiling"]["family_incomplete_reason"],
            "none"
        );
        assert_eq!(
            value["contract"]["pc"]["tiling"]["initial_page_complete"],
            true
        );
        assert_eq!(value["resource_report"]["truncated"], false);
        assert_eq!(
            value["resource_report"]["truncation_reason"],
            serde_json::Value::Null
        );
    }
}

mod case_ux_smoke_rejects_internal_fields_in_default_text {
    use super::*;

    #[test]
    fn ux_smoke_rejects_internal_fields_in_default_text() {
        let output = run_with_args([
            "clearra",
            "pc",
            "--lines",
            "2",
            "--queue",
            "IJLOO",
            "--fixed",
            "--no-hold",
        ]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        for internal_field in [
            "executor_flow",
            "compact_problem_descriptor",
            "gpu_backend_scope",
            "hybrid_scheduler",
            "score_event_basis",
            "coverage_row_view",
            "backend_report",
            "raw_coverage_export_path",
        ] {
            assert!(
                !output.stdout().contains(internal_field),
                "default text output leaked {internal_field}"
            );
        }
    }
}

mod case_run_with_args_selects_json_output_format {
    use super::*;

    #[test]
    fn run_with_args_selects_json_output_format() {
        let output = run_fixed_pc(
            [
                "clearra",
                "--format",
                "json",
                "pc",
                "--lines",
                "2",
                "--queue",
                "IJLOO",
                "--fixed",
                "--no-hold",
            ],
            "IJLOO",
        );

        assert_eq!(output.exit_code(), ExitCode::Success);
        let value: serde_json::Value = serde_json::from_str(output.stdout()).expect("pc JSON");
        assert_eq!(value["schema_version"], 2);
        assert_eq!(value["kind"], "pc");
        assert_eq!(value["contract"]["command"]["kind"], "pc");
        assert_eq!(value["summary"]["source_sequence_length"], 5);
        assert_eq!(value["summary"]["normalized_unique_solution_count"], 3);
        assert_eq!(value["summary"]["actual_backend"], "wasm-cpu");
    }
}

mod case_failed_queue_json_quotes_not_calculated_solution_metadata {
    use super::*;

    fn run_json(args: &[&str]) -> serde_json::Value {
        let output = run_with_args(args.iter().copied());
        assert_eq!(output.exit_code(), ExitCode::Success, "{args:?}");
        serde_json::from_str(output.stdout())
            .unwrap_or_else(|error| panic!("{args:?} did not produce valid JSON: {error}"))
    }

    #[test]
    fn failed_queue_json_quotes_not_calculated_solution_metadata() {
        let value = run_json(&[
            "clearra",
            "--format",
            "json",
            "failed-queue",
            "--lines",
            "2",
            "--patterns",
            "P5",
            "--backend",
            "cpu",
            "--failed-count",
            "7",
        ]);

        assert_eq!(value["summary"]["unique_solution_count"], "not-calculated");
        assert_eq!(
            value["summary"]["normalized_unique_solution_count"],
            "not-calculated"
        );
    }

    #[test]
    fn percent_json_quotes_not_calculated_solution_count() {
        let value = run_json(&[
            "clearra",
            "--format",
            "json",
            "percent",
            "--queue",
            "IOT",
            "--observed",
            "--min-len",
            "5",
            "--max-patterns",
            "16",
        ]);

        assert_eq!(value["summary"]["unique_solution_count"], "not-calculated");
    }

    #[test]
    fn generic_tiling_aliases_quote_probability_and_fail_closed_as_noncanonical() {
        for objective in ["--tiling-only", "--objective"] {
            let mut args = vec![
                "clearra",
                "--format",
                "json",
                "pc",
                "--lines",
                "2",
                "--queue",
                "IJLOO",
                "--fixed",
                "--backend",
                "cpu",
                "--workers",
                "1",
                "--no-hold",
                objective,
            ];
            if objective == "--objective" {
                args.push("tiling");
            }
            let value = run_json(&args);

            assert_eq!(value["kind"], "pc", "{objective}");
            assert_eq!(
                value["summary"]["coverage_probability"], "not-calculated",
                "{objective}"
            );
            assert_eq!(
                value["summary"]["probability_calculated"], false,
                "{objective}"
            );
            assert_eq!(
                value["summary"]["probability_complete"], false,
                "{objective}"
            );
            assert_eq!(
                value["summary"]["supply_probability_complete"], false,
                "{objective}"
            );
            assert_eq!(
                value["summary"]["resource_probability_complete"], false,
                "{objective}"
            );
            assert_eq!(value["resource_report"]["truncated"], true, "{objective}");
            assert_eq!(
                value["resource_report"]["truncation_reason"], "noncanonical-tiling-objective",
                "{objective}"
            );
        }
    }

    #[cfg(feature = "wasm-cpu-runtime")]
    #[test]
    fn build_probability_tiling_json_quotes_not_calculated_probability() {
        let value = run_json(&[
            "clearra",
            "--format",
            "json",
            "build-probability",
            "--base-mask",
            "0x0",
            "--target-mask",
            "0xf",
            "--height",
            "4",
            "--queue",
            "I",
            "--no-hold",
            "--no-mirror",
            "--tiling-only",
            "--backend",
            "cpu",
            "--workers",
            "1",
        ]);

        assert_eq!(value["summary"]["coverage_probability"], "not-calculated");
    }

    #[cfg(feature = "wasm-cpu-runtime")]
    #[test]
    fn build_probability_json_exposes_requested_per_solution_probabilities_only() {
        let run = |request_probabilities: bool, include_solution_data: bool| {
            let mut args = vec!["clearra", "--format", "json"];
            if include_solution_data {
                args.push("--include-solution-data");
            }
            args.extend([
                "build-probability",
                "--base-mask",
                "0x0",
                "--target-mask",
                "0xf",
                "--height",
                "4",
                "--queue",
                "I",
                "--no-hold",
                "--no-mirror",
                "--backend",
                "cpu",
                "--workers",
                "1",
            ]);
            if request_probabilities {
                args.push("--solution-probabilities");
            }
            run_json(&args)
        };

        let omitted = run(false, false);
        assert_eq!(
            omitted["summary"]["solution_probabilities_requested"],
            false
        );
        assert_eq!(omitted["summary"]["solution_probability_count"], 0);
        assert_eq!(omitted["summary"]["solution_probability_complete"], true);
        assert_eq!(
            omitted["summary"]["solution_probability_basis"],
            "not-requested"
        );
        assert_eq!(
            omitted["summary"]["solution_probability_incomplete_reason"],
            "none"
        );
        assert!(omitted["summary"]["solution_probabilities"].is_null());

        let included = run(true, false);
        assert_eq!(
            included["summary"]["solution_probabilities_requested"],
            true
        );
        assert_eq!(included["summary"]["solution_probability_count"], 1);
        assert_eq!(included["summary"]["solution_probability_complete"], true);
        assert_eq!(
            included["summary"]["solution_probability_basis"],
            "normalized-solution-pattern-bitset-or-union"
        );
        assert_eq!(
            included["summary"]["solution_probability_incomplete_reason"],
            "none"
        );
        let reports = included["summary"]["solution_probabilities"]
            .as_array()
            .expect("summary solution probability reports");
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0]["probability"], 1);
        assert_eq!(reports[0]["covered_pattern_count"], 1);
        assert_eq!(reports[0]["pattern_count"], 1);
        assert_eq!(reports[0]["probability_complete"], true);
        assert!(reports[0]["solution_key"]
            .as_str()
            .is_some_and(|key| !key.is_empty()));

        let artifact = run(true, true);
        assert!(artifact["summary"]["solution_probabilities"].is_null());
        let artifact_reports = artifact["contract"]["artifacts"]["solution_probabilities"]
            .as_array()
            .expect("artifact solution probability reports");
        let solution_keys = artifact["contract"]["artifacts"]["solution_keys"]
            .as_array()
            .expect("artifact solution keys");
        assert_eq!(artifact_reports.len(), 1);
        assert_eq!(solution_keys.len(), 1);
        assert_eq!(artifact_reports[0]["solution_key"], solution_keys[0]);
        assert_eq!(artifact_reports[0]["probability"], 1);
    }

    #[cfg(feature = "wasm-cpu-runtime")]
    #[test]
    fn wasm_pc_json_preserves_builtin_srs_x_rule_and_kick_identity() {
        let value = run_json(&[
            "clearra",
            "--format",
            "json",
            "pc",
            "--lines",
            "2",
            "--queue",
            "IIOOO",
            "--fixed",
            "--no-hold",
            "--rule",
            "srs-x",
            "--backend",
            "cpu",
            "--workers",
            "1",
        ]);

        assert_eq!(value["summary"]["rule_profile"], "srs-x");
        assert_eq!(value["summary"]["kick_profile"], "srs-x");
        assert_eq!(value["summary"]["effective_kick_model"], "srs-x");
        assert_eq!(value["summary"]["verified_kick_profile"], true);
        assert_eq!(value["summary"]["kick_profile_transition_count"], 84);
    }

    #[cfg(not(feature = "wasm-cpu-runtime"))]
    #[test]
    fn build_probability_native_only_harness_fails_closed_without_a_connected_backend() {
        let output = run_with_args([
            "clearra",
            "--format",
            "json",
            "build-probability",
            "--base-mask",
            "0x0",
            "--target-mask",
            "0xf",
            "--height",
            "4",
            "--queue",
            "I",
            "--no-hold",
            "--no-mirror",
            "--tiling-only",
            "--backend",
            "cpu",
            "--workers",
            "1",
        ]);

        assert_eq!(output.exit_code(), ExitCode::Unsupported);
        assert!(output
            .stderr()
            .contains(CliErrorCode::ProductRuntimeUnsupported.as_str()));
        assert!(output
            .stderr()
            .contains("native_build_probability_backend_not_connected"));
    }
}

mod case_run_with_args_verbose_text_reports_selected_product_backend {
    use super::*;

    #[test]
    fn run_with_args_verbose_text_reports_selected_product_backend() {
        let output = run_with_args([
            "clearra",
            "--verbose",
            "pc",
            "--lines",
            "2",
            "--queue",
            "IJLOO",
            "--fixed",
            "--no-hold",
        ]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("actual_backend: wasm-cpu"));
        assert!(!output.stdout().contains("native_c_core_executed: true"));
    }
}

mod case_run_with_args_selects_korean_help_label_without_translating_contract_keys {
    use super::*;

    #[test]
    fn run_with_args_selects_korean_help_label_without_translating_contract_keys() {
        let output = run_with_args(["clearra", "--lang", "ko", "--help"]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("Clearra 명령줄"));
        assert!(output.stdout().contains("--lang en|ko|ja"));
        assert!(output.stdout().contains("usage: clearra"));
        assert!(output
            .stdout()
            .contains("finesse search: clearra finesse search"));
        assert!(output
            .stdout()
            .contains("finesse score: clearra finesse score"));
        assert!(output
            .stdout()
            .contains("build-probability finesse: add --finesse inputs"));
    }
}

mod case_build_probability_help_matches_the_runnable_parser_surface {
    use super::*;

    #[test]
    fn build_probability_help_uses_runnable_spellings_and_dependencies() {
        let output = run_with_args(["clearra", "build-probability", "--help"]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        for marker in [
            "--base-mask HEX",
            "--hold empty|PIECE|--no-hold",
            "--aggregate buildability|tiling|spin",
            "--solution-probabilities",
            "--include-mirror|--no-mirror",
            "--source-pieces N",
            "--max-patterns N",
            "--max-candidates N",
            "--max-memory-mib N",
            "--spin-profile requires --aggregate spin or --preserve-b2b",
        ] {
            assert!(
                output.stdout().contains(marker),
                "missing help marker: {marker}"
            );
        }
        for stale in [
            "--initial-mask HEX",
            "--aggregation buildability",
            "--mirror|--no-mirror",
            "--gpu-warmup",
            "--gpu-device",
        ] {
            assert!(
                !output.stdout().contains(stale),
                "stale help marker: {stale}"
            );
        }
    }
}

mod case_run_with_args_routes_pc_queue_hold_and_objective {
    use super::*;

    #[test]
    fn run_with_args_routes_pc_queue_hold_and_objective() {
        let output = run_fixed_pc(
            [
                "clearra",
                "--verbose",
                "pc",
                "--lines",
                "2",
                "--queue",
                "I,I,O,O,O",
                "--fixed",
                "--no-hold",
                "--objective",
                "unique",
            ],
            "IIOOO",
        );

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("source_sequence_length: 5"));
        assert!(output
            .stdout()
            .contains("normalized_unique_solution_count: 4"));
        assert!(output.stdout().contains("objective: unique"));
        assert!(output.stdout().contains("actual_backend: wasm-cpu"));
    }
}

mod case_run_with_args_routes_pc_scenario_fixture {
    use super::*;

    #[test]
    fn run_with_args_routes_pc_scenario_fixture() {
        let args = [
            "clearra".to_owned(),
            "pc-scenario".to_owned(),
            "--fixture".to_owned(),
            fixture_path("tests/fixtures/pc/scenario_simple_4l.json")
                .display()
                .to_string(),
            "--verify-expected".to_owned(),
            "--format".to_owned(),
            "json".to_owned(),
        ];
        let crate::args::ParsedCliCommand::PcScenario(pc) = CliParser::parse(args.iter().cloned())
            .expect("parse fixture")
            .into_command()
        else {
            panic!("expected scenario fixture");
        };
        let assembly =
            crate::assemble::PcScenarioQueryAssembler::assemble(&pc).expect("assemble fixture");
        let query = assembly.query();
        assert_eq!(query.exact_pieces(), Some(1));
        assert_eq!(query.min_remaining_queue(), 0);
        assert!(query.allow_hold());
        assert_eq!(query.count_policy(), PcCountPolicy::CountAll);
        assert_eq!(query.retained_trace_limit(), 1);
        let output = run_with_args(args);
        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("\"kind\":\"pc-scenario\""));
        assert!(output.stdout().contains("\"expected_checked\":true"));
        assert!(output.stdout().contains("\"expected_match\":true"));
        assert!(output.stdout().contains("\"source_sequence_length\":1"));
        assert!(output.stdout().contains("\"retained_trace_count\":1"));
        assert!(output.stdout().contains("\"solution_found\":true"));
        assert!(output
            .stdout()
            .contains("\"normalized_unique_solution_count\":1"));
        assert!(output.stdout().contains("\"count_complete\":true"));
    }
}

mod case_run_with_args_accepts_duplicate_opening_fixed_sequence {
    use super::*;

    #[test]
    fn run_with_args_accepts_duplicate_opening_fixed_sequence() {
        let output = run_fixed_pc(
            [
                "clearra",
                "pc",
                "--lines",
                "2",
                "--queue",
                "IIOOO",
                "--fixed",
                "--no-hold",
                "--format",
                "json",
            ],
            "IIOOO",
        );

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("\"source_sequence_length\":5"));
        assert!(output
            .stdout()
            .contains("\"normalized_unique_solution_count\":4"));
        assert!(output.stdout().contains("\"solution_found\":true"));
    }
}

mod case_run_with_args_selects_command_local_output_format {
    use super::*;

    #[test]
    fn run_with_args_selects_command_local_output_format() {
        let output = run_with_args([
            "clearra",
            "pc",
            "--format",
            "fumen-like",
            "--lines",
            "2",
            "--queue",
            "IIOOO",
            "--fixed",
            "--no-hold",
        ]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        let decoded = FumenLikeReader::read(output.stdout()).expect("fumen-like output");
        assert_eq!(decoded.pages().len(), 1);
        assert!(decoded.pages()[0].contains("kind=pc"));
        assert!(decoded.pages()[0].contains("solution_found=true"));
        assert!(decoded.pages()[0].contains("backend_selected=wasm-cpu"));
        assert!(decoded.pages()[0].contains("normalized_unique_solution_count=4"));
        assert!(decoded.pages()[0].contains("count_complete=true"));
        assert!(decoded.pages()[0].contains("supply_probability_complete=true"));
    }
}

mod case_run_with_args_rejects_unknown_output_format {
    use super::*;

    #[test]
    fn run_with_args_rejects_unknown_output_format() {
        let output = run_with_args(["clearra", "pc", "--format", "yaml"]);

        assert_eq!(output.exit_code(), ExitCode::ValidationFailed);
        assert!(output
            .stderr()
            .contains(CliErrorCode::CliOutputFormatUnsupported.as_str()));
    }
}

mod case_run_with_args_routes_setup_command {
    use super::*;

    #[test]
    #[ignore = "full empty-4L exact setup acceptance runs in the release exact suite"]
    fn run_with_args_routes_setup_command() {
        let output = run_with_args(["clearra", "--verbose", "setup", "--remaining", "IOTSZJL"]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("status: setup-finder-complete"));
        assert!(output
            .stdout()
            .contains("backend_selected: wasm-cpu-setup-family-quotient"));
        assert!(output
            .stdout()
            .contains("coverage_semantics: full-future-oracle"));
        assert!(output.stdout().contains("cycle: 1"));
        assert!(output.stdout().contains("remaining_pieces: IOTSZJL"));
    }
}

mod case_run_with_args_routes_rules_scoring_path_and_percent_commands {
    use super::*;

    #[test]
    fn run_with_args_routes_rules_scoring_path_and_percent_commands() {
        let rules = run_with_args(["clearra", "rules", "inspect", "--profile", "srs"]);
        let scoring = run_with_args(["clearra", "scoring", "inspect", "--profile", "jstris-ultra"]);
        let path = run_with_args([
            "clearra",
            "path",
            "--lines",
            "2",
            "--queue",
            "IIOOO",
            "--fixed",
            "--no-hold",
        ]);
        let percent = run_with_args(["clearra", "percent", "--queue", "IOT", "--min-len", "5"]);

        assert_eq!(rules.exit_code(), ExitCode::Success);
        assert!(rules.stdout().contains("effective_kick_model: srs-90"));
        assert_eq!(scoring.exit_code(), ExitCode::Success);
        assert!(scoring.stdout().contains("score_model: jstris-ultra"));
        assert_eq!(path.exit_code(), ExitCode::Success);
        assert!(path.stdout().contains("kind: path"));
        assert_eq!(percent.exit_code(), ExitCode::Success);
        assert!(percent.stdout().contains("kind: percent"));
    }
}

mod case_run_with_args_routes_pc_scenario_inline_input {
    use super::*;

    #[test]
    fn run_with_args_routes_pc_scenario_inline_input() {
        let output = run_with_args([
            "clearra",
            "pc-scenario",
            "--field",
            "0x00000000000003f0",
            "--queue",
            "I",
            "--max-pieces",
            "1",
            "--exact-pieces",
            "1",
            "--retained-trace-limit",
            "1",
            "--format",
            "json",
        ]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("\"input_mode\":\"inline\""));
        assert!(output.stdout().contains("\"solution_found\":true"));
    }
}

mod case_run_with_args_routes_cover_command {
    use super::*;

    #[test]
    fn run_with_args_routes_cover_command() {
        let output = run_with_args(["clearra", "cover", "--template", "basic"]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("basic"));
    }
}

mod case_run_with_args_routes_cover_native_template_json_export {
    use super::*;

    #[test]
    fn run_with_args_routes_cover_native_template_json_export() {
        let output = run_with_args([
            "clearra",
            "cover",
            "--template",
            "basic",
            "--export-template-json",
        ]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("\"schema_version\": 2"));
        assert!(output.stdout().contains("\"id\": \"basic\""));
    }
}

mod case_run_with_args_routes_convert_command {
    use super::*;

    #[test]
    fn run_with_args_routes_convert_command() {
        let input =
            FumenLikeWriter::write(&FumenLikeTrace::new(vec!["kind=pc\nlines=2".to_owned()]))
                .expect("test fumen");
        let output = run_with_args(vec![
            "clearra".to_owned(),
            "convert".to_owned(),
            "--from".to_owned(),
            "fumen-like".to_owned(),
            "--to".to_owned(),
            "json".to_owned(),
            "--input".to_owned(),
            input,
        ]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("\"kind\":\"convert\""));
        assert!(output.stdout().contains("\"page_0\":\"kind=pc\\nlines=2\""));
    }
}

mod case_run_with_args_routes_continue_command_without_prompting {
    use super::*;

    #[test]
    fn run_with_args_routes_continue_command_without_prompting() {
        let token = "pc2:l2:bdstandard-10:psstandard-tetrominoes:bgstandard-7-bag:rsrs-plus:oall:e0:hnone:qIIOOO";
        let PcContinuationToken::Opening(query) =
            PcContinuationTokenCodec::parse(token).expect("opening token")
        else {
            panic!("opening continuation");
        };
        assert!(matches!(query.queue(), PcQueueInput::FixedSequence(q) if q.len() == 5));
        let output = run_with_args(["clearra", "continue", token]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("kind: continue"));
        assert!(output.stdout().contains("status: continued-searched"));
        assert!(output.stdout().contains("interactive_prompt: false"));
        assert!(output.stdout().contains("continuation_kind: opening"));
        assert!(output.stdout().contains("unique_solution_count: 4"));
        assert!(output.stdout().contains("rule_profile: srs-plus"));
        assert!(output.stdout().contains("objective: all"));
    }
}

mod case_run_with_args_routes_scenario_continue_token_without_prompting {
    use super::*;

    #[test]
    fn run_with_args_routes_scenario_continue_token_without_prompting() {
        let token = "sc2:w10:v2:m0x00000000000003f0:psstandard-tetrominoes:bgstandard-7-bag:rsrs-plus:hnone:qI:p1:x1:n0:a1:z0:gclear-to-empty:ccount-all:t1";
        let PcContinuationToken::Scenario(query) =
            PcContinuationTokenCodec::parse(token).expect("scenario token")
        else {
            panic!("scenario continuation");
        };
        assert_eq!(query.exact_pieces(), Some(1));
        assert_eq!(query.retained_trace_limit(), 1);
        let output = run_with_args(["clearra", "--verbose", "continue", token]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output
            .stdout()
            .contains("status: scenario-continued-searched"));
        assert!(output.stdout().contains("interactive_prompt: false"));
        assert!(output.stdout().contains("continuation_kind: scenario"));
        assert!(output.stdout().contains("retained_trace_count: 1"));
    }
}

mod case_run_with_args_rejects_unsupported_convert_direction {
    use super::*;

    #[test]
    fn run_with_args_rejects_unsupported_convert_direction() {
        let output = run_with_args([
            "clearra",
            "convert",
            "--from",
            "json",
            "--to",
            "fumen-like",
            "--input",
            "{}",
        ]);

        assert_eq!(output.exit_code(), ExitCode::Unsupported);
        assert!(output
            .stderr()
            .contains(CliErrorCode::ConvertDirectionUnsupported.as_str()));
    }
}

mod case_run_with_args_routes_verify_command {
    use super::*;

    #[test]
    fn run_with_args_routes_verify_command() {
        let output = run_with_args(["clearra", "verify", "pc"]);

        assert_eq!(output.exit_code(), ExitCode::Success, "{}", output.stderr());
        assert_eq!(
            output.stdout().lines().collect::<Vec<_>>(),
            vec![
                "kind: verify",
                "scope: pc",
                "status: verified",
                "probe_result_kind: pc",
                "probes_attempted: 1",
                "probes_passed: 1",
                "probes_failed: 0",
            ]
        );
        assert!(!output.stdout().contains("queue_len:"));
        assert!(!output.stdout().contains("hold_enabled:"));
    }
}

mod case_run_with_args_routes_verify_kicks_command {
    use super::*;

    #[test]
    fn run_with_args_routes_verify_kicks_command() {
        let output = run_with_args(["clearra", "verify", "kicks"]);

        assert_eq!(output.exit_code(), ExitCode::Success);
        assert!(output.stdout().contains("kind: verify-kicks"));
        assert!(output.stdout().contains("srs_jlstz_transitions: 8"));
        assert!(output
            .stdout()
            .contains("srs_plus_effective_kick_model: srs-plus-180"));
        assert!(output.stdout().contains("srs_plus_180_transitions: 24"));
    }
}

mod case_run_with_args_reports_unknown_command {
    use super::*;

    #[test]
    fn run_with_args_reports_unknown_command() {
        let output = run_with_args(["clearra", "wat"]);

        assert_eq!(output.exit_code(), ExitCode::ValidationFailed);
        assert!(output
            .stderr()
            .contains(CliErrorCode::CliCommandUnknown.as_str()));
    }
}

mod case_run_with_args_reports_unsupported_mvp_command {
    use super::*;

    #[test]
    fn run_with_args_reports_unsupported_mvp_command() {
        let command = "inspect";
        let output = run_with_args(["clearra", "--lang", "en", command]);

        assert_eq!(output.exit_code(), ExitCode::Unsupported);
        assert!(output
            .stderr()
            .contains(CliErrorCode::CliCommandUnsupported.as_str()));
        assert!(output
            .stderr()
            .contains("the requested operation is not supported"));
        assert!(!output.stderr().contains(command));
        let output = run_with_args(["clearra", "--lang", "en", "--verbose", command]);
        assert_eq!(output.exit_code(), ExitCode::Unsupported);
        assert!(output.stderr().contains(command));
        assert!(output
            .stderr()
            .contains("use rules inspect or scoring inspect for profile inspection"));
    }
}

mod case_run_with_args_reports_missing_option_value {
    use super::*;

    #[test]
    fn run_with_args_reports_missing_option_value() {
        let output = run_with_args(["clearra", "pc", "--lines"]);

        assert_eq!(output.exit_code(), ExitCode::ValidationFailed);
        assert!(output
            .stderr()
            .contains(CliErrorCode::CliMissingValue.as_str()));
    }
}

mod case_run_with_args_redacts_file_input_paths_by_default {
    use super::*;

    #[test]
    fn run_with_args_redacts_file_input_paths_by_default() {
        let path =
            std::env::temp_dir().join(format!("clearra-run-redacted-{}.txt", unique_suffix()));
        let output = run_with_args([
            "clearra".to_owned(),
            "cover".to_owned(),
            "--template-file".to_owned(),
            path.display().to_string(),
        ]);

        assert_eq!(output.exit_code(), ExitCode::ValidationFailed);
        assert!(output.stderr().contains(".../clearra-run-redacted-"));
        assert!(!output
            .stderr()
            .contains(&std::env::temp_dir().display().to_string()));
    }
}

mod case_run_with_args_verbose_paths_exposes_file_input_paths_explicitly {
    use super::*;

    #[test]
    fn run_with_args_verbose_paths_exposes_file_input_paths_explicitly() {
        let path =
            std::env::temp_dir().join(format!("clearra-run-verbose-{}.txt", unique_suffix()));
        let output = run_with_args([
            "clearra".to_owned(),
            "--verbose-paths".to_owned(),
            "cover".to_owned(),
            "--template-file".to_owned(),
            path.display().to_string(),
        ]);

        assert_eq!(output.exit_code(), ExitCode::ValidationFailed);
        assert!(output.stderr().contains(&path.display().to_string()));
    }
}
