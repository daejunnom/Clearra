//! Exact candidate-local placement proof composed with the existing supply
//! owner. This Boolean producer never enumerates the geometric family.

use clearra_core_domain::execution_cancellation::ExecutionControl;
use clearra_problem::SearchProblem;

use super::super::{
    catalog::GeometryCatalog,
    coverage_product::CoverageProductEvaluator,
    geometry::{GeometryCandidate, TargetGroup},
    realization_feasibility::RealizationFeasibilityWorkspace,
    symbolic_prefix_orders::{
        with_product_prefix_order, SymbolicPrefixOrders, SymbolicPrefixRefusal,
    },
    WasmExactSearchError,
};
use super::{
    certified_language_result, infeasible_candidate_result, BuildUpWorkspace, CandidateBuildResult,
    CandidateWitnessMode,
};
use crate::performance::{ExecutorSearchStage, SearchStageSpan};

mod witness;

#[cfg(test)]
#[path = "candidate_ilc_pruning_tests.rs"]
mod candidate_ilc_pruning_tests;

#[cfg(test)]
thread_local! {
    static CANDIDATE_ILC_OVERRIDE: core::cell::Cell<Option<bool>> = const { core::cell::Cell::new(None) };
}

fn candidate_ilc_pruning_enabled() -> bool {
    #[cfg(test)]
    if let Some(enabled) = CANDIDATE_ILC_OVERRIDE.get() {
        return enabled;
    }
    #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
    {
        // The local benchmark validates 0/1 before starting the request. Read
        // once per process, never query the environment on each candidate.
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ENABLED
            .get_or_init(|| std::env::var("CLEARRA_CANDIDATE_ILC_PRUNING").as_deref() != Ok("0"))
    }
    #[cfg(not(all(feature = "local-search-ab", not(target_family = "wasm"))))]
    true
}

fn candidate_ilc_rejects(
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
    workspace: &mut BuildUpWorkspace,
) -> bool {
    if !candidate_ilc_pruning_enabled() {
        return false;
    }
    if candidate.ilc_dependency_checked() {
        workspace.candidate_ilc_work.reused_prefix_certificates = workspace
            .candidate_ilc_work
            .reused_prefix_certificates
            .saturating_add(1);
        return false;
    }
    workspace.candidate_ilc_work.checks = workspace.candidate_ilc_work.checks.saturating_add(1);
    let rejected =
        RealizationFeasibilityWorkspace::relaxed_ilc_order_is_impossible(catalog, candidate);
    workspace.candidate_ilc_work.rejected_candidates = workspace
        .candidate_ilc_work
        .rejected_candidates
        .saturating_add(usize::from(rejected));
    rejected
}

/// Full languages can be shared by consumers which subsequently attach
/// their own execution evidence. Only the original qualified PC scope may
/// intersect supply early or stop at a certified membership answer.
pub(super) enum ProductScope {
    QualifiedPc(Option<super::super::grounded_cut::Inventory>),
    Complete { final_board: u64 },
}

pub(super) fn supports_candidate(catalog: &GeometryCatalog, candidate: &GeometryCandidate) -> bool {
    catalog.width() == 10
        && (1..=6).contains(&catalog.height())
        && (1..=15).contains(&candidate.row_ids().len())
}

#[cfg(feature = "parallel")]
fn covered_draw_result() -> CandidateBuildResult {
    let span = SearchStageSpan::begin(ExecutorSearchStage::WasmCoveredDraw);
    let mut result = certified_language_result(None);
    result.buildable = true;
    span.finish(1);
    result
}

#[allow(clippy::too_many_arguments)]
pub(super) fn verify_product(
    problem: &SearchProblem,
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
    target: &TargetGroup,
    workspace: &mut BuildUpWorkspace,
    evaluator: &mut CoverageProductEvaluator,
    witness_mode: CandidateWitnessMode,
    retain_trace: bool,
    supply_first: bool,
    scope: ProductScope,
    control: &ExecutionControl,
    profile_scale: u64,
) -> Result<CandidateBuildResult, WasmExactSearchError> {
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    #[cfg(test)]
    super::record_product_verifier(true);
    let span =
        SearchStageSpan::begin_scaled(ExecutorSearchStage::PlacementDependencyPc, profile_scale);
    let result = with_product_prefix_order(|work| {
        work.candidates_attempted += 1;
        // The automatic dependency route returns before the old concrete
        // verifier's optional prepass. Check completed candidates here, before
        // physical relation and full source coverage construction.
        if candidate_ilc_rejects(catalog, candidate, workspace) {
            work.candidates_certified += 1;
            return Ok(infeasible_candidate_result(0));
        }
        let covered = workspace
            .terminal_inventory
            .as_ref()
            .filter(|run| {
                run.full
                    && !retain_trace
                    && run.counts == target.key.counts()
                    && matches!(&scope, ProductScope::QualifiedPc(_))
                    && problem.exact_pieces() == Some(candidate.row_ids().len())
            })
            .map(|run| run.counts);
        let (final_board, source_constraint) = match scope {
            ProductScope::QualifiedPc(inventory) => (
                0,
                super::super::symbolic_prefix_orders::SourcePrefixConstraint::for_candidate(
                    problem, inventory,
                ),
            ),
            ProductScope::Complete { final_board } => (final_board, None),
        };
        // A complete shared block suffices only when every possible queue
        // for this candidate starts with its covered draw. The restricted
        // certificate checks the operation masks again inside the visitor.
        let lazy = source_constraint.and_then(|c| {
            if let Some(counts) = covered {
                return Some(
                    super::super::symbolic_prefix_orders::SourcePrefixConstraint::covered_inventory(
                        problem.supply().hold_enabled(),
                        counts,
                    ),
                );
            }
            if !c.may_certify_sparse_membership() || retain_trace {
                return None;
            }
            #[cfg(feature = "parallel")]
            if let CandidateWitnessMode::CoveredDraw(draw) = witness_mode {
                return if BuildUpWorkspace::shared_saturation_request_eligible(problem, false) {
                    c.for_covered_draw(draw)
                } else {
                    None
                };
            }
            if workspace.pc_union_hint {
                return Some(c);
            }
            (BuildUpWorkspace::bulk_membership_output(problem)
                && BuildUpWorkspace::membership_consumer(problem, witness_mode)
                && workspace
                    .standard_bag_coverage
                    .as_ref()
                    .is_some_and(|owner| {
                        owner.boolean_membership_enabled()
                            && owner.can_use_boolean_pattern_membership()
                    }))
            .then_some(c)
        });
        if let Some(constraint) = lazy {
            if let Some(exists) = SymbolicPrefixOrders::certified_sparse_membership(
                catalog,
                candidate,
                problem.kick_profile().profile_id(),
                control,
                &mut workspace.reachability,
                work,
                constraint,
            )
            .map_err(map_prefix_refusal)?
            {
                if !exists {
                    work.candidates_certified += 1;
                    return Ok(certified_language_result(None));
                }
                if covered.is_some() {
                    work.candidates_certified += 1;
                    let mut result = certified_language_result(None);
                    result.buildable = true;
                    return Ok(result);
                }
                #[cfg(feature = "parallel")]
                if matches!(witness_mode, CandidateWitnessMode::CoveredDraw(_)) {
                    work.candidates_certified += 1;
                    return Ok(covered_draw_result());
                }
                if let Some(result) = workspace.accept_certified_membership(
                    problem,
                    witness_mode,
                    retain_trace,
                    control,
                    || true,
                )? {
                    work.candidates_certified += 1;
                    return Ok(result);
                }
            }
        }
        let orders = SymbolicPrefixOrders::compile_product_completion_with_source(
            catalog,
            candidate,
            problem.kick_profile().profile_id(),
            control,
            &mut workspace.reachability,
            work,
            profile_scale,
            final_board,
            source_constraint,
        )
        .map_err(map_prefix_refusal)?;
        // Both endpoints are live only after the exact kick closure.
        // The source certificate covers every complete word, so existence
        // can be consumed before interning the language of those words.
        if orders.live_operations_after(0).next().is_none() {
            if control.is_cancelled() {
                return Err(WasmExactSearchError::Cancelled);
            }
            work.candidates_certified += 1;
            return Ok(certified_language_result(None));
        }
        // The candidate's only possible first draw is already fully covered.
        // A surviving exact path plus its supply proof suffices for this one
        // result. Other draw groups and replay still need their own evidence.
        #[cfg(feature = "parallel")]
        if let CandidateWitnessMode::CoveredDraw(draw) = witness_mode {
            if !retain_trace
                && source_constraint
                    .is_some_and(|c| c.certifies_covered_draw(draw, orders.geometry().pieces()))
            {
                if control.is_cancelled() {
                    return Err(WasmExactSearchError::Cancelled);
                }
                work.candidates_certified += 1;
                return Ok(covered_draw_result());
            }
        }
        if let Some(result) = workspace.accept_certified_membership(
            problem,
            witness_mode,
            retain_trace,
            control,
            || {
                source_constraint.is_some_and(|constraint| {
                    constraint.certifies_every_word(
                        candidate.row_ids().len(),
                        orders.geometry().pieces().iter().copied(),
                    )
                })
            },
        )? {
            work.candidates_certified += 1;
            return Ok(result);
        }
        // One fixed draw has no other word to cover. Test the live
        // relation against that draw and retain its canonical Hold choices
        // for replay, avoiding the complete suffix-language interner.
        if supply_first && witness_mode.enabled() {
            if let Some(index) = target
                .pattern_index
                .as_deref()
                .filter(|i| i.local_pattern_count() == 1)
            {
                let pattern =
                    index
                        .global_pattern_index(0)
                        .ok_or(WasmExactSearchError::InvalidProblem(
                            "wasm_witness_pattern_index_missing",
                        ))? as u32;
                let product_span = SearchStageSpan::begin_scaled(
                    ExecutorSearchStage::WasmCoverageLanguageProduct,
                    profile_scale,
                );
                let selected = witness::select(problem, &orders, pattern, retain_trace, control)?;
                product_span.finish(selected.as_ref().map_or(0, |p| p.visited as u64));
                let mut result = certified_language_result(None);
                if let Some(selected) = selected {
                    result.buildable = true;
                    result.witness_pattern_id = Some(pattern);
                    // One fixed index is both a witness and the complete
                    // row. Count each verified solution even after another
                    // candidate has already covered this queue globally.
                    result.covered_patterns = Some(target.possible_patterns.as_ref().clone());
                    result.coverage_product_states = selected.visited;
                    if retain_trace {
                        result.representative_path = witness::materialize(
                            catalog,
                            candidate,
                            &orders,
                            selected,
                            &mut workspace.reachability,
                            control,
                            &mut work.pose,
                        )?;
                    }
                }
                work.candidates_certified += 1;
                return Ok(result);
            }
        }
        let language_span = SearchStageSpan::begin_scaled(
            ExecutorSearchStage::PlacementDependencyPcLanguage,
            profile_scale,
        );
        let language =
            orders.compile_product_language(&mut workspace.piece_order_languages, work)?;
        language_span.finish(1);
        let mut result = if let Some(root) = language {
            let product_span = SearchStageSpan::begin_scaled(
                ExecutorSearchStage::WasmCoverageLanguageProduct,
                profile_scale,
            );
            let result = workspace.cover_piece_language(
                problem,
                target,
                root,
                witness_mode,
                retain_trace,
                evaluator,
                control,
            )?;
            product_span.finish(result.coverage_product_edge_checks as u64);
            result
        } else {
            certified_language_result(None)
        };
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        work.candidates_certified += 1;
        if retain_trace && result.buildable {
            let pattern = result
                .witness_pattern_id
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_placement_dependency_witness_pattern_missing",
                ))?;
            let selected = witness::select(problem, &orders, pattern, supply_first, control)?
                .ok_or(WasmExactSearchError::InvalidProblem(
                    "wasm_placement_dependency_witness_order_missing",
                ))?;
            result.representative_path = witness::materialize(
                catalog,
                candidate,
                &orders,
                selected,
                &mut workspace.reachability,
                control,
                &mut work.pose,
            )?;
        }
        Ok(result)
    });
    span.finish(u64::from(result.is_ok()));
    result
}

fn map_prefix_refusal(reason: SymbolicPrefixRefusal) -> WasmExactSearchError {
    // Refusal is neither a physical negative nor permission to silently
    // replace a bounded request with an unrequested expensive traversal.
    match reason {
        SymbolicPrefixRefusal::Cancelled => WasmExactSearchError::Cancelled,
        SymbolicPrefixRefusal::Unsupported => {
            WasmExactSearchError::InvalidProblem("wasm_symbolic_prefix_unsupported_candidate")
        }
        SymbolicPrefixRefusal::RelationLimit => {
            WasmExactSearchError::InvalidProblem("wasm_symbolic_prefix_relation_limit")
        }
        SymbolicPrefixRefusal::InconsistentProjection => {
            WasmExactSearchError::InvalidProblem("wasm_symbolic_prefix_inconsistent_projection")
        }
    }
}
