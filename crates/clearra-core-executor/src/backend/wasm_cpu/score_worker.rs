//! Compact distributed PC score can consume the exact worker cells directly.
//! The producer still owns the complete immutable problem. Wire fields only
//! corroborate that binding, they never authorize a result on their own.
use super::*;

impl WasmExactSearchSession {
    pub(super) fn ordinary_score_summary(&self) -> bool {
        use clearra_objectives::policy::objective_policy::ObjectivePolicy;
        use clearra_pc_graph::request::PcCountPolicy;
        let p = &self.problem;
        let score = p.objective().score();
        score.requested()
            && p.objective() == ObjectivePolicy::all().with_score_policy(score)
            && p.pc_chance_evidence_policy() == PcChanceEvidencePolicy::Disabled
            && p.output_policy() == SearchOutputPolicy::Trace
            && p.count_policy() == PcCountPolicy::CountAll
            && !p.solution_probability_policy().requested()
            && !p.queue_observation_policy().requires_observation_policy()
            && p.goal().as_str() == "clear-to-empty"
            && p.allowed_colored_solution_identities().is_none()
            && p.piece_source()
                .materialized_universe()
                .is_some_and(|u| u.complete())
    }

    pub(in super::super) fn accepts_score_worker_summary(&self) -> bool {
        self.checked_external_retained_upper_bound_bytes().is_some()
            && self.ordinary_score_summary()
    }

    fn score_worker_fields(&self) -> [(String, String); 3] {
        let p = &self.problem;
        let board = p.initial_board();
        let hold = p.initial_hold();
        let supply = p.supply();
        let universe = p
            .piece_source()
            .materialized_universe()
            .expect("score universe");
        let (kick, rule) = replay_profile_ids(p);
        [
            field(
                "score_worker_board",
                format!(
                    "{}:{}:{}:{}:{}",
                    board.width(),
                    board.visible_height(),
                    board.occupied_mask(),
                    kick,
                    rule
                ),
            ),
            field(
                "score_worker_supply",
                format!(
                    "{}:{}:{}:{}:{}",
                    hold.cursor(),
                    hold.hold_piece().map_or('-', |v| v.as_ascii()),
                    supply.hold_enabled(),
                    supply.projects_unplaced_lookahead(),
                    supply.projects_standard_bag_lookahead()
                ),
            ),
            field(
                "score_worker_universe",
                format!(
                    "{}:{}:{}",
                    p.piece_source().id().get(),
                    universe.pattern_universe_id().get(),
                    universe.pattern_weight_model_id().get()
                ),
            ),
        ]
    }

    pub(super) fn bind_score_worker(
        &self,
        batch: &ExactScoringExecutionBatch,
        identities: &[StandardBoard64TilingIdentity],
        fields: &mut Vec<(String, String)>,
    ) -> Result<(), WasmExactSearchError> {
        let p = &self.problem;
        let board = p.initial_board();
        let hold = p.initial_hold();
        let supply = p.supply();
        if batch.layout().width() != board.width()
            || batch.layout().height() != board.visible_height()
            || batch.initial_occupied() != board.occupied_mask()
            || batch.initial_cursor() != hold.cursor()
            || batch.initial_hold() != hold.hold_piece()
            || batch.hold_enabled() != supply.hold_enabled()
            || batch.projects_unplaced_lookahead() != supply.projects_unplaced_lookahead()
            || batch.projects_standard_bag_lookahead() != supply.projects_standard_bag_lookahead()
            || (batch.kick_table_id(), batch.rule_profile_id()) != replay_profile_ids(p)
            || batch.patterns().len() != self.covered_patterns.pattern_count()
            || batch.graphs().len() != identities.len()
            || batch
                .graphs()
                .iter()
                .zip(identities)
                .enumerate()
                .any(|(i, (g, id))| g.candidate_id() != (i + 1) as u64 || g.identity() != *id)
        {
            return Err(WasmExactSearchError::InvalidProblem(
                "wasm_score_worker_batch_mismatch",
            ));
        }
        let binding = self.score_worker_fields();
        fields.try_reserve_exact(binding.len()).map_err(|_| {
            WasmExactSearchError::InvalidProblem("wasm_result_field_storage_unavailable")
        })?;
        fields.extend(binding);
        Ok(())
    }

    pub(in super::super) fn validate_score_worker(
        &self,
        result: &CoreExecutionResult,
    ) -> Result<usize, WasmExactSearchError> {
        use WasmExactSearchError::InvalidProblem;
        let score = self.problem.objective().score();
        let ids = result.normalized_solution_identities();
        let patterns = self.covered_patterns.pattern_count();
        let candidates = exact_canonical_usize_field(result, "packing_candidate_count")
            .ok_or(InvalidProblem("wasm_score_worker_count_missing"))?;
        if self.execution_control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        if self
            .score_worker_fields()
            .iter()
            .any(|(key, value)| result.unique_field(key) != Some(value.as_str()))
            || result.unique_field("score_objective_mode") != Some(score.mode().as_str())
            || result.unique_field("score_profile_requested") != Some(score.profile().as_str())
            || result.unique_field("spin_profile_requested") != Some(score.spin_profile().as_str())
            || result.unique_field("score_initial_b2b")
                != Some(score.initial_b2b().to_string().as_str())
            || result.unique_field("postprocess_execution_complete") != Some("true")
            || result.unique_field("objective_search_complete") != Some("true")
            || result.unique_field("resource_truncated") != Some("false")
            || result.unique_field("probability_complete") != Some("true")
            || result.postprocess_score_profile_id().is_none()
            || !result.postprocess_score_cells_complete()
            || result.pc_score_distributed_merge_evidence().is_some()
            || exact_canonical_usize_field(result, "coverage_pattern_count") != Some(patterns)
            || result.coverage_pattern_words().len() != patterns.div_ceil(64)
            || exact_canonical_usize_field(result, "normalized_unique_solution_count")
                != Some(ids.len())
            || ids.len() > candidates
            || !ids.windows(2).all(|p| p[0] < p[1])
            || result.unique_field("normalized_solution_set_hash")
                != Some(
                    normalized_tiling_solution_set_hash_from_sorted_standard_board64_identities(
                        ids,
                    )
                    .as_str(),
                )
        {
            return Err(InvalidProblem("wasm_score_worker_binding_mismatch"));
        }
        // A single scratch word per 64 patterns, independent of field count.
        let bytes = |len: usize| (len as u128) * core::mem::size_of::<u64>() as u128;
        let words = result.coverage_pattern_words();
        self.validate_public_result_memory_with_future(result, bytes(words.len()))?;
        let mut union = Vec::new();
        union
            .try_reserve_exact(words.len())
            .map_err(|_| InvalidProblem("wasm_score_worker_storage_unavailable"))?;
        self.validate_public_result_memory_with_future(result, bytes(union.capacity()))?;
        union.resize(words.len(), 0u64);
        let mut fields = result
            .postprocess_score_cells()
            .chunk_by(|a, b| a.candidate_identity() == b.candidate_identity());
        let mismatch = || InvalidProblem("wasm_score_worker_cell_family_mismatch");
        for id in ids {
            let cells = fields.next().ok_or_else(mismatch)?;
            if cells[0].candidate_identity() != *id
                || id.initial_board_mask() != self.catalog.initial_board()
                || !cells.windows(2).all(|pair| pair[0] < pair[1])
            {
                return Err(mismatch());
            }
            // Resolution checks every physical placement against this catalog.
            // The projection has no allocation and does not replay any locks.
            exact_scoring_execution_graph_memory_projection(&self.problem, &self.catalog, *id)?;
            for (index, cell) in cells.iter().enumerate() {
                if index % 4096 == 0 && self.execution_control.is_cancelled() {
                    return Err(WasmExactSearchError::Cancelled);
                }
                let i = cell.pattern_id();
                if i >= patterns
                    || cell.trace_identity().is_empty()
                    || cell.trace_identity().chars().any(char::is_control)
                {
                    return Err(mismatch());
                }
                union[i / 64] |= 1u64 << (i % 64);
            }
        }
        if fields.next().is_some() || union != words {
            return Err(mismatch());
        }
        Ok(candidates)
    }
}
