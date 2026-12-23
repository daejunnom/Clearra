//! Connected post-processing for buildable execution evidence.
//!
//! Search proves PC/buildability. This crate evaluates owned replay traces into
//! score cells while the search owns PC coverage.

pub mod pc_scoring;
pub mod score_batch;
mod score_profile_selection;

pub use score_profile_selection::{
    checked_score_profile_memory_projection, score_profile_with_memory_guard,
    ScoreProfileMemoryGuardError, ScoreProfileMemoryProjection, ScoreProfileMemoryReport,
};

pub use pc_scoring::{
    PcPostProcessCancelled, PcScoringMemoryGuardError, PcScoringMemoryProjection,
    PcScoringMemoryReport, PcScoringPostProcessInput, PcScoringPostProcessResult,
    PcScoringPostProcessor,
};
#[cfg(feature = "stage-profiling")]
pub use score_batch::ExactScoringExecutionProfile;
pub use score_batch::{
    BackToBackEdgePolicy, BackToBackExecutionFilter, BackToBackFilterError,
    BackToBackFilterMemoryProjection, BackToBackFilterMemoryReport, BeforeSpinEvidenceDecision,
    CandidateExecution, CandidateExecutionAggregate, CandidatePatternCoverage,
    ExactReplayGraphLocation, ExactReplayLanguageSession, ExactReplayMaterializationError,
    ExactReplayMaterializationLimits, ExactReplayMaterializationReport,
    ExactScoreCellMaterialization, ExactScoreCellMaterializationError,
    ExactScoreCellMemoryProjection, ExactScoreCellMemoryReport, ExactScoredExecution,
    ExactScoringExecutionCancelled, ExactScoringExecutionMaterialization,
    ExactScoringExecutionMaterializer, FullHeightCandidateExecution,
    FullHeightReplayLanguageSession, ScoreCell, ScoreMatrix, ScoreMatrixMemoryGuardError,
    ScoreMatrixMemoryProjection, ScoreMatrixMemoryReport, SpinCoverageTarget,
    TSpinCoverageMaterializationError, TSpinCoverageMemoryProjection, TSpinCoverageMemoryReport,
    TSpinCoverageOnlyMaterialization, TSpinCoverageOnlyMaterializer,
};
