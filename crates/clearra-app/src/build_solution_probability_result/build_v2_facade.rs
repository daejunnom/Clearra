// SRP rationale: this module has one behavior-level change reason: executing admitted Build v2 requests and returning query-bound validated portfolio results.

//! App-owned execution seam for the first actual Build v2 vertical.
//!
//! The legacy `build-probability` command still owns its byte-compatible
//! response. This facade adds query-bound v2 results for cover and supplied evaluations.

use std::sync::Arc;

use crate::BuildPinnedDrawing;
use clearra_core_domain::execution_cancellation::ExecutionControl;
use clearra_core_domain::solution::{
    ExtendedTilingSolutionKey, StandardBoard64ColoredTilingIdentity,
};
use clearra_coverage::{
    cover::ExactMinimumCoverError,
    pattern::{pattern_bitset::PatternBitSet, weighted_pattern_set::WeightedPatternSet},
};
use clearra_objectives::policy::score_objective_policy::{
    ScoreProfileSelection, SpinProfileSelection,
};
use clearra_problem::{
    BuildProbabilityAggregation, BuildProbabilityQuery, BuildSolutionProbabilityPolicy,
    ProblemCompiler,
};
use clearra_supply::QueueObservationPolicy;

use crate::{
    app_services::AppCoreExecutorService,
    portfolio_alternative_store::{
        CoveragePortfolioAlternativeSet, CoveragePortfolioAlternativeSetPreparation,
    },
};

pub use super::{
    build_v2_options::{BuildObjective, BuildQueueKnowledge, BuildScoreProfile},
    build_v2_supplied_result::{
        BuildSuppliedCandidateCoverageV1, BuildSuppliedScoreWinnerV1,
        BuildSuppliedSolutionSetError, BuildSuppliedSolutionSetV1,
    },
};

use super::{
    build_v2_contract::{
        BuildSuppliedSolutionDocumentSnapshot, BuildSuppliedSolutionEvaluationContract,
        BuildSuppliedSolutionEvaluationQuerySnapshot, BuildSuppliedSolutionScoreQuerySnapshot,
        BuildTargetSearchQuerySnapshot, BuildV2QuerySnapshotError,
        ReportedBuildSuppliedSolutionEvaluationResultIdentity,
        ReportedBuildTargetSearchResultIdentity,
        ValidatedBuildSuppliedSolutionEvaluationResultAuthority,
        ValidatedBuildTargetSearchResultAuthority,
    },
    build_v2_options::{BuildExecutionSemantics, BuildV2OptionRequest},
    build_v2_result::{
        prepare_build_coverage_portfolio_v2_result_with_pins_and_memory_guard,
        BuildCoveragePortfolioResultError, BuildCoveragePortfolioV2Preparation,
        BuildCoveragePortfolioV2PreparationAdvance, BuildCoveragePortfolioV2Result,
    },
    build_v2_supplied_result::{
        validate_build_colored_replay_for_setup_score,
        validate_build_supplied_cover_percent_v1_result,
        validate_build_supplied_coverage_v1_result,
        validate_build_supplied_minimum_cover_v1_result, validate_build_supplied_score_v1_result,
        BuildCoverageOrdinals, BuildSuppliedCoverPercentV1Result, BuildSuppliedCoverageV1Result,
        BuildSuppliedMinimumCoverV1Result, BuildSuppliedScoreV1Result,
    },
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BuildCoverV2FacadeError {
    ObjectiveUnavailable,
    QueryNotPortfolioCapable,
    OptionsRejected {
        detail: String,
    },
    QueryCompileFailed {
        detail: String,
    },
    ExecutionFailed {
        detail: String,
    },
    ResultRejected {
        detail: String,
    },
    /// Guarded continuations must not allocate diagnostics after a rejected
    /// reservation while the source and merger owners are still retained.
    PreparationRejected {
        reason: &'static str,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BuildEvaluateMinimalsV1FacadeError {
    QueryNotPortfolioCapable,
    SuppliedInputDoesNotMatchQuery,
    PinnedCandidateInvalid,
    QuerySnapshotRejected { detail: String },
    QueryCompileFailed { detail: String },
    ExecutionFailed { detail: String },
    ResultRejected { detail: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BuildEvaluateCoverPercentV1FacadeError {
    QueryNotProbabilityCapable,
    SuppliedInputDoesNotMatchQuery,
    QuerySnapshotRejected { detail: String },
    QueryCompileFailed { detail: String },
    ExecutionFailed { detail: String },
    ResultRejected { detail: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BuildEvaluateCoverV1FacadeError {
    QueryNotCoverageCapable,
    SuppliedInputDoesNotMatchQuery,
    QuerySnapshotRejected { detail: String },
    QueryCompileFailed { detail: String },
    ExecutionFailed { detail: String },
    ResultRejected { detail: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BuildEvaluateScoreV1FacadeError {
    QueryNotScoreCapable,
    SuppliedInputDoesNotMatchQuery,
    QuerySnapshotRejected { detail: String },
    QueryCompileFailed { detail: String },
    ExecutionFailed { detail: String },
    ResultRejected { detail: String },
}

/// Complete producer-bound coverage evidence used by `setup.score` before its
/// score-only reduction. This is intentionally crate-private: public callers
/// receive the closed Setup score payload, never mutable coverage rows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SetupScoreCoverageEvidence {
    pub(crate) rows: Vec<PatternBitSet>,
    pub(crate) weights: WeightedPatternSet,
    pub(crate) ordinals: BuildCoverageOrdinals,
    pub(crate) required: PatternBitSet,
    pub(crate) union_probability: String,
}

impl BuildEvaluateCoverV1Request {
    /// One target has one placement universe, even for different colorings.
    /// Preserve each canonical identity's own validated row, including empty
    /// rows. Only normalization and the common replay are shared.
    pub(crate) fn execute_setup_score_coverage(
        self,
        executor: &AppCoreExecutorService,
        control: &ExecutionControl,
    ) -> Result<SetupScoreCoverageEvidence, BuildEvaluateCoverV1FacadeError> {
        let SuppliedCoverageExecution {
            query,
            authority,
            problem,
            result,
        } = run_supplied_coverage(
            self.query,
            &self.supplied,
            BuildSuppliedSolutionEvaluationContract::Cover,
            executor,
            control,
        )
        .map_err(|detail| BuildEvaluateCoverV1FacadeError::ExecutionFailed { detail })?;
        let (replay, ordinals) = validate_build_colored_replay_for_setup_score(
            &authority,
            &query,
            &self.supplied,
            &problem,
            &result,
        )
        .map_err(|error| BuildEvaluateCoverV1FacadeError::ResultRejected {
            detail: format!("replay:{error:?}"),
        })?;
        if replay.rows.len() != self.supplied.identities().len()
            || replay.pattern_count != replay.weights.len()
        {
            return Err(BuildEvaluateCoverV1FacadeError::ResultRejected {
                detail: "setup-score coverage row cardinality mismatch".to_owned(),
            });
        }
        Ok(SetupScoreCoverageEvidence {
            rows: replay.rows,
            weights: replay.weights,
            ordinals,
            required: replay.required,
            union_probability: replay.union_probability,
        })
    }

    pub(crate) fn checked_retained_capacity_bytes(&self) -> Option<u128> {
        self.query
            .checked_retained_capacity_bytes()?
            .checked_add(self.supplied.checked_retained_capacity_bytes()?)
    }

    pub(crate) fn setup_score_max_patterns(&self) -> usize {
        let query = self.query.core_query();
        let requested = query.execution_policy().max_patterns();
        let actual_upper = match query.remaining_queue() {
            clearra_pc_graph::request::PcQueueInput::FixedSequence(_) => 1,
            clearra_pc_graph::request::PcQueueInput::PatternExpression(expression) => {
                expression.pattern_count()
            }
            clearra_pc_graph::request::PcQueueInput::Standard7Bag => {
                let placed = query
                    .exact_pieces()
                    .unwrap_or_else(|| query.piece_window().max_pieces());
                let held = usize::from(query.allow_hold() && query.hold_state().piece().is_some());
                let source = query.supply_window_size().map_or_else(
                    || {
                        placed
                            .saturating_add(usize::from(query.allow_hold()))
                            .saturating_sub(held)
                    },
                    |window| window.source_pieces(),
                );
                (0..source)
                    .try_fold(1_usize, |count, index| count.checked_mul(7 - index % 7))
                    .unwrap_or(usize::MAX)
            }
            // These queue kinds are rejected by this finite Setup ingress.
            _ => requested,
        };
        if requested == 0 {
            actual_upper
        } else {
            actual_upper.min(requested)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuildCoverV2Request {
    query: BuildProbabilityQuery,
    objective: BuildObjective,
    pinned_candidate_keys: Vec<String>,
    pinned_colored_identities: Vec<StandardBoard64ColoredTilingIdentity>,
    pinned_extended_drawings: Vec<BuildPinnedDrawing>,
    expected_source_set_hash: Option<String>,
}

impl BuildCoverV2Request {
    pub fn new(
        query: BuildProbabilityQuery,
        objective: BuildObjective,
    ) -> Result<Self, BuildCoverV2FacadeError> {
        if !matches!(
            objective,
            BuildObjective::MinCover | BuildObjective::MaxProbabilityMinimum
        ) {
            return Err(BuildCoverV2FacadeError::ObjectiveUnavailable);
        }
        if query.aggregation() != BuildProbabilityAggregation::Buildability
            || query.finesse_metric().requested()
            || query.solution_probability_policy() != BuildSolutionProbabilityPolicy::Include
        {
            return Err(BuildCoverV2FacadeError::QueryNotPortfolioCapable);
        }
        validated_query_snapshot(&query, objective)?;
        Ok(Self {
            query,
            objective,
            pinned_candidate_keys: Vec::new(),
            pinned_colored_identities: Vec::new(),
            pinned_extended_drawings: Vec::new(),
            expected_source_set_hash: None,
        })
    }

    /// Pins are resolved only after the full Build producer has completed.
    /// The reducer must never treat a supplied subset as the candidate family.
    pub fn with_pinned_candidate_keys(mut self, keys: Vec<String>) -> Self {
        let mut seen = std::collections::BTreeSet::new();
        self.pinned_candidate_keys = keys
            .into_iter()
            .filter(|key| seen.insert(key.clone()))
            .collect();
        self
    }

    pub fn with_expected_source_set_hash(mut self, digest: String) -> Self {
        self.expected_source_set_hash = Some(digest);
        self
    }

    /// A colored document may merge touching copies of the same tetromino.
    /// Resolve it against the regenerated complete source, rejecting a drawing
    /// that has zero or multiple placement-level meanings.
    pub fn with_pinned_colored_identities(
        mut self,
        mut identities: Vec<StandardBoard64ColoredTilingIdentity>,
    ) -> Self {
        identities.sort_unstable();
        identities.dedup();
        self.pinned_colored_identities = identities;
        self.pinned_extended_drawings = Vec::new();
        self
    }

    pub fn with_pinned_drawings(mut self, mut drawings: Vec<BuildPinnedDrawing>) -> Self {
        if let Some(compact) = drawings
            .iter()
            .copied()
            .map(BuildPinnedDrawing::compact)
            .collect::<Option<Vec<_>>>()
        {
            return self.with_pinned_colored_identities(compact);
        }
        drawings.sort_unstable();
        drawings.dedup();
        self.pinned_extended_drawings = drawings;
        self.pinned_colored_identities = Vec::new();
        self
    }

    pub fn pinned_candidate_keys(&self) -> &[String] {
        &self.pinned_candidate_keys
    }

    pub fn pinned_colored_identities(&self) -> &[StandardBoard64ColoredTilingIdentity] {
        &self.pinned_colored_identities
    }

    pub(crate) fn checked_retained_capacity_bytes(&self) -> Option<u128> {
        let mut bytes = self
            .query
            .checked_retained_capacity_bytes()?
            .checked_add(
                (self.pinned_candidate_keys.capacity() as u128)
                    .checked_mul(core::mem::size_of::<String>() as u128)?,
            )?
            .checked_add(
                self.expected_source_set_hash
                    .as_ref()
                    .map_or(0, |digest| digest.capacity() as u128),
            )?
            .checked_add(
                (self.pinned_colored_identities.capacity() as u128).checked_mul(
                    core::mem::size_of::<StandardBoard64ColoredTilingIdentity>() as u128,
                )?,
            )?
            .checked_add(
                (self.pinned_extended_drawings.capacity() as u128)
                    .checked_mul(core::mem::size_of::<BuildPinnedDrawing>() as u128)?,
            )?;
        for key in &self.pinned_candidate_keys {
            bytes = bytes.checked_add(key.capacity() as u128)?;
        }
        Some(bytes)
    }

    pub const fn query(&self) -> &BuildProbabilityQuery {
        &self.query
    }

    pub const fn objective(&self) -> BuildObjective {
        self.objective
    }

    pub fn execute(
        self,
        executor: &AppCoreExecutorService,
        control: &ExecutionControl,
    ) -> Result<BuildCoveragePortfolioV2, BuildCoverV2FacadeError> {
        let problem =
            ProblemCompiler::compile_scenario_pc(self.query.core_query()).map_err(|error| {
                BuildCoverV2FacadeError::QueryCompileFailed {
                    detail: format!("{error:?}"),
                }
            })?;
        let result = executor
            .execute_build_probability_with_control(
                &problem,
                self.query.field(),
                self.query.aggregation(),
                self.query.finesse_request().clone(),
                self.query.solution_probability_policy(),
                control,
            )
            .map_err(|error| BuildCoverV2FacadeError::ExecutionFailed {
                detail: format!("{error:?}"),
            })?;

        self.prepare_from_result(&result, &problem, &mut |_| Ok(()))?
            .complete(&mut || control.is_cancelled())
    }

    /// Reuses the same query-bound reducer for native completion and the
    /// browser's bounded, cancellable parallel exact-cover continuation.
    pub(crate) fn prepare_from_result(
        self,
        result: &clearra_core_executor::CoreExecutionResult,
        expected_problem: &clearra_problem::SearchProblem,
        guard: &mut impl FnMut(u128) -> Result<(), ExactMinimumCoverError>,
    ) -> Result<BuildCoverV2Preparation, BuildCoverV2FacadeError> {
        let retained_overflow = || BuildCoverV2FacadeError::PreparationRejected {
            reason: "retained-capacity-overflow",
        };
        let request_bytes = (core::mem::size_of::<Self>() as u128)
            .checked_add(
                self.checked_retained_capacity_bytes()
                    .ok_or_else(retained_overflow)?,
            )
            .ok_or_else(retained_overflow)?;
        guard(request_bytes).map_err(|_| BuildCoverV2FacadeError::PreparationRejected {
            reason: "memory-guard-rejected",
        })?;
        let mut pinned_candidate_keys = self.pinned_candidate_keys;
        // The two representations are mutually exclusive.
        let pin_count = self
            .pinned_colored_identities
            .len()
            .max(self.pinned_extended_drawings.len());
        if pin_count > 0 {
            let extended = self.query.field().height() > 6;
            if !pinned_candidate_keys.is_empty()
                || (extended && result.normalized_identity_count() != 0)
                || (!extended
                    && result.normalized_solution_keys().len()
                        != result.normalized_identity_count())
            {
                return Err(BuildCoverV2FacadeError::PreparationRejected {
                    reason: "pinned-source-selection-conflict",
                });
            }
            let requested_headers = (pin_count as u128)
                .checked_mul(core::mem::size_of::<String>() as u128)
                .ok_or_else(retained_overflow)?;
            guard(
                request_bytes
                    .checked_add(requested_headers)
                    .ok_or_else(retained_overflow)?,
            )
            .map_err(|_| BuildCoverV2FacadeError::PreparationRejected {
                reason: "memory-guard-rejected",
            })?;
            pinned_candidate_keys
                .try_reserve_exact(pin_count)
                .map_err(|_| BuildCoverV2FacadeError::PreparationRejected {
                    reason: "pinned-key-allocation-failed",
                })?;
            let actual_headers = (pinned_candidate_keys.capacity() as u128)
                .checked_mul(core::mem::size_of::<String>() as u128)
                .ok_or_else(retained_overflow)?;
            let mut copied_key_bytes = 0_u128;
            // Resolve every requested drawing in one pass. Extended Build has
            // CTK2 keys but no parallel Board64 identity array. Never truncate
            // a placement to its low word or reconstruct a source key.
            pinned_candidate_keys.resize_with(pin_count, String::new);
            for (index, key) in result.normalized_solution_keys().iter().enumerate() {
                let slot = if extended {
                    let key = ExtendedTilingSolutionKey::parse_canonical(key)
                        .ok()
                        .filter(|key| key.height() == self.query.field().height())
                        .ok_or(BuildCoverV2FacadeError::PreparationRejected {
                            reason: "pinned-source-selection-conflict",
                        })?;
                    let drawing = BuildPinnedDrawing::from_extended(key);
                    if self.pinned_extended_drawings.is_empty() {
                        drawing.compact().and_then(|identity| {
                            self.pinned_colored_identities.binary_search(&identity).ok()
                        })
                    } else {
                        self.pinned_extended_drawings.binary_search(&drawing).ok()
                    }
                } else {
                    let identity =
                        StandardBoard64ColoredTilingIdentity::from_standard_board64_identity(
                            result.normalized_solution_identities()[index],
                        );
                    self.pinned_colored_identities.binary_search(&identity).ok()
                };
                let Some(slot) = slot else {
                    continue;
                };
                if !pinned_candidate_keys[slot].is_empty() {
                    return Err(BuildCoverV2FacadeError::PreparationRejected {
                        reason: "pinned-drawing-ambiguous",
                    });
                }
                copied_key_bytes = copied_key_bytes
                    .checked_add(key.len() as u128)
                    .ok_or_else(retained_overflow)?;
                guard(
                    request_bytes
                        .checked_add(actual_headers)
                        .and_then(|bytes| bytes.checked_add(copied_key_bytes))
                        .ok_or_else(retained_overflow)?,
                )
                .map_err(|_| BuildCoverV2FacadeError::PreparationRejected {
                    reason: "memory-guard-rejected",
                })?;
                pinned_candidate_keys[slot] = key.clone();
            }
            if pinned_candidate_keys.iter().any(String::is_empty) {
                return Err(BuildCoverV2FacadeError::PreparationRejected {
                    reason: "pinned-drawing-not-in-source",
                });
            }
        }
        let snapshot =
            validated_owned_query_snapshot(self.query, self.objective).map_err(|_| {
                BuildCoverV2FacadeError::PreparationRejected {
                    reason: "query-options-rejected",
                }
            })?;
        let contract = snapshot.contract();
        let authority = ValidatedBuildTargetSearchResultAuthority::validate(
            snapshot,
            ReportedBuildTargetSearchResultIdentity::new(
                contract.capability_id(),
                contract.problem_contract_id(),
                contract.input_schema_id(),
                contract.result_contract_id(),
            ),
        )
        .map_err(|_| BuildCoverV2FacadeError::PreparationRejected {
            reason: "result-identity-rejected",
        })?;
        let inner = prepare_build_coverage_portfolio_v2_result_with_pins_and_memory_guard(
            authority,
            result,
            expected_problem,
            pinned_candidate_keys,
            self.expected_source_set_hash.as_deref(),
            guard,
        )
        .map_err(|error| BuildCoverV2FacadeError::PreparationRejected {
            reason: match error {
                BuildCoveragePortfolioResultError::SourceSetHashMismatch => {
                    "source-set-hash-mismatch"
                }
                BuildCoveragePortfolioResultError::PinnedCandidateInvalid => {
                    "pinned-candidate-invalid"
                }
                _ => "source-evidence-rejected",
            },
        })?;
        Ok(BuildCoverV2Preparation { inner })
    }
}

pub(crate) struct BuildCoverV2Preparation {
    inner: BuildCoveragePortfolioV2Preparation,
}

// Terminal ownership moves once; keep its existing inline memory accounting.
#[allow(clippy::large_enum_variant)]
pub(crate) enum BuildCoverV2PreparationAdvance {
    Pending { work_steps: u64 },
    Completed(BuildCoveragePortfolioV2),
    Cancelled { work_steps: u64 },
}

impl BuildCoverV2Preparation {
    pub(crate) fn parallel_work(&self) -> &CoveragePortfolioAlternativeSetPreparation {
        self.inner.parallel_work()
    }

    pub(crate) fn parallel_work_mut(&mut self) -> &mut CoveragePortfolioAlternativeSetPreparation {
        self.inner.parallel_work_mut()
    }

    pub(crate) fn checked_retained_capacity_bytes(&self) -> Option<u128> {
        self.inner.checked_retained_capacity_bytes()
    }

    pub(crate) fn advance_with_memory_guard(
        &mut self,
        work: u64,
        guard: &mut impl FnMut(u128) -> Result<(), ExactMinimumCoverError>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<BuildCoverV2PreparationAdvance, BuildCoverV2FacadeError> {
        let result = self
            .inner
            .advance_with_memory_guard(work, guard, cancelled)
            .map_err(|_| BuildCoverV2FacadeError::PreparationRejected {
                reason: "continuation-rejected",
            })?;
        Ok(match result {
            BuildCoveragePortfolioV2PreparationAdvance::Pending { work_steps } => {
                BuildCoverV2PreparationAdvance::Pending { work_steps }
            }
            BuildCoveragePortfolioV2PreparationAdvance::Cancelled { work_steps } => {
                BuildCoverV2PreparationAdvance::Cancelled { work_steps }
            }
            BuildCoveragePortfolioV2PreparationAdvance::Completed(result) => {
                BuildCoverV2PreparationAdvance::Completed(BuildCoveragePortfolioV2 { result })
            }
        })
    }

    fn complete(
        self,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<BuildCoveragePortfolioV2, BuildCoverV2FacadeError> {
        self.inner
            .complete(cancelled)
            .map(|result| BuildCoveragePortfolioV2 { result })
            .map_err(|error| BuildCoverV2FacadeError::ResultRejected {
                detail: format!("evidence:{error:?}"),
            })
    }
}

/// Fully bound request for the actual `build.evaluate.minimals` vertical.
///
/// The supplied colored identities do not become candidates by declaration.
/// Execution installs them as an allow-list on the real Build producer, which
/// must rediscover each retained solution through geometry and buildability
/// replay before its coverage row is eligible for the exact reducer.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildEvaluateMinimalsV1Request {
    query: BuildProbabilityQuery,
    supplied: BuildSuppliedSolutionSetV1,
    pinned_candidate_keys: Vec<String>,
}

impl BuildEvaluateMinimalsV1Request {
    pub fn new(
        query: BuildProbabilityQuery,
        supplied: BuildSuppliedSolutionSetV1,
    ) -> Result<Self, BuildEvaluateMinimalsV1FacadeError> {
        if query.aggregation() != BuildProbabilityAggregation::Buildability
            || query.finesse_metric().requested()
            || query.solution_probability_policy() != BuildSolutionProbabilityPolicy::Include
        {
            return Err(BuildEvaluateMinimalsV1FacadeError::QueryNotPortfolioCapable);
        }
        if !supplied.matches_query(&query) {
            return Err(BuildEvaluateMinimalsV1FacadeError::SuppliedInputDoesNotMatchQuery);
        }
        validated_supplied_minimals_snapshot(&query, &supplied)?;
        Ok(Self {
            query,
            supplied,
            pinned_candidate_keys: Vec::new(),
        })
    }

    pub fn with_pinned_candidate_keys(
        mut self,
        mut keys: Vec<String>,
    ) -> Result<Self, BuildEvaluateMinimalsV1FacadeError> {
        let mut seen = std::collections::BTreeSet::new();
        keys.retain(|key| seen.insert(key.clone()));
        if keys
            .iter()
            .any(|key| !self.supplied.candidate_keys().contains(key))
        {
            return Err(BuildEvaluateMinimalsV1FacadeError::PinnedCandidateInvalid);
        }
        self.pinned_candidate_keys = keys;
        Ok(self)
    }

    pub fn pinned_candidate_keys(&self) -> &[String] {
        &self.pinned_candidate_keys
    }

    pub const fn query(&self) -> &BuildProbabilityQuery {
        &self.query
    }

    pub const fn supplied(&self) -> &BuildSuppliedSolutionSetV1 {
        &self.supplied
    }

    pub fn execute(
        self,
        executor: &AppCoreExecutorService,
        control: &ExecutionControl,
    ) -> Result<BuildSuppliedMinimumCoverV1, BuildEvaluateMinimalsV1FacadeError> {
        let query = self
            .query
            .with_allowed_colored_solution_identities(self.supplied.identities().iter().copied());
        let snapshot = validated_supplied_minimals_snapshot(&query, &self.supplied)?;
        let contract = snapshot.contract();
        let authority = ValidatedBuildSuppliedSolutionEvaluationResultAuthority::validate(
            snapshot,
            ReportedBuildSuppliedSolutionEvaluationResultIdentity::new(
                contract.capability_id(),
                contract.problem_contract_id(),
                contract.input_schema_id(),
                contract.result_contract_id(),
            ),
        )
        .map_err(|error| BuildEvaluateMinimalsV1FacadeError::ResultRejected {
            detail: format!("identity:{error:?}"),
        })?;
        let problem =
            ProblemCompiler::compile_scenario_pc(query.core_query()).map_err(|error| {
                BuildEvaluateMinimalsV1FacadeError::QueryCompileFailed {
                    detail: format!("{error:?}"),
                }
            })?;
        let result = executor
            .execute_build_probability_with_control(
                &problem,
                query.field(),
                query.aggregation(),
                query.finesse_request().clone(),
                query.solution_probability_policy(),
                control,
            )
            .map_err(
                |error| BuildEvaluateMinimalsV1FacadeError::ExecutionFailed {
                    detail: format!("{error:?}"),
                },
            )?;
        let result = validate_build_supplied_minimum_cover_v1_result(
            authority,
            &query,
            &self.supplied,
            &problem,
            &result,
            &self.pinned_candidate_keys,
        )
        .map_err(|error| BuildEvaluateMinimalsV1FacadeError::ResultRejected {
            detail: format!("evidence:{error:?}"),
        })?;
        Ok(BuildSuppliedMinimumCoverV1 { result })
    }
}

/// Public finite descriptor for one replay-validated supplied-solution
/// minimum-cover result. Tie alternatives retain the same immutable shared
/// owner consumed by the product pager seam.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildSuppliedMinimumCoverV1 {
    result: BuildSuppliedMinimumCoverV1Result,
}

impl BuildSuppliedMinimumCoverV1 {
    pub fn contract_id(&self) -> &'static str {
        self.result.contract_id()
    }

    pub fn replay_basis(&self) -> &'static str {
        self.result.replay_basis()
    }

    pub fn input_identity_sha256(&self) -> &str {
        self.result.input_identity_sha256()
    }

    pub fn source_candidate_count(&self) -> usize {
        self.result.source_candidate_count()
    }

    pub fn reachable_candidate_count(&self) -> usize {
        self.result.reachable_candidate_count()
    }

    pub fn selected_candidate_count(&self) -> usize {
        self.result.selected_candidate_count()
    }

    pub fn pattern_count(&self) -> usize {
        self.result.pattern_count()
    }

    pub fn required_pattern_count(&self) -> usize {
        self.result.required_pattern_count()
    }

    pub fn union_probability(&self) -> &str {
        self.result.union_probability()
    }

    pub fn canonical_candidate_keys(&self) -> &[String] {
        self.result.canonical_candidate_keys()
    }

    pub fn pinned_candidate_keys(&self) -> &[String] {
        self.result.pinned_candidate_keys()
    }

    pub fn completeness(&self) -> BuildSuppliedReplayCompleteness {
        let evidence = self.result.completeness();
        BuildSuppliedReplayCompleteness {
            input_identity_bound: evidence.input_identity_bound(),
            producer_filter_bound: evidence.producer_filter_bound(),
            buildability_replay_complete: evidence.buildability_replay_complete(),
            coverage_rows_complete: evidence.coverage_rows_complete(),
            probability_weights_complete: evidence.probability_weights_complete(),
            exact_minimum_proven: evidence.exact_minimum_proven(),
        }
    }

    pub fn portfolio_alternative_owner(&self) -> Option<&Arc<CoveragePortfolioAlternativeSet>> {
        self.result.portfolio_alternative_owner()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BuildSuppliedReplayCompleteness {
    input_identity_bound: bool,
    producer_filter_bound: bool,
    buildability_replay_complete: bool,
    coverage_rows_complete: bool,
    probability_weights_complete: bool,
    exact_minimum_proven: bool,
}

impl BuildSuppliedReplayCompleteness {
    pub const fn input_identity_bound(self) -> bool {
        self.input_identity_bound
    }

    pub const fn producer_filter_bound(self) -> bool {
        self.producer_filter_bound
    }

    pub const fn buildability_replay_complete(self) -> bool {
        self.buildability_replay_complete
    }

    pub const fn coverage_rows_complete(self) -> bool {
        self.coverage_rows_complete
    }

    pub const fn probability_weights_complete(self) -> bool {
        self.probability_weights_complete
    }

    pub const fn exact_minimum_proven(self) -> bool {
        self.exact_minimum_proven
    }

    pub const fn complete(self) -> bool {
        self.input_identity_bound
            && self.producer_filter_bound
            && self.buildability_replay_complete
            && self.coverage_rows_complete
            && self.probability_weights_complete
            && self.exact_minimum_proven
    }
}

/// Query-bound default-`unique` execution seam for
/// `build.evaluate.cover-percent`. Probability is computed from the OR union
/// of replay-validated coverage rows; candidate probabilities are never
/// summed.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildEvaluateCoverPercentV1Request {
    query: BuildProbabilityQuery,
    supplied: BuildSuppliedSolutionSetV1,
}

impl BuildEvaluateCoverPercentV1Request {
    pub fn new(
        query: BuildProbabilityQuery,
        supplied: BuildSuppliedSolutionSetV1,
    ) -> Result<Self, BuildEvaluateCoverPercentV1FacadeError> {
        if query.aggregation() != BuildProbabilityAggregation::Buildability
            || query.finesse_metric().requested()
            || query.solution_probability_policy() != BuildSolutionProbabilityPolicy::Include
        {
            return Err(BuildEvaluateCoverPercentV1FacadeError::QueryNotProbabilityCapable);
        }
        if !supplied.matches_query(&query) {
            return Err(BuildEvaluateCoverPercentV1FacadeError::SuppliedInputDoesNotMatchQuery);
        }
        validated_supplied_cover_percent_snapshot(&query, &supplied)?;
        Ok(Self { query, supplied })
    }

    pub fn execute(
        self,
        executor: &AppCoreExecutorService,
        control: &ExecutionControl,
    ) -> Result<BuildSuppliedCoverPercentV1, BuildEvaluateCoverPercentV1FacadeError> {
        let query = self
            .query
            .with_allowed_colored_solution_identities(self.supplied.identities().iter().copied());
        let snapshot = validated_supplied_cover_percent_snapshot(&query, &self.supplied)?;
        let contract = snapshot.contract();
        let authority = ValidatedBuildSuppliedSolutionEvaluationResultAuthority::validate(
            snapshot,
            ReportedBuildSuppliedSolutionEvaluationResultIdentity::new(
                contract.capability_id(),
                contract.problem_contract_id(),
                contract.input_schema_id(),
                contract.result_contract_id(),
            ),
        )
        .map_err(
            |error| BuildEvaluateCoverPercentV1FacadeError::ResultRejected {
                detail: format!("identity:{error:?}"),
            },
        )?;
        let problem =
            ProblemCompiler::compile_scenario_pc(query.core_query()).map_err(|error| {
                BuildEvaluateCoverPercentV1FacadeError::QueryCompileFailed {
                    detail: format!("{error:?}"),
                }
            })?;
        let result = executor
            .execute_build_probability_with_control(
                &problem,
                query.field(),
                query.aggregation(),
                query.finesse_request().clone(),
                query.solution_probability_policy(),
                control,
            )
            .map_err(
                |error| BuildEvaluateCoverPercentV1FacadeError::ExecutionFailed {
                    detail: format!("{error:?}"),
                },
            )?;
        let result = validate_build_supplied_cover_percent_v1_result(
            authority,
            &query,
            &self.supplied,
            &problem,
            &result,
        )
        .map_err(
            |error| BuildEvaluateCoverPercentV1FacadeError::ResultRejected {
                detail: format!("evidence:{error:?}"),
            },
        )?;
        Ok(BuildSuppliedCoverPercentV1 { result })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuildSuppliedCoverPercentV1 {
    result: BuildSuppliedCoverPercentV1Result,
}

impl BuildSuppliedCoverPercentV1 {
    pub fn contract_id(&self) -> &'static str {
        self.result.contract_id()
    }

    pub fn replay_basis(&self) -> &'static str {
        self.result.replay_basis()
    }

    pub fn input_identity_sha256(&self) -> &str {
        self.result.input_identity_sha256()
    }

    pub fn evaluation_identity_sha256(&self) -> &str {
        self.result.evaluation_identity_sha256()
    }

    pub fn source_candidate_count(&self) -> usize {
        self.result.source_candidate_count()
    }

    pub fn reachable_candidate_count(&self) -> usize {
        self.result.reachable_candidate_count()
    }

    pub fn pattern_count(&self) -> usize {
        self.result.pattern_count()
    }

    pub fn covered_pattern_count(&self) -> usize {
        self.result.covered_pattern_count()
    }

    pub fn union_probability(&self) -> &str {
        self.result.union_probability()
    }

    pub fn completeness(&self) -> BuildSuppliedProbabilityCompleteness {
        let evidence = self.result.completeness();
        BuildSuppliedProbabilityCompleteness {
            input_identity_bound: evidence.input_identity_bound(),
            producer_filter_bound: evidence.producer_filter_bound(),
            buildability_replay_complete: evidence.buildability_replay_complete(),
            coverage_rows_complete: evidence.coverage_rows_complete(),
            probability_weights_complete: evidence.probability_weights_complete(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BuildSuppliedProbabilityCompleteness {
    input_identity_bound: bool,
    producer_filter_bound: bool,
    buildability_replay_complete: bool,
    coverage_rows_complete: bool,
    probability_weights_complete: bool,
}

impl BuildSuppliedProbabilityCompleteness {
    pub const fn input_identity_bound(self) -> bool {
        self.input_identity_bound
    }

    pub const fn producer_filter_bound(self) -> bool {
        self.producer_filter_bound
    }

    pub const fn buildability_replay_complete(self) -> bool {
        self.buildability_replay_complete
    }

    pub const fn coverage_rows_complete(self) -> bool {
        self.coverage_rows_complete
    }

    pub const fn probability_weights_complete(self) -> bool {
        self.probability_weights_complete
    }

    pub const fn complete(self) -> bool {
        self.input_identity_bound
            && self.producer_filter_bound
            && self.buildability_replay_complete
            && self.coverage_rows_complete
            && self.probability_weights_complete
    }
}

/// Actual supplied-solution coverage replay. Every public row is rediscovered
/// by the Build producer; merely appearing in the input document is never
/// sufficient to make a candidate reachable.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildEvaluateCoverV1Request {
    query: BuildProbabilityQuery,
    supplied: BuildSuppliedSolutionSetV1,
}

impl BuildEvaluateCoverV1Request {
    pub fn new(
        query: BuildProbabilityQuery,
        supplied: BuildSuppliedSolutionSetV1,
    ) -> Result<Self, BuildEvaluateCoverV1FacadeError> {
        validate_supplied_coverage_query(&query, &supplied)?;
        validated_supplied_coverage_snapshot(
            &query,
            &supplied,
            BuildSuppliedSolutionEvaluationContract::Cover,
        )
        .map_err(|detail| BuildEvaluateCoverV1FacadeError::QuerySnapshotRejected { detail })?;
        Ok(Self { query, supplied })
    }

    pub fn execute(
        self,
        executor: &AppCoreExecutorService,
        control: &ExecutionControl,
    ) -> Result<BuildSuppliedCoverageV1, BuildEvaluateCoverV1FacadeError> {
        execute_supplied_coverage(
            self.query,
            self.supplied,
            BuildSuppliedSolutionEvaluationContract::Cover,
            executor,
            control,
        )
        .map(|result| BuildSuppliedCoverageV1 { result })
        .map_err(|detail| BuildEvaluateCoverV1FacadeError::ResultRejected { detail })
    }
}

/// Actual B2B-preserving supplied-solution coverage replay. The T-spin B2B
/// execution constraint is compiled into the query and materialized before
/// coverage rows become public.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildEvaluateB2bCoverV1Request {
    query: BuildProbabilityQuery,
    supplied: BuildSuppliedSolutionSetV1,
}

impl BuildEvaluateB2bCoverV1Request {
    pub fn new(
        query: BuildProbabilityQuery,
        supplied: BuildSuppliedSolutionSetV1,
    ) -> Result<Self, BuildEvaluateCoverV1FacadeError> {
        validate_supplied_coverage_query(&query, &supplied)?;
        let query = query.with_back_to_back_preservation(SpinProfileSelection::TSpins);
        validated_supplied_coverage_snapshot(
            &query,
            &supplied,
            BuildSuppliedSolutionEvaluationContract::B2bCover,
        )
        .map_err(|detail| BuildEvaluateCoverV1FacadeError::QuerySnapshotRejected { detail })?;
        Ok(Self { query, supplied })
    }

    pub fn execute(
        self,
        executor: &AppCoreExecutorService,
        control: &ExecutionControl,
    ) -> Result<BuildSuppliedCoverageV1, BuildEvaluateCoverV1FacadeError> {
        execute_supplied_coverage(
            self.query,
            self.supplied,
            BuildSuppliedSolutionEvaluationContract::B2bCover,
            executor,
            control,
        )
        .map(|result| BuildSuppliedCoverageV1 { result })
        .map_err(|detail| BuildEvaluateCoverV1FacadeError::ResultRejected { detail })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuildSuppliedCoverageV1 {
    result: BuildSuppliedCoverageV1Result,
}

impl BuildSuppliedCoverageV1 {
    pub fn contract_id(&self) -> &'static str {
        self.result.contract_id()
    }

    pub fn input_identity_sha256(&self) -> &str {
        self.result.input_identity_sha256()
    }

    pub fn evaluation_identity_sha256(&self) -> &str {
        self.result.evaluation_identity_sha256()
    }

    pub fn source_candidate_count(&self) -> usize {
        self.result.source_candidate_count()
    }

    pub fn reachable_candidate_count(&self) -> usize {
        self.result.reachable_candidate_count()
    }

    pub fn pattern_count(&self) -> usize {
        self.result.pattern_count()
    }

    pub fn covered_pattern_count(&self) -> usize {
        self.result.covered_pattern_count()
    }

    pub fn union_probability(&self) -> &str {
        self.result.union_probability()
    }

    pub fn b2b_preservation_required(&self) -> bool {
        self.result.b2b_preservation_required()
    }

    pub fn candidates(&self) -> &[BuildSuppliedCandidateCoverageV1] {
        self.result.candidates()
    }

    pub fn completeness(&self) -> BuildSuppliedProbabilityCompleteness {
        let evidence = self.result.completeness();
        BuildSuppliedProbabilityCompleteness {
            input_identity_bound: evidence.input_identity_bound(),
            producer_filter_bound: evidence.producer_filter_bound(),
            buildability_replay_complete: evidence.buildability_replay_complete(),
            coverage_rows_complete: evidence.coverage_rows_complete(),
            probability_weights_complete: evidence.probability_weights_complete(),
        }
    }
}

/// B-option maximum-score cover over actual supplied-solution replay. Score is
/// the only eligibility/equality relation. Attack belongs solely to the
/// canonical equal-score trace retained for display.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildEvaluateScoreV1Request {
    query: BuildProbabilityQuery,
    supplied: BuildSuppliedSolutionSetV1,
    score_profile: BuildScoreProfile,
    initial_b2b: u16,
}

/// Internal request-profile authority shared by the Build v2 facades.  Every
/// family retains the same typed Build query that is executed, so profile
/// selection can be derived from that query instead of being reconstructed
/// from frontend text or result metadata.
pub(crate) trait BuildV2RequestProfileQuery {
    fn request_profile_query(&self) -> &BuildProbabilityQuery;
}

macro_rules! impl_direct_request_profile_query {
    ($($request:ty),+ $(,)?) => {
        $(
            impl BuildV2RequestProfileQuery for $request {
                fn request_profile_query(&self) -> &BuildProbabilityQuery {
                    &self.query
                }
            }
        )+
    };
}

impl_direct_request_profile_query!(
    BuildCoverV2Request,
    BuildEvaluateMinimalsV1Request,
    BuildEvaluateCoverPercentV1Request,
    BuildEvaluateCoverV1Request,
    BuildEvaluateB2bCoverV1Request,
    BuildEvaluateScoreV1Request,
);

impl BuildEvaluateScoreV1Request {
    pub fn new(
        query: BuildProbabilityQuery,
        supplied: BuildSuppliedSolutionSetV1,
        score_profile: BuildScoreProfile,
        initial_b2b: u16,
    ) -> Result<Self, BuildEvaluateScoreV1FacadeError> {
        if query.aggregation() != BuildProbabilityAggregation::Buildability
            || query.finesse_metric().requested()
            || query.solution_probability_policy() != BuildSolutionProbabilityPolicy::Include
        {
            return Err(BuildEvaluateScoreV1FacadeError::QueryNotScoreCapable);
        }
        if !supplied.matches_query(&query) {
            return Err(BuildEvaluateScoreV1FacadeError::SuppliedInputDoesNotMatchQuery);
        }
        let query = query.with_score_summary(score_profile_selection(score_profile), initial_b2b);
        validated_supplied_score_snapshot(&query, &supplied, score_profile, initial_b2b)
            .map_err(|detail| BuildEvaluateScoreV1FacadeError::QuerySnapshotRejected { detail })?;
        Ok(Self {
            query,
            supplied,
            score_profile,
            initial_b2b,
        })
    }

    pub fn execute(
        self,
        executor: &AppCoreExecutorService,
        control: &ExecutionControl,
    ) -> Result<BuildSuppliedScoreV1, BuildEvaluateScoreV1FacadeError> {
        let query = self
            .query
            .with_allowed_colored_solution_identities(self.supplied.identities().iter().copied());
        let snapshot = validated_supplied_score_snapshot(
            &query,
            &self.supplied,
            self.score_profile,
            self.initial_b2b,
        )
        .map_err(|detail| BuildEvaluateScoreV1FacadeError::QuerySnapshotRejected { detail })?;
        let contract = snapshot.contract();
        let authority = ValidatedBuildSuppliedSolutionEvaluationResultAuthority::validate(
            snapshot,
            ReportedBuildSuppliedSolutionEvaluationResultIdentity::new(
                contract.capability_id(),
                contract.problem_contract_id(),
                contract.input_schema_id(),
                contract.result_contract_id(),
            ),
        )
        .map_err(|error| BuildEvaluateScoreV1FacadeError::ResultRejected {
            detail: format!("identity:{error:?}"),
        })?;
        let problem =
            ProblemCompiler::compile_scenario_pc(query.core_query()).map_err(|error| {
                BuildEvaluateScoreV1FacadeError::QueryCompileFailed {
                    detail: format!("{error:?}"),
                }
            })?;
        let (result, derivation) = executor
            .execute_build_probability_with_score_derivation_with_control(
                &problem,
                query.field(),
                query.aggregation(),
                query.finesse_request().clone(),
                query.solution_probability_policy(),
                control,
            )
            .map_err(|error| BuildEvaluateScoreV1FacadeError::ExecutionFailed {
                detail: format!("{error:?}"),
            })?;
        let result = validate_build_supplied_score_v1_result(
            authority,
            &query,
            &self.supplied,
            &problem,
            &result,
            &derivation,
        )
        .map_err(|error| BuildEvaluateScoreV1FacadeError::ResultRejected {
            detail: format!("evidence:{error:?}"),
        })?;
        Ok(BuildSuppliedScoreV1 { result })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuildSuppliedScoreV1 {
    result: BuildSuppliedScoreV1Result,
}

impl BuildSuppliedScoreV1 {
    pub fn contract_id(&self) -> &'static str {
        self.result.contract_id()
    }

    pub fn input_identity_sha256(&self) -> &str {
        self.result.input_identity_sha256()
    }

    pub fn score_profile(&self) -> &str {
        self.result.score_profile()
    }

    pub fn initial_b2b(&self) -> u16 {
        self.result.initial_b2b()
    }

    pub fn score_accuracy(&self) -> &'static str {
        "basic-approximation"
    }

    pub fn profile_specific_exact(&self) -> bool {
        false
    }

    pub fn score_equality_basis(&self) -> &'static str {
        "score-only"
    }

    pub fn informational_attack_basis(&self) -> &'static str {
        "canonical-equal-score-trace"
    }

    pub fn source_candidate_count(&self) -> usize {
        self.result.source_candidate_count()
    }

    pub fn reachable_candidate_count(&self) -> usize {
        self.result.reachable_candidate_count()
    }

    pub fn selected_candidate_count(&self) -> usize {
        self.result.selected_candidate_count()
    }

    pub fn pattern_count(&self) -> usize {
        self.result.pattern_count()
    }

    pub fn required_pattern_count(&self) -> usize {
        self.result.required_pattern_count()
    }

    pub fn canonical_candidate_keys(&self) -> &[String] {
        self.result.canonical_candidate_keys()
    }

    pub fn winners(&self) -> &[BuildSuppliedScoreWinnerV1] {
        self.result.winners()
    }

    pub fn portfolio_alternative_owner(&self) -> Option<&Arc<CoveragePortfolioAlternativeSet>> {
        self.result.portfolio_alternative_owner()
    }

    pub fn completeness(&self) -> BuildSuppliedReplayCompleteness {
        let evidence = self.result.completeness();
        BuildSuppliedReplayCompleteness {
            input_identity_bound: evidence.input_identity_bound(),
            producer_filter_bound: evidence.producer_filter_bound(),
            buildability_replay_complete: evidence.buildability_replay_complete(),
            coverage_rows_complete: evidence.coverage_rows_complete(),
            probability_weights_complete: evidence.probability_weights_complete(),
            exact_minimum_proven: evidence.exact_minimum_proven(),
        }
    }
}

/// Public, finite descriptor plus one immutable shared owner for lazy tie
/// paging. The source `CoreExecutionResult` and producer-private replay tables
/// are not retained by this boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildCoveragePortfolioV2 {
    result: BuildCoveragePortfolioV2Result,
}

impl BuildCoveragePortfolioV2 {
    pub fn contract_id(&self) -> &'static str {
        self.result.contract_id()
    }

    pub fn probability_basis(&self) -> &'static str {
        self.result.probability_basis()
    }

    pub fn objective(&self) -> BuildObjective {
        self.result.objective()
    }

    pub fn source_candidate_count(&self) -> usize {
        self.result.source_candidate_count()
    }

    pub fn selected_candidate_count(&self) -> usize {
        self.result.selected_candidate_count()
    }

    pub fn pattern_count(&self) -> usize {
        self.result.pattern_count()
    }

    pub fn required_pattern_count(&self) -> usize {
        self.result.required_pattern_count()
    }

    pub fn union_probability(&self) -> &str {
        self.result.union_probability()
    }

    pub fn normalized_solution_set_hash(&self) -> &str {
        self.result.normalized_solution_set_hash()
    }

    pub fn canonical_candidate_keys(&self) -> &[String] {
        self.result.canonical_candidate_keys()
    }

    pub fn pinned_candidate_keys(&self) -> &[String] {
        self.result.pinned_candidate_keys()
    }

    pub fn completeness(&self) -> BuildCoveragePortfolioCompleteness {
        let evidence = self.result.completeness();
        BuildCoveragePortfolioCompleteness {
            source_universe_complete: evidence.source_universe_complete(),
            coverage_rows_complete: evidence.coverage_rows_complete(),
            probability_weights_complete: evidence.probability_weights_complete(),
            exact_minimum_proven: evidence.exact_minimum_proven(),
            query_bound: evidence.query_bound(),
        }
    }

    pub fn portfolio_alternative_owner(&self) -> Option<&Arc<CoveragePortfolioAlternativeSet>> {
        self.result.portfolio_alternative_owner()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BuildCoveragePortfolioCompleteness {
    source_universe_complete: bool,
    coverage_rows_complete: bool,
    probability_weights_complete: bool,
    exact_minimum_proven: bool,
    query_bound: bool,
}

impl BuildCoveragePortfolioCompleteness {
    pub const fn source_universe_complete(self) -> bool {
        self.source_universe_complete
    }

    pub const fn coverage_rows_complete(self) -> bool {
        self.coverage_rows_complete
    }

    pub const fn probability_weights_complete(self) -> bool {
        self.probability_weights_complete
    }

    pub const fn exact_minimum_proven(self) -> bool {
        self.exact_minimum_proven
    }

    pub const fn query_bound(self) -> bool {
        self.query_bound
    }

    pub const fn complete(self) -> bool {
        self.source_universe_complete
            && self.coverage_rows_complete
            && self.probability_weights_complete
            && self.exact_minimum_proven
            && self.query_bound
    }
}

fn validated_query_snapshot(
    query: &BuildProbabilityQuery,
    objective: BuildObjective,
) -> Result<BuildTargetSearchQuerySnapshot, BuildCoverV2FacadeError> {
    validated_owned_query_snapshot(query.clone(), objective).map_err(|error| {
        BuildCoverV2FacadeError::OptionsRejected {
            detail: format!("{error:?}"),
        }
    })
}

fn validated_owned_query_snapshot(
    query: BuildProbabilityQuery,
    objective: BuildObjective,
) -> Result<BuildTargetSearchQuerySnapshot, BuildV2QuerySnapshotError> {
    let queue_knowledge = match query.queue_observation_policy() {
        QueueObservationPolicy::FullQueueOracle => BuildQueueKnowledge::Oracle,
        QueueObservationPolicy::VisibleSeven => BuildQueueKnowledge::VisibleSeven,
    };
    let execution_semantics = if query.aggregation().is_tiling_only() {
        BuildExecutionSemantics::TilingOnly
    } else {
        BuildExecutionSemantics::Reachable
    };
    BuildTargetSearchQuerySnapshot::cover(query).and_then(|snapshot| {
        snapshot.with_options(
            BuildV2OptionRequest::default()
                .with_queue_knowledge(queue_knowledge)
                .with_execution_semantics(execution_semantics)
                .with_objective(objective),
        )
    })
}

fn validated_supplied_minimals_snapshot(
    query: &BuildProbabilityQuery,
    supplied: &BuildSuppliedSolutionSetV1,
) -> Result<BuildSuppliedSolutionEvaluationQuerySnapshot, BuildEvaluateMinimalsV1FacadeError> {
    let document = BuildSuppliedSolutionDocumentSnapshot::new(
        supplied.initial_board_mask(),
        supplied.visible_height(),
        supplied.page_count(),
        supplied.identities().len(),
        true,
        supplied.input_identity_sha256(),
    )
    .map_err(
        |error| BuildEvaluateMinimalsV1FacadeError::QuerySnapshotRejected {
            detail: format!("document:{error:?}"),
        },
    )?;
    let queue_knowledge = match query.queue_observation_policy() {
        QueueObservationPolicy::FullQueueOracle => BuildQueueKnowledge::Oracle,
        QueueObservationPolicy::VisibleSeven => BuildQueueKnowledge::VisibleSeven,
    };
    BuildSuppliedSolutionEvaluationQuerySnapshot::minimals(document)
        .and_then(|snapshot| {
            snapshot.with_options(
                BuildV2OptionRequest::default()
                    .with_queue_knowledge(queue_knowledge)
                    .with_execution_semantics(BuildExecutionSemantics::Reachable)
                    .with_objective(BuildObjective::MinCover),
            )
        })
        .map_err(
            |error| BuildEvaluateMinimalsV1FacadeError::QuerySnapshotRejected {
                detail: format!("options:{error:?}"),
            },
        )
}

fn validated_supplied_cover_percent_snapshot(
    query: &BuildProbabilityQuery,
    supplied: &BuildSuppliedSolutionSetV1,
) -> Result<BuildSuppliedSolutionEvaluationQuerySnapshot, BuildEvaluateCoverPercentV1FacadeError> {
    let document = BuildSuppliedSolutionDocumentSnapshot::new(
        supplied.initial_board_mask(),
        supplied.visible_height(),
        supplied.page_count(),
        supplied.identities().len(),
        true,
        supplied.input_identity_sha256(),
    )
    .map_err(
        |error| BuildEvaluateCoverPercentV1FacadeError::QuerySnapshotRejected {
            detail: format!("document:{error:?}"),
        },
    )?;
    let queue_knowledge = match query.queue_observation_policy() {
        QueueObservationPolicy::FullQueueOracle => BuildQueueKnowledge::Oracle,
        QueueObservationPolicy::VisibleSeven => BuildQueueKnowledge::VisibleSeven,
    };
    BuildSuppliedSolutionEvaluationQuerySnapshot::cover_percent(document)
        .and_then(|snapshot| {
            snapshot.with_options(
                BuildV2OptionRequest::default()
                    .with_queue_knowledge(queue_knowledge)
                    .with_execution_semantics(BuildExecutionSemantics::Reachable),
            )
        })
        .map_err(
            |error| BuildEvaluateCoverPercentV1FacadeError::QuerySnapshotRejected {
                detail: format!("options:{error:?}"),
            },
        )
}

fn validate_supplied_coverage_query(
    query: &BuildProbabilityQuery,
    supplied: &BuildSuppliedSolutionSetV1,
) -> Result<(), BuildEvaluateCoverV1FacadeError> {
    if query.aggregation() != BuildProbabilityAggregation::Buildability
        || query.finesse_metric().requested()
        || query.solution_probability_policy() != BuildSolutionProbabilityPolicy::Include
    {
        return Err(BuildEvaluateCoverV1FacadeError::QueryNotCoverageCapable);
    }
    if !supplied.matches_query(query) {
        return Err(BuildEvaluateCoverV1FacadeError::SuppliedInputDoesNotMatchQuery);
    }
    Ok(())
}

fn validated_supplied_coverage_snapshot(
    query: &BuildProbabilityQuery,
    supplied: &BuildSuppliedSolutionSetV1,
    contract: BuildSuppliedSolutionEvaluationContract,
) -> Result<BuildSuppliedSolutionEvaluationQuerySnapshot, String> {
    let document = BuildSuppliedSolutionDocumentSnapshot::new(
        supplied.initial_board_mask(),
        supplied.visible_height(),
        supplied.page_count(),
        supplied.identities().len(),
        true,
        supplied.input_identity_sha256(),
    )
    .map_err(|error| format!("document:{error:?}"))?;
    let snapshot = match contract {
        BuildSuppliedSolutionEvaluationContract::Cover => {
            BuildSuppliedSolutionEvaluationQuerySnapshot::cover(document)
        }
        BuildSuppliedSolutionEvaluationContract::B2bCover => {
            BuildSuppliedSolutionEvaluationQuerySnapshot::b2b_cover(document)
        }
        _ => return Err("unsupported-coverage-contract".to_owned()),
    }
    .map_err(|error| format!("contract:{error:?}"))?;
    let queue_knowledge = match query.queue_observation_policy() {
        QueueObservationPolicy::FullQueueOracle => BuildQueueKnowledge::Oracle,
        QueueObservationPolicy::VisibleSeven => BuildQueueKnowledge::VisibleSeven,
    };
    snapshot
        .with_options(
            BuildV2OptionRequest::default()
                .with_queue_knowledge(queue_knowledge)
                .with_execution_semantics(BuildExecutionSemantics::Reachable),
        )
        .map_err(|error| format!("options:{error:?}"))
}

fn execute_supplied_coverage(
    query: BuildProbabilityQuery,
    supplied: BuildSuppliedSolutionSetV1,
    contract: BuildSuppliedSolutionEvaluationContract,
    executor: &AppCoreExecutorService,
    control: &ExecutionControl,
) -> Result<BuildSuppliedCoverageV1Result, String> {
    let SuppliedCoverageExecution {
        query,
        authority,
        problem,
        result,
    } = run_supplied_coverage(query, &supplied, contract, executor, control)?;
    validate_build_supplied_coverage_v1_result(authority, &query, &supplied, &problem, &result)
        .map_err(|error| format!("evidence:{error:?}"))
}

struct SuppliedCoverageExecution {
    query: BuildProbabilityQuery,
    authority: ValidatedBuildSuppliedSolutionEvaluationResultAuthority,
    problem: clearra_problem::SearchProblem,
    result: clearra_core_executor::CoreExecutionResult,
}

fn run_supplied_coverage(
    query: BuildProbabilityQuery,
    supplied: &BuildSuppliedSolutionSetV1,
    contract: BuildSuppliedSolutionEvaluationContract,
    executor: &AppCoreExecutorService,
    control: &ExecutionControl,
) -> Result<SuppliedCoverageExecution, String> {
    let query =
        query.with_allowed_colored_solution_identities(supplied.identities().iter().copied());
    let snapshot = validated_supplied_coverage_snapshot(&query, supplied, contract)?;
    let reported_contract = snapshot.contract();
    let authority = ValidatedBuildSuppliedSolutionEvaluationResultAuthority::validate(
        snapshot,
        ReportedBuildSuppliedSolutionEvaluationResultIdentity::new(
            reported_contract.capability_id(),
            reported_contract.problem_contract_id(),
            reported_contract.input_schema_id(),
            reported_contract.result_contract_id(),
        ),
    )
    .map_err(|error| format!("identity:{error:?}"))?;
    let problem = ProblemCompiler::compile_scenario_pc(query.core_query())
        .map_err(|error| format!("compile:{error:?}"))?;
    let result = executor
        .execute_build_probability_with_control(
            &problem,
            query.field(),
            query.aggregation(),
            query.finesse_request().clone(),
            query.solution_probability_policy(),
            control,
        )
        .map_err(|error| format!("execution:{error:?}"))?;
    Ok(SuppliedCoverageExecution {
        query,
        authority,
        problem,
        result,
    })
}

fn validated_supplied_score_snapshot(
    query: &BuildProbabilityQuery,
    supplied: &BuildSuppliedSolutionSetV1,
    score_profile: BuildScoreProfile,
    initial_b2b: u16,
) -> Result<BuildSuppliedSolutionEvaluationQuerySnapshot, String> {
    let document = BuildSuppliedSolutionDocumentSnapshot::new(
        supplied.initial_board_mask(),
        supplied.visible_height(),
        supplied.page_count(),
        supplied.identities().len(),
        true,
        supplied.input_identity_sha256(),
    )
    .map_err(|error| format!("document:{error:?}"))?;
    let queue_knowledge = match query.queue_observation_policy() {
        QueueObservationPolicy::FullQueueOracle => BuildQueueKnowledge::Oracle,
        QueueObservationPolicy::VisibleSeven => BuildQueueKnowledge::VisibleSeven,
    };
    BuildSuppliedSolutionEvaluationQuerySnapshot::score(
        BuildSuppliedSolutionScoreQuerySnapshot::new(document, score_profile, initial_b2b),
    )
    .and_then(|snapshot| {
        snapshot.with_options(
            BuildV2OptionRequest::default()
                .with_queue_knowledge(queue_knowledge)
                .with_execution_semantics(BuildExecutionSemantics::Reachable)
                .with_objective(BuildObjective::MaxScoreCover)
                .with_score_profile(score_profile)
                .with_initial_b2b(initial_b2b),
        )
    })
    .map_err(|error| format!("options:{error:?}"))
}

const fn score_profile_selection(profile: BuildScoreProfile) -> ScoreProfileSelection {
    match profile {
        BuildScoreProfile::Tetrio => ScoreProfileSelection::Tetrio,
        BuildScoreProfile::Guideline => ScoreProfileSelection::Guideline,
        BuildScoreProfile::JstrisUltra => ScoreProfileSelection::JstrisUltra,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use clearra_core_domain::{
        execution_cancellation::ExecutionControl, piece::piece_kind::PieceKind,
        solution::StandardBoard64ColoredTilingIdentity,
    };
    use clearra_objectives::policy::score_objective_policy::ScoreProfileSelection;
    use clearra_pc_graph::request::{PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow};
    use clearra_problem::{
        BuildProbabilityAggregation, BuildProbabilityField, BuildProbabilityQuery,
        BuildSolutionProbabilityPolicy,
    };
    use clearra_supply::{queue::fixed_sequence::FixedSequence, QueueObservationPolicy};

    use super::{
        BuildCoverV2FacadeError, BuildCoverV2Request, BuildEvaluateB2bCoverV1Request,
        BuildEvaluateCoverPercentV1Request, BuildEvaluateCoverV1Request,
        BuildEvaluateMinimalsV1FacadeError, BuildEvaluateMinimalsV1Request,
        BuildEvaluateScoreV1Request, BuildObjective, BuildQueueKnowledge, BuildScoreProfile,
        BuildSuppliedSolutionSetV1,
    };
    use crate::{
        build_solution_probability_result::build_probability_resource_test_guard,
        AppCoreExecutorService,
    };

    fn one_piece_query() -> BuildProbabilityQuery {
        let core = PcScenarioQuery::new(
            PcScenarioBoard::standard_10(4, 0),
            PcQueueInput::fixed_sequence(FixedSequence::new(vec![PieceKind::I])),
            PieceWindow::new(1),
        )
        .with_exact_pieces(Some(1))
        .with_execution_policy(
            crate::build_solution_probability_result::direct_build_fixture_policy(),
        );
        let field = BuildProbabilityField::from_words_preserving_height(4, [0; 4], [0xf, 0, 0, 0])
            .expect("canonical target");
        BuildProbabilityQuery::new(core, field)
            .with_solution_probability_policy(BuildSolutionProbabilityPolicy::Include)
    }

    fn colored_identity(piece_index: usize, cells: u64) -> StandardBoard64ColoredTilingIdentity {
        let mut piece_masks = [0_u64; 7];
        piece_masks[piece_index] = cells;
        StandardBoard64ColoredTilingIdentity::from_piece_masks(0, piece_masks)
            .expect("four colored cells")
    }

    #[test]
    fn setup_score_reuses_supplied_replay_including_unreachable_candidates() {
        let _resource_guard = build_probability_resource_test_guard();
        for (piece, expected) in [(0, "1"), (1, "0")] {
            let supplied = BuildSuppliedSolutionSetV1::new(
                4,
                1,
                "setup-score-single-candidate",
                [colored_identity(piece, 0xf)],
            )
            .unwrap();
            let evidence = BuildEvaluateCoverV1Request::new(one_piece_query(), supplied)
                .unwrap()
                .execute_setup_score_coverage(
                    &AppCoreExecutorService::wasm_cpu(),
                    &ExecutionControl::default(),
                )
                .expect("one complete candidate row, including zero coverage");
            assert_eq!(evidence.union_probability, expected);
            assert_eq!(evidence.rows[0].count_ones().to_string(), expected);
            assert_eq!(evidence.weights.len(), 1);
        }
    }

    #[test]
    fn setup_score_group_keeps_distinct_reachable_and_unreachable_colors() {
        let _resource_guard = build_probability_resource_test_guard();
        let first = colored_identity(0, 0xf);
        let second = colored_identity(1, 0xf);
        let supplied = BuildSuppliedSolutionSetV1::new(4, 2, "mixed", [second, first]).unwrap();
        let ids = supplied.identities().to_vec();
        let evidence = BuildEvaluateCoverV1Request::new(one_piece_query(), supplied)
            .unwrap()
            .execute_setup_score_coverage(
                &AppCoreExecutorService::wasm_cpu(),
                &ExecutionControl::default(),
            )
            .expect("one replay for both colorings of the same four cells");
        assert_eq!(evidence.rows.len(), 2);
        for (id, row) in ids.iter().zip(&evidence.rows) {
            assert_eq!(row.is_empty(), *id == second);
        }
        assert_eq!(evidence.union_probability, "1");
    }

    #[test]
    fn setup_score_unlimited_pattern_projection_accounts_for_the_complete_source() {
        use clearra_pc_graph::request::{PcExecutionPolicy, SupplyWindowSize};
        use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

        for (source, actual_patterns, source_length) in [
            (
                PcQueueInput::fixed_sequence(FixedSequence::new(vec![PieceKind::I])),
                1_usize,
                1,
            ),
            (
                PcQueueInput::pattern_expression(
                    QueuePatternExpression::parse("[IO][IO]", 0).unwrap(),
                ),
                4,
                2,
            ),
            (PcQueueInput::Standard7Bag, 42, 2),
        ] {
            for (budget, expected) in [(0, actual_patterns), (3, actual_patterns.min(3))] {
                let core = PcScenarioQuery::new(
                    PcScenarioBoard::standard_10(4, 0),
                    source.clone(),
                    PieceWindow::new(1),
                )
                .with_exact_pieces(Some(1))
                .with_allow_hold(true)
                .with_supply_window_size(SupplyWindowSize::new(source_length))
                .with_execution_policy(PcExecutionPolicy::default().with_max_patterns(budget));
                let query = BuildProbabilityQuery::new(core, one_piece_query().field())
                    .with_solution_probability_policy(BuildSolutionProbabilityPolicy::Include);
                let setup = BuildEvaluateCoverV1Request::new(
                    query,
                    BuildSuppliedSolutionSetV1::new(
                        4,
                        1,
                        "pattern-projection",
                        [colored_identity(0, 0xf)],
                    )
                    .unwrap(),
                )
                .unwrap();
                assert_eq!(setup.setup_score_max_patterns(), expected);
            }
        }
    }

    #[test]
    fn public_option_enums_keep_the_closed_spellings() {
        assert_eq!(
            BuildQueueKnowledge::parse("visible-7"),
            Some(BuildQueueKnowledge::VisibleSeven)
        );
        assert_eq!(
            BuildObjective::parse("minimum-cover"),
            Some(BuildObjective::MinCover)
        );
        assert_eq!(BuildObjective::parse("minimum"), None);
        assert_eq!(
            BuildScoreProfile::parse("jstris-ultra"),
            Some(BuildScoreProfile::JstrisUltra)
        );
    }

    #[test]
    fn facade_rejects_invalid_forms_before_execution() {
        assert_eq!(
            BuildCoverV2Request::new(one_piece_query(), BuildObjective::Unique),
            Err(BuildCoverV2FacadeError::ObjectiveUnavailable)
        );
        assert_eq!(
            BuildCoverV2Request::new(
                one_piece_query()
                    .with_solution_probability_policy(BuildSolutionProbabilityPolicy::Omit),
                BuildObjective::MinCover,
            ),
            Err(BuildCoverV2FacadeError::QueryNotPortfolioCapable)
        );
        assert!(matches!(
            BuildCoverV2Request::new(
                one_piece_query()
                    .with_aggregation(BuildProbabilityAggregation::TilingOnly)
                    .with_queue_observation_policy(QueueObservationPolicy::VisibleSeven),
                BuildObjective::MinCover,
            ),
            Err(BuildCoverV2FacadeError::QueryNotPortfolioCapable)
                | Err(BuildCoverV2FacadeError::OptionsRejected { .. })
        ));
    }

    #[test]
    fn app_facade_executes_and_retains_one_shared_page_source() {
        let _resource_guard = build_probability_resource_test_guard();
        let output = BuildCoverV2Request::new(one_piece_query(), BuildObjective::MinCover)
            .expect("valid portfolio request")
            .execute(
                &AppCoreExecutorService::wasm_cpu(),
                &ExecutionControl::default(),
            )
            .expect("complete Build portfolio execution");

        assert_eq!(output.contract_id(), "build-coverage-portfolio.v2");
        assert_eq!(output.objective(), BuildObjective::MinCover);
        assert_eq!(output.source_candidate_count(), 1);
        assert_eq!(output.selected_candidate_count(), 1);
        assert_eq!(output.union_probability(), "1");
        assert!(output.completeness().complete());
        let owner = output
            .portfolio_alternative_owner()
            .expect("portfolio forms own a page source");
        assert_eq!(Arc::strong_count(owner), 1);
        assert_eq!(owner.canonical_page().portfolio().candidate_ids(), &[1]);

        let owner_identity = owner.set_identity_sha256().to_owned();
        let canonical_first_candidate = output.canonical_candidate_keys()[0].clone();
        let response = crate::AppResponse::success(crate::AppRenderModel::Verify(
            crate::AppMessage::new(crate::AppResultKind::Verify, Vec::new()),
        ))
        .with_build_coverage_portfolio_v2(output)
        .expect("validated Build App response");
        let product = response
            .product_capability_result()
            .expect("Build product result");
        assert_eq!(product.contract().as_str(), "build.cover");
        assert_eq!(
            product.result_kind().as_str(),
            "build-coverage-portfolio.v2"
        );
        let crate::ProductPageSourceOwner::CoveragePortfolio(public_owner) = product
            .public_page_source_owner()
            .expect("one shared public page owner")
        else {
            panic!("Build uses coverage portfolio owner");
        };
        assert_eq!(public_owner.set_identity_sha256(), owner_identity);
        let public_payload = product
            .public_result_payload()
            .expect("finite Build payload");
        let clearra_host_contract::ProductResultPayloadContent::BuildCoveragePortfolioV2(
            build_payload,
        ) = public_payload.content()
        else {
            panic!("Build coverage payload kind");
        };
        assert_eq!(
            build_payload.canonical_first_candidate_id(),
            canonical_first_candidate
        );
        assert_eq!(
            build_payload.page_source_identity_sha256(),
            Some(owner_identity.as_str())
        );
        let host = response.to_host_response();
        assert_eq!(
            host.result().map(|result| result.kind()),
            Some("build-coverage-portfolio.v2")
        );
        assert_eq!(
            host.product_result_payload()
                .expect("Host Build payload")
                .content(),
            public_payload.content()
        );

        let app = crate::AppContext::new(
            crate::AppServices::default().with_core_executor(AppCoreExecutorService::wasm_cpu()),
        );
        let dispatched = app.run(crate::AppRequest::new(crate::AppCommand::BuildV2(
            crate::commands::BuildV2AppCommand::build_cover(
                BuildCoverV2Request::new(one_piece_query(), BuildObjective::MinCover)
                    .expect("checked Build command request"),
            ),
        )));
        assert_eq!(dispatched.status(), crate::AppStatus::Success);
        assert_eq!(
            dispatched.command(),
            Some(clearra_host_contract::AppCommandKind::BuildProbability)
        );
        assert_eq!(
            dispatched
                .product_capability_result()
                .expect("checked dispatch product result")
                .contract()
                .as_str(),
            "build.cover"
        );
        assert!(matches!(
            dispatched
                .to_host_response()
                .product_result_payload()
                .expect("checked dispatch Host payload")
                .content(),
            clearra_host_contract::ProductResultPayloadContent::BuildCoveragePortfolioV2(_)
        ));
    }

    #[test]
    fn pinned_build_cover_replays_the_full_source_and_checks_its_hash() {
        let _resource_guard = build_probability_resource_test_guard();
        let executor = AppCoreExecutorService::wasm_cpu();
        let control = ExecutionControl::default();
        let source = BuildCoverV2Request::new(one_piece_query(), BuildObjective::MinCover)
            .expect("valid full Build request")
            .execute(&executor, &control)
            .expect("complete Build source");
        let key = source.canonical_candidate_keys()[0].clone();
        let hash = source.normalized_solution_set_hash().to_owned();

        let pinned = BuildCoverV2Request::new(one_piece_query(), BuildObjective::MinCover)
            .expect("valid full Build request")
            .with_pinned_candidate_keys(vec![key.clone(), key.clone()])
            .with_expected_source_set_hash(hash.clone())
            .execute(&executor, &control)
            .expect("pin is revalidated against the full producer");
        assert_eq!(pinned.normalized_solution_set_hash(), hash);
        assert_eq!(
            pinned.source_candidate_count(),
            source.source_candidate_count()
        );
        assert_eq!(
            pinned.canonical_candidate_keys(),
            std::slice::from_ref(&key)
        );
        assert_eq!(
            pinned
                .portfolio_alternative_owner()
                .expect("pinned page source")
                .pinned_candidate_ids(),
            &[1],
        );

        let stale = BuildCoverV2Request::new(one_piece_query(), BuildObjective::MinCover)
            .expect("valid full Build request")
            .with_pinned_candidate_keys(vec![key])
            .with_expected_source_set_hash("cts1:0000000000000000".to_owned())
            .execute(&executor, &control);
        assert!(matches!(
            stale,
            Err(BuildCoverV2FacadeError::PreparationRejected {
                reason: "source-set-hash-mismatch"
            })
        ));
    }

    #[test]
    fn supplied_minimals_replays_actual_candidates_and_excludes_nominal_geometry() {
        let _resource_guard = build_probability_resource_test_guard();
        let horizontal_i = colored_identity(0, 0xf);
        let nominal_o_line = colored_identity(1, 0xf);
        let supplied = BuildSuppliedSolutionSetV1::new(
            4,
            2,
            "fumen-document:test-i-plus-nominal-o",
            [horizontal_i, nominal_o_line],
        )
        .expect("same-board colored candidates");
        let input_identity = supplied.input_identity_sha256().to_owned();
        let output = BuildEvaluateMinimalsV1Request::new(one_piece_query(), supplied)
            .expect("query-bound supplied request")
            .execute(
                &AppCoreExecutorService::wasm_cpu(),
                &ExecutionControl::default(),
            )
            .expect("complete supplied-solution replay");

        assert_eq!(output.contract_id(), "build-supplied-minimum-cover.v1");
        assert_eq!(
            output.replay_basis(),
            "supplied-colored-identity-filter-plus-buildability-replay"
        );
        assert_eq!(output.input_identity_sha256(), input_identity);
        assert_eq!(output.source_candidate_count(), 2);
        assert_eq!(output.reachable_candidate_count(), 1);
        assert_eq!(output.selected_candidate_count(), 1);
        assert_eq!(output.union_probability(), "1");
        assert!(output.completeness().complete());
        assert_eq!(output.canonical_candidate_keys().len(), 1);
        assert!(output.canonical_candidate_keys()[0].contains("colors=I:"));
        let owner = output
            .portfolio_alternative_owner()
            .expect("complete minimum cover owns its shared page source");
        assert_eq!(Arc::strong_count(owner), 1);
        assert_eq!(owner.canonical_page().portfolio().candidate_ids(), &[1]);
    }

    #[test]
    fn supplied_minimals_rejects_document_identity_mismatch_before_execution() {
        let supplied = BuildSuppliedSolutionSetV1::new(
            1,
            1,
            "fumen-document:height-one",
            [colored_identity(0, 0xf)],
        )
        .expect("one-row colored source is internally valid");

        assert_eq!(
            BuildEvaluateMinimalsV1Request::new(one_piece_query(), supplied),
            Err(BuildEvaluateMinimalsV1FacadeError::SuppliedInputDoesNotMatchQuery)
        );
    }

    #[test]
    fn supplied_cover_percent_uses_replayed_or_union_not_candidate_sum() {
        let _resource_guard = build_probability_resource_test_guard();
        let supplied = BuildSuppliedSolutionSetV1::new(
            4,
            2,
            "fumen-document:cover-percent",
            [colored_identity(0, 0xf), colored_identity(1, 0xf)],
        )
        .expect("same-mask supplied candidates");
        let input_identity = supplied.input_identity_sha256().to_owned();

        let output = BuildEvaluateCoverPercentV1Request::new(one_piece_query(), supplied)
            .expect("query-bound supplied probability request")
            .execute(
                &AppCoreExecutorService::wasm_cpu(),
                &ExecutionControl::default(),
            )
            .expect("complete supplied probability replay");

        assert_eq!(output.contract_id(), "build-supplied-probability.v1");
        assert_eq!(output.input_identity_sha256(), input_identity);
        assert_eq!(output.evaluation_identity_sha256().len(), 64);
        assert_eq!(output.source_candidate_count(), 2);
        assert_eq!(output.reachable_candidate_count(), 1);
        assert_eq!(output.pattern_count(), 1);
        assert_eq!(output.covered_pattern_count(), 1);
        assert_eq!(output.union_probability(), "1");
        assert!(output.completeness().complete());
    }

    #[test]
    fn build_evaluate_cover_replays_every_public_candidate() {
        let _resource_guard = build_probability_resource_test_guard();
        let supplied = BuildSuppliedSolutionSetV1::new(
            4,
            2,
            "fumen-document:cover",
            [colored_identity(0, 0xf), colored_identity(1, 0xf)],
        )
        .expect("same-mask supplied candidates");

        let output = BuildEvaluateCoverV1Request::new(one_piece_query(), supplied)
            .expect("query-bound supplied cover request")
            .execute(
                &AppCoreExecutorService::wasm_cpu(),
                &ExecutionControl::default(),
            )
            .expect("complete supplied coverage replay");

        assert_eq!(output.contract_id(), "build-supplied-coverage.v1");
        assert_eq!(output.source_candidate_count(), 2);
        assert_eq!(output.reachable_candidate_count(), 1);
        assert_eq!(output.pattern_count(), 1);
        assert_eq!(output.covered_pattern_count(), 1);
        assert_eq!(output.union_probability(), "1");
        assert!(!output.b2b_preservation_required());
        assert_eq!(output.candidates().len(), 2);
        assert_eq!(
            output
                .candidates()
                .iter()
                .map(|candidate| candidate.covered_pattern_count())
                .sum::<usize>(),
            1
        );
        assert!(output.candidates().iter().any(|candidate| {
            candidate.candidate_key().contains("colors=I:")
                && candidate.covered_pattern_count() == 1
        }));
        assert!(output.completeness().complete());
    }

    #[test]
    fn build_evaluate_b2b_cover_is_constraint_materialized_before_public_rows() {
        let _resource_guard = build_probability_resource_test_guard();
        let supplied = BuildSuppliedSolutionSetV1::new(
            4,
            1,
            "fumen-document:b2b-cover",
            [colored_identity(0, 0xf)],
        )
        .expect("one replayable supplied candidate");

        let output = BuildEvaluateB2bCoverV1Request::new(one_piece_query(), supplied)
            .expect("query-bound B2B request")
            .execute(
                &AppCoreExecutorService::wasm_cpu(),
                &ExecutionControl::default(),
            );

        match output {
            Ok(output) => {
                assert_eq!(output.contract_id(), "build-supplied-b2b-coverage.v1");
                assert!(output.b2b_preservation_required());
                assert!(output.completeness().complete());
            }
            Err(error) => {
                panic!("complete B2B replay must not downgrade to nominal output: {error:?}")
            }
        }
    }

    #[test]
    fn build_evaluate_score_uses_score_only_for_ties_and_owns_all_minimum_covers() {
        let _resource_guard = build_probability_resource_test_guard();
        let supplied = BuildSuppliedSolutionSetV1::new(
            4,
            2,
            "fumen-document:score",
            [colored_identity(0, 0xf), colored_identity(1, 0xf)],
        )
        .expect("same-mask supplied score candidates");

        let output = BuildEvaluateScoreV1Request::new(
            one_piece_query(),
            supplied,
            BuildScoreProfile::Tetrio,
            0,
        )
        .expect("query-bound supplied score request")
        .execute(
            &AppCoreExecutorService::wasm_cpu(),
            &ExecutionControl::default(),
        )
        .expect("complete supplied score replay");

        assert_eq!(output.contract_id(), "build-supplied-score.v1");
        assert_eq!(output.score_profile(), "tetrio");
        assert_eq!(output.initial_b2b(), 0);
        assert_eq!(output.score_accuracy(), "basic-approximation");
        assert!(!output.profile_specific_exact());
        assert_eq!(output.score_equality_basis(), "score-only");
        assert_eq!(
            output.informational_attack_basis(),
            "canonical-equal-score-trace"
        );
        assert_eq!(output.source_candidate_count(), 2);
        assert_eq!(output.reachable_candidate_count(), 1);
        assert_eq!(output.selected_candidate_count(), 1);
        assert_eq!(output.pattern_count(), 1);
        assert_eq!(output.required_pattern_count(), 1);
        assert_eq!(output.canonical_candidate_keys().len(), 1);
        assert_eq!(output.winners().len(), 1);
        assert_eq!(output.winners()[0].pattern_id(), 0);
        assert!(output.winners()[0].candidate_key().contains("colors=I:"));
        let owner = output
            .portfolio_alternative_owner()
            .expect("complete score result owns the shared lazy page source");
        assert_eq!(Arc::strong_count(owner), 1);
        assert_eq!(owner.canonical_page().portfolio().candidate_ids(), &[1]);
        assert!(output.completeness().complete());
    }

    #[test]
    fn build_score_request_materializes_the_actual_replay_score_matrix() {
        let _resource_guard = build_probability_resource_test_guard();
        let query = one_piece_query().with_score_summary(ScoreProfileSelection::Tetrio, 0);
        let problem = clearra_problem::ProblemCompiler::compile_scenario_pc(query.core_query())
            .expect("score Build problem compiles");
        assert!(problem.objective().score().requested());
        assert_eq!(
            problem.objective().score().profile(),
            ScoreProfileSelection::Tetrio
        );
        let (result, derivation) = AppCoreExecutorService::wasm_cpu()
            .execute_build_probability_with_score_derivation_with_control(
                &problem,
                query.field(),
                query.aggregation(),
                query.finesse_request().clone(),
                query.solution_probability_policy(),
                &ExecutionControl::default(),
            )
            .expect("score Build execution");

        assert_eq!(result.field("score_summary_complete"), Some("true"));
        assert_eq!(result.field("score_profile_requested"), Some("tetrio"));
        assert_eq!(result.field("score_equality_basis"), Some("score-only"));
        assert!(result.exact_scoring_execution_batch().is_some());
        assert!(derivation.execution_source_complete());
        assert!(!derivation.pattern_winners().is_empty());
    }
}
