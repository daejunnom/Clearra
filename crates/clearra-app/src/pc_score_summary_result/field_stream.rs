//! The ordinary field gallery needs every field average and the maximum
//! score of each queue. It never asks for a per-queue family of witnesses.
//! Keep the witness-bearing AppResponse and minimals interfaces independent.
use super::{
    score_profile_for_policy, size_of, Arc, ObjectivePolicy, PcCountPolicy,
    PcScoreCompiledAuthority, PcScoreQuerySnapshot, ProblemCompiler, SearchOutputPolicy,
    SearchProblem,
};
use crate::{
    app_command::RunnableAppCommand, app_context::checked_pc_score_direct_context_retained_bytes,
    commands::core_execution_error_response, AppCommand, AppContext, AppRequest, AppResponse,
    ProductCapabilityContract,
};
use clearra_core_domain::execution_cancellation::ExecutionControl;
use clearra_core_executor::{
    bag_split::{Board, Split, COLS, ROWS, SECOND},
    CoreExecutionError, CoreExecutionResult, WasmCpuSearchBackend,
};
use clearra_host_contract::{PcScoreFieldPayload, ProductResultPayload};
use clearra_pc_graph::request::PcQueueInput;
use std::sync::{
    atomic::{AtomicU16, AtomicUsize, Ordering::Relaxed},
    OnceLock,
};

const QUEUES: usize = 2 * ROWS * SECOND;
const MEMORY: &str = "pc_score_field_projection_memory_exhausted";
const INVALID: &str = "pc_score_field_projection_incomplete";

fn failed(component: &'static str) -> CoreExecutionError {
    CoreExecutionError::RuntimeUnavailable { component }
}

fn possible(queue: &PcQueueInput) -> bool {
    match queue {
        PcQueueInput::Standard7Bag => true,
        PcQueueInput::PatternExpression(expr) => {
            expr.pattern_count() == QUEUES && expr.sequence_len() == 11
        }
        _ => false,
    }
}

impl AppContext {
    /// Opt in only when the entire requested result is the ordinary host
    /// field payload. None leaves request ownership with the standard path.
    /// After execution starts every failure is final, including cancellation.
    #[allow(clippy::result_large_err)]
    pub fn try_pc_score_field_payload(
        &self,
        request: &AppRequest,
        control: &ExecutionControl,
    ) -> Option<Result<ProductResultPayload, AppResponse>> {
        if request.product_capability_contract() != Some(ProductCapabilityContract::PcScore)
            || !self
                .services()
                .core_executor()
                .supports_cooperative_wasm_search()
            || self
                .services()
                .core_executor()
                .product_retention_budget()
                .is_some_and(|b| {
                    b.maximum_bytes()
                        < clearra_core_executor::resource::product_memory_capacity_bytes()
                })
            || request.resource_budget().max_memory_mib().is_some()
            || request.resource_budget().memory_mib().is_some()
            || !request.output_policy().include_render_model()
        {
            return None;
        }
        let workers = match request.command() {
            AppCommand::Pc(c) if c.query().target().lines() == 4 && possible(c.query().queue()) => {
                c.query().execution_policy().workers()
            }
            AppCommand::Scenario(c) if possible(c.query().remaining_queue()) => {
                c.query().execution_policy().workers()
            }
            _ => return None,
        };
        let control = control.clone().with_parallelism_if_unbound(workers);
        if control.parallelism() != workers {
            return None;
        }
        match self.run_native_task(request.command_kind(), &control, || {
            let (command, policy, _, _, _, contract) =
                request.clone().into_execution_parts().ok()?;
            let validation = command.validate();
            // Well-formed products carry informational diagnostics. Preserve
            // warnings and errors through the full response path.
            if validation.diagnostics().iter().any(|d| {
                d.severity()
                    != clearra_validation::diagnostic::diagnostic_code::DiagnosticSeverity::Info
            }) {
                return None;
            }
            let bytes = checked_pc_score_direct_context_retained_bytes(
                &validation,
                &policy,
                contract.as_ref(),
            )
            .ok()??;
            // Compilation validates the original query and acquires one parent
            // lease. Unsupported requests still use the standard diagnostics.
            let authority = match &command {
                AppCommand::Pc(c) => PcScoreCompiledAuthority::compile_opening(
                    c.query_arc(),
                    c.result_projection().score_origin()?,
                ),
                AppCommand::Scenario(c) => PcScoreCompiledAuthority::compile_scenario(
                    c.query_arc(),
                    c.result_projection().score_origin()?,
                ),
                _ => return None,
            }
            .ok()?;
            let p = &authority.problem;
            if !Split::supports(p)
                || p.visible_height() > 6
                || p.initial_board().width() != 10
                || (usize::from(p.compact_pc_geometry_height()) * 10)
                    .checked_sub(p.initial_board().occupied_mask().count_ones() as usize)
                    != Some(40)
            {
                return None;
            }
            let inventory = authority.inventory_problem()?;
            if !inventory.pc_placement_dependency_eligible() {
                return None;
            }
            Some(
                authority
                    .run_gallery(inventory, bytes, &control)
                    .map_err(|error| {
                        core_execution_error_response(error)
                            .with_contract_context(request.command_kind())
                    }),
            )
        }) {
            Ok(result) => result,
            Err(error) => Some(Err(error)),
        }
    }
}

impl PcScoreCompiledAuthority {
    fn inventory_problem(&self) -> Option<SearchProblem> {
        let p = match self.query.as_ref() {
            PcScoreQuerySnapshot::Scenario(q) => ProblemCompiler::compile_scenario_pc(
                &q.as_ref()
                    .clone()
                    .with_count_policy(PcCountPolicy::CountUnique)
                    .with_retained_trace_limit(0),
            ),
            PcScoreQuerySnapshot::Opening(q) => ProblemCompiler::compile_opening_pc(
                &q.as_ref()
                    .clone()
                    .with_count_policy(PcCountPolicy::CountUnique)
                    .with_objective(ObjectivePolicy::unique()),
            ),
        }
        .ok()?
        .with_output_policy(SearchOutputPolicy::Summary)
        .without_candidate_digest();
        let s = &self.problem;
        // The lower objective only selects candidate fields. Preserve the
        // original physical and supply inputs including the last draw.
        if p.initial_board() != s.initial_board()
            || p.rule_profile() != s.rule_profile()
            || p.exact_pieces() != s.exact_pieces()
            || p.piece_window() != s.piece_window()
            || p.initial_hold() != s.initial_hold()
            || p.supply() != s.supply()
            || p.piece_source().id() != s.piece_source().id()
            || p.goal() != s.goal()
            || p.backend_policy().workers() != s.backend_policy().workers()
        {
            return None;
        }
        Some(p)
    }

    fn run_gallery(
        &self,
        inventory: SearchProblem,
        context: u128,
        control: &ExecutionControl,
    ) -> Result<ProductResultPayload, CoreExecutionError> {
        let external = self
            .checked_external_retained_upper_bound_bytes(context)
            .map_err(|e| failed(e.component()))?;
        let source = WasmCpuSearchBackend::execute_score_inventory_under_authority(
            Arc::new(inventory),
            external,
            &self.terminal_resource_authority,
            control,
        )
        .map_err(|e| e.into_core_execution_error())?;
        if control.is_cancelled() {
            return Err(CoreExecutionError::Cancelled);
        }
        if source.unique_field("objective_search_complete") != Some("true")
            || source.unique_field("count_complete") != Some("true")
            || source.unique_field("probability_complete") != Some("true")
            || source.unique_field("resource_truncated") != Some("false")
        {
            return Err(failed("pc_score_inventory_incomplete"));
        }
        let n = source.normalized_identity_count();
        if source.normalized_solution_keys().len() != n {
            return Err(failed("pc_score_inventory_key_count_mismatch"));
        }
        // Both the OnceLock publication array and the final Vec, including
        // decimal text. Keys move from the already charged source.
        // 128 is the full seven-bit repeat-kind domain. Only 70 are active.
        let shared = (n as u128)
            .checked_mul(
                (size_of::<OnceLock<(String, String, String)>>()
                    + size_of::<PcScoreFieldPayload>()
                    + 192) as u128,
            )
            .and_then(|v| {
                v.checked_add(
                    (128 * ROWS * COLS * size_of::<AtomicU16>() + ROWS * SECOND * size_of::<u16>())
                        as u128,
                )
            })
            .and_then(|v| v.checked_add(4 << 20))
            .and_then(|v| v.checked_add(external))
            .ok_or_else(|| failed(MEMORY))?;
        let peak = source
            .checked_resource_retained_bytes()
            .and_then(|v| v.checked_add(shared))
            .and_then(|v| v.checked_add((control.parallelism() as u128) << 20))
            .ok_or_else(|| failed(MEMORY))?;
        if peak > self.terminal_resource_authority.memory_capacity_bytes() {
            return Err(failed(MEMORY));
        }
        self.project_gallery(source, shared, control)
    }

    fn project_gallery(
        &self,
        source: CoreExecutionResult,
        shared: u128,
        control: &ExecutionControl,
    ) -> Result<ProductResultPayload, CoreExecutionError> {
        let n = source.normalized_identity_count();
        let p = &self.problem;
        let split = Split::try_new(p).map_err(failed)?;
        let profile = score_profile_for_policy(p.objective().score());
        let universe = p
            .piece_source()
            .materialized_universe()
            .ok_or_else(|| failed(INVALID))?;
        let weight = universe.weight_at(0).get();
        let maxima = allocate(128 * ROWS * COLS, || AtomicU16::new(0))?;
        let rows = allocate(n, OnceLock::new)?;
        let done = AtomicUsize::new(0);
        WasmCpuSearchBackend::visit_score_inventory_under_authority(
            p,
            &source,
            control,
            shared,
            1 << 20,
            &self.terminal_resource_authority,
            |_| Board::try_new(),
            |board, i, graph| {
                board.solve(&split, graph, &profile, control)?;
                let (covered, average) = record_field(board, &split, weight, &maxima);
                if covered == 0 || covered > QUEUES || !average.is_finite() {
                    return Err(INVALID);
                }
                rows[i]
                    .set((average.to_string(), covered.to_string(), QUEUES.to_string()))
                    .map_err(|_| INVALID)?;
                let completed = done.fetch_add(1, Relaxed) + 1;
                if completed % 1024 == 0 || completed == n {
                    control.report_progress(
                        "score-cell-execution",
                        completed as u64,
                        Some(n as u64),
                    );
                }
                Ok(())
            },
        )
        .map_err(|reason| {
            if control.is_cancelled() {
                CoreExecutionError::Cancelled
            } else {
                failed(reason)
            }
        })?;
        if control.is_cancelled() {
            return Err(CoreExecutionError::Cancelled);
        }
        if done.into_inner() != n {
            return Err(failed(INVALID));
        }
        let (count, probability, score) = totals(&split, &maxima, weight, control)?;
        if source.usize_field("covered_pattern_count") != Some(count) {
            return Err(failed("pc_score_inventory_coverage_mismatch"));
        }
        drop(maxima);
        let keys = source.into_normalized_solution_keys();
        let mut fields = Vec::new();
        fields.try_reserve_exact(n).map_err(|_| failed(MEMORY))?;
        for (index, (row, key)) in rows.into_iter().zip(keys).enumerate() {
            if index % 1024 == 0 && control.is_cancelled() {
                return Err(CoreExecutionError::Cancelled);
            }
            let (average, covered, total) = row.into_inner().ok_or_else(|| failed(INVALID))?;
            fields.push(PcScoreFieldPayload::new(key, average, covered, total, true));
        }
        if control.is_cancelled() {
            return Err(CoreExecutionError::Cancelled);
        }
        Ok(crate::pc_score_field_result::gallery_payload(
            self.piece_source_id,
            self.pattern_universe_id,
            self.pattern_weight_model_id,
            QUEUES,
            count,
            probability.to_string(),
            score.to_string(),
            (count != 0).then(|| (score / probability).to_string()),
            fields,
        ))
    }
}

fn allocate<T>(n: usize, mut init: impl FnMut() -> T) -> Result<Vec<T>, CoreExecutionError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| failed(MEMORY))?;
    v.resize_with(n, &mut init);
    Ok(v)
}

// Max commutes with expanding the unused second-bag kind. Publish one
// maximum per repeat set, first-bag pair and feasible suffix class. Expand
// the set only once at the end. Do not reorder the floating-point sums.
fn record_field(board: &Board, split: &Split, weight: f64, best: &[AtomicU16]) -> (usize, f64) {
    let mut covered = 0;
    let col = &split.columns[board.doubles];
    for &row in &board.touched {
        let mut bits = board.active[row];
        covered += bits.count_ones() as usize;
        let start = (board.doubles * ROWS + row) * COLS;
        while bits != 0 {
            let j = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let score = board.scores[row][j].score;
            let cell = &best[start + j];
            if cell.load(Relaxed) < score {
                cell.fetch_max(score, Relaxed);
            }
        }
    }
    let mut average = 0.0;
    for &row in &split.first_index {
        let mask = board.active[row];
        if mask == 0 {
            continue;
        }
        let scores = &board.scores[row];
        for j in col.lanes(mask) {
            average += weight * f64::from(scores[j].score - 1);
        }
    }
    (covered * 2 * col.copies, average)
}

fn totals(
    split: &Split,
    best: &[AtomicU16],
    weight: f64,
    control: &ExecutionControl,
) -> Result<(usize, f64, f64), CoreExecutionError> {
    let mut queues = allocate(ROWS * SECOND, || 0u16)?;
    for (d, c) in split
        .columns
        .iter()
        .enumerate()
        .filter(|(_, c)| c.copies > 0)
    {
        if control.is_cancelled() {
            return Err(CoreExecutionError::Cancelled);
        }
        for (row, q) in queues.chunks_exact_mut(SECOND).enumerate() {
            let base = (d * ROWS + row) * COLS;
            for (lane, ranks) in c.ranks.iter().enumerate() {
                let score = best[base + lane].load(Relaxed);
                for &rank in &ranks[..c.copies] {
                    q[rank as usize] = q[rank as usize].max(score);
                }
            }
        }
    }
    let (mut count, mut covered, mut average) = (0, 0.0, 0.0);
    for &row in &split.first_index {
        for &score in &queues[row * SECOND..(row + 1) * SECOND] {
            if score != 0 {
                count += 1;
                covered += weight;
                average += weight * f64::from(score - 1);
            }
        }
    }
    Ok((count, covered, average))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clearra_pc_graph::request::{
        PcScenarioBoard, PcScenarioQuery, PieceWindow, SupplyWindowSize,
    };
    use std::collections::BTreeMap;

    #[test]
    fn score_field_projection_unions_overlapping_classes_in_original_weight_order() {
        let query = PcScenarioQuery::new(
            PcScenarioBoard::standard_10(4, 0),
            PcQueueInput::standard_7_bag(),
            PieceWindow::new(10),
        )
        .with_min_remaining_queue(0)
        .with_allow_hold(true)
        .with_exact_pieces(Some(10))
        .with_supply_window_size(SupplyWindowSize::new(11))
        .with_retained_trace_limit(1)
        .with_objective(ObjectivePolicy::all().with_score_summary());
        let problem = ProblemCompiler::compile_scenario_pc(&query).unwrap();
        let split = Split::try_new(&problem).unwrap();
        let weight = problem
            .piece_source()
            .materialized_universe()
            .unwrap()
            .weight_at(0)
            .get();
        let mut expected = BTreeMap::new();
        let best = allocate(128 * ROWS * COLS, || AtomicU16::new(0)).unwrap();
        // Independent reconstruction into concrete ranks. These sets overlap
        // but differ on both the required draws and the unused-kind count.
        for (d, offset) in [(7, 0), (15, 3750), (7, 50), (14, 100)] {
            let mut board = Board::try_new().unwrap();
            let mut concrete = BTreeMap::new();
            board.doubles = d;
            let columns = &split.columns[d];
            for row in [2519, 43, 0, 1023, 128] {
                board.touched.push(row);
                for j in 0..COLS {
                    if (j + row) % 5 == 1 {
                        continue;
                    }
                    let score = offset + (j * 50) as u16;
                    board.active[row] |= 1 << j;
                    board.scores[row][j].score = score + 1;
                    for first in split.first[row] {
                        for &suffix in &columns.ranks[j][..columns.copies] {
                            let rank = first * SECOND + suffix as usize;
                            assert!(concrete.insert(rank, score).is_none());
                            let m = expected.entry(rank).or_insert(0u16);
                            *m = (*m).max(score);
                        }
                    }
                }
            }
            let (n, avg) = record_field(&board, &split, weight, &best);
            assert_eq!(n, concrete.len());
            let reference = concrete
                .values()
                .fold(0.0, |s, &v| s + weight * f64::from(v));
            assert_eq!(avg.to_bits(), reference.to_bits());
        }
        let control = ExecutionControl::default();
        let (n, prob, score) = totals(&split, &best, weight, &control).unwrap();
        assert_eq!(n, expected.len());
        assert_eq!(
            prob.to_bits(),
            expected.values().fold(0.0, |s, _| s + weight).to_bits()
        );
        assert_eq!(
            score.to_bits(),
            expected
                .values()
                .fold(0.0, |s, &v| s + weight * f64::from(v))
                .to_bits()
        );
        control.cancellation.handle().cancel();
        assert!(matches!(
            totals(&split, &best, weight, &control),
            Err(CoreExecutionError::Cancelled)
        ));
    }
}
