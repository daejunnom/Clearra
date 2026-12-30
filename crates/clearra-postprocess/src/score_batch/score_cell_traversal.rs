//! Physical score traversal for full-height validation and the exhaustive
//! reference tests. Keep every physical lock and canonical witness here.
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

/// Score accumulated along an accepted replay prefix. Equality includes the
/// full scoring state, even when two prefixes have the same numeric score.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScoredPrefix(ScoreState);

impl ScoredPrefix {
    pub fn initial(b2b_chain: u32) -> Self {
        Self(ScoreState::default().with_b2b_chain(b2b_chain))
    }

    #[inline]
    pub fn advance(self, profile: &ScoreProfile, depth: usize, edge: ScoringExecutionEdge) -> Self {
        Self(ScoreModelEvaluator::evaluate_classified_lock(
            profile,
            self.0,
            depth,
            edge.cleared_lines(),
            edge.perfect_clear(),
            SpinDetector::detect_scoring_edge_with_profile(edge, profile.spin_profile()),
        ))
    }

    /// The split-bag cache stores increments for a fixed combo and B2B
    /// activity. Only that cache may discard the preceding totals and chain length.
    #[inline]
    pub fn split_suffix(self) -> Self {
        Self(
            ScoreState::default()
                .with_combo(self.0.combo())
                .with_b2b_active(self.0.b2b_active()),
        )
    }

    #[inline]
    pub fn split_key(self) -> (u16, bool) {
        (self.0.combo().combo(), self.0.b2b_active())
    }

    #[inline]
    pub fn b2b_chain(self) -> u32 {
        self.0.b2b_chain()
    }

    #[inline]
    pub fn score(self) -> u64 {
        self.0.score()
    }

    #[inline]
    pub fn attack(self) -> u32 {
        self.0.attack()
    }
}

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
    fn advance(
        &self,
        state: Self::State,
        edge: ScoringExecutionEdge,
    ) -> Result<Self::State, ScoreCellTraversalError>;
    fn validate_terminal(&self, state: Self::State) -> Result<(), ScoreCellTraversalError>;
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
    for &edge in graph
        .edges(node)
        .ok_or(ScoreCellTraversalError::InvalidEvidence)?
    {
        let next_physical = projection.advance(physical_state, edge)?;
        let ScoredPrefix(next_score) = ScoredPrefix(score_state).advance(profile, path.len(), edge);
        let mut visit = |decision: HoldDecision, next: SupplyState| {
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
