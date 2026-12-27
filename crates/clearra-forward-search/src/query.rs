use clearra_core_domain::{board::standard_pc_board::Board256Mask, piece::piece_kind::PieceKind};
use clearra_rules::profile::rule_profile::RuleProfileId;
use clearra_scoring::profile::SpinProfileId;
use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ForwardPieceSource {
    FixedQueue(Vec<PieceKind>),
    Pattern(QueuePatternExpression),
}

impl ForwardPieceSource {
    pub fn fixed_queue(queue: Vec<PieceKind>) -> Self {
        Self::FixedQueue(queue)
    }

    pub fn pattern(expression: QueuePatternExpression) -> Self {
        Self::Pattern(expression)
    }

    pub const fn is_pattern(&self) -> bool {
        matches!(self, Self::Pattern(_))
    }

    pub fn sequence_len(&self) -> usize {
        match self {
            Self::FixedQueue(queue) => queue.len(),
            Self::Pattern(expression) => expression.sequence_len(),
        }
    }

    pub fn pattern_count(&self) -> usize {
        match self {
            Self::FixedQueue(_) => 1,
            Self::Pattern(expression) => expression.pattern_count(),
        }
    }

    pub fn sequence_at(&self, pattern_index: usize) -> Vec<PieceKind> {
        match self {
            Self::FixedQueue(queue) => {
                debug_assert_eq!(pattern_index, 0);
                queue.clone()
            }
            Self::Pattern(expression) => expression.sequence_at(pattern_index).into_owned(),
        }
    }

    pub fn fixed_sequence(&self) -> Option<&[PieceKind]> {
        match self {
            Self::FixedQueue(queue) => Some(queue),
            Self::Pattern(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForwardSpinCategory {
    Any,
    T,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForwardSpinLineRequirement {
    Any,
    Exact(u8),
    AtLeast(u8),
}

impl ForwardSpinLineRequirement {
    pub const fn threshold(self) -> Option<u8> {
        match self {
            Self::Any => None,
            Self::Exact(lines) | Self::AtLeast(lines) => Some(lines),
        }
    }

    pub const fn matches(self, lines: u8) -> bool {
        match self {
            Self::Any => true,
            Self::Exact(required) => lines == required,
            Self::AtLeast(required) => lines >= required,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForwardSpinTarget {
    line_requirement: ForwardSpinLineRequirement,
    category: ForwardSpinCategory,
}

impl ForwardSpinTarget {
    pub const fn new(lines: Option<u8>, category: ForwardSpinCategory) -> Self {
        Self::with_line_requirement(
            match lines {
                Some(lines) => ForwardSpinLineRequirement::Exact(lines),
                None => ForwardSpinLineRequirement::Any,
            },
            category,
        )
    }

    pub const fn at_least(lines: u8, category: ForwardSpinCategory) -> Self {
        Self::with_line_requirement(ForwardSpinLineRequirement::AtLeast(lines), category)
    }

    pub const fn with_line_requirement(
        line_requirement: ForwardSpinLineRequirement,
        category: ForwardSpinCategory,
    ) -> Self {
        Self {
            line_requirement,
            category,
        }
    }

    pub const fn lines(self) -> Option<u8> {
        self.line_requirement.threshold()
    }

    pub const fn line_requirement(self) -> ForwardSpinLineRequirement {
        self.line_requirement
    }

    pub const fn matches_lines(self, lines: u8) -> bool {
        self.line_requirement.matches(lines)
    }

    pub const fn category(self) -> ForwardSpinCategory {
        self.category
    }
}

/// One required spin event, independent of the piece category.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForwardSpinKind {
    Any,
    Full,
    Mini,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForwardSpinStep {
    kind: ForwardSpinKind,
    target: ForwardSpinTarget,
}

impl ForwardSpinStep {
    pub const fn new(kind: ForwardSpinKind, target: ForwardSpinTarget) -> Self {
        Self { kind, target }
    }

    pub const fn kind(self) -> ForwardSpinKind {
        self.kind
    }
    pub const fn target(self) -> ForwardSpinTarget {
        self.target
    }
}

impl Default for ForwardSpinTarget {
    fn default() -> Self {
        Self::new(None, ForwardSpinCategory::Any)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForwardSearchMode {
    MaximumDamage,
    DamageAtLeast(u32),
    SpinFinder(ForwardSpinTarget),
    /// Finds every distinct witness attaining the longest uninterrupted line-clear chain.
    ///
    /// The chain starts after initial completed rows have been normalized away, so the first
    /// accepted lock has REN 0. A non-clearing lock is never a continuation of this mode.
    MaximumRen,
}

impl ForwardSearchMode {
    pub const fn is_damage(self) -> bool {
        matches!(self, Self::MaximumDamage | Self::DamageAtLeast(_))
    }

    pub const fn is_ren(self) -> bool {
        matches!(self, Self::MaximumRen)
    }

    pub(crate) const fn preserves_all_paths(self) -> bool {
        matches!(
            self,
            Self::MaximumDamage | Self::DamageAtLeast(_) | Self::SpinFinder(_) | Self::MaximumRen
        )
    }

    pub const fn minimum_damage(self) -> Option<u32> {
        match self {
            Self::DamageAtLeast(damage) => Some(damage),
            Self::MaximumDamage | Self::SpinFinder(_) | Self::MaximumRen => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ForwardLineClearPolicy {
    #[default]
    Any,
    PreserveBackToBack,
}

/// Success is tested on the same path that reaches the post-clear field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForwardGuaranteeKind {
    Build,
    Damage,
    Spin,
}
impl ForwardGuaranteeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Damage => "damage",
            Self::Spin => "spin",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ForwardGuarantee {
    pub kind: ForwardGuaranteeKind,
    pub all_locks: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForwardSearchQuery {
    board: Board256Mask,
    height: u8,
    piece_source: ForwardPieceSource,
    hold_enabled: bool,
    rule_profile: RuleProfileId,
    spin_profile: SpinProfileId,
    initial_combo: Option<u16>,
    initial_back_to_back: Option<u16>,
    line_clear_policy: ForwardLineClearPolicy,
    mode: ForwardSearchMode,
    guarantee: Option<ForwardGuarantee>,
    spin_sequence: Vec<ForwardSpinStep>,
    representative_per_queue: bool,
}

impl ForwardSearchQuery {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        board: Board256Mask,
        height: u8,
        queue: Vec<PieceKind>,
        hold_enabled: bool,
        rule_profile: RuleProfileId,
        spin_profile: SpinProfileId,
        initial_combo: Option<u16>,
        initial_back_to_back: Option<u16>,
        mode: ForwardSearchMode,
    ) -> Self {
        Self::new_with_source(
            board,
            height,
            ForwardPieceSource::fixed_queue(queue),
            hold_enabled,
            rule_profile,
            spin_profile,
            initial_combo,
            initial_back_to_back,
            mode,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_source(
        board: Board256Mask,
        height: u8,
        piece_source: ForwardPieceSource,
        hold_enabled: bool,
        rule_profile: RuleProfileId,
        spin_profile: SpinProfileId,
        initial_combo: Option<u16>,
        initial_back_to_back: Option<u16>,
        mode: ForwardSearchMode,
    ) -> Self {
        Self {
            board,
            height,
            piece_source,
            hold_enabled,
            rule_profile,
            spin_profile,
            initial_combo,
            initial_back_to_back,
            line_clear_policy: ForwardLineClearPolicy::Any,
            guarantee: None,
            spin_sequence: Vec::new(),
            representative_per_queue: false,
            mode,
        }
    }

    pub const fn with_guarantee(mut self, guarantee: ForwardGuarantee) -> Self {
        // A shared build is defined by its post-clear occupancy. Never
        // inherit a damage/spin height from the surrounding search mode.
        if matches!(guarantee.kind, ForwardGuaranteeKind::Build) {
            self.height = crate::FORWARD_BOARD_HEIGHT;
        }
        self.guarantee = Some(guarantee);
        self
    }
    /// Ordered subsequence required on each individual build witness.
    /// One lock can satisfy at most one step. Extra events are allowed.
    pub fn with_spin_sequence(mut self, sequence: Vec<ForwardSpinStep>) -> Self {
        self.spin_sequence = sequence;
        self
    }
    pub fn spin_sequence(&self) -> &[ForwardSpinStep] {
        &self.spin_sequence
    }
    pub const fn guarantee(&self) -> Option<ForwardGuarantee> {
        self.guarantee
    }
    pub const fn with_representative_per_queue(mut self, enabled: bool) -> Self {
        self.representative_per_queue = enabled;
        self
    }
    pub const fn representative_per_queue(&self) -> bool {
        self.representative_per_queue
    }
    pub const fn board(&self) -> Board256Mask {
        self.board
    }

    pub const fn height(&self) -> u8 {
        self.height
    }

    pub const fn piece_source(&self) -> &ForwardPieceSource {
        &self.piece_source
    }

    pub const fn hold_enabled(&self) -> bool {
        self.hold_enabled
    }

    pub const fn rule_profile(&self) -> RuleProfileId {
        self.rule_profile
    }

    pub const fn spin_profile(&self) -> SpinProfileId {
        self.spin_profile
    }

    pub const fn initial_combo(&self) -> Option<u16> {
        self.initial_combo
    }

    pub const fn initial_back_to_back(&self) -> Option<u16> {
        self.initial_back_to_back
    }

    pub const fn line_clear_policy(&self) -> ForwardLineClearPolicy {
        self.line_clear_policy
    }

    pub const fn mode(&self) -> ForwardSearchMode {
        self.mode
    }

    pub const fn with_line_clear_policy(
        mut self,
        line_clear_policy: ForwardLineClearPolicy,
    ) -> Self {
        self.line_clear_policy = line_clear_policy;
        self
    }
}
