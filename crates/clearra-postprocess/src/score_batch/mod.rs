mod b2b_execution_filter;
pub mod candidate_execution_aggregate;
mod compact_replay_language_domain;
mod exact_replay_language;
mod exact_scoring_execution_materializer;
mod execution_supply;
mod full_height_replay_language_domain;
mod full_height_score_cell_materializer;
mod replay_language_domain;
mod score_cell_traversal;
pub mod score_matrix;
mod t_spin_coverage_only_materializer;

pub use b2b_execution_filter::{
    BackToBackEdgePolicy, BackToBackExecutionFilter, BackToBackFilterError,
    BackToBackFilterMemoryProjection, BackToBackFilterMemoryReport, BeforeSpinEvidenceDecision,
};
pub use candidate_execution_aggregate::{CandidateExecution, CandidateExecutionAggregate};
// Profile types already accepted by the replay and B2B filters. Keep spin
// classification and score transitions inside post-processing.
pub use clearra_scoring::profile::{ScoreProfile, SpinProfileId};
pub use exact_replay_language::{
    ExactReplayGraphLocation, ExactReplayLanguageSession, FullHeightReplayLanguageSession,
};
#[cfg(feature = "stage-profiling")]
pub use exact_scoring_execution_materializer::ExactScoringExecutionProfile;
pub use exact_scoring_execution_materializer::{
    compact_score_cell_trace_identity, ExactReplayMaterializationError,
    ExactReplayMaterializationLimits, ExactReplayMaterializationReport, ExactScoreBands,
    ExactScoreCellMaterialization, ExactScoreCellMaterializationError,
    ExactScoreCellMemoryProjection, ExactScoreCellMemoryReport, ExactScoredExecution,
    ExactScoringExecutionCancelled, ExactScoringExecutionMaterialization,
    ExactScoringExecutionMaterializer, COMPACT_SCORE_CELL_TRACE_ID_BYTES,
};
pub use full_height_replay_language_domain::FullHeightCandidateExecution;
pub use full_height_score_cell_materializer::{
    FullHeightScoreCellError, FullHeightScoreCellMaterialization, FullHeightScoreCellMaterializer,
    FullHeightScoreCellMemoryProjection, PreparedFullHeightScoreCells,
};
pub use score_cell_traversal::ScoredPrefix;
pub use score_matrix::{
    ScoreCell, ScoreMatrix, ScoreMatrixMemoryGuardError, ScoreMatrixMemoryProjection,
    ScoreMatrixMemoryReport,
};
pub use t_spin_coverage_only_materializer::{
    CandidatePatternCoverage, SpinCoverageTarget, TSpinCoverageMaterializationError,
    TSpinCoverageMemoryProjection, TSpinCoverageMemoryReport, TSpinCoverageOnlyMaterialization,
    TSpinCoverageOnlyMaterializer,
};
