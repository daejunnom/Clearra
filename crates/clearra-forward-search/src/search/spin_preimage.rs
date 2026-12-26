//! Necessary conditions before a future spin. A target consumes one specific
//! piece. Only earlier pieces may supply the rest of its clearing rows. With
//! hold we relax the order, still reserving one copy of that target.

use std::sync::OnceLock;

use super::{
    demand::{ClearIndex, Demand, Gaps, Section},
    pair, place_and_clear, ForwardBoard, ForwardSearchConfig, ForwardSearchMode,
    ForwardSpinCategory, PieceKind, StateKey, TetrioDamageState,
};
use crate::reachability::piece_index;

const FULL: u16 = 0x3ff;

pub(super) fn possible(config: ForwardSearchConfig, queue: &[PieceKind], key: StateKey) -> bool {
    let ForwardSearchMode::SpinFinder(target) = config.mode else {
        return true;
    };
    let lines = target.lines().unwrap_or(0);
    // The public board also accepts pre-existing full rows. They vanish
    // on the first lock without any contribution by its piece. All later
    // states have passed through place_and_clear and need no such guard.
    if lines > 0
        && key.cursor == 1
        && key.hold.is_none()
        && (0..key.board.occupied_height_10()).any(|y| key.board.row_10(y) == FULL)
    {
        return true;
    }
    let eligible = |piece: PieceKind| {
        if piece == PieceKind::T {
            lines <= 3 && target.category() != ForwardSpinCategory::Other
        } else {
            let span = match piece {
                PieceKind::O => 2,
                PieceKind::I => 4,
                _ => 3,
            };
            lines <= span
                && target.category() != ForwardSpinCategory::T
                && config.spin_profile.recognizes_non_t_immobile_spins()
        }
    };

    let mut tail = &queue[key.cursor as usize..];
    if !config.hold_enabled {
        // The suffix after the last eligible piece cannot contribute cells.
        tail = &tail[..tail.iter().rposition(|&p| eligible(p)).map_or(0, |i| i + 1)];
    }
    let count = 1 + tail.len() + usize::from(key.hold.is_some());
    if count > 10 {
        return true;
    }
    let mut supply = [key.active; 10];
    if let Some(piece) = key.hold {
        supply[1] = piece;
    }
    supply[count - tail.len()..count].copy_from_slice(tail);
    let supply = &supply[..count];
    if lines > 0
        && (count * 4 + cells(key.board) < usize::from(lines) * 10 || lines > config.height)
    {
        return false;
    }
    let first_bag_double = lines == 2
        && config.board.is_empty()
        && queue.len() <= 7
        && distinct_mask(queue).count_ones() as usize == queue.len();
    let mut seen = 0_u8;
    for (i, &piece) in supply.iter().enumerate().rev() {
        let bit = 1 << piece_index(piece);
        if seen & bit != 0 || !eligible(piece) {
            continue;
        }
        // Setup pieces may miss every observed row. The latest occurrence
        // of each kind thus also permits any earlier witness of that kind.
        seen |= bit;
        let end = if config.hold_enabled { count } else { i + 1 };
        let prefix = &supply[..end];
        if first_bag_double && !double_possible(key.board, config.height, prefix, piece) {
            continue;
        }
        if prefix.len() <= 2 {
            if short(config, key.board, prefix, i, lines) {
                return true;
            }
        } else if lines == 0 || rows_possible(key.board, prefix, i, lines) {
            return true;
        }
    }
    false
}

fn cells(board: ForwardBoard) -> usize {
    board.words().into_iter().map(u64::count_ones).sum::<u32>() as usize
}

fn distinct_mask(pieces: &[PieceKind]) -> u8 {
    pieces
        .iter()
        .fold(0, |bits, &piece| bits | 1 << piece_index(piece))
}

// The first distinct bag has only 28 cells. A double must be its first
// clear. Two nonadjacent rows can contain at most 19 cells (see pair).
// Hence both sections have to fit a single adjacent pair, with the T
// touching both if it is the target. All fresh pairs have the same mask.
fn double_possible(
    board: ForwardBoard,
    height: u8,
    prefix: &[PieceKind],
    target: PieceKind,
) -> bool {
    let pieces = distinct_mask(prefix);
    let mut low = FULL ^ board.row_10(0);
    for y in 1..=(height - 1).min(board.occupied_height_10() + 1) {
        let high = FULL ^ board.row_10(y);
        let possible = if target == PieceKind::T {
            pair::with_final_t(low, high, pieces ^ (1 << piece_index(PieceKind::T)))
        } else {
            pair::simultaneous(low, high, pieces)
        };
        if possible {
            return true;
        }
        low = high;
    }
    false
}

// Try all geometrically supported poses of one preparatory piece, independent
// of its movement, and apply real line compaction before testing the spin.
// First accept any already possible target: the setup is optional here.
pub(super) fn short(
    config: ForwardSearchConfig,
    board: ForwardBoard,
    prefix: &[PieceKind],
    i: usize,
    lines: u8,
) -> bool {
    let goal = Demand::compile(config, &[], prefix[i], 0, None).expect("single spin");
    let accepts = |field| goal.accepts(field, TetrioDamageState::default());
    if prefix.len() == 1 {
        return accepts(board);
    }
    let setup = prefix[1 - i];
    if lines > 0 {
        // Two sections cover at most eight columns, so empty rows cannot clear.
        let all = Gaps::from_pieces(prefix.iter().copied()).expect("two pieces");
        let mut candidates = source_rows(board, all);
        if candidates.count_ones() < u32::from(lines) {
            return false;
        }
        let target = ClearIndex::get(prefix[i]);
        let prior = ClearIndex::get(setup);
        let mut solo = 0;
        while candidates != 0 {
            let y = candidates.trailing_zeros() as u8;
            candidates &= candidates - 1;
            let gap = FULL ^ board.row_10(y);
            solo += u8::from(!target.by_gap[usize::from(gap)].is_empty());
            if solo == lines {
                break;
            }
            if split_gap(gap, |mask, residual| {
                if residual == 0 || target.by_gap[usize::from(mask)].is_empty() {
                    return false;
                }
                prior.by_gap[usize::from(residual)].iter().any(|pose| {
                    let Some(bottom) = y.checked_sub(pose.offset) else {
                        return false;
                    };
                    bottom + pose.span <= config.height
                        && prepare(board, config.height, pose, bottom).is_some_and(accepts)
                })
            }) {
                return true;
            }
        }
        // At least one jointly filled row was compulsory. Its split pinned
        // the setup to one of the actual poses just checked. Otherwise the
        // setup can miss the scoring rows and make only a corner or a roof.
        if solo < lines {
            return false;
        }
    }
    if accepts(board) {
        return true;
    }
    let poses = setup_poses(setup);
    let top = board.occupied_height_10();
    for section in poses {
        if section.span > config.height {
            continue;
        }
        for y in 0..=top.min(config.height - section.span) {
            if let Some(after) = prepare(board, config.height, section, y) {
                if accepts(after) {
                    return true;
                }
            }
        }
    }
    false
}

fn setup_poses(piece: PieceKind) -> &'static [&'static Section] {
    static POSES: [OnceLock<Vec<&'static Section>>; 7] = [const { OnceLock::new() }; 7];
    POSES[piece_index(piece)].get_or_init(|| {
        let mut poses: Vec<&Section> = Vec::new();
        for section in ClearIndex::get(piece).by_gap.iter().flatten() {
            if section.offset == 0 && !poses.iter().any(|other| other.rows == section.rows) {
                poses.push(section);
            }
        }
        poses
    })
}

fn prepare(board: ForwardBoard, height: u8, section: &Section, bottom: u8) -> Option<ForwardBoard> {
    let mut support = bottom == 0;
    let mut bits = 0_u64;
    for i in 0..section.span {
        let mask = section.rows[usize::from(i)];
        let y = bottom + i;
        if board.row_10(y) & mask != 0 {
            return None;
        }
        if !support && board.row_10(y - 1) & mask != 0 {
            support = true;
        }
        bits |= u64::from(mask) << (10 * i);
    }
    if !support {
        return None;
    }
    let bit = usize::from(bottom) * 10;
    let word = bit / 64;
    let shift = bit % 64;
    let mut words = board.words();
    words[word] |= bits << shift;
    if shift != 0 && word < 3 {
        words[word + 1] |= bits >> (64 - shift);
    }
    Some(place_and_clear(10, height, ForwardBoard::from_words(words)).0)
}

// The lowest row cleared by the spin has a source row in the current
// board or in fresh sky. Its missing cells must be the disjoint union of
// a section of the target and a subset of sections from earlier pieces.
// Preserve the target's x and orientation when checking the rows above.
fn rows_possible(board: ForwardBoard, supply: &[PieceKind], target: usize, lines: u8) -> bool {
    let all = Gaps::from_pieces(supply.iter().copied()).expect("bounded supply");
    if all.contains(FULL) {
        // A clear might originate in fresh sky. The area test still applies.
        return true;
    }
    let mut candidate_rows = source_rows(board, all);
    if candidate_rows.count_ones() < u32::from(lines) {
        return false;
    }
    let setup = Gaps::from_pieces(
        supply[..target]
            .iter()
            .chain(&supply[target + 1..])
            .copied(),
    )
    .expect("bounded setup");
    let index = ClearIndex::get(supply[target]);
    while candidate_rows.count_ones() >= u32::from(lines) {
        let y = candidate_rows.trailing_zeros() as u8;
        candidate_rows &= candidate_rows - 1;
        let gap = FULL ^ board.row_10(y);
        if split_gap(gap, |mask, residual| {
            setup.contains(residual)
                && index.by_gap[usize::from(mask)].iter().any(|section| {
                    if section.offset > y || section.span - section.offset < lines {
                        return false;
                    }
                    let above =
                        &section.rows[usize::from(section.offset + 1)..usize::from(section.span)];
                    upper_rows(board, setup, y + 1, above, lines - 1)
                })
        }) {
            return true;
        }
    }
    false
}

fn source_rows(board: ForwardBoard, gaps: &Gaps) -> u32 {
    let mut candidates = 0;
    for y in 0..board.occupied_height_10() {
        if gaps.contains(FULL ^ board.row_10(y)) {
            candidates |= 1 << y;
        }
    }
    candidates
}

// One bit per possible left endpoint of an interval of the given width.
fn split_gap(gap: u16, mut accept: impl FnMut(u16, u16) -> bool) -> bool {
    let mut starts = gap;
    for width in 1..=4 {
        let mut available = starts;
        while available != 0 {
            let x = available.trailing_zeros();
            available &= available - 1;
            let mask = ((1 << width) - 1) << x;
            if accept(mask, gap ^ mask) {
                return true;
            }
        }
        starts &= starts >> 1;
    }
    false
}

// A row between two target sections may disappear only if the setup can
// fill it first. Surviving rows preserve their order and horizontal cells.
// At most three sections remain. Reusing setup independently on each row
// is a relaxation which can only admit extra poses.
fn upper_rows(board: ForwardBoard, setup: &Gaps, mut y: u8, sections: &[u16], needed: u8) -> bool {
    if needed == 0 {
        return true;
    }
    if usize::from(needed) > sections.len() {
        return false;
    }
    while y < board.occupied_height_10() {
        let gap = FULL ^ board.row_10(y);
        let mask = sections[0];
        if gap & mask == mask {
            let clear = u8::from(setup.contains(gap ^ mask));
            if upper_rows(board, setup, y + 1, &sections[1..], needed - clear) {
                return true;
            }
        }
        if !setup.contains(gap) {
            break;
        }
        y += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::{
        expand_search_node, ExecutionControl, ExpandedAction, ForwardLineClearPolicy,
        ForwardSpinTarget, ReachabilityWorkspace, RuleProfileId, SeenLockOutcomes, SpinProfileId,
    };
    use super::*;

    fn t_clear_possible(
        mut config: ForwardSearchConfig,
        queue: &[PieceKind],
        key: StateKey,
    ) -> bool {
        config.mode =
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::at_least(1, ForwardSpinCategory::T));
        possible(config, queue, key)
    }

    fn config(board: ForwardBoard, profile: SpinProfileId, hold: bool) -> ForwardSearchConfig {
        ForwardSearchConfig {
            board,
            height: 6,
            hold_enabled: hold,
            rule_profile: RuleProfileId::SrsPlus,
            spin_profile: profile,
            initial_combo: None,
            initial_back_to_back: None,
            line_clear_policy: ForwardLineClearPolicy::Any,
            mode: ForwardSearchMode::DamageAtLeast(0),
            damage_floor: 0,
            representative_per_queue: false,
        }
    }

    fn start(config: ForwardSearchConfig, queue: &[PieceKind]) -> StateKey {
        StateKey {
            board: config.board,
            active: queue[0],
            cursor: 1,
            hold: None,
            combo: None,
            back_to_back: None,
        }
    }

    #[test]
    fn the_first_two_draws_cannot_clear_an_empty_row_without_hold() {
        use PieceKind::*;
        let config = config(ForwardBoard::EMPTY, SpinProfileId::TSpins, false);
        let queue = [I, T, O, S, Z, L, J];
        let key = start(config, &queue);
        assert!(!t_clear_possible(config, &queue, key));
        assert!(t_clear_possible(
            ForwardSearchConfig {
                hold_enabled: true,
                ..config
            },
            &queue,
            key
        ));
        let short_sections = [S, Z, T, I, L, J, O];
        assert!(!t_clear_possible(
            config,
            &short_sections,
            start(config, &short_sections)
        ));
    }

    #[test]
    fn intervening_rows_are_optional_only_if_the_setup_can_clear_them() {
        let setup = Gaps::from_pieces(std::iter::once(PieceKind::I)).unwrap();
        let rows =
            |gap: u16| ForwardBoard::from_words([(FULL ^ gap) as u64 | (0x3fe << 10), 0, 0, 0]);
        assert!(upper_rows(rows(0b100), setup, 0, &[1], 1));
        assert!(!upper_rows(rows(0b10100), setup, 0, &[1], 1));
    }

    #[test]
    fn a_double_before_the_last_two_draws_would_require_a_perfect_cover() {
        use PieceKind::*;
        let mut config = config(ForwardBoard::EMPTY, SpinProfileId::TSpins, false);
        config.mode =
            ForwardSearchMode::SpinFinder(ForwardSpinTarget::at_least(2, ForwardSpinCategory::T));
        let queue = [I, O, J, S, T, L, Z];
        let key = start(config, &queue);
        assert!(!possible(config, &queue, key));
        // Saving T for later permits the full set of geometric suppliers.
        config.hold_enabled = true;
        assert!(possible(config, &queue, key));
    }

    // Use a zero damage threshold as an independent generator of every
    // physical prefix. Check the preimage at the root *and* at every
    // intermediate input state, including hold exchanges.
    fn witnesses(
        config: ForwardSearchConfig,
        queue: &[PieceKind],
        movement: &mut ReachabilityWorkspace,
        path: &mut Vec<StateKey>,
        state: TetrioDamageState,
        found: &mut [usize; 3],
    ) {
        let mut actions = Vec::new();
        expand_search_node(
            config,
            queue,
            *path.last().unwrap(),
            state,
            &ExecutionControl::default(),
            movement,
            &mut actions,
            &mut SeenLockOutcomes::default(),
        )
        .unwrap();
        for action in actions {
            let step = match &action {
                ExpandedAction::Child { step, .. }
                | ExpandedAction::DamageTerminal { step, .. } => step,
                _ => panic!("unexpected damage action"),
            };
            if step.spin().is_some() {
                let category = if step.piece() == PieceKind::T {
                    ForwardSpinCategory::T
                } else {
                    ForwardSpinCategory::Other
                };
                let target = ForwardSpinTarget::new(Some(step.cleared_lines()), category);
                let cfg = ForwardSearchConfig {
                    mode: ForwardSearchMode::SpinFinder(target),
                    ..config
                };
                for &key in path.iter() {
                    assert!(possible(cfg, queue, key), "{queue:?} {key:?} {target:?}");
                }
                found[path.len() - 1] += 1;
            }
            if let ExpandedAction::Child {
                key, damage_state, ..
            } = action
            {
                path.push(key);
                witnesses(config, queue, movement, path, damage_state, found);
                path.pop();
            }
        }
    }

    #[test]
    fn every_real_spin_survives_the_projection_from_each_prior_layer() {
        use PieceKind::*;
        let mut movement = ReachabilityWorkspace::new(6, RuleProfileId::SrsPlus).unwrap();
        let mut found = [0; 3];
        for (mask, queue, profile, hold) in [
            (0x100005, vec![T, O], SpinProfileId::TSpins, true),
            (
                0x300c0f03e1f8f,
                vec![J, T],
                SpinProfileId::TSpinsPlus,
                false,
            ),
            (0x3fcff3fc, vec![O, I, T], SpinProfileId::TSpinSimple, false),
            (0x3fcff3fc, vec![I, O, T], SpinProfileId::AllMiniPlus, true),
            (0x300c0f03e1f8f, vec![S, T], SpinProfileId::AllSpin, true),
            (0x3f8, vec![T, T], SpinProfileId::TSpinSimple, false),
            (0x3ff, vec![T, I], SpinProfileId::TSpinSimple, false),
        ] {
            let config = config(ForwardBoard::from_words([mask, 0, 0, 0]), profile, hold);
            witnesses(
                config,
                &queue,
                &mut movement,
                &mut vec![start(config, &queue)],
                TetrioDamageState::default(),
                &mut found,
            );
        }
        assert!(found.iter().all(|&count| count > 0), "{found:?}");
    }
}
