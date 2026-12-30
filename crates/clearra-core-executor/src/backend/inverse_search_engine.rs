//! PC, Build and Setup return the same value without depending on their caller.
use crate::CoreExecutionResult;

#[derive(Clone, Debug, Eq, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum InverseSearchAdvance {
    Pending,
    Completed(CoreExecutionResult),
    Cancelled,
}

use super::wasm_cpu::{ExactSearchAdvance, WasmExactSearchSession};
use clearra_core_domain::execution_cancellation::{ExecutionControl, ExecutionPartition};
use clearra_objectives::policy::{
    objective_policy::ObjectivePolicy, score_objective_policy::SpinProfileSelection,
};
use clearra_pc_graph::request::{
    PcCountPolicy, PcExecutionPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow,
    RequestedSearchBackend, SupplyWindowSize,
};
use clearra_problem::{ProblemCompiler, SearchOutputPolicy};
use clearra_rules::profile::rule_profile::{RuleProfile, RuleProfileId};
use clearra_scoring::profile::SpinProfileId;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

/// For n positive locks and d clears, the next shorter stopping depth
/// would consume n-5 locks and d-2 clears. Each initially occupied row
/// must disappear. With grounded, connected locks, a gap-free stack stays
/// gap-free. No successful path needs to lock above the d-row frame.
fn compact_frame([board, hi, upper, top]: [u64; 4], n: usize) -> Option<u16> {
    if !(1..=15).contains(&n) {
        return None;
    }
    let area = board.count_ones() + 4 * n as u32;
    let d = area / 10;
    if hi | upper | top != 0 || !area.is_multiple_of(10) || d > 6 || board >> (10 * d) != 0 {
        return None;
    }
    let height = (64 - board.leading_zeros()).div_ceil(10);
    if (n > 5 && height <= d - 2)
        || (0..height).any(|i| matches!((board >> (10 * i)) & 1023, 0 | 1023))
    {
        return None;
    }
    Some(d as u16)
}

/// Prove a common empty field using the original, fixed-multiset supply.
/// Returns (covered, geometry nodes, reachability lock queries). None
/// means the caller must continue its own solver or propagate cancellation.
/// The caller owns the representative and the physical ceiling check.
pub fn prove_compact_pc(
    initial: [u64; 4],
    supply: &QueuePatternExpression,
    hold: bool,
    rule: RuleProfileId,
    preserve: Option<SpinProfileId>,
    control: &ExecutionControl,
) -> Option<(bool, u64, u64)> {
    let n = supply.sequence_len();
    let count = supply.pattern_count();
    let height = compact_frame(initial, n)?;
    supply.fixed_piece_counts()?;
    if control.is_cancelled()
        || !matches!(
            rule,
            RuleProfileId::Srs
                | RuleProfileId::SrsPlus
                | RuleProfileId::SrsX
                | RuleProfileId::Jstris180
        )
    {
        return None;
    }
    let mut objective = ObjectivePolicy::unique();
    if let Some(spin) = preserve {
        objective =
            objective.with_back_to_back_preservation(SpinProfileSelection::parse(spin.as_str())?);
    }
    let query = PcScenarioQuery::new(
        PcScenarioBoard::standard_10(height, initial[0]),
        PcQueueInput::pattern_expression(supply.clone()),
        PieceWindow::new(n),
    )
    .with_rule(RuleProfile::new(rule))
    .with_allow_hold(hold)
    .with_exact_pieces(Some(n))
    .with_supply_window_size(SupplyWindowSize::new(n))
    .with_count_policy(PcCountPolicy::CountUnique)
    .with_objective(objective)
    .with_retained_trace_limit(0)
    .with_execution_policy(
        PcExecutionPolicy::mvp_default()
            .with_requested_backend(RequestedSearchBackend::Cpu)
            .with_allow_backend_fallback(false)
            .with_workers(1)
            .without_candidate_digest()
            .with_exact_legal_board_enabled(false)
            .with_conditioned_reachability_enabled(false),
    );
    let mut problem = ProblemCompiler::compile_scenario_pc(&query)
        .ok()?
        .with_output_policy(SearchOutputPolicy::CoverageSummary);
    if preserve.is_some() {
        // Typed chance rows apply the B2B test before union. Ordinary
        // solution output can defer this constraint to a product host.
        problem = problem.with_pc_chance_probability_v2_evidence();
    }
    let universe = problem.piece_source().materialized_universe()?;
    if !universe.complete()
        || universe.pattern_count() != count
        || universe.total_possible_pattern_count() != count as u128
        || problem.exact_pieces() != Some(n)
        || !problem.initial_hold().hold_empty()
        || problem.supply().hold_enabled() != hold
        || (hold && !problem.supply().projects_unplaced_lookahead())
        || problem.supply().source_sequence_length() != n
        || problem.compact_pc_geometry_height() != height
    {
        return None;
    }
    // Poll the single-owner CPU session directly inside the current worker.
    // Its target covers every queue even when the caller owns one DFS shard.
    // Keep the request's cancellation and permits; hide internal progress.
    let mut child = control.clone().with_partition(ExecutionPartition::whole());
    child.progress_sink = None;
    let mut session = WasmExactSearchSession::new_for_selected_cpu(&problem).ok()?;
    let result = loop {
        match session.advance(64, &child).ok()? {
            ExactSearchAdvance::Pending => {
                if let Some((nodes, locks)) = session.saturated_pc_work(count) {
                    return (!control.is_cancelled()).then_some((true, nodes, locks));
                }
            }
            ExactSearchAdvance::Cancelled => return None,
            ExactSearchAdvance::Completed(result) => break result,
        }
    };
    if control.is_cancelled()
        || result.bool_field("resource_truncated") != Some(false)
        || result.bool_field("probability_complete") != Some(true)
        || result.usize_field("coverage_pattern_count") != Some(count)
    {
        return None;
    }
    if preserve.is_some() {
        let evidence = result.pc_chance_coverage_evidence()?;
        if result.bool_field("execution_constraint_materialized") != Some(true)
            || !evidence.complete()
            || !evidence.problem().matches_search_problem(&problem)
        {
            return None;
        }
    }
    Some((
        result.usize_field("covered_pattern_count")? == count,
        result.u64_field("searched_nodes")?,
        result.u64_field("reachability_lock_queries")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(rows: &[u64]) -> [u64; 4] {
        [rows.iter().rev().fold(0, |b, row| (b << 10) | row), 0, 0, 0]
    }

    fn full_bag_frame(initial: [u64; 4]) -> Option<u16> {
        compact_frame(initial, 7)
    }

    #[test]
    fn compact_frame_requires_a_unique_stop_and_contiguous_initial_stack() {
        // All have 22 cells, but only the first admits an exclusive 5-line frame.
        assert_eq!(full_bag_frame(field(&[127, 255, 31, 3])), Some(5));
        assert_eq!(full_bag_frame(field(&[127, 255, 127])), None);
        assert_eq!(full_bag_frame(field(&[127, 0, 255, 31, 3])), None);
        assert_eq!(full_bag_frame(field(&[1023, 15, 15, 15])), None);
        assert_eq!(full_bag_frame(field(&[127, 255, 31, 1, 0, 1])), None);
        assert_eq!(full_bag_frame(field(&[255, 255, 255, 15, 15])), Some(6));
        assert_eq!(full_bag_frame([0, 1, 0, 0]), None);
    }

    #[test]
    fn six_lines_with_two_pieces_use_the_actual_supply() {
        let board = field(&[1022, 1022, 1022, 1022, 1020, 1020]);
        let supply = QueuePatternExpression::parse("[IO]!", 0).unwrap();
        for hold in [false, true] {
            let p = prove_compact_pc(
                board,
                &supply,
                hold,
                RuleProfileId::SrsPlus,
                None,
                &ExecutionControl::default(),
            );
            assert_eq!(p.map(|p| p.0), Some(true), "hold={hold}");
        }
        let variable = QueuePatternExpression::parse("P2", 0).unwrap();
        assert!(prove_compact_pc(
            board,
            &variable,
            true,
            RuleProfileId::SrsPlus,
            None,
            &ExecutionControl::default()
        )
        .is_none());
    }

    #[test]
    fn cancellation_and_unrepresented_rules_defer_instead_of_refuting() {
        let supply = QueuePatternExpression::parse("P7", 0).unwrap();
        let board = field(&[127, 255, 31, 3]);
        let control = ExecutionControl::default();
        assert_eq!(
            prove_compact_pc(board, &supply, true, RuleProfileId::Custom, None, &control),
            None
        );
        assert_eq!(
            prove_compact_pc(
                board,
                &supply,
                true,
                RuleProfileId::SrsPlus,
                Some(SpinProfileId::TSpinSimple),
                &control
            ),
            None
        );
        control.cancellation.handle().cancel();
        assert_eq!(
            prove_compact_pc(board, &supply, true, RuleProfileId::SrsPlus, None, &control),
            None
        );
    }
}
