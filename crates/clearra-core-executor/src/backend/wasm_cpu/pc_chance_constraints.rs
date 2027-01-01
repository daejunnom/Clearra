//! Request-bound early B2B authority for the typed PC probability product.
//! Ordinary solution producers retain the raw-family checkpoints separately.

use clearra_core_domain::objective::objective_kind::ObjectiveKind;
use clearra_pc_graph::request::PcCountPolicy;
use clearra_problem::{PcChanceEvidencePolicy, SearchOutputPolicy, SearchProblem};
use clearra_supply::QueueObservationPolicy;

use crate::{CoreExecutionResult, SolutionAuditCheckpoint};

use super::WasmExactSearchError;

pub(super) const FILTERED_PC_CHANCE_BASIS: &str = "filtered-pc-chance-order-language";

pub(super) fn filters_pc_chance_constraints(problem: &SearchProblem) -> bool {
    problem.pc_chance_evidence_policy() == PcChanceEvidencePolicy::PcProbabilityV2
        && problem.output_policy() == SearchOutputPolicy::CoverageSummary
        && problem.objective().kind() == ObjectiveKind::Unique
        && problem.count_policy() == PcCountPolicy::CountUnique
        && !problem.objective().score().requested()
        && !problem.solution_probability_policy().requested()
        && problem.queue_observation_policy() == QueueObservationPolicy::FullQueueOracle
        && problem
            .objective()
            .execution_constraints()
            .preserves_back_to_back()
}

pub(super) fn mark_filtered_pc_chance_constraints(
    result: CoreExecutionResult,
    problem: &SearchProblem,
) -> Result<CoreExecutionResult, WasmExactSearchError> {
    let invalid =
        || WasmExactSearchError::InvalidProblem("wasm_pc_chance_filtered_authority_invalid");
    if !filters_pc_chance_constraints(problem) {
        return Err(invalid());
    }
    let evidence = result.pc_chance_coverage_evidence().ok_or_else(invalid)?;
    if !evidence.problem().matches_search_problem(problem) {
        return Err(invalid());
    }
    let witnessed = evidence
        .rows()
        .iter()
        .try_fold(0_u128, |count, row| {
            count.checked_add(u128::from(row.coverage_bits().count_ones()))
        })
        .ok_or_else(invalid)?;
    let text = |name| result.unique_field(name).ok_or_else(invalid);
    let count_complete = text("count_complete")?;
    let probability_complete = text("probability_complete")?;
    if !matches!(count_complete, "true" | "false")
        || !matches!(probability_complete, "true" | "false")
    {
        return Err(invalid());
    }
    let complete = count_complete == "true" && probability_complete == "true";
    let fields = vec![
        field("execution_constraint_materialized", true),
        field(
            "b2b_preservation_evaluation_basis",
            FILTERED_PC_CHANCE_BASIS,
        ),
        field("b2b_preservation_selection", "existential"),
        field(
            "b2b_preservation_denominator_semantics",
            "original-materialized-queue",
        ),
        field(
            "b2b_preserving_pattern_count",
            text("covered_pattern_count")?,
        ),
        field(
            "b2b_preservation_pattern_universe_count",
            text("coverage_pattern_count")?,
        ),
        field(
            "b2b_preservation_probability",
            text("coverage_probability")?,
        ),
        field("b2b_preservation_count_complete", count_complete),
        field(
            "b2b_preservation_probability_complete",
            probability_complete,
        ),
        field("b2b_preserving_candidate_pattern_count", witnessed),
        field("b2b_preservation_path_multiplicity_counted", false),
        field("objective_complete", complete),
        field(
            "objective_incomplete_reason",
            if complete {
                "none"
            } else {
                "search-incomplete"
            },
        ),
    ];
    // Probability output does not count or retain a public solution family.
    // The only pre-filter family known here is unknown, never the filtered row count.
    let result = result
        .with_replaced_fields(fields)
        .with_pre_b2b_produced_solution_audit_checkpoint(SolutionAuditCheckpoint::unknown(
            "b2b-filtered-during-pc-chance-order-construction",
        ))
        .with_pre_b2b_solution_audit_checkpoint(SolutionAuditCheckpoint::unknown(
            "b2b-filtered-during-pc-chance-order-construction",
        ));
    validate_filtered_pc_chance_metadata(&result, problem)?;
    Ok(result)
}

/// A distributed worker cannot turn raw or differently filtered rows into the
/// coordinator's typed filtered proof by supplying only the same source IDs.
pub(super) fn validate_filtered_pc_chance_metadata(
    result: &CoreExecutionResult,
    problem: &SearchProblem,
) -> Result<(), WasmExactSearchError> {
    let invalid =
        || WasmExactSearchError::InvalidProblem("wasm_pc_chance_filtered_authority_invalid");
    if !filters_pc_chance_constraints(problem) {
        return Err(invalid());
    }
    for (name, expected) in [
        ("execution_constraint_preserve_b2b", "true"),
        ("execution_constraint_materialized", "true"),
        (
            "execution_constraint_spin_profile",
            problem
                .objective()
                .execution_constraints()
                .spin_profile()
                .as_str(),
        ),
        (
            "b2b_preservation_evaluation_basis",
            FILTERED_PC_CHANCE_BASIS,
        ),
        ("b2b_preservation_selection", "existential"),
        (
            "b2b_preservation_denominator_semantics",
            "original-materialized-queue",
        ),
        ("b2b_preservation_path_multiplicity_counted", "false"),
    ] {
        if result.unique_field(name) != Some(expected) {
            return Err(invalid());
        }
    }
    for (filtered, ordinary) in [
        ("b2b_preserving_pattern_count", "covered_pattern_count"),
        (
            "b2b_preservation_pattern_universe_count",
            "coverage_pattern_count",
        ),
        ("b2b_preservation_probability", "coverage_probability"),
        ("b2b_preservation_count_complete", "count_complete"),
        (
            "b2b_preservation_probability_complete",
            "probability_complete",
        ),
    ] {
        let expected = result.unique_field(ordinary).ok_or_else(invalid)?;
        if result.unique_field(filtered) != Some(expected) {
            return Err(invalid());
        }
    }
    Ok(())
}

fn field(name: &str, value: impl ToString) -> (String, String) {
    (name.to_owned(), value.to_string())
}

use clearra_core_domain::solution::normalized_tiling_solution::{
    normalized_tiling_solution_key_set_hash_from_sorted_standard_board64_identities,
    StandardBoard64TilingIdentity,
};

/// A local full-family owner can audit both sides of the B2B restriction.
/// Remote partitions, score/replay, constrained budgets, all-order counts,
/// minimum covers and preview languages keep their own evidence protocols.
#[cfg(feature = "parallel")]
pub(super) fn dual_pc_b2b(problem: &SearchProblem) -> bool {
    problem
        .objective()
        .execution_constraints()
        .preserves_back_to_back()
        && problem.pc_chance_evidence_policy() == PcChanceEvidencePolicy::Disabled
        && matches!(
            problem.output_policy(),
            SearchOutputPolicy::Summary | SearchOutputPolicy::Trace
        )
        && problem.objective().kind() == ObjectiveKind::Unique
        && problem.count_policy() == PcCountPolicy::CountUnique
        && !problem.objective().score().requested()
        && !problem.build_replay_evidence_requested()
        && problem.queue_observation_policy() == QueueObservationPolicy::FullQueueOracle
        && problem.backend_policy().max_memory_mib().is_none()
        && problem.backend_request().max_memory_mib().is_none()
        && problem.budget().max_nodes() == 0
        && problem.backend_request().max_candidates() == 0
        && problem.backend_request().max_frontier_states() == 0
        && problem.rule_profile().verified_kick_profile().is_none()
        && !super::pc_placement_dependency_reference_requested()
}

pub(super) fn finish_dual_pc_b2b(
    result: CoreExecutionResult,
    mut inventory: Vec<StandardBoard64TilingIdentity>,
) -> Result<CoreExecutionResult, WasmExactSearchError> {
    let invalid = || WasmExactSearchError::InvalidProblem("wasm_pc_b2b_audit_mismatch");
    inventory.sort_unstable();
    inventory.dedup();
    let count = result
        .usize_field("unique_solution_count")
        .ok_or_else(invalid)?;
    let rows = result.normalized_solution_coverages();
    if rows.len() != count
        || result.solution_coverages().len() != count
        || result.normalized_solution_keys().len() != count
    {
        return Err(invalid());
    }
    let mut raw = inventory.iter().peekable();
    let mut pairs = 0u128;
    for ((row, named), key) in result
        .solution_coverages()
        .iter()
        .zip(rows)
        .zip(result.normalized_solution_keys())
    {
        let id = row.identity();
        while raw.next_if(|x| **x < id).is_some() {}
        if raw.next() != Some(&id)
            || named.solution_key() != key
            || row.covered_patterns().count_ones() == 0
        {
            return Err(invalid());
        }
        pairs += u128::from(row.covered_patterns().count_ones());
    }
    let witness = rows
        .first()
        .map(|row| {
            row.covered_patterns()
                .first_pattern()
                .map(|p| (row.solution_key(), p.index()))
                .ok_or_else(invalid)
        })
        .transpose()?;
    let text = |k| result.unique_field(k).ok_or_else(invalid);
    let count_complete = text("count_complete")? == "true";
    let probability_complete = text("probability_complete")? == "true";
    let complete =
        count_complete && probability_complete && text("objective_search_complete")? == "true";
    let fields = vec![
        field("execution_constraint_materialized", true),
        field("original_unique_solution_count", count),
        field(
            "original_covered_pattern_count",
            text("covered_pattern_count")?,
        ),
        field(
            "original_coverage_probability",
            text("coverage_probability")?,
        ),
        field("b2b_preserving_solution_count", count),
        field("b2b_preservation_selection", "existential"),
        field(
            "b2b_preservation_denominator_semantics",
            "original-materialized-queue",
        ),
        field(
            "b2b_preservation_pattern_universe_count",
            text("coverage_pattern_count")?,
        ),
        field(
            "b2b_preserving_pattern_count",
            text("covered_pattern_count")?,
        ),
        field(
            "b2b_preservation_probability",
            text("coverage_probability")?,
        ),
        field("b2b_preservation_count_complete", count_complete),
        field(
            "b2b_preservation_probability_complete",
            probability_complete,
        ),
        field("b2b_preservation_witness_available", witness.is_some()),
        field(
            "b2b_preservation_witness_kind",
            if witness.is_some() {
                "candidate-pattern"
            } else {
                "none"
            },
        ),
        field(
            "b2b_preservation_witness_pattern_semantics",
            "original-queue-index",
        ),
        field(
            "b2b_preservation_witness_candidate_key",
            witness.map_or("", |w| w.0),
        ),
        field(
            "b2b_preservation_witness_pattern_index",
            witness.map_or_else(String::new, |w| w.1.to_string()),
        ),
        field("pattern_verified_execution_count", pairs),
        field("coverage_row_count", count),
        field("b2b_preserving_candidate_pattern_count", pairs),
        field(
            "b2b_preservation_evaluation_basis",
            "candidate-pattern-existence",
        ),
        field("b2b_preservation_path_multiplicity_counted", false),
        field("objective_complete", complete),
        field(
            "objective_incomplete_reason",
            if complete {
                "none"
            } else if count_complete && !probability_complete {
                "pattern_universe_incomplete"
            } else {
                "search_incomplete"
            },
        ),
        field("sample_trace_available", false),
        field("retained_trace_count", 0),
        field("trace_steps", 0),
        field("representative_candidate_id", ""),
        field("representative_candidate_ordinal", ""),
        field("representative_pattern_id", ""),
    ];
    let hash =
        normalized_tiling_solution_key_set_hash_from_sorted_standard_board64_identities(&inventory);
    let checkpoint = |reason| {
        SolutionAuditCheckpoint::new(
            Some(inventory.len()),
            count_complete,
            Some(hash.clone()),
            if count_complete {
                Vec::new()
            } else {
                vec![reason]
            },
        )
    };
    Ok(result
        .with_replaced_fields(fields)
        .with_pre_b2b_produced_solution_audit_checkpoint(checkpoint(
            "pre-b2b-produced-solution-count-incomplete",
        ))
        .with_pre_b2b_solution_audit_checkpoint(checkpoint("pre-b2b-solution-count-incomplete")))
}
