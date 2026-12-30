//! Clearra Forward Search Engine. Damage, REN, spin and guaranteed-field
//! discovery share queue, hold, reachable locks and movement state. Fixed
//! recovery stages consume inverse domains and verify the live boundary here.

/// Physical ten-column field used by forward movement and build discovery.
pub const FORWARD_BOARD_HEIGHT: u8 = 24;

mod board;
mod boundary_recovery;
mod boundary_recovery_pattern;
mod boundary_recovery_population;
mod cross_stage_catalog;
mod cross_stage_recovery;
mod parallel;
mod query;
mod reachability;
mod recovery_build;
mod result;
mod search;
mod t_spin_acceleration;

pub use boundary_recovery::{
    BoundaryRecoveryBagRoleError, BoundaryRecoveryBagRolePlan, BoundaryRecoveryError,
    BoundaryRecoveryQuery, BoundaryRecoveryReport, BoundaryRecoveryStatus, BoundaryRecoveryStep,
    EarlyPlacementPolicy, MAX_BOUNDARY_QUEUE_PIECES,
};
pub use boundary_recovery_pattern::{BoundaryRecoveryPatternError, BoundaryRecoveryPatternQuery};
pub use boundary_recovery_population::{
    search_boundary_recovery_population, BoundaryRecoveryPopulationError,
    BoundaryRecoveryPopulationLimits, BoundaryRecoveryPopulationReport,
};
pub use cross_stage_catalog::{
    CrossStageCatalog, CrossStageCatalogCompletion, CrossStageCatalogError, CrossStageCatalogQuery,
    CrossStageCatalogReport, CrossStageCatalogStatus, CrossStageCatalogWitness,
    CrossStageExecution,
};
pub use cross_stage_recovery::{
    CrossStageEarlyLimit, CrossStagePairReport, CrossStagePairStatus, CrossStageRecoveryQuery,
    CrossStageRole, CrossStageSearchError,
};
pub use parallel::{
    ForwardParallelBatch, ForwardParallelBatchPolicy, ForwardParallelCoordinator,
    ForwardParallelError, ForwardParallelProduce, ForwardParallelProgress, ForwardParallelResult,
    ForwardParallelWorker, ForwardParallelWorkerInitialization,
};
pub use query::{
    ForwardGuarantee, ForwardGuaranteeKind, ForwardLineClearPolicy, ForwardPieceSource,
    ForwardSearchMode, ForwardSearchQuery, ForwardSpinCategory, ForwardSpinLineRequirement,
    ForwardSpinTarget,
};
pub use result::{
    ForwardGuaranteeReport, ForwardPathStep, ForwardSearchOutcome, ForwardSearchReport,
    ForwardSpinGroup,
};
pub use search::{
    discover_guaranteed_fields, ForwardSearchAdvance, ForwardSearchError, ForwardSearchSession,
};

mod guarantee_options;

pub use recovery_build::{
    RecoveryBuildError, RecoveryBuildExample, RecoveryBuildFields, RecoveryBuildFixedQuery,
    RecoveryBuildFixedReport, RecoveryBuildParallelCoordinator, RecoveryBuildParallelError,
    RecoveryBuildParallelProduce, RecoveryBuildParallelProgress, RecoveryBuildParallelWorker,
    RecoveryBuildParallelWorkerInitialization, RecoveryBuildPopulation, RecoveryBuildQuery,
    RecoveryBuildSolution, RecoveryBuildStatus, RecoveryBuildStep, RecoveryChainStage,
};
