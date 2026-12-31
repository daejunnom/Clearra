//! Compact distributed PC score can consume the exact worker cells directly.
//! The producer still owns the complete immutable problem. Wire fields only
//! corroborate that binding, they never authorize a result on their own.
use super::*;
use crate::CoreScoreBand;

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
        let masked = !result.postprocess_score_bands().is_empty();
        let mut band_fields = result
            .postprocess_score_bands()
            .chunk_by(|a, b| a.identity == b.identity);
        for (ordinal, id) in ids.iter().enumerate() {
            if id.initial_board_mask() != self.catalog.initial_board() {
                return Err(mismatch());
            }
            // Resolution checks every physical placement against this catalog.
            // The projection has no allocation and does not replay any locks.
            exact_scoring_execution_graph_memory_projection(&self.problem, &self.catalog, *id)?;
            if masked {
                let bands = band_fields.next().ok_or_else(mismatch)?;
                if bands[0].identity != *id
                    || !validate_band_field(
                        bands,
                        ordinal as u64 + 1,
                        patterns,
                        &mut union,
                        &self.execution_control,
                    )?
                {
                    return Err(mismatch());
                }
                continue;
            }
            let cells = fields.next().ok_or_else(mismatch)?;
            if cells[0].candidate_identity() != *id
                || !cells.windows(2).all(|pair| pair[0] < pair[1])
            {
                return Err(mismatch());
            }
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
        if fields.next().is_some() || band_fields.next().is_some() || union != words {
            return Err(mismatch());
        }
        Ok(candidates)
    }
}

/// A field in one worker has exactly one local trace tag. A successful
/// pattern can belong to only one (score, attack) band, including zero.
fn validate_band_field(
    bands: &[CoreScoreBand],
    tag: u64,
    patterns: usize,
    union: &mut [u64],
    control: &ExecutionControl,
) -> Result<bool, WasmExactSearchError> {
    let mut seen = 0;
    let mut previous = None;
    for (index, band) in bands.iter().enumerate() {
        if index % 4096 == 0 && control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        if band.tag != tag
            || band.lanes == 0
            || band.base % 64 != 0
            || previous.is_some_and(|base| base > band.base)
            || band.base >= patterns
            || (64 - band.lanes.leading_zeros()) as usize > patterns - band.base
        {
            return Ok(false);
        }
        if previous != Some(band.base) {
            seen = 0;
            previous = Some(band.base);
        }
        if seen & band.lanes != 0 {
            return Ok(false);
        }
        seen |= band.lanes;
        union[band.base / 64] |= band.lanes;
    }
    Ok(true)
}

impl WasmExactSearchSession {
    pub(in super::super) fn reserve_worker_score_bands(
        &mut self,
        worker: &CoreExecutionResult,
        owned: bool,
    ) -> Result<(), WasmExactSearchError> {
        let old = &self.distributed_score_bands;
        let count = worker.postprocess_score_bands().len();
        if (owned && old.is_empty()) || count <= old.capacity() - old.len() {
            // Transfer the first owned buffer; both live capacities were
            // already charged by validate_score_worker.
            return Ok(());
        }
        let unavailable =
            || WasmExactSearchError::InvalidProblem("wasm_score_worker_storage_unavailable");
        let capacity = old.len().checked_add(count).ok_or_else(unavailable)?;
        // The old merger allocation and incoming result coexist with the
        // destination during relocation. Recheck actual retained capacity.
        self.validate_public_result_memory_with_future(
            worker,
            capacity as u128 * core::mem::size_of::<CoreScoreBand>() as u128,
        )?;
        self.distributed_score_bands
            .try_reserve_exact(count)
            .map_err(|_| unavailable())?;
        self.validate_public_result_memory_with_future(worker, 0)
    }

    pub(in super::super) fn canonicalize_score_bands(
        &mut self,
    ) -> Result<(), WasmExactSearchError> {
        if self.distributed_score_bands.is_empty() {
            return Ok(());
        }
        merge_bands(&mut self.distributed_score_bands, &self.execution_control)
    }
}

/// Different workers can return overlapping words from the same field.
/// Equal trace tags identify one canonical trace per pattern. Distinct tags
/// remain separate until the score reducer selects the first tied witness.
fn merge_bands(
    bands: &mut Vec<CoreScoreBand>,
    control: &ExecutionControl,
) -> Result<(), WasmExactSearchError> {
    if control.is_cancelled() {
        return Err(WasmExactSearchError::Cancelled);
    }
    if !bands.is_sorted() {
        bands.sort_unstable();
    }
    let same_word = |a: &CoreScoreBand, b: &CoreScoreBand| {
        a.base == b.base && a.tag == b.tag && a.identity == b.identity
    };
    bands.dedup_by(|next, prev| {
        if next.score == prev.score && next.attack == prev.attack && same_word(next, prev) {
            prev.lanes |= next.lanes;
            true
        } else {
            false
        }
    });
    for (index, word) in bands.chunk_by(same_word).enumerate() {
        if index % 1024 == 0 && control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        let mut seen = 0;
        for band in word {
            if seen & band.lanes != 0 {
                return Err(WasmExactSearchError::InvalidProblem(
                    "wasm_score_worker_trace_conflict",
                ));
            }
            seen |= band.lanes;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(tag: u64, base: usize, lanes: u64, score: u64) -> CoreScoreBand {
        CoreScoreBand {
            identity: StandardBoard64TilingIdentity::from_placements(0, []).unwrap(),
            base,
            tag,
            lanes,
            score,
            attack: 0,
        }
    }

    #[test]
    fn score_worker_bands_validate_tail_tag_alignment_and_unique_ownership() {
        let control = ExecutionControl::default();
        let first = band(1, 0, 1 << 63, 0);
        let second = band(1, 0, 7, 500);
        let end = band(1, 64, 1, 300);
        let mut union = [0; 2];
        assert!(validate_band_field(&[first, second, end], 1, 65, &mut union, &control).unwrap());
        assert_eq!(union, [(1 << 63) | 7, 1]);
        for pair in [
            [first, first],
            [first, band(2, 0, 7, 0)],
            [first, band(1, 32, 1, 0)],
            [first, band(1, 0, 0, 0)],
            [first, band(1, 64, 2, 0)],
            [end, first],
        ] {
            assert!(!validate_band_field(&pair, 1, 65, &mut [0; 2], &control).unwrap());
        }
    }

    #[test]
    fn score_worker_bands_preserve_distinct_tags_and_charge_actual_capacity() {
        let control = ExecutionControl::default();
        let mut bands = Vec::with_capacity(16);
        bands.extend([band(2, 0, 7, 100), band(1, 0, 3, 100), band(1, 0, 6, 100)]);
        merge_bands(&mut bands, &control).unwrap();
        assert_eq!(bands, [band(1, 0, 7, 100), band(2, 0, 7, 100)]);
        let charge = core::mem::size_of::<CoreScoreBand>() * bands.capacity();
        let worker =
            CoreExecutionResult::default().with_postprocess_score_bands(bands, true, "tetrio");
        assert_eq!(worker.postprocess_score_count(), 6);
        assert!(worker.postprocess_score_cells().is_empty());
        assert!(worker.pc_score_distributed_merge_evidence().is_none());
        let before = worker.checked_resource_retained_bytes().unwrap();
        let cleared = worker.with_postprocess_score_cells(Vec::new(), true, "tetrio");
        assert_eq!(
            before - cleared.checked_resource_retained_bytes().unwrap(),
            charge as u128
        );
        assert_eq!(cleared.postprocess_score_count(), 0);
        let mut conflict = vec![band(1, 0, 3, 100), band(1, 0, 2, 200)];
        assert!(merge_bands(&mut conflict, &control).is_err());
    }
}
