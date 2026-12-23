use crate::support::read_workspace_responsibility;

#[test]
fn product_cpu_pruning_context_comes_from_the_problem_descriptor() {
    let catalog = read_workspace_responsibility("core-c/src/packing/geometry_catalog.c");
    let context = read_workspace_responsibility("core-c/src/packing/packing_prune_context.c");

    assert_contains(&catalog, "clearra_packing_prune_context_from_problem");
    assert_contains(
        &catalog,
        "clearra_placement_candidates_visit_with_pruning_ledger",
    );
    assert!(!catalog.contains("prune_context.batch_id = UINT64_C(1)"));
    assert!(!catalog.contains("prune_context.rule_profile_id = CLR_RULE_SRS"));
    assert_contains(&context, "clearra_cache_identity_from_packing_problem");
    assert_contains(&context, "problem->rule.piece_set_profile_id");
    assert_contains(&context, "problem->rule.rule_profile_id");
    assert_contains(&context, "problem->rule.kick_profile_id");
}

#[test]
fn ledger_aware_drop_api_rejects_missing_context_or_ledger() {
    let pruner = read_workspace_responsibility("core-c/src/packing/packing_pruner.c");

    assert_contains(
        &pruner,
        "!clearra_packing_prune_context_is_valid(context) || ledger == 0",
    );
    assert!(!pruner.contains("if (ledger == 0) {\n        return CLEARRA_PACKING_OK;"));
}

fn assert_contains(text: &str, marker: &str) {
    assert!(
        text.contains(marker),
        "expected pruning hot-path contract to contain {marker:?}"
    );
}
