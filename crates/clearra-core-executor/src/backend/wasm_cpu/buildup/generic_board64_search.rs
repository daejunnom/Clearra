//! Physical BuildUp for one candidate in a generic Board64 frame. The
//! product planner still uses its specialized compact and wide solvers.

use std::collections::{HashMap, HashSet};

use clearra_core_domain::{
    execution_cancellation::ExecutionControl,
    piece::{piece_kind::PieceKind, rotation::RotationState},
    resource::ResourceTruncationReason,
};
use clearra_geometry::layout::board64_layout::Board64Layout;
use clearra_replay::ScoringLockEvidence;
use clearra_rules::kicks::KickTableProfileId;
use clearra_supply::{
    hold::hold_policy::HoldPolicy, piece_source::PieceSourceKind, QueueObservationPolicy,
    SupplyBranchKind, SupplyExecutionAutomaton, SupplyExecutionState, SupplyHoldState,
};

use super::super::{
    generic_geometry::GeometryRealization,
    prefix_dependency::{DependencyCatalog, PrefixDependencies},
    reachability::harddrop_path_mask,
    MAX_BOARD64_PIECES as MAX_CANDIDATE_PLACEMENTS,
};
use super::{merge_deleted_rows, place_and_clear, placement_is_grounded};
use crate::backend::{generic_geometry::GeometryCover, DocumentReachabilityEngine};

const MAX_ORIGINAL_ROWS: usize = u16::BITS as usize;
const MAX_SUPPLY_BRANCHES: usize = 1 + PieceKind::STANDARD_TETROMINOES.len();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GenericBuildUpPlacement {
    pub piece: PieceKind,
    /// Coordinates before line clears, as in the generic geometry stream.
    pub target_cells: u64,
    /// When absent, all grounded rotations matching the geometry are legal
    /// alternatives. An authoritative exact operation must supply its pose.
    pub exact_pose: Option<GenericBuildUpOriginalPose>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GenericBuildUpOriginalPose {
    pub rotation: RotationState,
    pub x: u8,
    pub y: u8,
    /// Exact original deleted-row state, not a minimum required set.
    pub required_deleted_rows: u16,
}

#[derive(Clone, Copy, Debug)]
pub enum GenericBuildUpSource<'a> {
    /// The caller owns one complete, concrete pattern, even when it originated
    /// in an observed or materialized universe. This computes no probability.
    Concrete {
        queue: &'a [PieceKind],
        initial: SupplyExecutionState,
        release_held_at_terminal: bool,
    },
    StandardBag {
        initial: SupplyExecutionState,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GenericBuildUpLimits {
    /// Limits expanded candidate/supply states, not individual movement poses.
    pub max_states: usize,
    /// Bounds the exact suffix memo. After the cap, traversal continues.
    pub max_memo_entries: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GenericBuildUpSupplyAction {
    Queue(SupplyBranchKind),
    ReleaseHeldAtTerminal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GenericBuildUpStep {
    pub placement_index: usize,
    pub rotation: RotationState,
    pub x: u8,
    pub y: u8,
    pub physical_cells: u64,
    pub cleared_original_rows: u16,
    pub supply_action: GenericBuildUpSupplyAction,
    pub supply_after: SupplyExecutionState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GenericBuildUpOutcome {
    Buildable { steps: Vec<GenericBuildUpStep> },
    NotBuildable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenericBuildUpReport {
    pub outcome: GenericBuildUpOutcome,
    pub expanded_states: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GenericBuildUpCountReport {
    /// Concrete lock rotation, placement order, and hold history all contribute
    /// to this multiplicity. Movement paths to a lock do not.
    pub variants: u64,
    pub expanded_states: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GenericBuildUpTSpinEvidence {
    pub step_index: usize,
    pub rotation: ScoringLockEvidence,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenericBuildUpTSpinReport {
    pub build: GenericBuildUpReport,
    /// Only T locks where an exact final-rotation witness exists.
    pub t_spin_evidence: Vec<GenericBuildUpTSpinEvidence>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GenericBuildUpError {
    InvalidRequest,
    UnsupportedScope,
    Cancelled,
    Resource(ResourceTruncationReason),
}

/// Reachability templates are layout/profile-owned and reused across
/// independently supplied geometry covers; search state/memo is per request.
pub struct GenericBoard64BuildUpWorkspace {
    layout: Board64Layout,
    harddrop_only: bool,
    reachability: DocumentReachabilityEngine,
}

impl GenericBoard64BuildUpWorkspace {
    pub fn new(
        layout: Board64Layout,
        kick_profile: KickTableProfileId,
    ) -> Result<Self, GenericBuildUpError> {
        if usize::from(layout.height()) > MAX_ORIGINAL_ROWS {
            return Err(GenericBuildUpError::UnsupportedScope);
        }
        Ok(Self {
            layout,
            harddrop_only: kick_profile == KickTableProfileId::NoKick,
            reachability: DocumentReachabilityEngine::new(
                layout.width() as u8,
                layout.height() as u8,
                kick_profile,
            )
            .ok_or(GenericBuildUpError::UnsupportedScope)?,
        })
    }

    /// Verifies exact existential BuildUp. Resource exhaustion is never an
    /// exact negative.
    pub fn verify(
        &mut self,
        initial_board: u64,
        placements: &[GenericBuildUpPlacement],
        source: GenericBuildUpSource<'_>,
        limits: GenericBuildUpLimits,
        control: &ExecutionControl,
    ) -> Result<GenericBuildUpReport, GenericBuildUpError> {
        let (mut search, root) = self.prepare_search(
            initial_board,
            placements,
            source,
            limits,
            control,
            SearchMemo::Failed(HashSet::new()),
        )?;
        search
            .path
            .try_reserve_exact(placements.len())
            .map_err(|_| GenericBuildUpError::Resource(ResourceTruncationReason::MemoryExceeded))?;
        let found = search.visit::<false>(root)? != 0;
        if control.is_cancelled() {
            return Err(GenericBuildUpError::Cancelled);
        }
        Ok(GenericBuildUpReport {
            outcome: if found {
                GenericBuildUpOutcome::Buildable { steps: search.path }
            } else {
                GenericBuildUpOutcome::NotBuildable
            },
            expanded_states: search.expanded,
        })
    }

    /// Counts all C-style BuildUp histories for one candidate. It does not
    /// retain, score, or rank variants. The memo cap only bounds storage; a
    /// state or variant limit returns typed incompleteness instead of a count.
    pub fn count_all(
        &mut self,
        initial_board: u64,
        placements: &[GenericBuildUpPlacement],
        source: GenericBuildUpSource<'_>,
        limits: GenericBuildUpLimits,
        max_variants: Option<u64>,
        control: &ExecutionControl,
    ) -> Result<GenericBuildUpCountReport, GenericBuildUpError> {
        let (mut search, root) = self.prepare_search(
            initial_board,
            placements,
            source,
            limits,
            control,
            SearchMemo::Completions {
                counts: HashMap::new(),
                variant_limit: max_variants.unwrap_or(u64::MAX),
            },
        )?;
        let variants = search.visit::<true>(root)?;
        if control.is_cancelled() {
            return Err(GenericBuildUpError::Cancelled);
        }
        Ok(GenericBuildUpCountReport {
            variants,
            expanded_states: search.expanded,
        })
    }

    /// Annotates the chosen build witness with the strongest *tier* of
    /// verified final T rotation. This is not a score or alternate build-order
    /// optimizer, and does not inherit C's traversal order inside a tier.
    pub fn verify_with_t_spin_evidence(
        &mut self,
        initial_board: u64,
        placements: &[GenericBuildUpPlacement],
        source: GenericBuildUpSource<'_>,
        limits: GenericBuildUpLimits,
        control: &ExecutionControl,
    ) -> Result<GenericBuildUpTSpinReport, GenericBuildUpError> {
        let build = self.verify(initial_board, placements, source, limits, control)?;
        let mut t_spin_evidence = Vec::new();
        if let GenericBuildUpOutcome::Buildable { steps } = &build.outcome {
            if !self.harddrop_only {
                let mut board = initial_board;
                let width = self.layout.width() as u8;
                let height = self.layout.height() as u8;
                for (step_index, step) in steps.iter().enumerate() {
                    if control.is_cancelled() {
                        return Err(GenericBuildUpError::Cancelled);
                    }
                    if placements[step.placement_index].piece == PieceKind::T {
                        if let Some(rotation) = self.preferred_t_spin_rotation_before_clear(
                            board,
                            step.rotation,
                            step.x,
                            step.y,
                        )? {
                            t_spin_evidence.try_reserve(1).map_err(|_| {
                                GenericBuildUpError::Resource(
                                    ResourceTruncationReason::MemoryExceeded,
                                )
                            })?;
                            t_spin_evidence.push(GenericBuildUpTSpinEvidence {
                                step_index,
                                rotation,
                            });
                        }
                    }
                    board = place_and_clear(width, height, board | step.physical_cells).0;
                }
            }
        }
        if control.is_cancelled() {
            return Err(GenericBuildUpError::Cancelled);
        }
        Ok(GenericBuildUpTSpinReport {
            build,
            t_spin_evidence,
        })
    }

    /// Uses the legacy tier order for a concrete pre-clear T lock: first
    /// success at kick index four, then any other reachable final rotation.
    /// The returned evidence proves the rotation, not a spin classification.
    pub fn preferred_t_spin_rotation_before_clear(
        &mut self,
        board: u64,
        rotation: RotationState,
        x: u8,
        y: u8,
    ) -> Result<Option<ScoringLockEvidence>, GenericBuildUpError> {
        if board & !self.layout.all_cells_mask() != 0 {
            return Err(GenericBuildUpError::InvalidRequest);
        }
        if self.harddrop_only
            || u16::from(x) >= self.layout.width()
            || u16::from(y) >= self.layout.height()
        {
            return Ok(None);
        }
        Ok(self
            .reachability
            .preferred_t_spin_rotation(board, rotation, x as i8, y as i8))
    }

    fn prepare_search<'workspace, 'request, 'queue>(
        &'workspace mut self,
        initial_board: u64,
        placements: &'request [GenericBuildUpPlacement],
        source: GenericBuildUpSource<'queue>,
        limits: GenericBuildUpLimits,
        control: &'request ExecutionControl,
        memo: SearchMemo,
    ) -> Result<(Search<'workspace, 'request, 'queue>, SearchState), GenericBuildUpError> {
        if control.is_cancelled() {
            return Err(GenericBuildUpError::Cancelled);
        }
        if placements.is_empty() {
            return Err(GenericBuildUpError::InvalidRequest);
        }
        if control.partition().count() != 1 || placements.len() > MAX_CANDIDATE_PLACEMENTS {
            return Err(GenericBuildUpError::UnsupportedScope);
        }
        let target = self.validate_placements(initial_board, placements)?;
        let (supply, initial_supply) = Supply::prepare(source, placements.len())?;
        let dependencies = LockDependencies::compile(self.layout, target, placements);
        Ok((
            Search {
                workspace: self,
                supply,
                control,
                placements,
                dependencies,
                limits,
                expanded: 0,
                memo,
                path: Vec::new(),
            },
            SearchState {
                board: initial_board,
                deleted_rows: 0,
                remaining: (1_u16 << placements.len()) - 1,
                supply: initial_supply,
            },
        ))
    }

    /// The geometry stream's preferred rotation is not an exact physical
    /// witness after a clear. Keep the whole shape domain at this boundary.
    pub fn verify_geometry_cover(
        &mut self,
        initial_board: u64,
        cover: &GeometryCover<'_>,
        source: GenericBuildUpSource<'_>,
        limits: GenericBuildUpLimits,
        control: &ExecutionControl,
    ) -> Result<GenericBuildUpReport, GenericBuildUpError> {
        let (placements, count) = cover_placements(cover)?;
        self.verify(initial_board, &placements[..count], source, limits, control)
    }

    pub fn count_all_geometry_cover(
        &mut self,
        initial_board: u64,
        cover: &GeometryCover<'_>,
        source: GenericBuildUpSource<'_>,
        limits: GenericBuildUpLimits,
        max_variants: Option<u64>,
        control: &ExecutionControl,
    ) -> Result<GenericBuildUpCountReport, GenericBuildUpError> {
        let (placements, count) = cover_placements(cover)?;
        self.count_all(
            initial_board,
            &placements[..count],
            source,
            limits,
            max_variants,
            control,
        )
    }

    fn validate_placements(
        &self,
        initial_board: u64,
        placements: &[GenericBuildUpPlacement],
    ) -> Result<u64, GenericBuildUpError> {
        let layout_mask = self.layout.all_cells_mask();
        let mut occupied = initial_board;
        if occupied & !layout_mask != 0 {
            return Err(GenericBuildUpError::InvalidRequest);
        }
        for placement in placements {
            let cells = placement.target_cells;
            if cells.count_ones() != 4 || cells & (occupied | !layout_mask) != 0 {
                return Err(GenericBuildUpError::InvalidRequest);
            }
            if let Some(pose) = placement.exact_pose {
                if u16::from(pose.x) >= self.layout.width()
                    || u16::from(pose.y) >= self.layout.height()
                    || u32::from(pose.required_deleted_rows) >> self.layout.height() != 0
                {
                    return Err(GenericBuildUpError::InvalidRequest);
                }
            }
            occupied |= cells;
        }
        Ok(occupied)
    }

    fn reachable_rotations(
        &mut self,
        board: u64,
        piece: PieceKind,
        lock: ProjectedLock,
        count_all: bool,
    ) -> u8 {
        let ProjectedLock {
            cells,
            x,
            y,
            mut rotations,
        } = lock;
        let width = self.layout.width() as u8;
        if cells & board != 0 || !placement_is_grounded(width, board, cells) {
            return 0;
        }
        if self.harddrop_only {
            // Identical masks have the same vertical sweep, even when each
            // distinct true rotation must contribute a separate history.
            return if harddrop_path_mask(cells, width) & board == 0 {
                rotations
            } else {
                0
            };
        }
        let mut result = 0;
        while rotations != 0 {
            let index = rotations.trailing_zeros() as usize;
            rotations &= rotations - 1;
            let reached = self.reachability.check_lock(
                board,
                piece,
                RotationState::ALL[index],
                x as i8,
                y as i8,
            );
            if reached.reachable && reached.lock_mask == cells {
                result |= 1 << index;
                if !count_all {
                    break;
                }
            }
        }
        result
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct ProjectedLock {
    cells: u64,
    x: u8,
    y: u8,
    rotations: u8,
}

#[derive(Clone, Copy, Default)]
struct LockDomain {
    occupied: u16,
    gaps: u16,
    // Pose with exactly the internal gaps removed, no lower rows removed.
    lock: ProjectedLock,
}

impl LockDomain {
    fn project(&self, width: u8, deleted: u16) -> Option<ProjectedLock> {
        if self.occupied & deleted != 0 || self.gaps & !deleted != 0 {
            return None;
        }
        // Connected tetrominoes span consecutive physical rows. Once the
        // internal gaps are gone, any other deletion is above the footprint
        // or translates all four cells by the same number of rows.
        let below = (deleted & ((1_u16 << self.lock.y) - 1)).count_ones() as u8;
        Some(ProjectedLock {
            cells: self.lock.cells >> (width * below),
            y: self.lock.y - below,
            ..self.lock
        })
    }
}

struct LockDependencies {
    domains: [LockDomain; MAX_CANDIDATE_PLACEMENTS],
    completed: u16,
    stalled: bool,
}

impl DependencyCatalog for LockDependencies {
    fn occupied(&self, id: u32) -> u32 {
        u32::from(self.domains[id as usize].occupied)
    }

    fn completable(&self) -> u32 {
        u32::from(self.completed)
    }
}

impl LockDependencies {
    fn compile(layout: Board64Layout, target: u64, placements: &[GenericBuildUpPlacement]) -> Self {
        let width = layout.width() as u8;
        // Disjoint target ownership and stable compaction imply that each
        // nonempty final row must be full, irrespective of the lock order.
        let (residue, completed, _) = place_and_clear(width, layout.height() as u8, target);
        let mut plan = Self {
            domains: [LockDomain::default(); MAX_CANDIDATE_PLACEMENTS],
            completed,
            stalled: residue != 0,
        };
        if plan.stalled {
            return plan;
        }
        let mut order = PrefixDependencies::default();
        let mut indices = [0; MAX_CANDIDATE_PLACEMENTS];
        for (index, placement) in placements.iter().enumerate() {
            let mut cells = placement.target_cells;
            let mut x = width;
            let mut occupied = 0_u16;
            while cells != 0 {
                let bit = cells.trailing_zeros() as u8;
                x = x.min(bit % width);
                occupied |= 1 << (bit / width);
                cells &= cells - 1;
            }
            let y = occupied.trailing_zeros() as u8;
            plan.domains[index].occupied = occupied;
            indices[index] = index as u32;
            order.append(&plan, &indices);
            let gaps = plan.deletion_edges(index as u32).1 as u16;
            // Surviving original rows project injectively, so an exact
            // anchor cannot become equal to a different surviving anchor.
            if order.stalled()
                || placement.exact_pose.is_some_and(|pose| {
                    pose.x != x
                        || pose.y != y
                        || gaps & !pose.required_deleted_rows != 0
                        || pose.required_deleted_rows & (!completed | occupied) != 0
                })
            {
                plan.stalled = true;
                break;
            }
            let mut lock = ProjectedLock {
                x,
                y,
                ..Default::default()
            };
            for rotation in RotationState::ALL {
                if placement
                    .exact_pose
                    .is_some_and(|pose| pose.rotation != rotation)
                {
                    continue;
                }
                let realization = GeometryRealization {
                    piece: placement.piece,
                    target_cells: placement.target_cells,
                    minimum_deleted_rows: gaps,
                    rotation,
                    target_x: x as i8,
                    target_anchor_y: y as i8,
                };
                if let Some(valid) = realization.instantiate(layout, gaps) {
                    lock.cells = valid.mask;
                    lock.rotations |= 1 << rotation.quarter_turns();
                }
            }
            if lock.rotations == 0 {
                plan.stalled = true;
                break;
            }
            plan.domains[index] = LockDomain {
                occupied,
                gaps,
                lock,
            };
        }
        plan
    }
}

fn cover_placements(
    cover: &GeometryCover<'_>,
) -> Result<([GenericBuildUpPlacement; MAX_CANDIDATE_PLACEMENTS], usize), GenericBuildUpError> {
    let representatives = cover.representatives();
    let count = representatives.len();
    if count > MAX_CANDIDATE_PLACEMENTS {
        return Err(GenericBuildUpError::UnsupportedScope);
    }
    let mut placements = [GenericBuildUpPlacement {
        piece: PieceKind::I,
        target_cells: 0,
        exact_pose: None,
    }; MAX_CANDIDATE_PLACEMENTS];
    for (placement, representative) in placements.iter_mut().zip(representatives) {
        placement.piece = representative.piece;
        placement.target_cells = representative.target_cells;
    }
    Ok((placements, count))
}

struct Supply<'a> {
    source: GenericBuildUpSource<'a>,
    automaton: SupplyExecutionAutomaton,
}

#[derive(Clone, Copy)]
struct SupplyBranch {
    action: GenericBuildUpSupplyAction,
    next: SupplyExecutionState,
}

impl<'a> Supply<'a> {
    fn prepare(
        source: GenericBuildUpSource<'a>,
        placements: usize,
    ) -> Result<(Self, SupplyExecutionState), GenericBuildUpError> {
        let invalid = |_| GenericBuildUpError::InvalidRequest;
        let (automaton, state) = match source {
            GenericBuildUpSource::Concrete {
                queue,
                initial,
                release_held_at_terminal,
            } => {
                if usize::from(initial.cursor) > queue.len()
                    || queue.len() > usize::from(u16::MAX)
                    || initial.hold_empty != initial.hold_piece.is_none()
                    || initial.hold_policy == HoldPolicy::Forbidden
                        && (!initial.hold_empty || release_held_at_terminal)
                {
                    return Err(GenericBuildUpError::InvalidRequest);
                }
                if initial.source_kind == PieceSourceKind::BagUniverse {
                    return Err(GenericBuildUpError::UnsupportedScope);
                }
                (SupplyExecutionAutomaton::sequence(), initial)
            }
            GenericBuildUpSource::StandardBag { initial } => {
                let automaton = SupplyExecutionAutomaton::for_bag(&PieceKind::STANDARD_TETROMINOES)
                    .map_err(invalid)?;
                let initial = automaton
                    .project_bag_initial_state(
                        initial,
                        initial.hold_policy != HoldPolicy::Forbidden,
                        placements,
                    )
                    .map_err(invalid)?;
                (automaton, initial)
            }
        };
        if state.observation.policy != QueueObservationPolicy::FullQueueOracle {
            return Err(GenericBuildUpError::UnsupportedScope);
        }
        Ok((Self { source, automaton }, state))
    }

    fn branches(
        &self,
        state: SupplyExecutionState,
        piece: PieceKind,
        terminal: bool,
    ) -> Result<[Option<SupplyBranch>; MAX_SUPPLY_BRANCHES], GenericBuildUpError> {
        let mut branches = [None; MAX_SUPPLY_BRANCHES];
        let mut index = 0;
        let mut overflow = false;
        let mut push = |action, next| {
            if let Some(slot) = branches.get_mut(index) {
                *slot = Some(SupplyBranch { action, next });
                index += 1;
            } else {
                overflow = true;
            }
        };
        match self.source {
            GenericBuildUpSource::Concrete {
                queue,
                release_held_at_terminal,
                ..
            } => {
                let cursor = usize::from(state.cursor);
                if let Some(&current) = queue.get(cursor) {
                    let next = queue.get(cursor + 1).copied();
                    for kind in [
                        SupplyBranchKind::Current,
                        SupplyBranchKind::SwapHeld,
                        SupplyBranchKind::StoreCurrent,
                    ] {
                        let permitted = match kind {
                            SupplyBranchKind::Current => {
                                state.hold_policy != HoldPolicy::Required && current == piece
                            }
                            SupplyBranchKind::SwapHeld => {
                                state.hold_state() == SupplyHoldState::Occupied(piece)
                            }
                            SupplyBranchKind::StoreCurrent => {
                                state.hold_state() == SupplyHoldState::Empty && next == Some(piece)
                            }
                        };
                        if permitted {
                            let step = self
                                .automaton
                                .transition(state, kind, current, next)
                                .map_err(|_| GenericBuildUpError::InvalidRequest)?;
                            push(GenericBuildUpSupplyAction::Queue(kind), step.next_state);
                        }
                    }
                } else if release_held_at_terminal && terminal && state.hold_piece == Some(piece) {
                    let mut released = state;
                    released.hold_piece = None;
                    released.hold_empty = true;
                    push(GenericBuildUpSupplyAction::ReleaseHeldAtTerminal, released);
                }
            }
            GenericBuildUpSource::StandardBag { .. } => {
                self.automaton
                    .for_each_matching_bag_step(state, piece, |step| {
                        push(
                            GenericBuildUpSupplyAction::Queue(step.evidence.branch_kind),
                            step.next_state,
                        );
                    })
                    .map_err(|_| GenericBuildUpError::InvalidRequest)?;
            }
        }
        if overflow {
            return Err(GenericBuildUpError::Resource(
                ResourceTruncationReason::FrontierBudgetExceeded,
            ));
        }
        Ok(branches)
    }
}

#[derive(Clone, Copy)]
struct SearchState {
    board: u64,
    deleted_rows: u16,
    remaining: u16,
    supply: SupplyExecutionState,
}

// This memo belongs to exactly one validated input. For every non-root
// subset the original full rows of (initial | executed) are precisely the
// deleted rows, and compacting the rest yields the board. The root is the
// sole state with no executed operations, including on a prefilled field.
// Source, observation, provenance and hold policy are request constants.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct SuffixKey {
    bag_remainder: u64,
    remaining: u16,
    cursor: u16,
    bag_epoch: u16,
    hold_piece: Option<PieceKind>,
}

impl SearchState {
    fn suffix_key(&self) -> SuffixKey {
        SuffixKey {
            remaining: self.remaining,
            cursor: self.supply.cursor,
            hold_piece: self.supply.hold_piece,
            bag_epoch: self.supply.bag_epoch,
            bag_remainder: self.supply.bag_remainder_key,
        }
    }
}

enum SearchMemo {
    Failed(HashSet<SuffixKey>),
    Completions {
        counts: HashMap<SuffixKey, u64>,
        variant_limit: u64,
    },
}

impl SearchMemo {
    fn lookup(&self, state: &SuffixKey) -> Option<u64> {
        match self {
            Self::Failed(states) => states.contains(state).then_some(0),
            Self::Completions { counts, .. } => counts.get(state).copied(),
        }
    }

    fn accept_count(&self, count: Option<u64>) -> Result<u64, GenericBuildUpError> {
        let limit = match self {
            Self::Failed(_) => u64::MAX,
            Self::Completions { variant_limit, .. } => *variant_limit,
        };
        count
            .filter(|&value| value <= limit)
            .ok_or(GenericBuildUpError::Resource(
                ResourceTruncationReason::CandidateBudgetExceeded,
            ))
    }

    fn remember(
        &mut self,
        state: SuffixKey,
        count: u64,
        limit: usize,
    ) -> Result<(), GenericBuildUpError> {
        let exhausted = |_| GenericBuildUpError::Resource(ResourceTruncationReason::MemoryExceeded);
        match self {
            Self::Failed(states) if count == 0 && states.len() < limit => {
                states.try_reserve(1).map_err(exhausted)?;
                states.insert(state);
            }
            Self::Completions { counts, .. } if counts.len() < limit => {
                counts.try_reserve(1).map_err(exhausted)?;
                counts.insert(state, count);
            }
            _ => {}
        }
        Ok(())
    }
}

struct Search<'workspace, 'request, 'queue> {
    workspace: &'workspace mut GenericBoard64BuildUpWorkspace,
    placements: &'request [GenericBuildUpPlacement],
    dependencies: LockDependencies,
    control: &'request ExecutionControl,
    supply: Supply<'queue>,
    limits: GenericBuildUpLimits,
    expanded: usize,
    memo: SearchMemo,
    path: Vec<GenericBuildUpStep>,
}

impl Search<'_, '_, '_> {
    fn visit<const COUNT_ALL: bool>(
        &mut self,
        state: SearchState,
    ) -> Result<u64, GenericBuildUpError> {
        if self.control.is_cancelled() {
            return Err(GenericBuildUpError::Cancelled);
        }
        if state.remaining == 0 {
            let count = u64::from(state.board == 0);
            return if COUNT_ALL {
                self.memo.accept_count(Some(count))
            } else {
                Ok(count)
            };
        }
        let key = state.suffix_key();
        if let Some(count) = self.memo.lookup(&key) {
            return Ok(count);
        }
        if self.expanded == self.limits.max_states {
            return Err(GenericBuildUpError::Resource(
                ResourceTruncationReason::FrontierBudgetExceeded,
            ));
        }
        self.expanded += 1;
        if self.dependencies.stalled {
            return Ok(0);
        }
        let width = self.workspace.layout.width() as u8;
        let height = self.workspace.layout.height() as u8;
        let mut count = 0_u64;
        let mut remaining = state.remaining;
        while remaining != 0 {
            let placement_index = remaining.trailing_zeros() as usize;
            remaining &= remaining - 1;
            let placement = self.placements[placement_index];
            if placement
                .exact_pose
                .is_some_and(|pose| pose.required_deleted_rows != state.deleted_rows)
            {
                continue;
            }
            let Some(lock) =
                self.dependencies.domains[placement_index].project(width, state.deleted_rows)
            else {
                continue;
            };
            let next_remaining = state.remaining & !(1_u16 << placement_index);
            let branches =
                self.supply
                    .branches(state.supply, placement.piece, next_remaining == 0)?;
            if branches[0].is_none() {
                continue;
            }
            let reachable =
                self.workspace
                    .reachable_rotations(state.board, placement.piece, lock, COUNT_ALL);
            if reachable == 0 {
                continue;
            }
            let (board, cleared_current_rows, _) =
                place_and_clear(width, height, state.board | lock.cells);
            let deleted_rows = merge_deleted_rows(height, state.deleted_rows, cleared_current_rows)
                .ok_or(GenericBuildUpError::InvalidRequest)?;
            for branch in branches.into_iter().flatten() {
                let next = SearchState {
                    board,
                    deleted_rows,
                    remaining: next_remaining,
                    supply: branch.next,
                };
                if COUNT_ALL {
                    let child = self.visit::<true>(next)?;
                    let total = child
                        .checked_mul(u64::from(reachable.count_ones()))
                        .and_then(|contribution| count.checked_add(contribution));
                    count = self.memo.accept_count(total)?;
                } else {
                    self.path.push(GenericBuildUpStep {
                        placement_index,
                        rotation: RotationState::ALL[reachable.trailing_zeros() as usize],
                        x: lock.x,
                        y: lock.y,
                        physical_cells: lock.cells,
                        cleared_original_rows: deleted_rows & !state.deleted_rows,
                        supply_action: branch.action,
                        supply_after: branch.next,
                    });
                    if self.visit::<false>(next)? != 0 {
                        return Ok(1);
                    }
                    self.path.pop();
                }
            }
        }
        self.memo
            .remember(key, count, self.limits.max_memo_entries)?;
        Ok(count)
    }
}

#[cfg(test)]
#[path = "generic_board64_search_tests.rs"]
mod tests;
