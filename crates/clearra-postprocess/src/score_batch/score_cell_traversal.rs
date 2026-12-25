//! Shared exact graph/supply/score traversal. Board projection is a typed
//! adapter. Compact score cells merge equivalent continuations. Full-height
//! replay still validates every physical lock and retains canonical ties.
use clearra_core_domain::{execution_cancellation::ExecutionControl, piece::piece_kind::PieceKind};
use clearra_replay::{
    ExactScoringExecutionGraph, HoldDecision, ScoringExecutionEdge, ScoringExecutionNode,
    SpinCoverageExecutionGraph,
};
use clearra_scoring::{
    event::SpinDetector, model::ScoreModelEvaluator, profile::ScoreProfile, state::ScoreState,
};

use super::{
    exact_scoring_execution_materializer::ExactScoringExecutionCancelled,
    execution_supply::{
        first_standard_bag_lookahead, for_each_supply_successor, terminal_supply_state_is_accepted,
        ExecutionSupplyBatch, SupplyState,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ScoreCellTraversalError {
    Cancelled,
    InvalidEvidence,
    ScratchCapacity,
}

pub(super) trait ScoreCellGraph {
    fn node(&self, index: u32) -> Option<ScoringExecutionNode>;
    fn edges(&self, node: ScoringExecutionNode) -> Option<&[ScoringExecutionEdge]>;
}

impl ScoreCellGraph for ExactScoringExecutionGraph {
    fn node(&self, index: u32) -> Option<ScoringExecutionNode> {
        self.node(index)
    }
    fn edges(&self, node: ScoringExecutionNode) -> Option<&[ScoringExecutionEdge]> {
        self.checked_edges(node)
    }
}

impl ScoreCellGraph for SpinCoverageExecutionGraph {
    fn node(&self, index: u32) -> Option<ScoringExecutionNode> {
        self.node(index)
    }
    fn edges(&self, node: ScoringExecutionNode) -> Option<&[ScoringExecutionEdge]> {
        self.checked_edges(node)
    }
}

pub(super) trait ScoreCellPhysicalProjection {
    type State: Copy;
    const SCORE_ONLY: bool = false;
    fn seen(&self, _: SupplyState, _: ScoreState, _: usize) -> bool {
        false
    }
    fn advance(
        &self,
        state: Self::State,
        edge: ScoringExecutionEdge,
    ) -> Result<Self::State, ScoreCellTraversalError>;
    fn validate_terminal(&self, state: Self::State) -> Result<(), ScoreCellTraversalError>;
}

// Each owner covers one graph, one queue and one immutable score profile
// at a time. ScoreState includes accumulated attack, combo and B2B chain.
// A direct-mapped collision only replaces a hint, never an equality check.
type ScorePrefix = (SupplyState, ScoreState, usize);
pub(super) struct CompactScoreCellProjection {
    seen: Vec<std::cell::Cell<Option<ScorePrefix>>>,
}

impl CompactScoreCellProjection {
    fn slots(nodes: usize) -> usize {
        if nodes < 8 {
            0
        } else {
            nodes.min(1024).next_power_of_two() * 2
        }
    }

    pub(super) fn scratch_bytes(nodes: usize) -> u128 {
        (Self::slots(nodes) * core::mem::size_of::<Option<ScorePrefix>>()) as u128
    }

    pub(super) fn try_new(nodes: usize) -> Result<Self, std::collections::TryReserveError> {
        let mut seen = Vec::new();
        seen.try_reserve_exact(Self::slots(nodes))?;
        Ok(Self { seen })
    }

    pub(super) fn begin_cell(&mut self, nodes: usize) {
        self.seen.clear();
        self.seen
            .resize_with(Self::slots(nodes), || std::cell::Cell::new(None));
    }
}
impl ScoreCellPhysicalProjection for CompactScoreCellProjection {
    type State = ();
    const SCORE_ONLY: bool = true;

    fn seen(&self, supply: SupplyState, score: ScoreState, depth: usize) -> bool {
        if self.seen.is_empty() {
            return false;
        }
        let key = (supply, score, depth);
        let mix = u64::from(supply.node)
            ^ (u64::from(supply.cursor) << 32)
            ^ (supply.hold.map_or(0, |piece| piece as u64 + 1) << 48)
            ^ score.score().rotate_left(21)
            ^ (u64::from(score.combo().combo()) << 16)
            ^ (u64::from(score.b2b_chain()) << 9);
        let index = (mix.wrapping_mul(0x9e37_79b9_7f4a_7c15)
            >> (64 - self.seen.len().trailing_zeros())) as usize;
        self.seen[index].replace(Some(key)) == Some(key)
    }

    fn advance(&self, _: (), _: ScoringExecutionEdge) -> Result<(), ScoreCellTraversalError> {
        Ok(())
    }
    fn validate_terminal(&self, _: ()) -> Result<(), ScoreCellTraversalError> {
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn visit_score_cell_paths<B, G, P, F>(
    batch: &B,
    graph: &G,
    sequence: &[PieceKind],
    state: SupplyState,
    physical_state: P::State,
    projection: &P,
    path: &mut Vec<ScoringExecutionEdge>,
    holds: &mut Vec<HoldDecision>,
    max_path_len: usize,
    profile: &ScoreProfile,
    score_state: ScoreState,
    terminal: &mut F,
    control: &ExecutionControl,
) -> Result<bool, ScoreCellTraversalError>
where
    B: ExecutionSupplyBatch,
    G: ScoreCellGraph,
    P: ScoreCellPhysicalProjection,
    F: FnMut(
        &[ScoringExecutionEdge],
        &[HoldDecision],
        ScoreState,
    ) -> Result<(), ScoreCellTraversalError>,
{
    if control.is_cancelled() {
        return Err(ScoreCellTraversalError::Cancelled);
    }
    // Equal depth precludes an active ancestor. A repeat therefore has
    // already contributed its maximum, including the first-on-tie attack.
    // Cancellation and malformed evidence propagate out of the whole cell.
    if projection.seen(state, score_state, path.len()) {
        return Ok(true);
    }
    let Some(node) = graph.node(state.node) else {
        return Ok(false);
    };
    if node.accepting() {
        if terminal_supply_state_is_accepted(batch, sequence, state) {
            projection.validate_terminal(physical_state)?;
            terminal(path, holds, score_state)?;
        }
        return Ok(true);
    }
    let mut complete = true;
    let mut previous_edge = None;
    for &edge in graph
        .edges(node)
        .ok_or(ScoreCellTraversalError::InvalidEvidence)?
    {
        let next_physical = projection.advance(physical_state, edge)?;
        let next_score = ScoreModelEvaluator::evaluate_classified_lock(
            profile,
            score_state,
            path.len(),
            edge.cleared_lines(),
            edge.perfect_clear(),
            SpinDetector::detect_scoring_edge_with_profile(edge, profile.spin_profile()),
        );
        // Classify the actual spin before merging rotations. Different
        // kicks may give different scores on an identical footprint.
        if P::SCORE_ONLY {
            let key = (edge.to(), edge.piece(), next_score);
            if previous_edge.replace(key) == Some(key) {
                continue;
            }
        }
        let mut previous_supply = None;
        let mut visit = |decision: HoldDecision, next: SupplyState| {
            if P::SCORE_ONLY && previous_supply.replace(next) == Some(next) {
                return Ok(());
            }
            if path.len() >= max_path_len
                || holds.len() >= max_path_len
                || path.len() == path.capacity()
                || holds.len() == holds.capacity()
            {
                return Err(ScoreCellTraversalError::ScratchCapacity);
            }
            path.push(edge);
            holds.push(decision);
            let result = visit_score_cell_paths(
                batch,
                graph,
                sequence,
                SupplyState {
                    node: edge.to(),
                    ..next
                },
                next_physical,
                projection,
                path,
                holds,
                max_path_len,
                profile,
                next_score,
                terminal,
                control,
            );
            path.pop();
            holds.pop();
            complete &= result?;
            Ok(())
        };
        if batch.projects_unplaced_lookahead()
            && batch.hold_enabled()
            && state.cursor as usize == sequence.len()
            && state.hold == Some(edge.piece())
            && graph.node(edge.to()).is_some_and(|child| child.accepting())
            && (!batch.projects_standard_bag_lookahead()
                || first_standard_bag_lookahead(sequence).is_none())
        {
            visit(
                HoldDecision::ReleaseHeldAtTerminal {
                    held_piece: edge.piece(),
                },
                SupplyState {
                    node: edge.to(),
                    cursor: state.cursor.saturating_add(1),
                    hold: state.hold,
                },
            )?;
        }
        let mut branch_error = None;
        let result =
            for_each_supply_successor(batch, sequence, state, edge.piece(), |decision, next| {
                visit(decision, next).map_err(|error| {
                    branch_error = Some(error);
                    ExactScoringExecutionCancelled
                })
            });
        if let Some(error) = branch_error {
            return Err(error);
        }
        if result.is_err() {
            return Err(ScoreCellTraversalError::Cancelled);
        }
    }
    Ok(complete)
}
