//! Native worker bridge for an exact, request-bound shared completion proof.
//! The immutable consumer scope is checked once per branch. Owner switches
//! occur only at candidate boundaries after the previous result was accepted.

use super::super::parallel_coverage::SharedCoverage;
use super::*;

impl BuildUpWorkspace {
    /// The sole consumer here is the final union. In particular, the typed
    /// chance and failed-queue products also use CoverageSummary but require
    /// every candidate row, including those adding no bits to the union.
    pub fn coverage_only_request_eligible(
        &self,
        problem: &SearchProblem,
        exact_candidate_coverage: bool,
        control: &ExecutionControl,
    ) -> bool {
        use clearra_core_domain::objective::objective_kind::ObjectiveKind;
        use clearra_problem::{PcChanceEvidencePolicy, SearchOutputPolicy};

        if problem.output_policy() != SearchOutputPolicy::CoverageSummary
            || exact_candidate_coverage
            || problem.retains_candidate_digest()
            || problem.pc_chance_evidence_policy() != PcChanceEvidencePolicy::Disabled
            || problem.solution_probability_policy().requested()
            || problem.objective().kind() != ObjectiveKind::Unique
            || problem.backend_request().precompute_build_dependencies()
            || control.partition().count() != 1
            // This also requires CountUnique, full oracle visibility, no
            // constraints, replay, filters or resource caps.
            || !super::super::uses_pc_placement_dependency(problem)
        {
            return false;
        }
        #[cfg(any(test, feature = "local-search-ab"))]
        if self.operation_mask_experiment_active() {
            return false;
        }
        #[cfg(any(test, all(feature = "local-search-ab", not(target_family = "wasm"))))]
        if super::super::symbolic_prefix_orders::in_strict_prefix_order() {
            return false;
        }
        problem
            .piece_source()
            .materialized_universe()
            .is_some_and(|universe| universe.complete() && universe.pattern_count() != 0)
    }

    #[inline]
    pub fn coverage_only_complete(&self, source: &SharedCoverage) -> bool {
        source.standard_bag_complete_proof().is_some_and(|proof| {
            self.shared_standard_bag_request
                .as_ref()
                .is_some_and(|request| Arc::ptr_eq(request, proof.request()))
        })
    }

    pub fn shared_saturation_request_eligible(
        problem: &SearchProblem,
        exact_candidate_coverage: bool,
    ) -> bool {
        !exact_candidate_coverage
            && Self::bulk_membership_output(problem)
            && problem.count_policy() == PcCountPolicy::CountUnique
            && !problem.solution_probability_policy().requested()
            && !problem
                .pc_chance_evidence_policy()
                .retains_pc_coverage_evidence()
            && !problem.objective().execution_constraints().requested()
            && !problem
                .queue_observation_policy()
                .requires_observation_policy()
            && super::super::uses_pc_placement_dependency(problem)
    }

    /// Ordinary bulk consumers can write exact canonical blocks straight to
    /// this request's result instead of maintaining one bitmap per worker.
    pub fn merge_worker_coverage(
        &mut self,
        destination: &SharedCoverage,
        root: u32,
        bulk: bool,
    ) -> Result<(), WasmExactSearchError> {
        if bulk && self.shared_saturation_owner_enabled() {
            if let (Some(owner), Some(request)) = (
                self.standard_bag_coverage.as_mut(),
                self.shared_standard_bag_request.as_ref(),
            ) {
                if owner.publish_tail(root, request, destination)? {
                    return self.recycle_symbolic_caches_if_needed();
                }
            }
        }
        self.merge_standard_bag_coverage(root)
    }

    pub fn covered_draw(&self, destination: &SharedCoverage, target: &TargetGroup) -> Option<u8> {
        let request = self.shared_standard_bag_request.as_ref()?;
        // Only the complete, canonical single-then-two-bags source can
        // authorize this. The exact sparse verifier rechecks that binding.
        if !self.shared_saturation_owner_enabled() {
            return None;
        }
        let counts = target.key.counts();
        let first = counts.iter().position(|&n| n == 3)?;
        destination
            .covered_first_draw(request, first)
            .then_some(first as u8)
    }

    fn shared_saturation_owner_enabled(&self) -> bool {
        #[cfg(any(test, feature = "local-search-ab"))]
        if self.operation_mask_experiment_active() {
            return false;
        }
        self.standard_bag_coverage.as_ref().is_some_and(|owner| {
            owner.boolean_membership_enabled() && owner.shared_saturation_enabled()
        })
    }

    /// Boolean-only authority; it never changes the local coverage query or
    /// the minimum-original-ordinal capability used by Trace consumers.
    pub fn shared_boolean_saturation_available(&self) -> bool {
        self.shared_saturation_owner_enabled()
            && self.standard_bag_coverage.as_ref().is_some_and(|owner| {
                owner.has_shared_boolean_saturation() && owner.can_use_boolean_pattern_membership()
            })
    }

    /// The caller has checked the bulk consumer scope and has no pending
    /// candidate roots. Disabled owners do not even inspect the shared latch.
    pub fn adopt_shared_standard_bag_saturation(
        &mut self,
        source: &SharedCoverage,
        control: &ExecutionControl,
    ) -> Result<bool, WasmExactSearchError> {
        if !self.shared_saturation_owner_enabled() {
            return Ok(false);
        }
        let owner = self.standard_bag_coverage.as_mut().expect("enabled owner");
        if owner.has_shared_boolean_saturation() || owner.global_is_complete() {
            return Ok(false);
        }
        let Some(proof) = source.standard_bag_complete_proof() else {
            return Ok(false);
        };
        if !self
            .shared_standard_bag_request
            .as_ref()
            .is_some_and(|request| Arc::ptr_eq(request, proof.request()))
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_standard_bag_shared_saturation_request_mismatch",
            ));
        }
        owner.adopt_shared_boolean_saturation(&proof, control)
    }

    /// Invoked only after capture/materialization, local union, and aggregate
    /// acceptance. Partial unions become Boolean authority only through the
    /// same request-bound full-bitmap proof used at worker retirement.
    pub fn publish_early_standard_bag_saturation(
        &mut self,
        allow_partial: bool,
        destination: &SharedCoverage,
        control: &ExecutionControl,
    ) -> Result<bool, WasmExactSearchError> {
        if !self.shared_saturation_owner_enabled() || self.shared_standard_bag_request.is_none() {
            return Ok(false);
        }
        let owner = self.standard_bag_coverage.as_ref().expect("enabled owner");
        if !owner.needs_early_shared_publication()
            && (!allow_partial
                || !owner.partial_publication_due()
                || destination.standard_bag_complete_proof().is_some())
        {
            return Ok(false);
        }
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let span = SearchStageSpan::begin(ExecutorSearchStage::WasmSharedCoveragePublish);
        // Flush only the pending union. Keep the decision and product caches
        // live and lend the existing ordinal words to the shared accumulator.
        self.publish_worker_standard_bag_coverage(destination)?;
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let owner = self.standard_bag_coverage.as_mut().expect("enabled owner");
        if owner.global_is_complete() {
            owner.record_early_shared_publication();
        }
        span.finish(1);
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
