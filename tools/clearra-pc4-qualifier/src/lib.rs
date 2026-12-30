//! Reusable, local-only data-product generation boundaries.
//!
//! Product search never links these routines into a hot path. The native CLI
//! exposes them only through explicit legal-board or reachability-pack
//! candidate-generation and bounded coverage-proof requests.

mod conditioned_local_candidate_validation;
mod legal_board_candidate_validation;

pub use conditioned_local_candidate_validation::{
    validate_conditioned_local_candidate_catalog, ConditionedLocalCandidateSummary,
};
pub use legal_board_candidate_validation::{
    validate_legal_board_candidate_catalog, LegalBoardCandidateSummary,
};

#[cfg(feature = "legal-board-assets")]
mod conditioned_local_coverage_proof;
#[cfg(feature = "legal-board-assets")]
mod conditioned_local_product_qualification;
#[cfg(feature = "legal-board-assets")]
mod conditioned_local_relation_generation;
#[cfg(feature = "legal-board-assets")]
mod conditioned_reachability_generation;
#[cfg(feature = "legal-board-assets")]
#[allow(dead_code)]
mod domain;
#[cfg(feature = "legal-board-assets")]
mod legal_board_generation;

#[cfg(feature = "legal-board-assets")]
pub use conditioned_local_candidate_validation::{
    verify_conditioned_local_cover_source, VerifiedBoundedLocalCover,
};
#[cfg(feature = "legal-board-assets")]
pub use conditioned_local_coverage_proof::{
    prove_conditioned_local_candidate_coverage, ConditionedLocalCoverageProofOptions,
};
#[cfg(feature = "legal-board-assets")]
pub use conditioned_local_product_qualification::{
    validate_v081_conditioned_source, verify_v081_conditioned_product_candidate,
    VerifiedV081ConditionedProductCandidate,
};
#[cfg(feature = "legal-board-assets")]
pub use conditioned_local_relation_generation::{
    generate_conditioned_local_relation, structurally_valid_conditioned_local_candidate,
    synthesize_bounded_local_relation_cover, ConditionedLocalRelationGenerationOptions,
};
#[cfg(feature = "legal-board-assets")]
pub use conditioned_reachability_generation::{
    generate_conditioned_reachability, ConditionedReachabilityGenerationOptions,
};
#[cfg(feature = "legal-board-assets")]
pub use legal_board_generation::{
    generate_legal_board, legal_board_source_chain_identity,
    verify_legal_board_candidate_source_chain, LegalBoardGenerationOptions,
};
