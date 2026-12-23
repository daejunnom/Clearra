use crate::support::{read_workspace_contract_surface, read_workspace_file, workspace_root};
use std::{fs, path::Path};

#[test]
fn score_event_spin_detector_are_postprocess_only() {
    let score_event =
        read_workspace_contract_surface("crates/clearra-scoring/src/event/score_event.rs");
    assert_contains_all(
        &score_event,
        &[
            "score_event_from_step_postprocess_only",
            "score_must_not_prune_packing_candidate",
            "SpinDetector::detect",
        ],
    );

    let spin_detector =
        read_workspace_contract_surface("crates/clearra-scoring/src/event/spin_detector.rs");
    assert_contains_all(
        &spin_detector,
        &[
            "spin_detector_postprocess_only",
            "accepted replay evidence",
            "unknown_spin_not_false_for_pc_pruning",
        ],
    );
}

#[test]
fn scoring_source_does_not_own_search_pruning_surface() {
    let scoring_source = read_dir_text("crates/clearra-scoring/src");

    assert_not_contains_any(
        &scoring_source,
        &[
            "CPackingCandidate",
            "PruneReason",
            "DropCandidate",
            "prune_candidate",
            "can_drop_candidate",
            "clearra_core_ffi",
            "clearra_core_executor",
        ],
    );
}

#[test]
fn spin_unknown_and_postprocess_probability_boundaries_are_pinned() {
    let spin =
        read_workspace_contract_surface("crates/clearra-spin/src/target/predicate_result.rs");
    assert_contains_all(&spin, &["Unknown", "is_false_for_pc_pruning"]);

    let boundary = read_workspace_file("docs/search-postprocess-boundary.md");
    assert_contains_all(
        &boundary,
        &[
            "Unknown or incomplete spin classification is not `false` for PC pruning",
            "postprocess_does_not_change_pc_probability",
        ],
    );
}

#[test]
fn fin_iso_neo_are_not_rule_kick_tables() {
    let rules_source = read_dir_text("crates/clearra-rules/src");

    assert_not_contains_any(
        &rules_source,
        &[
            "KickTableProfileId::FinSpecial",
            "KickTableProfileId::IsoSpecial",
            "KickTableProfileId::NeoSpecial",
            "FinSpecial",
            "IsoSpecial",
            "NeoSpecial",
        ],
    );

    let spin_special_cases =
        read_workspace_contract_surface("crates/clearra-spin/src/special/special_spin_case_id.rs");
    assert_contains_all(
        &spin_special_cases,
        &["SpecialSpinCaseId", "Fin", "Iso", "Neo"],
    );
}

#[test]
fn pco_external_pc_solution_set_is_colored_tiling_oracle_not_replay_oracle() {
    let pco_source =
        read_workspace_file("tests/fixtures/external-pc/pco_opener_full_63.source_solutions.json");
    assert_contains_all(
        &pco_source,
        &[
            "\"solution_set_contract\": \"fumen-colored-tiling-set\"",
            "\"operation_replay_available\": false",
            "\"worker_correctness_basis\": \"source-fumen-colored-tiling-set\"",
            "Color groups provide exact piece placement masks",
        ],
    );

    let pco_fixture =
        read_workspace_file("tests/fixtures/external-pc/pco_i_hold_6p_second_bag_pc.json");
    assert_contains_all(
        &pco_fixture,
        &[
            "\"oracle_kind\": \"source-fumen-colored-tiling-set\"",
            "\"documented_source_page_count\": 63",
            "\"expected_normalized_unique_solution_count\": 63",
            "\"worker_correctness_basis\": \"source-fumen-colored-tiling-set\"",
        ],
    );
}

fn read_dir_text(relative_dir: &str) -> String {
    let mut output = String::new();
    read_dir_text_inner(&workspace_root().join(relative_dir), &mut output);
    output
}

fn read_dir_text_inner(dir: &Path, output: &mut String) {
    let mut entries = fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("failed to read directory {}: {error}", dir.display()))
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|error| {
            panic!(
                "failed to read directory entry in {}: {error}",
                dir.display()
            )
        });
    entries.sort_by_key(|entry| entry.path());

    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            read_dir_text_inner(&path, output);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            output.push_str(
                &fs::read_to_string(&path)
                    .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display())),
            );
            output.push('\n');
        }
    }
}

fn assert_contains_all(text: &str, needles: &[&str]) {
    for needle in needles {
        assert!(text.contains(needle), "expected text to contain {needle:?}");
    }
}

fn assert_not_contains_any(text: &str, needles: &[&str]) {
    for needle in needles {
        assert!(
            !text.contains(needle),
            "expected text not to contain forbidden marker {needle:?}"
        );
    }
}
