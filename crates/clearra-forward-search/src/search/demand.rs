//! Necessary conditions for *some* future event, independent of a final board.
//! A negative answer is a proof of failure. A positive answer still needs
//! physical reachability, ordered kicks and the normal scoring rules.

use std::sync::OnceLock;

use crate::reachability::piece_index;

use super::{
    standard_tetromino_registry, t_corner_counts, ForwardBoard, ForwardSearchConfig,
    ForwardSearchMode, ForwardSpinCategory, PieceKind, RotationState, SpinProfileId,
    TetrioDamageAction, TetrioDamageProfile, TetrioDamageState,
};

const FULL: u16 = 0x3ff;

// Every horizontal section of a standard piece is a single interval.
// Keep its possible widths, forgetting orientation, gravity and other rows.
fn section_family(piece: PieceKind) -> usize {
    match piece {
        PieceKind::I => 0,
        PieceKind::O => 1,
        PieceKind::S | PieceKind::Z => 2,
        PieceKind::J | PieceKind::L | PieceKind::T => 3,
    }
}

const WIDTHS: [&[u8]; 4] = [&[1, 4], &[2], &[1, 2], &[1, 2, 3]];

#[derive(Clone, Copy, Default)]
pub(super) struct Gaps([u64; 16]);

impl Gaps {
    pub(super) fn contains(&self, gap: u16) -> bool {
        (self.0[usize::from(gap >> 6)] >> (gap & 63)) & 1 != 0
    }

    fn insert(&mut self, gap: u16) {
        self.0[usize::from(gap >> 6)] |= 1 << (gap & 63);
    }

    pub(super) fn from_pieces(pieces: impl Iterator<Item = PieceKind>) -> Option<&'static Self> {
        let mut count = [0; 4];
        for (index, piece) in pieces.enumerate() {
            if index == 10 {
                return None;
            }
            count[section_family(piece)] += 1;
        }
        Some(Self::for_supply(count))
    }

    // Rank a sorted multiset of 0..=10 sections by four separator
    // positions among 14 slots (stars and bars). Removing a member
    // strictly decreases the depth, including in concurrent initialization.
    fn for_supply(mut count: [usize; 4]) -> &'static Self {
        static TABLES: [OnceLock<Gaps>; 1001] = [const { OnceLock::new() }; 1001];
        let [a, b, c, d] = count;
        let b = a + b + 1;
        let c = b + c + 1;
        let d = c + d + 1;
        let id =
            a + b * (b - 1) / 2 + c * (c - 1) * (c - 2) / 6 + d * (d - 1) * (d - 2) * (d - 3) / 24;
        TABLES[id].get_or_init(|| {
            let Some(family) = count.iter().rposition(|&n| n != 0) else {
                let mut empty = Self::default();
                empty.insert(0);
                return empty;
            };
            count[family] -= 1;
            let prefix = Self::for_supply(count);
            let mut union = *prefix; // The piece can miss this row entirely.
            for gap in 0..=FULL {
                if !prefix.contains(gap) {
                    continue;
                }
                for &width in WIDTHS[family] {
                    for x in 0..=10 - width {
                        let section = ((1 << width) - 1) << x;
                        if gap & section == 0 {
                            union.insert(gap | section);
                        }
                    }
                }
            }
            union
        })
    }

    // A surviving row can move down but never changes x. Until its first
    // clear each piece contributes at most one disjoint section. Allow an
    // unbounded number of fresh rows if a blank row can be filled.
    pub(super) fn clearable(&self, board: ForwardBoard, limit: u8) -> u8 {
        if self.contains(FULL) {
            return limit;
        }
        let mut count = 0;
        for y in 0..board.occupied_height_10() {
            if self.contains(FULL ^ board.row_10(y)) {
                count += 1;
                if count == limit {
                    break;
                }
            }
        }
        count
    }
}

pub(super) struct Demand {
    config: ForwardSearchConfig,
    gaps: &'static Gaps,
    bag: Option<super::bag::Bag>,
    distinct: Option<u8>,
    landing: Option<&'static ClearIndex>,
    count: u8,
    can_t: bool,
    can_other: bool,
}

impl Demand {
    pub(super) fn compile(
        config: ForwardSearchConfig,
        queue: &[PieceKind],
        active: PieceKind,
        cursor: u32,
        hold: Option<PieceKind>,
    ) -> Option<Self> {
        let tail = &queue[cursor as usize..];
        let count = 1 + usize::from(hold.is_some()) + tail.len();
        // The multi-piece spin preimage reserves the target itself.
        // Come here for its final lock or for a damage suffix.
        if count > 10
            || config.mode.is_ren()
            || (matches!(config.mode, ForwardSearchMode::SpinFinder(_)) && count != 1)
        {
            return None;
        }
        let mut families = [0; 4];
        let mut distinct = 0_u8;
        let mut has_t = false;
        let mut other = false;
        for p in std::iter::once(active)
            .chain(hold)
            .chain(tail.iter().copied())
        {
            families[section_family(p)] += 1;
            distinct |= 1 << piece_index(p);
            has_t |= p == PieceKind::T;
            other |= p != PieceKind::T;
        }
        Some(Self {
            config,
            gaps: Gaps::for_supply(families),
            bag: if count > 1 && config.mode.is_damage() {
                queue
                    .len()
                    .checked_sub(count)
                    .and_then(|start| super::bag::Bag::compile(config, queue, start))
                    .map(|bag| {
                        if config.hold_enabled {
                            bag.live(active, hold, tail)
                        } else {
                            bag
                        }
                    })
            } else {
                None
            },
            distinct: (distinct.count_ones() as usize == count).then_some(distinct),
            landing: (count == 1
                && !matches!(config.mode, ForwardSearchMode::SpinFinder(target)
                    if target.lines().unwrap_or(0) == 0))
            .then(|| ClearIndex::get(active)),
            count: count as u8,
            can_t: has_t && config.spin_profile != SpinProfileId::Disabled,
            can_other: other && config.spin_profile.recognizes_non_t_immobile_spins(),
        })
    }

    fn spin_possible(&self, board: ForwardBoard, allow_t: bool, allow_other: bool) -> bool {
        let t = allow_t && self.can_t;
        let other = allow_other && self.can_other;
        if self.count != 1 {
            return t || other;
        }
        let profile = self.config.spin_profile;
        (t && (profile == SpinProfileId::TSpinSimple || has_t_center(board, self.config.height)))
            || ((other || (t && profile.allows_immobile_t_fallback())) && has_roof(board))
    }

    pub(super) fn accepts(&self, board: ForwardBoard, state: TetrioDamageState) -> bool {
        if let ForwardSearchMode::DamageAtLeast(goal) = self.config.mode {
            if state.total_damage() >= goal {
                return true;
            }
        }
        if let Some(index) = self.landing {
            return index.accepts(self.config, board, state);
        }
        let minimum = match self.config.mode {
            ForwardSearchMode::SpinFinder(target) => {
                return self.spin_possible(
                    board,
                    target.category() != ForwardSpinCategory::Other,
                    target.category() != ForwardSpinCategory::T,
                );
            }
            ForwardSearchMode::MaximumDamage => state
                .total_damage()
                .saturating_add(1)
                .max(u32::from(self.config.damage_floor)),
            ForwardSearchMode::DamageAtLeast(goal) => goal,
            ForwardSearchMode::MaximumRen => return true,
        };
        if let Some(bag) = self.bag {
            return bag.possible(board, state, minimum, self.gaps, self.config);
        }
        match self.gaps.clearable(board, 2) {
            0 => return false,
            1 => {}
            _ if self
                .distinct
                .is_none_or(|supply| super::pair::fits(board, self.config.height, supply)) =>
            {
                return true
            }
            _ => {}
        }

        // At most one future clear, so there is no earlier clear which
        // could build combo or B2B. Keeping the incoming combo is optimistic.
        // A perfect clear also requires exactly ten cells at that step.
        let cells: u32 = board.words().into_iter().map(u64::count_ones).sum();
        let possible_pc = cells == 6 || (cells == 2 && self.count >= 2);
        let meets = |action, pc| {
            TetrioDamageProfile
                .evaluate(state, action, pc)
                .state()
                .total_damage()
                >= minimum
        };
        let single = TetrioDamageAction::LineClear(1);
        if (possible_pc && meets(single, true)) || (state.combo().is_some() && meets(single, false))
        {
            return true;
        }
        let regular = TetrioDamageAction::AllSpin { lines: 1 };
        let mini = TetrioDamageAction::AllSpinMini { lines: 1 };
        let other = if self.config.spin_profile.non_t_spins_score_as_t_spin_mini() {
            mini
        } else {
            regular
        };
        let allow_t = self.can_t
            && meets(
                TetrioDamageAction::TSpin {
                    mini: false,
                    lines: 1,
                },
                false,
            );
        let allow_other = self.can_other && meets(other, false);
        self.spin_possible(board, allow_t, allow_other)
    }
}

fn has_roof(board: ForwardBoard) -> bool {
    // Upward translation of an in-field lock is always inside the movement
    // domain. Immobility requires a board cell above an empty cell.
    (1..board.occupied_height_10()).any(|y| board.row_10(y) & !board.row_10(y - 1) != 0)
}

#[inline]
fn three(a: u16, b: u16, c: u16, d: u16) -> u16 {
    (a & b & (c | d)) | (c & d & (a | b))
}

fn has_t_center(board: ForwardBoard, height: u8) -> bool {
    // Ten centers at once. A T needs three empty axial neighbors and a
    // corner spin needs three occupied diagonals. The sky is open for
    // corners, but cannot hold an arm of a locked piece.
    let left = |row: u16| (row << 1) | 1;
    let right = |row: u16| (row >> 1) | 512;
    let mut below = FULL;
    let mut middle = board.row_10(0);
    for y in 0..height.min(board.occupied_height_10() + 1) {
        let top = y + 1 == height;
        let above = if top { 0 } else { board.row_10(y + 1) };
        let corners = three(left(below), right(below), left(above), right(above));
        let arms = three(
            !left(middle),
            !right(middle),
            !below,
            if top { 0 } else { !above },
        );
        if FULL & !middle & corners & arms != 0 {
            return true;
        }
        below = middle;
        middle = above;
    }
    false
}

// Invert "this lock completes a row". A gap fixes x for each possible
// horizontal section, and the row's y fixes the vertical translation.
// No final field or enumeration of all empty poses is needed.
pub(super) struct ClearIndex {
    piece: PieceKind,
    pub(super) by_gap: Box<[Vec<Section>]>,
}

pub(super) struct Section {
    pub(super) mask: u64,
    pub(super) rows: [u16; 4],
    pub(super) span: u8,
    pub(super) offset: u8,
    pub(super) rotation: RotationState,
    pub(super) x: i8,
}

impl ClearIndex {
    pub(super) fn get(piece: PieceKind) -> &'static Self {
        static INDEX: [OnceLock<ClearIndex>; 7] = [const { OnceLock::new() }; 7];
        INDEX[piece_index(piece)].get_or_init(|| {
            let mut by_gap: Vec<Vec<Section>> = (0..=FULL).map(|_| Vec::new()).collect();
            let definition = standard_tetromino_registry()
                .get(piece)
                .expect("standard piece");
            for rotation in RotationState::ALL {
                // These probes ask only about geometry, support and possible
                // spin classes. T keeps every orientation. Aliases on the
                // other pieces have identical tests, including immobility.
                // The physical kick search still retains all four rotations.
                if rotation != super::canonical_result_rotation(piece, rotation) {
                    continue;
                }
                let shape = definition.shape(rotation);
                let mut rows = [0_u16; 4];
                let mut span = 0;
                let mut width = 0;
                for cell in shape.cells() {
                    rows[cell.y() as usize] |= 1 << cell.x();
                    span = span.max(cell.y() as u8 + 1);
                    width = width.max(cell.x() + 1);
                }
                for x in 0..=10 - width {
                    let rows = rows.map(|r| r << x);
                    let mask = rows
                        .iter()
                        .enumerate()
                        .fold(0_u64, |acc, (i, &row)| acc | (u64::from(row) << (10 * i)));
                    for offset in 0..span {
                        by_gap[usize::from(rows[usize::from(offset)])].push(Section {
                            mask,
                            rows,
                            span,
                            offset,
                            rotation,
                            x,
                        });
                    }
                }
            }
            Self {
                piece,
                by_gap: by_gap.into_boxed_slice(),
            }
        })
    }

    pub(super) fn accepts(
        &self,
        config: ForwardSearchConfig,
        board: ForwardBoard,
        state: TetrioDamageState,
    ) -> bool {
        for y in 0..board.occupied_height_10() {
            let gap = FULL ^ board.row_10(y);
            for section in &self.by_gap[usize::from(gap)] {
                let Some(bottom) = y.checked_sub(section.offset) else {
                    continue;
                };
                if bottom + section.span > config.height {
                    continue;
                }
                let window = Section::window(board, bottom);
                let Some(lines) = section.clears(window) else {
                    continue;
                };
                if let ForwardSearchMode::SpinFinder(target) = config.mode {
                    if !target.matches_lines(lines)
                        || (target.category() == ForwardSpinCategory::T
                            && self.piece != PieceKind::T)
                        || (target.category() == ForwardSpinCategory::Other
                            && self.piece == PieceKind::T)
                    {
                        continue;
                    }
                    if section
                        .possible_spin(config, board, self.piece, bottom, window)
                        .is_some()
                    {
                        return true;
                    }
                    continue;
                }
                let pc = board.words().into_iter().map(u64::count_ones).sum::<u32>() + 4
                    == 10 * u32::from(lines);
                let meets = |action| {
                    let next = TetrioDamageProfile.evaluate(state, action, pc);
                    match config.mode {
                        ForwardSearchMode::DamageAtLeast(goal) => {
                            next.state().total_damage() >= goal
                        }
                        _ => {
                            next.damage() > 0
                                && next.state().total_damage() >= u32::from(config.damage_floor)
                        }
                    }
                };
                if meets(TetrioDamageAction::LineClear(lines)) {
                    return true;
                }
                if let Some(mini) = section.possible_spin(config, board, self.piece, bottom, window)
                {
                    // A three-corner mini may be upgraded by a fifth kick.
                    // Keep the best possible award until the real edge is known.
                    let action = if self.piece == PieceKind::T {
                        TetrioDamageAction::TSpin { mini, lines }
                    } else if mini {
                        TetrioDamageAction::AllSpinMini { lines }
                    } else {
                        TetrioDamageAction::AllSpin { lines }
                    };
                    if meets(action) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

impl Section {
    // One support row, up to four occupied rows and the roof fit in a
    // single word. The synthetic floor is full. Above the board is sky.
    #[inline]
    pub(super) fn window(board: ForwardBoard, bottom: u8) -> u64 {
        let words = board.words();
        if bottom == 0 {
            return (words[0] << 10) | u64::from(FULL);
        }
        let bit = usize::from(bottom - 1) * 10;
        let word = bit / 64;
        let shift = bit % 64;
        let mut cells = words[word] >> shift;
        if shift != 0 && word < 3 {
            cells |= words[word + 1] << (64 - shift);
        }
        cells
    }

    #[inline]
    pub(super) fn fits_supported(&self, window: u64) -> bool {
        window & (self.mask << 10) == 0 && window & self.mask != 0
    }

    #[inline]
    pub(super) fn clears(&self, window: u64) -> Option<u8> {
        if !self.fits_supported(window) {
            return None;
        }
        let rows = crate::board::full_rows_6((window >> 10) | self.mask) & ((1 << self.span) - 1);
        // Each multi-line placement belongs to its lowest cleared row.
        (rows & ((1 << self.offset) - 1) == 0).then_some(rows.count_ones() as u8)
    }

    fn immobile(&self, window: u64) -> bool {
        const LEFT: u64 = 1 | 1 << 10 | 1 << 20 | 1 << 30;
        let cells = window >> 10;
        self.mask & (window >> 20) != 0
            && self.mask & ((cells << 1) | LEFT) != 0
            && self.mask & ((cells >> 1) | (LEFT << 9)) != 0
    }

    fn possible_spin(
        &self,
        config: ForwardSearchConfig,
        board: ForwardBoard,
        piece: PieceKind,
        y: u8,
        window: u64,
    ) -> Option<bool> {
        let profile = config.spin_profile;
        if piece == PieceKind::T
            && profile != SpinProfileId::Disabled
            && (profile == SpinProfileId::TSpinSimple
                || t_corner_counts(board, config.height, piece, self.rotation, self.x, y as i8).0
                    >= 3)
        {
            return Some(false);
        }
        if !super::immobility_affects_result(profile, piece) {
            return None;
        }
        self.immobile(window)
            .then_some(piece == PieceKind::T || profile.non_t_spins_score_as_t_spin_mini())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        ExecutionControl, ForwardLineClearPolicy, ForwardQueueSession, ForwardSearchAdvance,
        ForwardSpinTarget, ReachabilityWorkspace, RuleProfileId,
    };
    use super::*;

    #[test]
    fn packed_sections_match_all_rotations_and_scalar_rows() {
        let mut seed = 0x5dc8_1a20_60b2_ab19_u64;
        for piece in PieceKind::STANDARD_TETROMINOES {
            let definition = standard_tetromino_registry().get(piece).unwrap();
            let index = ClearIndex::get(piece);
            for rotation in RotationState::ALL {
                let shape = definition.shape(rotation);
                let width = shape.cells().iter().map(|c| c.x()).max().unwrap() + 1;
                for x in 0..=10 - width {
                    let mut sections = [0_u16; 4];
                    for c in shape.cells() {
                        sections[c.y() as usize] |= 1 << (x + c.x());
                    }
                    for (offset, &gap) in sections.iter().enumerate().filter(|(_, gap)| **gap != 0)
                    {
                        let mut hits = index.by_gap[usize::from(gap)]
                            .iter()
                            .filter(|s| s.rows == sections && usize::from(s.offset) == offset);
                        let section = hits
                            .next()
                            .expect("every physical direction is represented");
                        assert!(hits.next().is_none());
                        for bottom in 0..=24 - section.span {
                            for sample in 0..6 {
                                let mut board =
                                    ForwardBoard::from_words(std::array::from_fn(|_| {
                                        seed =
                                            seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                                        seed
                                    }));
                                if sample < 4 {
                                    let mut words = board.words();
                                    for (dy, row) in sections.iter().enumerate() {
                                        for dx in 0..10 {
                                            let bit = 10 * (usize::from(bottom) + dy) + dx;
                                            if bit >= 240 {
                                                continue;
                                            }
                                            let m = 1 << (bit % 64);
                                            if row & (1 << dx) != 0 {
                                                words[bit / 64] &= !m;
                                            } else if dy == offset || sample == 0 {
                                                words[bit / 64] |= m;
                                            }
                                        }
                                    }
                                    board = ForwardBoard::from_words(words);
                                }
                                let mut free = true;
                                let mut down = bottom == 0;
                                let (mut left, mut right, mut up) = (false, false, false);
                                let mut full = 0_u8;
                                for dy in 0..section.span {
                                    let y = bottom + dy;
                                    let row = board.row_10(y);
                                    let mask = sections[usize::from(dy)];
                                    free &= row & mask == 0;
                                    down |= y > 0 && board.row_10(y - 1) & mask != 0;
                                    left |= ((row << 1) | 1) & mask != 0;
                                    right |= ((row >> 1) | 512) & mask != 0;
                                    up |= board.row_10(y + 1) & mask != 0;
                                    full |= u8::from(row | mask == FULL) << dy;
                                }
                                let window = Section::window(board, bottom);
                                assert_eq!(section.fits_supported(window), free && down);
                                assert_eq!(section.immobile(window), left && right && up);
                                assert_eq!(
                                    section.clears(window),
                                    (free && down && full & ((1 << offset) - 1) == 0)
                                        .then_some(full.count_ones() as u8)
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn projected_sections_cover_all_standard_rotations() {
        for piece in PieceKind::STANDARD_TETROMINOES {
            let family = section_family(piece);
            let table = Gaps::from_pieces(std::iter::once(piece)).unwrap();
            for (gap, poses) in ClearIndex::get(piece).by_gap.iter().enumerate() {
                if poses.is_empty() {
                    continue;
                }
                let width = gap.count_ones() as u8;
                assert!(WIDTHS[family].contains(&width));
                assert_eq!(gap >> gap.trailing_zeros(), (1 << width) - 1);
                assert!(table.contains(gap as u16));
            }
        }
        // A new blank row can be filled by two horizontal I's and an O.
        assert!(Gaps::for_supply([2, 1, 0, 0]).contains(FULL));
        assert!(!Gaps::for_supply([2, 0, 0, 0]).contains(FULL));
    }

    #[test]
    fn every_unfiltered_scoring_or_spin_witness_passes_its_inverse_test() {
        // Threshold zero deliberately requests every complete route. Its
        // continuation predicate never rejects a board. Replay each result
        // as a witness for every suffix, including hold reorderings.
        use PieceKind::{I, J, O, T};
        let control = ExecutionControl::default();
        let mut movement = ReachabilityWorkspace::new(6, RuleProfileId::SrsPlus).unwrap();
        let mut scoring = 0;
        let mut spinning = 0;
        for (mask, queue, profile, hold) in [
            (0x3fc3f0, vec![I, O], SpinProfileId::Disabled, true),
            (0x100005, vec![O, T], SpinProfileId::TSpins, true),
            (
                0x300c0f03e1f8f,
                vec![J, T],
                SpinProfileId::TSpinsPlus,
                false,
            ),
            (0xffbfeffbfe, vec![I, J], SpinProfileId::AllSpin, true),
            (0x3fcff3fc, vec![O, I, T], SpinProfileId::AllMiniPlus, false),
            (0x3f8, vec![O, T], SpinProfileId::TSpinSimple, false),
        ] {
            let mut config = ForwardSearchConfig {
                board: ForwardBoard::from_words([mask, 0, 0, 0]),
                height: 6,
                hold_enabled: hold,
                rule_profile: RuleProfileId::SrsPlus,
                spin_profile: profile,
                initial_combo: Some(2),
                initial_back_to_back: Some(0),
                line_clear_policy: ForwardLineClearPolicy::Any,
                mode: ForwardSearchMode::DamageAtLeast(0),
                damage_floor: 0,
                representative_per_queue: false,
            };
            let mut session = ForwardQueueSession::new(config, queue, 0);
            let ForwardSearchAdvance::Completed(report) = session
                .advance(usize::MAX, &control, &mut movement)
                .unwrap()
            else {
                panic!("incomplete")
            };
            assert!(!report.outcomes().is_empty());
            for result in report.outcomes() {
                let mut board = config.board;
                let mut state =
                    TetrioDamageState::new(config.initial_combo, config.initial_back_to_back);
                let pieces: Vec<_> = result.path().iter().map(|s| s.piece()).collect();
                for (i, step) in result.path().iter().enumerate() {
                    if result.total_damage() > state.total_damage() {
                        config.mode = ForwardSearchMode::DamageAtLeast(result.total_damage());
                        assert!(
                            Demand::compile(config, &pieces, step.piece(), i as u32 + 1, None)
                                .unwrap()
                                .accepts(board, state)
                        );
                        scoring += 1;
                    }
                    let spin = step.spin().map(|(piece, mini)| {
                        super::super::SpinEvent::new(piece, mini, step.cleared_lines())
                    });
                    if spin.is_some() {
                        for lines in [None, Some(step.cleared_lines())] {
                            config.mode = ForwardSearchMode::SpinFinder(ForwardSpinTarget::new(
                                lines,
                                ForwardSpinCategory::Any,
                            ));
                            assert!(Demand::compile(config, &[], step.piece(), 0, None)
                                .unwrap()
                                .accepts(board, state));
                        }
                        spinning += 1;
                    }
                    board = ForwardBoard::from_words(step.board_after());
                    state = TetrioDamageProfile
                        .evaluate(
                            state,
                            TetrioDamageAction::from_clear(step.cleared_lines(), spin),
                            board.is_empty() && step.cleared_lines() > 0,
                        )
                        .state();
                    assert_eq!(state.total_damage(), step.total_damage());
                }
            }
        }
        assert!(scoring > 0 && spinning > 0);
    }
}
