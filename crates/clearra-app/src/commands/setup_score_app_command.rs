use clearra_coverage::{
    pattern::{pattern_bitset::PatternBitSet, pattern_id::PatternId},
    probability::union_probability::union_probability,
};
use clearra_host_contract::{
    ProductResultPayload, ProductResultPayloadContent, SetupScoreCandidatePayload,
    SetupScoreRankingPayload,
};
use clearra_objectives::policy::{
    objective_policy::ObjectivePolicy, score_objective_policy::ScoreProfileSelection,
};
use clearra_pc_graph::request::{
    PcCountPolicy, PcExecutionPolicy, PcQueueInput, PcScenarioBoard, PcScenarioQuery, PieceWindow,
    RequestedSearchBackend, SupplyWindowSize,
};
use clearra_problem::{
    BuildProbabilityAggregation, BuildProbabilityField, BuildProbabilityQuery,
    BuildSolutionProbabilityPolicy,
};
use clearra_rules::profile::rule_profile::RuleProfile;
use sha2::{Digest, Sha256};

use crate::{
    app_command::RunnableAppCommand,
    app_context::AppExecutionContext,
    app_error::{AppError, AppErrorCode},
    app_response::{AppResponse, AppStatus},
    build_solution_probability_result::build_v2_facade::{
        BuildEvaluateCoverV1Request, BuildSuppliedSolutionSetV1, BuildV2RequestProfileQuery,
    },
    commands::execution_error_response::core_execution_error_response,
    pc_score_summary_result::{
        PcScoreCompiledAuthority, PcScoreCompiledAuthorityError, PcScoreIngressOrigin,
    },
    render::{AppMessage, AppRenderModel, AppResultKind},
    SetupScoreDocumentV1, PC_SCORE_MAX_PATTERNS,
};

pub const SETUP_SCORE_PROBLEM_CONTRACT: &str = "setup-document-score.v1";
pub const SETUP_SCORE_INPUT_CONTRACT: &str = "setup-score-document.v1";
pub const SETUP_SCORE_RESULT_CONTRACT: &str = "setup-score-ranking.v1";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SetupScoreAppCommandError {
    ClearHeightInvalid,
    DocumentOutsideClearHeight,
    CompletedBoardInvalid,
    ContinuationPieceCountInvalid,
    CoverageExecutionPolicyInvalid,
    CoverageQueryInvalid,
    CoverageRequestInvalid,
}

#[derive(Clone, Debug, PartialEq)]
struct SetupScoreCandidateRequest {
    candidate_ids: Vec<String>,
    completed_board_mask: u64,
    coverage: BuildEvaluateCoverV1Request,
    continuation: PcScenarioQuery,
}

/// Nominal App request for the three-phase `setup.score` product.
///
/// The command owns both actual producer inputs. It never accepts caller-
/// supplied coverage rows or score scalars, and attack is absent from its
/// reduction and public DTO.
#[derive(Clone, Debug, PartialEq)]
pub struct SetupScoreAppCommand {
    document_format: crate::FieldDocumentFormat,
    document_hash: String,
    source_page_count: usize,
    rule: RuleProfile,
    score_profile: ScoreProfileSelection,
    initial_b2b: u32,
    candidates: Vec<SetupScoreCandidateRequest>,
}

impl SetupScoreAppCommand {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        document: SetupScoreDocumentV1,
        setup_queue: PcQueueInput,
        setup_standard_bag_len: Option<usize>,
        solution_queue: PcQueueInput,
        solution_standard_bag_len: Option<usize>,
        clear_height: u8,
        setup_hold_enabled: bool,
        score_profile: ScoreProfileSelection,
        initial_b2b: u32,
        rule: RuleProfile,
        coverage_execution_policy: PcExecutionPolicy,
    ) -> Result<Self, SetupScoreAppCommandError> {
        if !(1..=6).contains(&clear_height) {
            return Err(SetupScoreAppCommandError::ClearHeightInvalid);
        }
        if document.visible_height() > clear_height {
            return Err(SetupScoreAppCommandError::DocumentOutsideClearHeight);
        }
        if coverage_execution_policy.requested_backend() != RequestedSearchBackend::Cpu
            || coverage_execution_policy.allow_backend_fallback()
            || coverage_execution_policy.max_memory_mib().is_some()
        {
            return Err(SetupScoreAppCommandError::CoverageExecutionPolicyInvalid);
        }
        let continuation_execution_policy = score_execution_policy(&coverage_execution_policy);

        let document_format = document.format();
        let document_hash = document.document_hash().to_owned();
        let source_page_count = document.source_page_count();
        // The decoded document already guarantees one base, piece count,
        // and unique color identities. The command supplies one rule, hold
        // policy and queue. Equal occupied targets therefore differ only
        // by the colored filter, which the producer can evaluate as a set.
        let mut pages: Vec<_> = document.candidates().iter().collect();
        pages.sort_unstable_by_key(|page| page.completed_board_mask());
        let groups = pages.chunk_by(|a, b| a.completed_board_mask() == b.completed_board_mask());
        let mut candidates = Vec::new();
        let visible_cell_count = usize::from(clear_height) * 10;
        let visible_mask = (1_u64 << visible_cell_count) - 1;
        for group in groups {
            let candidate = group[0];
            let completed_board_mask = candidate.completed_board_mask();
            if completed_board_mask & !visible_mask != 0 {
                return Err(SetupScoreAppCommandError::DocumentOutsideClearHeight);
            }

            let field = BuildProbabilityField::from_words_preserving_height(
                clear_height,
                [candidate.initial_board_mask(), 0, 0, 0],
                [candidate.target_cells_mask(), 0, 0, 0],
            )
            .map_err(|_| SetupScoreAppCommandError::CoverageQueryInvalid)?
            .with_horizontal_mirror_included(false);
            let setup_piece_count = field.target_piece_count();
            if setup_piece_count != document.setup_piece_count() {
                return Err(SetupScoreAppCommandError::CoverageQueryInvalid);
            }
            let compact_base = field
                .compact_base_mask()
                .ok_or(SetupScoreAppCommandError::CoverageQueryInvalid)?;
            let mut setup_query = PcScenarioQuery::new(
                PcScenarioBoard::standard_10(u16::from(clear_height), compact_base),
                setup_queue.clone(),
                PieceWindow::new(setup_piece_count),
            )
            .with_rule(rule)
            .with_exact_pieces(Some(setup_piece_count))
            .with_min_remaining_queue(0)
            .with_allow_hold(setup_hold_enabled)
            .with_count_policy(PcCountPolicy::CountUnique)
            .with_objective(ObjectivePolicy::unique())
            .with_retained_trace_limit(1)
            .with_execution_policy(coverage_execution_policy.clone());
            if let Some(length) = setup_standard_bag_len {
                setup_query =
                    setup_query
                        .with_supply_window_size(SupplyWindowSize::new(length.min(
                            setup_piece_count.saturating_add(usize::from(setup_hold_enabled)),
                        )));
            }
            let coverage_query = BuildProbabilityQuery::new(setup_query, field)
                .with_aggregation(BuildProbabilityAggregation::Buildability)
                .with_solution_probability_policy(BuildSolutionProbabilityPolicy::Include);
            let target = BuildSuppliedSolutionSetV1::new(
                clear_height,
                group.len(),
                document_hash.as_str(),
                group.iter().map(|page| page.identity()),
            )
            .map_err(|_| SetupScoreAppCommandError::CoverageRequestInvalid)?;
            // BuildSuppliedSolutionSet sorts the identities. Its candidate
            // keys use the same colored_candidate_key as the Setup decoder.
            let candidate_ids = target.candidate_keys().to_vec();
            let coverage = BuildEvaluateCoverV1Request::new(coverage_query, target)
                .map_err(|_| SetupScoreAppCommandError::CoverageRequestInvalid)?;

            let normalized_board =
                PcScenarioBoard::standard_10(u16::from(clear_height), completed_board_mask)
                    .after_initial_line_clear();
            let occupied = normalized_board.occupied_mask().count_ones() as usize;
            let empty_cells = visible_cell_count
                .checked_sub(occupied)
                .ok_or(SetupScoreAppCommandError::CompletedBoardInvalid)?;
            if empty_cells == 0 || empty_cells % 4 != 0 {
                return Err(SetupScoreAppCommandError::ContinuationPieceCountInvalid);
            }
            let continuation_piece_count = empty_cells / 4;
            if continuation_piece_count > 15 {
                return Err(SetupScoreAppCommandError::ContinuationPieceCountInvalid);
            }
            let mut continuation = PcScenarioQuery::new(
                normalized_board,
                solution_queue.clone(),
                PieceWindow::new(continuation_piece_count),
            )
            .with_rule(rule)
            .with_exact_pieces(Some(continuation_piece_count))
            .with_min_remaining_queue(0)
            .with_allow_hold(false)
            .with_count_policy(PcCountPolicy::CountAll)
            .with_objective(
                ObjectivePolicy::all()
                    .with_score_profile(score_profile)
                    .with_initial_b2b(initial_b2b),
            )
            .with_retained_trace_limit(1)
            .with_execution_policy(continuation_execution_policy.clone());
            if let Some(length) = solution_standard_bag_len {
                continuation = continuation.with_supply_window_size(SupplyWindowSize::new(
                    length.min(continuation_piece_count),
                ));
            }
            candidates.push(SetupScoreCandidateRequest {
                candidate_ids,
                completed_board_mask,
                coverage,
                continuation,
            });
        }
        Ok(Self {
            document_format,
            document_hash,
            source_page_count,
            rule,
            score_profile,
            initial_b2b,
            candidates,
        })
    }

    pub const fn document_format(&self) -> crate::FieldDocumentFormat {
        self.document_format
    }

    pub fn document_hash(&self) -> &str {
        &self.document_hash
    }

    pub const fn source_page_count(&self) -> usize {
        self.source_page_count
    }

    pub const fn score_profile(&self) -> ScoreProfileSelection {
        self.score_profile
    }

    pub const fn rule(&self) -> RuleProfile {
        self.rule
    }

    pub const fn initial_b2b(&self) -> u32 {
        self.initial_b2b
    }

    /// Setup-score's coverage candidates are built from one caller policy.
    /// An empty document performs no construction work and loads no accelerator.
    pub(crate) fn exact_accelerator_policy(&self) -> Option<(bool, bool)> {
        let policy = self
            .candidates
            .first()?
            .coverage
            .request_profile_query()
            .core_query()
            .execution_policy();
        Some((
            policy.exact_legal_board_enabled(),
            policy.conditioned_reachability_enabled(),
        ))
    }

    /// Conservative upper bound for every Setup-score owner which remains
    /// live beside one exact PC-score authority during direct App execution.
    pub(crate) fn checked_direct_external_retained_upper_bound_bytes(
        &self,
        parallelism: usize,
    ) -> Option<u128> {
        let mut bytes = (self.document_hash.capacity() as u128).checked_add(
            (self.candidates.capacity() as u128)
                .checked_mul(core::mem::size_of::<SetupScoreCandidateRequest>() as u128)?,
        )?;
        let mut transient = (self.candidates.len() as u128)
            .checked_mul((2 * core::mem::size_of::<usize>()) as u128)?;
        for candidate in &self.candidates {
            bytes = bytes
                .checked_add(
                    (candidate.candidate_ids.capacity() as u128)
                        .checked_mul(core::mem::size_of::<String>() as u128)?,
                )?
                .checked_add(candidate.coverage.checked_retained_capacity_bytes()?)?
                .checked_add(candidate.continuation.checked_retained_capacity_bytes()?)?;
            let pattern_count = candidate.coverage.setup_score_max_patterns();
            let row_bytes =
                PatternBitSet::checked_all_projection(pattern_count)?.storage_retained_bytes;
            let weight_bytes =
                (pattern_count as u128).checked_mul(core::mem::size_of::<f64>() as u128)?;
            // Rows and the union can stay live beside the PC authority.
            transient = transient.checked_add(row_bytes)?.checked_add(weight_bytes)?;
            for id in &candidate.candidate_ids {
                bytes = bytes.checked_add(id.capacity() as u128)?;
                transient = transient
                    .checked_add(id.capacity() as u128)?
                    .checked_add(core::mem::size_of::<ReducedCandidate>() as u128)?
                    .checked_add(core::mem::size_of::<PatternBitSet>() as u128)?
                    .checked_add(row_bytes)?
                    .checked_add(256)?;
            }
        }
        let patterns = self
            .candidates
            .first()
            .map_or(0, |candidate| candidate.coverage.setup_score_max_patterns());
        bytes.checked_add(transient)?.checked_add(
            (priority_reduction_window(patterns, parallelism) as u128)
                .checked_mul(core::mem::size_of::<std::sync::atomic::AtomicU64>() as u128)?,
        )
    }
}

#[derive(Clone, Debug)]
struct ReducedCandidate {
    candidate_id: String,
    completed_board_mask: u64,
    setup_covered_pattern_count: usize,
    setup_covered_probability: String,
    setup_row: PatternBitSet,
    continuation: ValidatedContinuationScore,
}

#[derive(Clone, Debug)]
struct ValidatedContinuationScore {
    probability: String,
    expected_score_bits: u64,
    expected_score: String,
}

impl RunnableAppCommand for SetupScoreAppCommand {
    fn run(self, context: &AppExecutionContext<'_>) -> AppResponse {
        match execute(self, context) {
            Ok(payload) => AppResponse::success(AppRenderModel::Verify(AppMessage::new(
                AppResultKind::Setup,
                Vec::new(),
            )))
            .with_public_product_result(payload, None),
            Err(SetupScoreRunError::Core(error)) => core_execution_error_response(error),
            Err(SetupScoreRunError::Rejected(detail)) => AppResponse::failed(
                AppStatus::ExecutionFailed,
                AppError::new(AppErrorCode::ExecutionFailed, detail),
            ),
        }
    }
}

enum SetupScoreRunError {
    Core(clearra_core_executor::CoreExecutionError),
    Rejected(String),
}

fn execute(
    mut command: SetupScoreAppCommand,
    context: &AppExecutionContext<'_>,
) -> Result<ProductResultPayload, SetupScoreRunError> {
    let candidates = std::mem::take(&mut command.candidates);
    let row_count = candidates.iter().map(|group| group.candidate_ids.len()).sum();
    let mut reduced: Vec<ReducedCandidate> = Vec::with_capacity(row_count);
    let mut continuation_producers = continuation_producer_indices(&candidates);
    let mut canonical_weights = None;
    let mut shared_ordinals = None;
    for (index, candidate) in candidates.into_iter().enumerate() {
        let coverage = candidate
            .coverage
            .execute_setup_score_coverage(
                context.services().core_executor(),
                context.execution_control(),
            )
            .map_err(|error| {
                SetupScoreRunError::Rejected(format!(
                    "setup score Build coverage rejected: {error:?}"
                ))
            })?;
        if let Some(weights) = &canonical_weights {
            if weights != &coverage.weights {
                return Err(SetupScoreRunError::Rejected(
                    "setup score Build pattern weights differ between candidates".to_owned(),
                ));
            }
        }
        let weights = canonical_weights.get_or_insert(coverage.weights);
        if let Some(ordinals) = shared_ordinals {
            if ordinals != coverage.ordinals {
                return Err(SetupScoreRunError::Rejected(
                    "setup score Build coverage ordinals differ between candidates".to_owned(),
                ));
            }
        } else {
            shared_ordinals = Some(coverage.ordinals);
        }

        if context.execution_control().is_cancelled() {
            return Err(SetupScoreRunError::Core(
                clearra_core_executor::CoreExecutionError::Cancelled,
            ));
        }
        let producer = continuation_producers[index];
        let continuation = if producer == index {
            // Later groups can have the same normalized board after clears.
            // Replace the producer's self-index with its first row offset.
            continuation_producers[index] = reduced.len();
            evaluate_continuation(candidate.continuation, context)?
        } else {
            reduced[continuation_producers[producer]].continuation.clone()
        };
        if candidate.candidate_ids.len() != coverage.rows.len() {
            return Err(SetupScoreRunError::Rejected(
                "setup score candidate and coverage counts differ".to_owned(),
            ));
        }
        let continuations = std::iter::repeat_n(continuation, coverage.rows.len());
        for ((candidate_id, setup_row), continuation) in candidate
            .candidate_ids
            .into_iter()
            .zip(coverage.rows)
            .zip(continuations)
        {
            if context.execution_control().is_cancelled() {
                return Err(SetupScoreRunError::Core(
                    clearra_core_executor::CoreExecutionError::Cancelled,
                ));
            }
            // The union probability is reusable precisely for a row equal
            // to that union. Other rows use the same ordered weight sum as
            // a single-color execution, never a share of the group total.
            let setup_covered_probability = if setup_row == coverage.required {
                coverage.union_probability.clone()
            } else {
                union_probability(&setup_row, weights)
                    .map_err(|_| {
                        SetupScoreRunError::Rejected(
                            "setup score row probability is invalid".to_owned(),
                        )
                    })?
                    .get()
                    .to_string()
            };
            reduced.push(ReducedCandidate {
                candidate_id,
                completed_board_mask: candidate.completed_board_mask,
                setup_covered_pattern_count: setup_row.count_ones() as usize,
                setup_covered_probability,
                setup_row,
                continuation,
            });
        }
    }
    let weights = canonical_weights.ok_or_else(|| {
        SetupScoreRunError::Rejected("setup score candidate set is empty".to_owned())
    })?;
    reduced.sort_by(|left, right| {
        f64::from_bits(right.continuation.expected_score_bits)
            .total_cmp(&f64::from_bits(left.continuation.expected_score_bits))
            .then_with(|| left.candidate_id.cmp(&right.candidate_id))
    });
    let average_priority_score =
        reduce_priority_score(&reduced, &weights, context.execution_control())?;
    if !average_priority_score.is_finite() || average_priority_score < 0.0 {
        return Err(SetupScoreRunError::Rejected(
            "setup score reduction produced an invalid average".to_owned(),
        ));
    }
    let ordinal_identity = shared_ordinals
        .ok_or_else(|| {
            SetupScoreRunError::Rejected(
                "setup score Build coverage ordinal identity is missing".to_owned(),
            )
        })?
        .evaluation_identity_component();
    let evaluation_identity_sha256 = evaluation_identity(&command, &ordinal_identity, &reduced);
    let candidates = reduced
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            SetupScoreCandidatePayload::try_new(
                (index + 1).to_string(),
                candidate.candidate_id.as_str(),
                format!("0x{:016x}", candidate.completed_board_mask),
                candidate.setup_covered_pattern_count.to_string(),
                candidate.setup_covered_probability.as_str(),
                candidate.continuation.probability.as_str(),
                candidate.continuation.expected_score.as_str(),
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            SetupScoreRunError::Rejected(format!("setup score Host candidate rejected: {error:?}"))
        })?;
    let payload = SetupScoreRankingPayload::try_new(
        SETUP_SCORE_RESULT_CONTRACT,
        command.document_hash.as_str(),
        evaluation_identity_sha256,
        command.document_format.as_str(),
        command.rule.id().as_str(),
        command.score_profile.as_str(),
        command.initial_b2b.to_string(),
        "unconditional-expected-score-descending-then-canonical-candidate-id",
        command.source_page_count.to_string(),
        candidates.len().to_string(),
        weights.len().to_string(),
        average_priority_score.to_string(),
        true,
        candidates,
    )
    .map_err(|error| {
        SetupScoreRunError::Rejected(format!("setup score Host payload rejected: {error:?}"))
    })?;
    Ok(ProductResultPayload::new(
        "setup.score",
        SETUP_SCORE_RESULT_CONTRACT,
        ProductResultPayloadContent::SetupScoreRanking(payload),
    ))
}

fn priority_reduction_window(patterns: usize, parallelism: usize) -> usize {
    // Keep a team busy for up to 64 words per worker per launch. The
    // projection and the actual scratch use the same 512 KiB ceiling.
    patterns.min(parallelism.max(1).saturating_mul(4096).min(65_536))
}

/// The published ranking is already descending by validated finite score.
/// In each coverage word, the first row containing an unassigned bit wins
/// that queue. Ties have identical scores. Assign each bit once and keep a
/// bounded scalar window, then add its values in the original order so thread
/// completion order cannot change the public f64 result or evaluation proof.
fn reduce_priority_score(
    candidates: &[ReducedCandidate],
    weights: &clearra_coverage::pattern::weighted_pattern_set::WeightedPatternSet,
    control: &clearra_core_domain::execution_cancellation::ExecutionControl,
) -> Result<f64, SetupScoreRunError> {
    use clearra_core_domain::parallel_work::{try_for_each_chunk, ParallelWorkError};
    use std::sync::atomic::{AtomicU64, Ordering};

    let window_size = priority_reduction_window(weights.len(), control.parallelism());
    if window_size == 0 {
        return Ok(0.0);
    }
    // A zero-score winner and an unassigned bit both add zero. All
    // individual (including zero-score) rows stay in the public ranking.
    let candidates = &candidates[..candidates.partition_point(|candidate| {
        f64::from_bits(candidate.continuation.expected_score_bits) > 0.0
    })];
    let mut window = Vec::new();
    window.try_reserve_exact(window_size).map_err(|_| {
        SetupScoreRunError::Rejected("setup score reduction allocation failed".to_owned())
    })?;
    window.resize_with(window_size, || AtomicU64::new(0));
    let mut total = 0.0_f64;
    for first in (0..weights.len()).step_by(window_size) {
        let count = window_size.min(weights.len() - first);
        let words = count.div_ceil(64);
        let grain = words.div_ceil(control.parallelism().max(1).saturating_mul(8));
        try_for_each_chunk(
            control,
            words,
            grain,
            || Ok::<(), SetupScoreRunError>(()),
            |_, range| {
                for word in range {
                    // All multi-window starts are multiples of 256. The
                    // final partial word must ignore non-pattern tail bits.
                    let offset = word * 64;
                    let start = first + offset;
                    let len = (count - offset).min(64);
                    let mut left = u64::MAX >> (64 - len);
                    for candidate in candidates {
                        let mut won = left & candidate.setup_row.word_at(start / 64);
                        left &= !won;
                        let score = f64::from_bits(candidate.continuation.expected_score_bits);
                        while won != 0 {
                            let bit = won.trailing_zeros() as usize;
                            won &= won - 1;
                            let weight =
                                weights.weight(PatternId::new(start + bit)).ok_or_else(|| {
                                    SetupScoreRunError::Rejected(
                                        "setup score pattern weight is missing".to_owned(),
                                    )
                                })?;
                            window[offset + bit]
                                .store((weight.get() * score).to_bits(), Ordering::Relaxed);
                        }
                        if left == 0 {
                            break;
                        }
                    }
                    // Uncovered queues must overwrite any previous window.
                    while left != 0 {
                        let bit = left.trailing_zeros() as usize;
                        left &= left - 1;
                        window[offset + bit].store(0, Ordering::Relaxed);
                    }
                }
                Ok(())
            },
        )
        .map_err(|error| match error {
            ParallelWorkError::Worker(error) => error,
            ParallelWorkError::Cancelled => {
                SetupScoreRunError::Core(clearra_core_executor::CoreExecutionError::Cancelled)
            }
            ParallelWorkError::ThreadSpawnFailed | ParallelWorkError::WorkerPanicked => {
                SetupScoreRunError::Rejected("setup score reduction worker failed".to_owned())
            }
        })?;
        for value in &window[..count] {
            total += f64::from_bits(value.load(Ordering::Relaxed));
        }
        control.report_progress(
            "setup-score-reduction",
            (first + count) as u64,
            Some(weights.len() as u64),
        );
    }
    Ok(total)
}

fn continuation_producer_indices(candidates: &[SetupScoreCandidateRequest]) -> Vec<usize> {
    let mut producers = (0..candidates.len()).collect::<Vec<_>>();
    let mut by_field = producers.clone();
    by_field.sort_unstable_by_key(|&index| {
        let field = candidates[index].continuation.initial_board();
        (
            field.width(),
            field.visible_height(),
            field.occupied_words(),
            index,
        )
    });
    for pair in by_field.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        // Board grouping only locates possible duplicates. Full equality
        // binds queue/window, observation, rule, objective and resource policy.
        if candidates[left].continuation == candidates[right].continuation {
            producers[right] = producers[left];
        }
    }
    producers
}

fn evaluate_continuation(
    query: PcScenarioQuery,
    context: &AppExecutionContext<'_>,
) -> Result<ValidatedContinuationScore, SetupScoreRunError> {
    let authority = match PcScoreCompiledAuthority::compile_scenario(
        query,
        PcScoreIngressOrigin::CanonicalPcScore,
    ) {
        Ok(authority) => authority,
        Err(PcScoreCompiledAuthorityError::ResourceAdmission(report)) => {
            return Err(SetupScoreRunError::Core(
                clearra_core_executor::CoreExecutionError::resource_incomplete(
                    "execution-admission",
                    0,
                    *report,
                ),
            ));
        }
        Err(PcScoreCompiledAuthorityError::ProblemCompile(error)) => {
            return Err(SetupScoreRunError::Rejected(format!(
                "setup score continuation compile failed: {error:?}"
            )));
        }
        Err(PcScoreCompiledAuthorityError::Contract(error)) => {
            return Err(SetupScoreRunError::Rejected(format!(
                "setup score continuation contract rejected: {error}"
            )));
        }
    };
    let (_, evidence) = context
        .services()
        .core_executor()
        .execute_pc_score_with_control(
            &authority,
            context.pc_score_external_retained_context_bytes(),
            context.execution_control(),
        )
        .map_err(SetupScoreRunError::Core)?;
    let score = evidence.report();
    Ok(ValidatedContinuationScore {
        probability: score.covered_probability().to_owned(),
        expected_score_bits: score.unconditional_expected_score_bits(),
        expected_score: score.unconditional_expected_score().to_owned(),
    })
}

fn score_execution_policy(coverage_policy: &PcExecutionPolicy) -> PcExecutionPolicy {
    let policy = PcExecutionPolicy::mvp_default()
        .with_requested_backend(RequestedSearchBackend::Cpu)
        .with_allow_backend_fallback(false)
        .with_exact_legal_board_enabled(coverage_policy.exact_legal_board_enabled())
        .with_conditioned_reachability_enabled(coverage_policy.conditioned_reachability_enabled())
        .with_max_patterns(PC_SCORE_MAX_PATTERNS);

    #[cfg(target_family = "wasm")]
    {
        // Browser workers own separate WASM module instances. A Setup-score
        // continuation therefore remains a one-worker child; the host-side
        // coordinator owns any wider coverage policy.
        let _ = coverage_policy;
        policy.with_workers(1)
    }

    #[cfg(not(target_family = "wasm"))]
    {
        let use_all = coverage_policy.use_all_logical_processors();
        let effective_workers = coverage_policy.workers();
        // `with_worker_policy` deliberately clears an Auto ceiling. Rebuild a
        // hardware ceiling which preserves the already-clamped effective
        // width while retaining Auto versus Fixed and the n-1/use-all rule.
        let effective_hardware_limit = if use_all {
            effective_workers
        } else {
            effective_workers.saturating_add(1)
        };
        policy
            .with_worker_policy(coverage_policy.worker_policy())
            .with_worker_hardware_limit(effective_hardware_limit)
            .with_use_all_logical_processors(use_all)
            .with_cpu_warmup(coverage_policy.cpu_warmup())
    }
}

fn evaluation_identity(
    command: &SetupScoreAppCommand,
    pattern_universe_identity: &str,
    candidates: &[ReducedCandidate],
) -> String {
    let mut hasher = Sha256::new();
    // This is an evidence-hash domain, independent of the public payload schema.
    hasher.update(b"clearra.setup-score-evaluation.v2\0");
    for value in [
        command.document_hash.as_str(),
        pattern_universe_identity,
        command.document_format.as_str(),
        command.rule.id().as_str(),
        command.score_profile.as_str(),
    ] {
        hash_text(&mut hasher, value);
    }
    hasher.update(command.initial_b2b.to_be_bytes());
    hasher.update((candidates.len() as u128).to_be_bytes());
    for candidate in candidates {
        hash_text(&mut hasher, candidate.candidate_id.as_str());
        hasher.update(candidate.completed_board_mask.to_be_bytes());
        hasher.update(candidate.continuation.expected_score_bits.to_be_bytes());
        hash_text(&mut hasher, candidate.continuation.probability.as_str());
        hasher.update((candidate.setup_covered_pattern_count as u128).to_be_bytes());
        for pattern in candidate
            .setup_row
            .covered_patterns_before(candidate.setup_row.pattern_count())
        {
            hasher.update((pattern.index() as u128).to_be_bytes());
        }
    }
    format!("{:x}", hasher.finalize())
}

fn hash_text(hasher: &mut Sha256, value: &str) {
    hasher.update((value.len() as u128).to_be_bytes());
    hasher.update(value.as_bytes());
}

#[cfg(test)]
mod tests {
    use clearra_ctk3::{encode_ctk3, Ctk3Color, Ctk3Document, Ctk3Page, Ctk3Piece};
    #[cfg(target_family = "wasm")]
    use clearra_pc_graph::request::WorkerPolicy;
    use clearra_rules::profile::rule_profile::RuleProfileId;
    use clearra_supply::queue::queue_parser;

    use super::*;

    fn setup_score_document() -> SetupScoreDocumentV1 {
        let mut cells = vec![Ctk3Color::Empty; 20];
        cells[0..4].fill(Ctk3Color::Piece(Ctk3Piece::I));
        let source = encode_ctk3(&Ctk3Document::new(10, vec![Ctk3Page::new(2, cells)]))
            .expect("Setup-score CTK3 fixture");
        SetupScoreDocumentV1::decode(crate::FieldDocumentFormat::Ctk3, &source)
            .expect("canonical Setup-score document")
    }

    fn setup_score_command(policy: PcExecutionPolicy) -> SetupScoreAppCommand {
        SetupScoreAppCommand::new(
            setup_score_document(),
            PcQueueInput::fixed_sequence(
                queue_parser::parse_fixed_sequence("I").expect("Setup queue"),
            ),
            None,
            PcQueueInput::fixed_sequence(
                queue_parser::parse_fixed_sequence("OTSJ").expect("continuation queue"),
            ),
            None,
            2,
            false,
            ScoreProfileSelection::Tetrio,
            0,
            RuleProfile::new(RuleProfileId::SrsPlus),
            policy,
        )
        .expect("valid Setup-score command")
    }

    #[test]
    fn setup_score_groups_only_identical_targets_and_keeps_every_color() {
        let page = |piece, offset: usize| {
            let mut cells = vec![Ctk3Color::Empty; 20];
            cells[offset..offset + 4].fill(Ctk3Color::Piece(piece));
            Ctk3Page::new(2, cells)
        };
        let pages = vec![
            page(Ctk3Piece::I, 0),
            page(Ctk3Piece::I, 1),
            page(Ctk3Piece::O, 0),
        ];
        let source = encode_ctk3(&Ctk3Document::new(10, pages)).unwrap();
        let document = SetupScoreDocumentV1::decode(crate::FieldDocumentFormat::Ctk3, &source)
            .unwrap();
        let command = SetupScoreAppCommand::new(
            document.clone(),
            PcQueueInput::fixed_sequence(queue_parser::parse_fixed_sequence("I").unwrap()),
            None,
            PcQueueInput::fixed_sequence(queue_parser::parse_fixed_sequence("OTSJ").unwrap()),
            None,
            2,
            false,
            ScoreProfileSelection::Tetrio,
            0,
            RuleProfile::new(RuleProfileId::SrsPlus),
            PcExecutionPolicy::mvp_default()
                .with_requested_backend(RequestedSearchBackend::Cpu)
                .with_allow_backend_fallback(false),
        )
        .unwrap();
        assert_eq!(command.candidates.len(), 2);
        for group in command.candidates {
            let expected: Vec<_> = document
                .candidates()
                .iter()
                .filter(|page| page.completed_board_mask() == group.completed_board_mask)
                .map(|page| page.candidate_id().to_owned())
                .collect();
            assert_eq!(group.candidate_ids, expected);
        }
    }

    #[test]
    fn setup_score_priority_words_match_scalar_for_ties_gaps_and_last_window() {
        use clearra_core_domain::execution_cancellation::ExecutionControl;
        use clearra_coverage::pattern::{
            pattern_bitset::PatternBitSet, weighted_pattern_set::WeightedPatternSet,
        };
        for n in [1_usize, 63, 64, 65, 256, 257, 1037, 12_289] {
            let weights = WeightedPatternSet::uniform(n).unwrap();
            let candidates = [99.25_f64, 99.25, 70.0, 0.125, 0.0]
                .into_iter()
                .enumerate()
                .map(|(i, score)| {
                    let mut setup_row = PatternBitSet::new(n);
                    for bit in 0..n {
                        if bit % (i + 2) == 0 && bit % 19 != 18 {
                            setup_row.insert(PatternId::new(bit)).unwrap();
                        }
                    }
                    ReducedCandidate {
                        candidate_id: i.to_string(),
                        completed_board_mask: 0,
                        setup_covered_pattern_count: setup_row.count_ones() as usize,
                        setup_covered_probability: String::new(),
                        setup_row,
                        continuation: ValidatedContinuationScore {
                            probability: String::new(),
                            expected_score: score.to_string(),
                            expected_score_bits: score.to_bits(),
                        },
                    }
                })
                .collect::<Vec<_>>();
            let expected: f64 = (0..n)
                .map(|bit| {
                    let pattern = PatternId::new(bit);
                    let best = candidates
                        .iter()
                        .filter(|c| c.setup_row.contains(pattern))
                        .map(|c| f64::from_bits(c.continuation.expected_score_bits))
                        .reduce(f64::max)
                        .unwrap_or(0.0);
                    weights.weight(pattern).unwrap().get() * best
                })
                .sum();
            for workers in [1, 3] {
                let actual = reduce_priority_score(
                    &candidates,
                    &weights,
                    &ExecutionControl::default().with_parallelism(workers),
                )
                .ok()
                .unwrap();
                assert_eq!(actual.to_bits(), expected.to_bits());
            }
        }
    }

    #[test]
    fn setup_score_reuse_requires_full_continuation_query_not_candidate_identity() {
        let policy = PcExecutionPolicy::mvp_default()
            .with_requested_backend(RequestedSearchBackend::Cpu)
            .with_allow_backend_fallback(false);
        let mut first = setup_score_command(policy).candidates.remove(0);
        first.continuation = first.continuation.with_initial_board(
            PcScenarioBoard::standard_10_from_words(7, [0xf, 1, 0, 0]).unwrap(),
        );
        let mut same_board_different_candidate = first.clone();
        same_board_different_candidate.candidate_ids[0].push_str("-colored");
        let mut high_word_differs = same_board_different_candidate.clone();
        high_word_differs.continuation = high_word_differs.continuation.with_initial_board(
            PcScenarioBoard::standard_10_from_words(7, [0xf, 2, 0, 0]).unwrap(),
        );
        let mut observation_differs = first.clone();
        observation_differs.continuation = observation_differs
            .continuation
            .with_queue_observation_policy(clearra_supply::QueueObservationPolicy::VisibleSeven);
        assert_eq!(
            continuation_producer_indices(&[
                first,
                high_word_differs,
                same_board_different_candidate,
                observation_differs,
            ]),
            [0, 1, 0, 3]
        );
    }

    #[test]
    fn setup_score_evaluation_identity_binds_covered_ordinals_not_just_count() {
        use clearra_coverage::pattern::pattern_bitset::PatternBitSet;

        let command = setup_score_command(
            PcExecutionPolicy::mvp_default()
                .with_requested_backend(RequestedSearchBackend::Cpu)
                .with_allow_backend_fallback(false),
        );
        let candidate = |ordinal| {
            let mut setup_row = PatternBitSet::new(2);
            setup_row.insert(PatternId::new(ordinal)).unwrap();
            ReducedCandidate {
                candidate_id: command.candidates[0].candidate_ids[0].clone(),
                completed_board_mask: command.candidates[0].completed_board_mask,
                setup_covered_pattern_count: 1,
                setup_covered_probability: "0.5".to_owned(),
                setup_row,
                continuation: ValidatedContinuationScore {
                    probability: "1".to_owned(),
                    expected_score_bits: 1.0_f64.to_bits(),
                    expected_score: "1".to_owned(),
                },
            }
        };
        assert_ne!(
            evaluation_identity(&command, "same-axis", &[candidate(0)]),
            evaluation_identity(&command, "same-axis", &[candidate(1)])
        );
    }

    #[test]
    fn setup_score_preserves_both_accelerator_switches_in_coverage_and_continuation() {
        for legal in [false, true] {
            for conditioned in [false, true] {
                let policy = PcExecutionPolicy::mvp_default()
                    .with_requested_backend(RequestedSearchBackend::Cpu)
                    .with_allow_backend_fallback(false)
                    .with_exact_legal_board_enabled(legal)
                    .with_conditioned_reachability_enabled(conditioned);
                let command = setup_score_command(policy);
                assert_eq!(
                    crate::AppCommand::SetupScore(command.clone()).exact_accelerator_policy(),
                    Some((legal, conditioned))
                );
                let candidate = command.candidates.first().expect("Setup-score candidate");
                let coverage = candidate
                    .coverage
                    .request_profile_query()
                    .core_query()
                    .execution_policy();
                let continuation = candidate.continuation.execution_policy();
                for selected in [coverage, continuation] {
                    assert_eq!(selected.exact_legal_board_enabled(), legal);
                    assert_eq!(selected.conditioned_reachability_enabled(), conditioned);
                }
            }
        }
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn setup_score_continuation_inherits_native_cpu_parallel_controls_only() {
        let baseline = PcExecutionPolicy::mvp_default();
        let policies = [
            baseline
                .clone()
                .with_requested_backend(RequestedSearchBackend::Cpu)
                .with_workers(3)
                .with_worker_hardware_limit(4)
                .with_cpu_warmup(true)
                .with_allow_backend_fallback(false),
            baseline
                .with_requested_backend(RequestedSearchBackend::Cpu)
                .with_automatic_worker_limit(2)
                .with_worker_hardware_limit(8)
                .with_use_all_logical_processors(true)
                .with_allow_backend_fallback(false),
        ];

        for coverage_policy in policies {
            let expected_worker_policy = coverage_policy.worker_policy();
            let expected_workers = coverage_policy.workers();
            let expected_use_all = coverage_policy.use_all_logical_processors();
            let expected_cpu_warmup = coverage_policy.cpu_warmup();
            let command = setup_score_command(coverage_policy);
            let continuation = command
                .candidates
                .first()
                .expect("Setup-score candidate")
                .continuation
                .execution_policy();

            assert_eq!(continuation.worker_policy(), expected_worker_policy);
            assert_eq!(continuation.workers(), expected_workers);
            assert_eq!(continuation.use_all_logical_processors(), expected_use_all);
            assert_eq!(continuation.cpu_warmup(), expected_cpu_warmup);
            assert_eq!(
                continuation.requested_backend(),
                RequestedSearchBackend::Cpu
            );
            assert!(!continuation.allow_backend_fallback());
            assert!(!continuation.gpu_warmup());
            assert!(!continuation.precompute_build_dependencies());
            assert_eq!(continuation.max_memory_mib(), None);
            assert_eq!(continuation.max_patterns(), PC_SCORE_MAX_PATTERNS);
        }
    }

    #[test]
    #[cfg(target_family = "wasm")]
    fn setup_score_continuation_keeps_one_worker_per_wasm_instance() {
        let command = setup_score_command(
            PcExecutionPolicy::mvp_default()
                .with_requested_backend(RequestedSearchBackend::Cpu)
                .with_workers(4)
                .with_worker_hardware_limit(4)
                .with_use_all_logical_processors(true)
                .with_allow_backend_fallback(false),
        );
        let continuation = command
            .candidates
            .first()
            .expect("Setup-score candidate")
            .continuation
            .execution_policy();
        assert_eq!(continuation.worker_policy(), WorkerPolicy::Fixed(1));
        assert_eq!(continuation.workers(), 1);
    }
}
