use clearra_core_domain::piece::{piece_kind::PieceKind, rotation::RotationState};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ForwardSpinGroup {
    T,
    Other,
    Integrated,
}

impl ForwardSpinGroup {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::T => "t",
            Self::Other => "other",
            Self::Integrated => "integrated",
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ForwardPathStep {
    piece: PieceKind,
    rotation: RotationState,
    placement_rotation: RotationState,
    x: i8,
    y: i8,
    hold_decision: &'static str,
    cleared_lines: u8,
    spin: Option<(char, bool)>,
    damage: u32,
    total_damage: u32,
    placement_mask: [u64; 4],
    cleared_row_mask: u32,
    board_after: [u64; 4],
}

impl ForwardPathStep {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        piece: PieceKind,
        rotation: RotationState,
        placement_rotation: RotationState,
        x: i8,
        y: i8,
        hold_decision: &'static str,
        cleared_lines: u8,
        spin: Option<(char, bool)>,
        damage: u32,
        total_damage: u32,
        placement_mask: [u64; 4],
        cleared_row_mask: u32,
        board_after: [u64; 4],
    ) -> Self {
        Self {
            piece,
            rotation,
            placement_rotation,
            x,
            y,
            hold_decision,
            cleared_lines,
            spin,
            damage,
            total_damage,
            placement_mask,
            cleared_row_mask,
            board_after,
        }
    }

    pub const fn piece(&self) -> PieceKind {
        self.piece
    }
    pub const fn rotation(&self) -> RotationState {
        self.rotation
    }
    pub(crate) const fn placement_rotation(&self) -> RotationState {
        self.placement_rotation
    }
    pub const fn x(&self) -> i8 {
        self.x
    }
    pub const fn y(&self) -> i8 {
        self.y
    }
    pub(crate) fn store_active(&mut self) {
        debug_assert_eq!(self.hold_decision, "none");
        self.hold_decision = "store";
    }
    pub const fn hold_decision(&self) -> &'static str {
        self.hold_decision
    }
    pub const fn cleared_lines(&self) -> u8 {
        self.cleared_lines
    }
    pub const fn spin(&self) -> Option<(char, bool)> {
        self.spin
    }
    pub const fn damage(&self) -> u32 {
        self.damage
    }
    pub const fn total_damage(&self) -> u32 {
        self.total_damage
    }
    pub const fn placement_mask(&self) -> [u64; 4] {
        self.placement_mask
    }
    pub const fn cleared_row_mask(&self) -> u32 {
        self.cleared_row_mask
    }
    pub const fn board_after(&self) -> [u64; 4] {
        self.board_after
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForwardSearchOutcome {
    id: u64,
    source_pattern_index: u32,
    source_queue: Arc<[PieceKind]>,
    group: Option<ForwardSpinGroup>,
    final_board: [u64; 4],
    spin_piece: Option<PieceKind>,
    spin_mini: bool,
    spin_lines: u8,
    ren_count: Option<u8>,
    total_damage: u32,
    // A sole witness needs no decimal allocation, including after wire decode.
    evidence_path_count: Option<Box<str>>,
    evidence_complete: bool,
    path: Vec<ForwardPathStep>,
}

impl ForwardSearchOutcome {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        id: u64,
        source_pattern_index: u32,
        source_queue: Arc<[PieceKind]>,
        group: Option<ForwardSpinGroup>,
        final_board: [u64; 4],
        spin_piece: Option<PieceKind>,
        spin_mini: bool,
        spin_lines: u8,
        ren_count: Option<u8>,
        total_damage: u32,
        path: Vec<ForwardPathStep>,
    ) -> Self {
        Self {
            id,
            source_pattern_index,
            source_queue,
            group,
            final_board,
            spin_piece,
            spin_mini,
            spin_lines,
            ren_count,
            total_damage,
            evidence_path_count: None,
            evidence_complete: true,
            path,
        }
    }

    pub const fn id(&self) -> u64 {
        self.id
    }
    pub const fn source_pattern_index(&self) -> u32 {
        self.source_pattern_index
    }
    pub fn source_queue(&self) -> &[PieceKind] {
        &self.source_queue
    }
    pub const fn group(&self) -> Option<ForwardSpinGroup> {
        self.group
    }
    pub const fn final_board(&self) -> [u64; 4] {
        self.final_board
    }
    pub const fn spin_piece(&self) -> Option<PieceKind> {
        self.spin_piece
    }
    pub const fn spin_mini(&self) -> bool {
        self.spin_mini
    }
    pub const fn spin_lines(&self) -> u8 {
        self.spin_lines
    }
    pub const fn ren_count(&self) -> Option<u8> {
        self.ren_count
    }
    pub const fn total_damage(&self) -> u32 {
        self.total_damage
    }
    /// Exact decimal count of distinct placement-path witnesses folded into this outcome.
    ///
    /// Damage and REN witnesses remain one public outcome per path, so their count is one.
    /// Forward-spin outcomes use terminal spin identity and retain every equivalent path in the
    /// search trace DAG; this field reports the exact folded witness count without materializing
    /// an exponentially duplicated result vector.
    pub fn evidence_path_count(&self) -> &str {
        self.evidence_path_count.as_deref().unwrap_or("1")
    }
    pub const fn evidence_complete(&self) -> bool {
        self.evidence_complete
    }
    pub fn path(&self) -> &[ForwardPathStep] {
        &self.path
    }

    pub(crate) fn with_evidence_path_count(
        mut self,
        count: impl AsRef<str> + Into<Box<str>>,
    ) -> Self {
        let digits: &str = count.as_ref();
        debug_assert!(!digits.is_empty());
        debug_assert!(digits.bytes().all(|byte| byte.is_ascii_digit()));
        debug_assert!(!digits.starts_with('0'));
        self.evidence_path_count = (digits != "1").then(|| count.into());
        self
    }

    pub(crate) fn mark_representative(&mut self) {
        self.evidence_complete = false;
    }
    pub(crate) fn assign_id(&mut self, id: u64) {
        self.id = id;
    }
}

/// Complete producer-owned order used before assigning public candidate IDs.
///
/// The ID itself is deliberately excluded because it is derived from this
/// order. Keeping the comparator beside the outcome contract prevents serial
/// and distributed producers from silently assigning different canonical IDs
/// to the same result family.
pub(crate) fn compare_canonical_outcomes(
    left: &ForwardSearchOutcome,
    right: &ForwardSearchOutcome,
) -> core::cmp::Ordering {
    left.source_pattern_index()
        .cmp(&right.source_pattern_index())
        .then_with(|| left.source_queue().cmp(right.source_queue()))
        .then_with(|| left.group().cmp(&right.group()))
        .then_with(|| left.path().len().cmp(&right.path().len()))
        .then_with(|| left.final_board().cmp(&right.final_board()))
        .then_with(|| left.spin_piece().cmp(&right.spin_piece()))
        .then_with(|| left.spin_mini().cmp(&right.spin_mini()))
        .then_with(|| left.spin_lines().cmp(&right.spin_lines()))
        .then_with(|| left.ren_count().cmp(&right.ren_count()))
        .then_with(|| left.total_damage().cmp(&right.total_damage()))
        .then_with(|| left.evidence_path_count().cmp(right.evidence_path_count()))
        .then_with(|| left.evidence_complete().cmp(&right.evidence_complete()))
        .then_with(|| left.path().cmp(right.path()))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForwardGuaranteeReport {
    pub kind: &'static str,
    pub depth: &'static str,
    pub mirror: &'static str,
    pub total_patterns: usize,
    pub covered_fields: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForwardSearchReport {
    complete: bool,
    initial_board: [u64; 4],
    workers_used: usize,
    visited_states: u64,
    generated_locks: u64,
    peak_frontier: usize,
    // Completed sessions and host renderers can share the same witnesses.
    // Intermediate reports stay uniquely owned while workers merge them.
    outcomes: Arc<Vec<ForwardSearchOutcome>>,
    pub(crate) guarantee: Option<ForwardGuaranteeReport>,
}

impl ForwardSearchReport {
    pub(crate) fn new(
        complete: bool,
        initial_board: [u64; 4],
        workers_used: usize,
        visited_states: u64,
        generated_locks: u64,
        peak_frontier: usize,
        outcomes: Vec<ForwardSearchOutcome>,
    ) -> Self {
        Self {
            complete,
            initial_board,
            workers_used: workers_used.max(1),
            visited_states,
            generated_locks,
            peak_frontier,
            outcomes: Arc::new(outcomes),
            guarantee: None,
        }
    }

    pub const fn guarantee(&self) -> Option<ForwardGuaranteeReport> {
        self.guarantee
    }
    pub(crate) fn keep_representative(&mut self) {
        if let Some((i, _)) = self.outcomes.iter().enumerate().min_by(|(_, a), (_, b)| {
            b.ren_count()
                .cmp(&a.ren_count())
                .then_with(|| b.total_damage().cmp(&a.total_damage()))
                .then_with(|| compare_canonical_outcomes(a, b))
        }) {
            let outcomes = self.outcomes_mut();
            outcomes.swap(0, i);
            outcomes.truncate(1);
            outcomes[0].assign_id(1);
        }
    }
    pub const fn complete(&self) -> bool {
        self.complete
    }
    pub const fn initial_board(&self) -> [u64; 4] {
        self.initial_board
    }
    pub const fn workers_used(&self) -> usize {
        self.workers_used
    }
    pub const fn visited_states(&self) -> u64 {
        self.visited_states
    }
    pub const fn generated_locks(&self) -> u64 {
        self.generated_locks
    }
    pub const fn peak_frontier(&self) -> usize {
        self.peak_frontier
    }
    pub fn outcomes(&self) -> &[ForwardSearchOutcome] {
        &self.outcomes
    }

    /// Core-owned representative from the canonical outcome order.
    ///
    /// Search producers assign ascending numeric IDs in this order. Presenters
    /// that need one witness must use this member and must not rank outcomes
    /// again with host-local criteria.
    pub fn canonical_outcome(&self) -> Option<&ForwardSearchOutcome> {
        self.outcomes.first()
    }

    pub(crate) fn outcomes_mut(&mut self) -> &mut Vec<ForwardSearchOutcome> {
        Arc::make_mut(&mut self.outcomes)
    }
    pub fn maximum_damage(&self) -> Option<u32> {
        self.outcomes
            .iter()
            .filter(|outcome| outcome.ren_count().is_none())
            .map(ForwardSearchOutcome::total_damage)
            .max()
    }

    pub fn maximum_ren(&self) -> Option<u8> {
        self.outcomes
            .iter()
            .filter_map(ForwardSearchOutcome::ren_count)
            .max()
    }

    pub(crate) fn with_workers_used(mut self, workers_used: usize) -> Self {
        self.workers_used = workers_used.max(1);
        self
    }
}
