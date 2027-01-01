use clearra_core_domain::piece::{piece_kind::PieceKind, rotation::RotationState};
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;
use clearra_replay::{RotationRequest as ReplayRotationRequest, ScoringLockEvidence};
use clearra_rules::{
    kicks::{
        movement::{
            source_ceiling, state_from_index, state_index, RotationTarget, RotationTargets, State,
        },
        KickTableProfile, NoKick, SrsKicks,
    },
    profile::rule_profile::RuleProfileId,
};

use crate::board::ForwardBoard;

mod planes;

const INVALID_STATE: u16 = u16::MAX;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ReachableRotationEdge {
    source: u16,
    slot: u8,
    target: RotationTarget,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ReachableLock {
    pub rotation: RotationState,
    pub x: i8,
    pub y: i8,
    pub mask: ForwardBoard,
    pub evidence: LockEvidence,
    pub immobile: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum LockEvidence {
    NoRotation,
    Rotation {
        from: RotationState,
        request: RotationMove,
        kick_index: u8,
        kick_dx: i8,
        kick_dy: i8,
        predecessor_x: i8,
        predecessor_y: i8,
    },
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum RotationMove {
    Clockwise,
    CounterClockwise,
    HalfTurn,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum ScoringEvidenceClass {
    NoRotation,
    Rotation,
    FinalKickOverride,
}

impl LockEvidence {
    pub fn scoring(self, rotation: RotationState, immobile: bool) -> ScoringLockEvidence {
        match self {
            Self::NoRotation => ScoringLockEvidence::no_rotation(rotation),
            Self::Rotation {
                from,
                request,
                kick_index,
                kick_dx,
                kick_dy,
                predecessor_x,
                predecessor_y,
            } => ScoringLockEvidence::rotation(
                from,
                request.replay(),
                kick_index,
                kick_dx,
                kick_dy,
                predecessor_x,
                predecessor_y,
            ),
        }
        .with_immobile_before_clear(immobile)
    }

    const fn scoring_class(self) -> ScoringEvidenceClass {
        match self {
            Self::NoRotation => ScoringEvidenceClass::NoRotation,
            Self::Rotation {
                request: RotationMove::Clockwise | RotationMove::CounterClockwise,
                kick_index: 4,
                ..
            } => ScoringEvidenceClass::FinalKickOverride,
            Self::Rotation { .. } => ScoringEvidenceClass::Rotation,
        }
    }

    pub(crate) const fn last_action_was_rotation(self) -> bool {
        matches!(self, Self::Rotation { .. })
    }
}

const LOCK_EVIDENCE_CLASS_COUNT: usize = 3;
const LOCK_PRESENCE_WORDS: usize = 4 * 10 * LOCK_EVIDENCE_CLASS_COUNT;

struct DenseLockTable {
    slots: Vec<Option<ReachableLock>>,
    presence_by_rotation_x_class: [u64; LOCK_PRESENCE_WORDS],
}

impl Default for DenseLockTable {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            presence_by_rotation_x_class: [0; LOCK_PRESENCE_WORDS],
        }
    }
}

impl DenseLockTable {
    fn begin(&mut self, state_count: usize) {
        let slot_count = state_count.saturating_mul(LOCK_EVIDENCE_CLASS_COUNT);
        if self.slots.len() < slot_count {
            self.slots.resize(slot_count, None);
        }
        self.presence_by_rotation_x_class.fill(0);
    }

    fn insert(&mut self, state_index: usize, state: State, lock: ReachableLock) {
        let class = scoring_evidence_class_index(lock.evidence.scoring_class());
        let y_bit = 1_u64 << state.y as u32;
        let presence = (state.rotation.quarter_turns() as usize * 10 + state.x as usize)
            * LOCK_EVIDENCE_CLASS_COUNT
            + class;
        if self.presence_by_rotation_x_class[presence] & y_bit != 0 {
            return;
        }
        self.presence_by_rotation_x_class[presence] |= y_bit;
        self.slots[state_index * LOCK_EVIDENCE_CLASS_COUNT + class] = Some(lock);
    }

    fn write_sorted(&self, template: &ReachabilityTemplate, output: &mut Vec<ReachableLock>) {
        output.clear();
        for rotation in RotationState::ALL {
            for x in 0..10_i8 {
                let presence_base = (rotation.quarter_turns() as usize * 10 + x as usize)
                    * LOCK_EVIDENCE_CLASS_COUNT;
                let mut ys = self.presence_by_rotation_x_class[presence_base]
                    | self.presence_by_rotation_x_class[presence_base + 1]
                    | self.presence_by_rotation_x_class[presence_base + 2];
                while ys != 0 {
                    let y = ys.trailing_zeros() as i8;
                    ys &= ys - 1;
                    let state = State { rotation, x, y };
                    let state_index = state_index(10, template.ceiling, state)
                        .expect("dense lock state belongs to its template");
                    let slot_base = state_index * LOCK_EVIDENCE_CLASS_COUNT;
                    let mut candidates = [None; LOCK_EVIDENCE_CLASS_COUNT];
                    let mut count = 0;
                    for class in 0..LOCK_EVIDENCE_CLASS_COUNT {
                        if self.presence_by_rotation_x_class[presence_base + class]
                            & (1_u64 << y as u32)
                            != 0
                        {
                            candidates[count] = self.slots[slot_base + class];
                            count += 1;
                        }
                    }
                    candidates[..count].sort_unstable_by_key(|lock| {
                        lock.map(lock_evidence_sort_key).unwrap_or((
                            u8::MAX,
                            u8::MAX,
                            i8::MAX,
                            i8::MAX,
                        ))
                    });
                    output.extend(candidates[..count].iter().flatten().copied());
                }
            }
        }
    }
}

const fn scoring_evidence_class_index(class: ScoringEvidenceClass) -> usize {
    match class {
        ScoringEvidenceClass::NoRotation => 0,
        ScoringEvidenceClass::Rotation => 1,
        ScoringEvidenceClass::FinalKickOverride => 2,
    }
}

const fn lock_evidence_sort_key(lock: ReachableLock) -> (u8, u8, i8, i8) {
    match lock.evidence {
        LockEvidence::NoRotation => (0, 0, 0, 0),
        LockEvidence::Rotation {
            kick_index,
            predecessor_x,
            predecessor_y,
            ..
        } => (1, kick_index, predecessor_x, predecessor_y),
    }
}

#[derive(Default)]
struct ReachabilityScratch {
    visited: Vec<u16>,
    non_rotation_arrival: Vec<u16>,
    first_rotation_edge: Vec<Option<ReachableRotationEdge>>,
    lock_immobility: Vec<Option<bool>>,
    generation: u16,
    queue: Vec<u16>,
    rotation_edges: Vec<ReachableRotationEdge>,
}

impl ReachabilityScratch {
    fn begin(&mut self, state_count: usize) -> u16 {
        if self.visited.len() < state_count {
            self.visited.resize(state_count, 0);
            self.non_rotation_arrival.resize(state_count, 0);
            self.first_rotation_edge.resize(state_count, None);
            self.lock_immobility.resize(state_count, None);
            self.queue
                .reserve(state_count.saturating_sub(self.queue.capacity()));
        }
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.visited.fill(0);
            self.non_rotation_arrival.fill(0);
            self.generation = 1;
        }
        self.queue.clear();
        self.rotation_edges.clear();
        self.generation
    }
}

// Target probes and independent queues revisit the same parent. Cache only
// movement results, before any target, combo, B2B or queue filtering.
// Height and the kick profile are immutable properties of the workspace.
#[derive(Clone, Copy, Eq, PartialEq)]
struct LockKey {
    board: ForwardBoard,
    piece: PieceKind,
    retain: bool,
    immobile: bool,
}

#[derive(Default)]
struct LockSlot {
    key: Option<LockKey>,
    locks: Vec<ReachableLock>,
}

impl LockKey {
    // Roots have only one board. Keep all evidence variants resident.
    // Deeper states cannot evict the small, heavily shared first layer.
    const ROOTS: usize = 7 * 4;
    const BANK: usize = 256;
    const SLOTS: usize = Self::ROOTS + 2 * Self::BANK;

    fn slot(self, depth: usize) -> usize {
        let id =
            piece_index(self.piece) * 4 + usize::from(self.retain) * 2 + usize::from(self.immobile);
        if depth == 0 {
            return id;
        }
        let [a, b, c, d] = self.board.words();
        let mixed = a ^ b.rotate_left(13) ^ c.rotate_left(29) ^ d.rotate_left(47);
        let hash = (mixed ^ id as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let bucket = (hash >> (64 - Self::BANK.ilog2())) as usize;
        Self::ROOTS + usize::from(depth > 1) * Self::BANK + bucket
    }
}

pub(crate) struct ReachabilityWorkspace {
    cached: Vec<LockSlot>,
    templates: [Option<ReachabilityTemplate>; 7],
    forward: [Option<planes::ForwardPlanes>; 7],
    scratch: ReachabilityScratch,
    locks: DenseLockTable,
    lock_output: Vec<ReachableLock>,
    rule_profile: RuleProfileId,
    height: u8,
}

// A collision shadows all lower cells in its column. This is sufficient
// only for a physical footprint that is already known to be grounded.
#[inline]
pub(crate) fn drop_shadow(before: u128) -> u128 {
    let mut shadow = before | (before >> 10);
    shadow |= shadow >> 20;
    shadow |= shadow >> 40;
    shadow |= shadow >> 80;
    shadow
}

// Starting from any free sky column is legal in the forward movement
// kernel. Walk backwards from the grounded pose along the same row. A
// clear column gives an explicit descent and a horizontal translation
// sequence. A collision or a wall terminates just that direction.
// This gives no evidence of rotation and is never used to prove a spin.
#[inline]
pub(crate) fn can_slide(before: u128, mask: u128, shadow: u128) -> bool {
    const LEFT: u128 = ((1u128 << 120) - 1) / 1023;
    const RIGHT: u128 = LEFT << 9;
    // The last partial row cannot represent all horizontal shifts.
    if mask == 0 || mask >> 120 != 0 || before & mask != 0 {
        return false;
    }
    let mut m = mask;
    while m & LEFT == 0 {
        m >>= 1;
        if m & before != 0 {
            break;
        }
        if m & shadow == 0 {
            return true;
        }
    }
    m = mask;
    while m & RIGHT == 0 {
        m <<= 1;
        if m & before != 0 {
            break;
        }
        if m & shadow == 0 {
            return true;
        }
    }
    false
}

impl ReachabilityWorkspace {
    pub fn new(height: u8, rule_profile: RuleProfileId) -> Result<Self, &'static str> {
        builtin_kick_profile(rule_profile)?;
        Ok(Self {
            cached: Vec::new(),
            templates: std::array::from_fn(|_| None),
            forward: std::array::from_fn(|_| None),
            scratch: ReachabilityScratch::default(),
            locks: DenseLockTable::default(),
            lock_output: Vec::new(),
            rule_profile,
            height,
        })
    }

    pub(crate) const fn height(&self) -> u8 {
        self.height
    }

    /// Geometry-only membership. Any physical orientation with this exact
    /// footprint suffices, including arrivals whose scoring witnesses differ.
    pub(crate) fn can_lock(
        &mut self,
        board: ForwardBoard,
        piece: PieceKind,
        mask: ForwardBoard,
    ) -> bool {
        self.lock_membership(board, piece, mask, false)
    }

    /// Replay a physical in-bounds footprint from a prior witness on a
    /// different board. The new order may have removed its support.
    pub(crate) fn can_replay_lock(
        &mut self,
        board: ForwardBoard,
        piece: PieceKind,
        mask: ForwardBoard,
    ) -> bool {
        let [a, b, c, d] = board.words();
        let [x, y, z, w] = mask.words();
        if c | d | z | w == 0 {
            let before = u128::from(a) | (u128::from(b) << 64);
            let cells = u128::from(x) | (u128::from(y) << 64);
            if cells & (1023 | (before << 10)) == 0 {
                return false;
            }
            let shadow = drop_shadow(before);
            if cells & shadow == 0 || can_slide(before, cells, shadow) {
                return true;
            }
        }
        self.can_lock(board, piece, mask)
    }

    /// Does an ordered rotation land on this exact grounded footprint?
    /// The caller separately checks corners and immobility on the pre-clear
    /// board. This predicate does not distinguish mini and regular spins.
    pub(crate) fn can_rotate_into(
        &mut self,
        board: ForwardBoard,
        piece: PieceKind,
        mask: ForwardBoard,
    ) -> bool {
        self.lock_membership(board, piece, mask, true)
    }

    fn lock_membership(
        &mut self,
        board: ForwardBoard,
        piece: PieceKind,
        mask: ForwardBoard,
        require_rotation: bool,
    ) -> bool {
        let planes = self.forward[piece_index(piece)].get_or_insert_with(|| {
            planes::ForwardPlanes::compile(self.height, piece, self.rule_profile)
        });
        if let Some(found) = planes.can_lock(board, mask, require_rotation) {
            return found;
        }
        self.reachable_locks(board, piece, require_rotation, false)
            .iter()
            .any(|lock| {
                lock.mask == mask && (!require_rotation || lock.evidence.last_action_was_rotation())
            })
    }

    // Cache exact ordered lists, including scalar fallback witnesses. The
    // depth is a replacement hint only. A collision costs one recomputation.
    pub(crate) fn cached_forward_locks(
        &mut self,
        board: ForwardBoard,
        piece: PieceKind,
        retain: bool,
        immobile: bool,
        depth: usize,
    ) -> &[ReachableLock] {
        let key = LockKey {
            board,
            piece,
            retain,
            immobile,
        };
        let i = key.slot(depth);
        if self.cached.is_empty() {
            self.cached.resize_with(LockKey::SLOTS, LockSlot::default);
        }
        if self.cached[i].key != Some(key) {
            self.forward_locks(board, piece, retain, immobile);
            // Bound retained memory even on tall, highly irregular boards.
            // Leave oversized results in the normal reusable scratch buffer.
            if self.lock_output.len() > 128 {
                return &self.lock_output;
            }
            let slot = &mut self.cached[i];
            slot.key = Some(key);
            if self.lock_output.capacity() > 128 {
                // A previous tall parent may have enlarged scratch. Retain
                // that allocation for later large parents without poisoning
                // all subsequent cache fills.
                slot.locks.clear();
                slot.locks.reserve_exact(self.lock_output.len());
                slot.locks.extend_from_slice(&self.lock_output);
            } else {
                std::mem::swap(&mut slot.locks, &mut self.lock_output);
            }
        }
        &self.cached[i].locks
    }

    /// Forward scoring only exposes the arrival class and the physical pose.
    /// Consumers that need the BFS predecessor itself use reachable_locks.
    pub fn forward_locks(
        &mut self,
        board: ForwardBoard,
        piece: PieceKind,
        retain_rotation_evidence: bool,
        measure_immobility: bool,
    ) -> &[ReachableLock] {
        self.collect_forward_locks(
            board,
            piece,
            retain_rotation_evidence,
            measure_immobility,
            false,
        )
    }

    pub(crate) fn collect_forward_locks(
        &mut self,
        board: ForwardBoard,
        piece: PieceKind,
        retain_rotation_evidence: bool,
        measure_immobility: bool,
        fold_aliases: bool,
    ) -> &[ReachableLock] {
        let planes = self.forward[piece_index(piece)].get_or_insert_with(|| {
            planes::ForwardPlanes::compile(self.height, piece, self.rule_profile)
        });
        if planes.solve(
            board,
            retain_rotation_evidence,
            measure_immobility,
            &mut self.lock_output,
            fold_aliases,
        ) {
            &self.lock_output
        } else {
            self.reachable_locks(board, piece, retain_rotation_evidence, measure_immobility)
        }
    }

    pub fn reachable_locks(
        &mut self,
        board: ForwardBoard,
        piece: PieceKind,
        retain_rotation_evidence: bool,
        measure_immobility: bool,
    ) -> &[ReachableLock] {
        let index = piece_index(piece);
        let template = self.templates[index].get_or_insert_with(|| {
            ReachabilityTemplate::compile(self.height, piece, self.rule_profile)
                .expect("validated kick profile")
        });
        match self.height {
            0..=6 => search_reachable_locks::<1>(
                template,
                board,
                &mut self.scratch,
                &mut self.locks,
                &mut self.lock_output,
                retain_rotation_evidence,
                measure_immobility,
            ),
            7..=12 => search_reachable_locks::<2>(
                template,
                board,
                &mut self.scratch,
                &mut self.locks,
                &mut self.lock_output,
                retain_rotation_evidence,
                measure_immobility,
            ),
            _ => search_reachable_locks::<4>(
                template,
                board,
                &mut self.scratch,
                &mut self.locks,
                &mut self.lock_output,
                retain_rotation_evidence,
                measure_immobility,
            ),
        }
        &self.lock_output
    }
}

#[derive(Clone, Copy, Default)]
struct SkyCut {
    queued: usize,
    processed: usize,
}

struct ReachabilityTemplate {
    ceiling: i8,
    allow_180: bool,
    state_masks: Vec<ForwardBoard>,
    lock_inside_field: Vec<bool>,
    translations: Vec<[u16; 3]>,
    upward_translations: Vec<u16>,
    sky_seeds: Vec<u16>,
    sky_order: Vec<u16>,
    sky_cuts: Vec<SkyCut>,
    rotations: RotationTargets,
}

impl ReachabilityTemplate {
    fn compile(
        height: u8,
        piece: PieceKind,
        rule_profile: RuleProfileId,
    ) -> Result<Self, &'static str> {
        let width = 10_u8;
        let profile = builtin_kick_profile(rule_profile)?;
        let allow_180 = profile.supports_180();
        let ceiling = source_ceiling(height, piece, allow_180, profile);
        let state_count = 4 * (ceiling as usize + 1) * width as usize;
        let definition = standard_tetromino_registry()
            .get(piece)
            .expect("standard tetromino exists");
        let mut state_masks = vec![ForwardBoard::EMPTY; state_count];
        let mut valid_states = vec![false; state_count];
        let mut lock_inside_field = vec![false; state_count];
        for rotation in RotationState::ALL {
            let shape = definition.shape(rotation);
            for y in 0..=ceiling {
                for x in 0..width as i8 {
                    let state = State { rotation, x, y };
                    let index = state_index(width, ceiling, state).expect("state in range");
                    let mut mask = ForwardBoard::EMPTY;
                    let mut valid = true;
                    let mut inside = true;
                    for cell in shape.cells() {
                        let cell_x = i16::from(x) + i16::from(cell.x());
                        let cell_y = i16::from(y) + i16::from(cell.y());
                        if cell_x < 0 || cell_x >= i16::from(width) || cell_y < 0 {
                            valid = false;
                            break;
                        }
                        if cell_y >= i16::from(height) {
                            inside = false;
                        } else {
                            mask.insert(cell_y as u16 * u16::from(width) + cell_x as u16);
                        }
                    }
                    if valid {
                        state_masks[index] = mask;
                        valid_states[index] = true;
                        lock_inside_field[index] = inside;
                    }
                }
            }
        }

        let (translations, upward_translations) =
            compile_translations(width, ceiling, &valid_states);
        let sky_seeds = (0..state_count)
            .filter(|index| {
                let state = state_from_index(width, ceiling, *index);
                state.y >= height as i8 && valid_states[*index]
            })
            .filter_map(|index| u16::try_from(index).ok())
            .collect();
        let rotations =
            RotationTargets::compile(width, ceiling, piece, allow_180, profile, &valid_states);
        let mut template = Self {
            ceiling,
            allow_180,
            state_masks,
            lock_inside_field,
            translations,
            upward_translations,
            sky_seeds,
            sky_order: Vec::new(),
            sky_cuts: vec![SkyCut::default(); usize::from(height) + 1],
            rotations,
        };
        template.compile_sky_order(height);
        Ok(template)
    }

    // Replay the empty-board BFS once. A prefix is reusable only while
    // every enqueued pose lies strictly above the occupied height. Even
    // its downward neighbor is then collision-free, so none can lock.
    // Stop BEFORE the first source whose translation or first legal kick
    // could enter the contact region. This preserves queue order as well
    // as the first witness of each rotation class.
    fn compile_sky_order(&mut self, height: u8) {
        let mut visited = vec![false; self.state_masks.len()];
        let mut limit = height;
        for &seed in &self.sky_seeds {
            if !self.state_masks[usize::from(seed)].is_empty() {
                return;
            }
            visited[usize::from(seed)] = true;
            self.sky_order.push(seed);
        }
        let mut cursor = 0;
        while cursor < self.sky_order.len() && limit != 0 {
            let source = usize::from(self.sky_order[cursor]);
            let before = SkyCut {
                queued: self.sky_order.len(),
                processed: cursor,
            };
            let slots = if self.allow_180 { 3 } else { 2 };
            let rotations = (0..slots).filter_map(|slot| {
                self.rotations
                    .candidates(source, slot)
                    .first()
                    .map(|kick| kick.state)
            });
            for target in self.translations[source].into_iter().chain(rotations) {
                if target == INVALID_STATE || visited[usize::from(target)] {
                    continue;
                }
                let index = usize::from(target);
                let y = state_from_index(10, self.ceiling, index).y as u8;
                if y < limit {
                    self.sky_cuts[usize::from(y)..usize::from(limit)].fill(before);
                    limit = y;
                }
                visited[index] = true;
                self.sky_order.push(target);
            }
            cursor += 1;
        }
        self.sky_order.truncate(self.sky_cuts[0].queued);
    }
}

fn search_reachable_locks<const ACTIVE_WORDS: usize>(
    template: &ReachabilityTemplate,
    board: ForwardBoard,
    scratch: &mut ReachabilityScratch,
    locks: &mut DenseLockTable,
    output: &mut Vec<ReachableLock>,
    retain_rotation_evidence: bool,
    measure_immobility: bool,
) {
    let generation = scratch.begin(template.state_masks.len());
    let cut = template
        .sky_cuts
        .get(usize::from(board.occupied_height_10()))
        .copied()
        .unwrap_or_default();
    if cut.queued == 0 {
        for &seed in &template.sky_seeds {
            push_translation_or_seed::<ACTIVE_WORDS>(template, board, seed, scratch, generation);
        }
    } else {
        scratch
            .queue
            .extend_from_slice(&template.sky_order[..cut.queued]);
        for &state in &scratch.queue {
            let index = usize::from(state);
            scratch.visited[index] = generation;
            // Later rotations may point back to the prefilled sky.
            scratch.lock_immobility[index] = None;
        }
    }
    let mut cursor = cut.processed;
    while cursor < scratch.queue.len() {
        let source = scratch.queue[cursor];
        cursor += 1;
        let index = usize::from(source);
        for &target in &template.translations[index] {
            if target != INVALID_STATE {
                push_translation_or_seed::<ACTIVE_WORDS>(
                    template, board, target, scratch, generation,
                );
            }
        }
        let rotation_count = if template.allow_180 { 3 } else { 2 };
        for slot in 0..rotation_count {
            if let Some(target) =
                first_successful_kick::<ACTIVE_WORDS>(template, board, index, slot)
            {
                let edge = ReachableRotationEdge {
                    source,
                    slot: slot as u8,
                    target,
                };
                let target_index = usize::from(target.state);
                // The range compiler has validated the pose, and kick selection
                // has already checked the board. Every edge still witnesses an
                // arrival, including alternative kicks into a visited pose.
                if scratch.visited[target_index] != generation {
                    scratch.visited[target_index] = generation;
                    scratch.queue.push(target.state);
                    if !retain_rotation_evidence {
                        scratch.first_rotation_edge[target_index] = Some(edge);
                    }
                }
                if retain_rotation_evidence && template.lock_inside_field[target_index] {
                    scratch.rotation_edges.push(edge);
                }
            }
        }
    }

    locks.begin(template.state_masks.len());
    for &state_id in &scratch.queue[cut.queued..] {
        let index = usize::from(state_id);
        if !template.lock_inside_field[index] || !grounded::<ACTIVE_WORDS>(template, board, index) {
            scratch.lock_immobility[index] = None;
            continue;
        }
        let state = state_from_index(10, template.ceiling, index);
        let lock_immobile = measure_immobility && immobile::<ACTIVE_WORDS>(template, board, index);
        scratch.lock_immobility[index] = Some(lock_immobile);
        if scratch.non_rotation_arrival[index] == generation {
            let lock = ReachableLock {
                rotation: state.rotation,
                x: state.x,
                y: state.y,
                mask: template.state_masks[index],
                evidence: LockEvidence::NoRotation,
                immobile: lock_immobile,
            };
            locks.insert(index, state, lock);
        } else if !retain_rotation_evidence {
            // Seeds and translations always mark non_rotation_arrival.
            // A rotation-only state entered the queue through this edge.
            let edge = scratch.first_rotation_edge[index]
                .expect("rotation arrival generation has representative edge");
            let source_state = state_from_index(10, template.ceiling, usize::from(edge.source));
            let lock = ReachableLock {
                rotation: state.rotation,
                x: state.x,
                y: state.y,
                mask: template.state_masks[index],
                evidence: LockEvidence::Rotation {
                    from: source_state.rotation,
                    request: replay_rotation_request(usize::from(edge.slot)),
                    kick_index: edge.target.kick_index,
                    kick_dx: edge.target.kick_dx,
                    kick_dy: edge.target.kick_dy,
                    predecessor_x: source_state.x,
                    predecessor_y: source_state.y,
                },
                immobile: lock_immobile,
            };
            locks.insert(index, state, lock);
        }
    }
    if retain_rotation_evidence {
        for &edge in &scratch.rotation_edges {
            let target_index = usize::from(edge.target.state);
            let Some(immobile) = scratch.lock_immobility[target_index] else {
                continue;
            };
            let source_state = state_from_index(10, template.ceiling, usize::from(edge.source));
            let target_state = state_from_index(10, template.ceiling, target_index);
            let lock = ReachableLock {
                rotation: target_state.rotation,
                x: target_state.x,
                y: target_state.y,
                mask: template.state_masks[target_index],
                evidence: LockEvidence::Rotation {
                    from: source_state.rotation,
                    request: replay_rotation_request(usize::from(edge.slot)),
                    kick_index: edge.target.kick_index,
                    kick_dx: edge.target.kick_dx,
                    kick_dy: edge.target.kick_dy,
                    predecessor_x: source_state.x,
                    predecessor_y: source_state.y,
                },
                immobile,
            };
            locks.insert(target_index, target_state, lock);
        }
    }
    locks.write_sorted(template, output);
}

fn immobile<const ACTIVE_WORDS: usize>(
    template: &ReachabilityTemplate,
    board: ForwardBoard,
    source: usize,
) -> bool {
    let blocked = |target: u16| {
        target == INVALID_STATE
            || board.intersects_words::<ACTIVE_WORDS>(template.state_masks[usize::from(target)])
    };
    template.translations[source].iter().copied().all(blocked)
        && blocked(template.upward_translations[source])
}

fn push_translation_or_seed<const ACTIVE_WORDS: usize>(
    template: &ReachabilityTemplate,
    board: ForwardBoard,
    state: u16,
    scratch: &mut ReachabilityScratch,
    generation: u16,
) {
    let index = usize::from(state);
    if scratch.non_rotation_arrival[index] == generation
        || board.intersects_words::<ACTIVE_WORDS>(template.state_masks[index])
    {
        return;
    }
    scratch.non_rotation_arrival[index] = generation;
    if scratch.visited[index] != generation {
        scratch.visited[index] = generation;
        scratch.queue.push(state);
    }
}

fn grounded<const ACTIVE_WORDS: usize>(
    template: &ReachabilityTemplate,
    board: ForwardBoard,
    source: usize,
) -> bool {
    let down = template.translations[source][0];
    down == INVALID_STATE
        || board.intersects_words::<ACTIVE_WORDS>(template.state_masks[usize::from(down)])
}

fn first_successful_kick<const ACTIVE_WORDS: usize>(
    template: &ReachabilityTemplate,
    board: ForwardBoard,
    source: usize,
    slot: usize,
) -> Option<RotationTarget> {
    template
        .rotations
        .candidates(source, slot)
        .iter()
        .copied()
        .find(|target| {
            !board.intersects_words::<ACTIVE_WORDS>(template.state_masks[usize::from(target.state)])
        })
}

fn compile_translations(width: u8, ceiling: i8, valid: &[bool]) -> (Vec<[u16; 3]>, Vec<u16>) {
    let mut translations = Vec::with_capacity(valid.len());
    let mut upward_translations = Vec::with_capacity(valid.len());
    for source in 0..valid.len() {
        let state = state_from_index(width, ceiling, source);
        let candidates = [
            State {
                y: state.y - 1,
                ..state
            },
            State {
                x: state.x - 1,
                ..state
            },
            State {
                x: state.x + 1,
                ..state
            },
        ];
        let mut targets = [INVALID_STATE; 3];
        for (slot, candidate) in candidates.into_iter().enumerate() {
            if let Some(index) = state_index(width, ceiling, candidate).filter(|i| valid[*i]) {
                targets[slot] = u16::try_from(index).unwrap_or(INVALID_STATE);
            }
        }
        translations.push(targets);
        let upward = State {
            y: state.y + 1,
            ..state
        };
        upward_translations.push(
            state_index(width, ceiling, upward)
                .filter(|index| valid[*index])
                .and_then(|index| u16::try_from(index).ok())
                .unwrap_or(INVALID_STATE),
        );
    }
    (translations, upward_translations)
}

fn replay_rotation_request(slot: usize) -> RotationMove {
    match slot {
        0 => RotationMove::Clockwise,
        1 => RotationMove::CounterClockwise,
        _ => RotationMove::HalfTurn,
    }
}

impl RotationMove {
    const fn replay(self) -> ReplayRotationRequest {
        match self {
            Self::Clockwise => ReplayRotationRequest::Clockwise,
            Self::CounterClockwise => ReplayRotationRequest::CounterClockwise,
            Self::HalfTurn => ReplayRotationRequest::HalfTurn,
        }
    }
}

// These five immutable tables depend only on the rule, not on a worker,
// piece, or field. Share them across template compilation and validation.
fn builtin_kick_profile(rule: RuleProfileId) -> Result<&'static KickTableProfile, &'static str> {
    use std::sync::LazyLock;
    static SRS_PLUS: LazyLock<KickTableProfile> = LazyLock::new(SrsKicks::srs_plus_profile);
    static SRS: LazyLock<KickTableProfile> = LazyLock::new(SrsKicks::profile);
    static SRS_X: LazyLock<KickTableProfile> = LazyLock::new(SrsKicks::srs_x_profile);
    static JSTRIS: LazyLock<KickTableProfile> = LazyLock::new(SrsKicks::jstris_180_profile);
    static NO_KICK: LazyLock<KickTableProfile> = LazyLock::new(NoKick::profile);
    match rule {
        RuleProfileId::SrsPlus => Ok(&SRS_PLUS),
        RuleProfileId::Srs => Ok(&SRS),
        RuleProfileId::SrsX => Ok(&SRS_X),
        RuleProfileId::Jstris180 => Ok(&JSTRIS),
        RuleProfileId::NoKick => Ok(&NO_KICK),
        RuleProfileId::Asc | RuleProfileId::Ars | RuleProfileId::Custom => {
            Err("forward_search_rule_profile_not_connected")
        }
    }
}

pub(crate) const fn piece_index(piece: PieceKind) -> usize {
    match piece {
        PieceKind::I => 0,
        PieceKind::O => 1,
        PieceKind::T => 2,
        PieceKind::S => 3,
        PieceKind::Z => 4,
        PieceKind::J => 5,
        PieceKind::L => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_reuse_preserves_all_lock_evidence_and_rechecks_collisions() {
        for (height, rule) in [(4, RuleProfileId::SrsPlus), (24, RuleProfileId::Jstris180)] {
            let mut cached = ReachabilityWorkspace::new(height, rule).unwrap();
            let mut reference = ReachabilityWorkspace::new(height, rule).unwrap();
            for board in [
                ForwardBoard::EMPTY,
                ForwardBoard::from_words([0x280e3, 0, 0, 0]),
                ForwardBoard::EMPTY,
            ] {
                for piece in PieceKind::STANDARD_TETROMINOES {
                    for (retain, immobile) in
                        [(false, false), (false, true), (true, false), (true, true)]
                    {
                        let expected = reference.forward_locks(board, piece, retain, immobile);
                        for depth in [0, 1, 2, 5, 1, 0] {
                            assert_eq!(
                                cached.cached_forward_locks(board, piece, retain, immobile, depth),
                                expected
                            );
                        }
                    }
                }
            }
            assert!(reference.cached.is_empty());
            assert!(cached
                .cached
                .iter()
                .all(|slot| slot.locks.capacity() <= 128));
        }
    }

    #[test]
    fn cached_ren_poses_match_scalar_bfs_after_workspace_reuse() {
        // REN never reads a rotation predecessor. Its public lock order
        // still distinguishes physical rotations with identical footprints.
        for rule in [
            RuleProfileId::Srs,
            RuleProfileId::SrsPlus,
            RuleProfileId::NoKick,
            RuleProfileId::SrsX,
            RuleProfileId::Jstris180,
        ] {
            let mut workspace = ReachabilityWorkspace::new(24, rule).unwrap();
            let mut reference = ReachabilityWorkspace::new(24, rule).unwrap();
            workspace.lock_output.reserve(256);
            for words in [[0xff3fcff3fcff3fc, 0, 0, 0], [0x03fe, 1, 7, 8]] {
                let board = ForwardBoard::from_words(words);
                for piece in PieceKind::STANDARD_TETROMINOES {
                    let poses = |lock: &ReachableLock| (lock.rotation, lock.x, lock.y, lock.mask);
                    let expected: Vec<_> = reference
                        .reachable_locks(board, piece, false, false)
                        .iter()
                        .map(poses)
                        .collect();
                    for depth in [0, 3, 5, 0] {
                        let actual =
                            workspace.cached_forward_locks(board, piece, false, false, depth);
                        assert!(actual.iter().map(poses).eq(expected.iter().copied()));
                    }
                }
            }
            assert!(workspace
                .cached
                .iter()
                .all(|slot| slot.locks.capacity() <= 128));
        }
    }

    #[test]
    fn slide_needs_a_free_descent_and_every_intermediate_pose() {
        let square = 3 | (3 << 10);
        for (mask, roof, wall) in [(square, 1 << 21, 1 << 2), (square << 8, 1 << 28, 1 << 7)] {
            assert_ne!(drop_shadow(roof) & mask, 0);
            assert!(can_slide(roof, mask, drop_shadow(roof)));
            assert!(!can_slide(roof | wall, mask, drop_shadow(roof | wall)));
            assert!(!can_slide(roof | mask, mask, drop_shadow(roof | mask)));
        }
        assert!(!can_slide(0, 0, 0));
        assert!(!can_slide(0, 1 << 120, 0));
    }

    #[test]
    fn sky_prefix_preserves_every_lock_and_kick_in_bfs_order() {
        let mut seed = 713_u64;
        for rule in [
            RuleProfileId::Srs,
            RuleProfileId::SrsPlus,
            RuleProfileId::SrsX,
            RuleProfileId::NoKick,
            RuleProfileId::Jstris180,
        ] {
            for height in [4_u8, 8, 13, 24, 25] {
                let mut fast = ReachabilityWorkspace::new(height, rule).unwrap();
                let mut reference = ReachabilityWorkspace::new(height, rule).unwrap();
                for piece in PieceKind::STANDARD_TETROMINOES {
                    let mut raw = ReachabilityTemplate::compile(height, piece, rule).unwrap();
                    if height >= 8 {
                        assert!(raw.sky_cuts[0].processed > 0);
                    }
                    raw.sky_cuts.fill(SkyCut::default());
                    reference.templates[piece_index(piece)] = Some(raw);
                    for top in (0..=height).rev() {
                        let mut board = ForwardBoard::EMPTY;
                        for i in 0..u16::from(top) * 10 {
                            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                            if seed >> 62 == 0 || i + 1 == u16::from(top) * 10 {
                                board.insert(i);
                            }
                        }
                        for (retain, immobile) in [(false, false), (true, true)] {
                            assert_eq!(
                                fast.reachable_locks(board, piece, retain, immobile),
                                reference.reachable_locks(board, piece, retain, immobile),
                                "{rule:?} {height} {piece:?} {top} {retain}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn shared_rotation_ranges_preserve_order_and_original_kick_evidence() {
        use clearra_rules::kicks::{normalized_kick_delta, KickTransition};

        for rule in [
            RuleProfileId::Srs,
            RuleProfileId::NoKick,
            RuleProfileId::SrsPlus,
            RuleProfileId::SrsX,
            RuleProfileId::Jstris180,
        ] {
            let profile = builtin_kick_profile(rule).unwrap();
            for piece in PieceKind::STANDARD_TETROMINOES {
                let template = ReachabilityTemplate::compile(4, piece, rule).unwrap();
                let definition = standard_tetromino_registry().get(piece).unwrap();
                for source in 0..template.state_masks.len() {
                    let State {
                        rotation: from,
                        x,
                        y,
                    } = state_from_index(10, template.ceiling, source);
                    for (slot, to) in [
                        from.clockwise(),
                        from.counter_clockwise(),
                        from.rotated_180(),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let mut actual = template.rotations.candidates(source, slot).iter();
                        if let Some(sequence) =
                            profile.sequence_for(KickTransition::new(piece, from, to))
                        {
                            for (rank, offset) in sequence.offsets().iter().enumerate() {
                                let (dx, dy) = normalized_kick_delta(
                                    piece,
                                    from,
                                    to,
                                    offset.dx(),
                                    offset.dy(),
                                );
                                let (x, y) = (x + dx, y + dy);
                                if !(0..=template.ceiling).contains(&y)
                                    || !definition.shape(to).cells().iter().all(|cell| {
                                        (0..10).contains(&(x + cell.x())) && y + cell.y() >= 0
                                    })
                                {
                                    continue;
                                }
                                let index = (i16::from(to.quarter_turns())
                                    * (i16::from(template.ceiling) + 1)
                                    + i16::from(y))
                                    * 10
                                    + i16::from(x);
                                assert_eq!(
                                    actual.next().copied(),
                                    Some(RotationTarget {
                                        state: index as u16,
                                        kick_index: rank as u8,
                                        kick_dx: offset.dx(),
                                        kick_dy: offset.dy(),
                                    }),
                                    "{rule:?} {piece:?} {source} {slot}"
                                );
                            }
                        }
                        assert!(actual.next().is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn jstris_half_turn_kernel_uses_the_second_kick_after_the_origin_is_blocked() {
        use RotationState::{Left, Right, Two, Zero};

        for piece in [
            PieceKind::I,
            PieceKind::J,
            PieceKind::L,
            PieceKind::S,
            PieceKind::T,
            PieceKind::Z,
        ] {
            let template = ReachabilityTemplate::compile(8, piece, RuleProfileId::Jstris180)
                .expect("Jstris 180 reachability template");

            for (from, expected_dx, expected_dy) in
                [(Zero, 0, 1), (Right, 1, 0), (Two, 0, -1), (Left, -1, 0)]
            {
                let (source, blocker) = find_origin_only_blocker(&template, from)
                    .unwrap_or_else(|| panic!("no isolated origin blocker for {piece:?} {from:?}"));
                let targets = template.rotations.candidates(source, 2);
                assert_eq!(targets.len(), 2, "{piece:?} {from:?}");
                assert_eq!(targets[0].kick_index, 0, "{piece:?} {from:?}");
                assert_eq!(
                    (
                        targets[1].kick_index,
                        targets[1].kick_dx,
                        targets[1].kick_dy
                    ),
                    (1, expected_dx, expected_dy),
                    "{piece:?} {from:?}"
                );

                let mut board = ForwardBoard::EMPTY;
                assert!(board.insert(blocker));
                let selected = first_successful_kick::<1>(&template, board, source, 2)
                    .expect("second Jstris kick remains placeable");
                assert_eq!(
                    (selected.kick_index, selected.kick_dx, selected.kick_dy),
                    (1, expected_dx, expected_dy),
                    "{piece:?} {from:?}"
                );
            }
        }
    }

    #[test]
    fn jstris_o_piece_has_no_rotation_edges() {
        let template = ReachabilityTemplate::compile(8, PieceKind::O, RuleProfileId::Jstris180)
            .expect("Jstris O reachability template");

        for source in 0..template.state_masks.len() {
            for slot in 0..3 {
                assert!(template.rotations.candidates(source, slot).is_empty());
            }
        }
    }

    fn find_origin_only_blocker(
        template: &ReachabilityTemplate,
        from: RotationState,
    ) -> Option<(usize, u16)> {
        for y in 0..8_i8 {
            for x in 0..10_i8 {
                let source = state_index(
                    10,
                    template.ceiling,
                    State {
                        rotation: from,
                        x,
                        y,
                    },
                )?;
                let targets = template.rotations.candidates(source, 2);
                if targets.len() != 2 {
                    continue;
                }
                let source_mask = template.state_masks[source];
                let origin_mask = template.state_masks[usize::from(targets[0].state)];
                let kicked_mask = template.state_masks[usize::from(targets[1].state)];
                if let Some(blocker) = (0..80_u16).find(|index| {
                    origin_mask.contains(*index)
                        && !kicked_mask.contains(*index)
                        && !source_mask.contains(*index)
                }) {
                    return Some((source, blocker));
                }
            }
        }
        None
    }
}
