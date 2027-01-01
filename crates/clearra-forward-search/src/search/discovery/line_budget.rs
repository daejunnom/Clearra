//! A completed common build spends every supplied piece. Thus the total
//! number of clears depends only on final occupancy, even with hold and
//! intermediate PCs. In the seed walk we can also disprove future clears
//! without guessing a target field. A positive test still needs the usual
//! physical search and universal proof.
use super::one_bag::tiling::{self, BITS, FULL, ROWS};
use super::*;
use crate::reachability::piece_index;
use std::sync::OnceLock;

#[derive(Clone, Copy)]
pub(super) enum LineBudget {
    Any,
    Exact(u64),
    AtMost(u64),
    Impossible,
}
impl LineBudget {
    pub(super) fn new(q: &ForwardSearchQuery, board: ForwardBoard) -> Self {
        use ForwardSpinLineRequirement::*;
        let lines = q.build_lines();
        let Some(n) = lines.threshold() else {
            return Self::Any;
        };
        // Queue lengths use u32 even on wasm32. Compute masses in u64.
        let mass = cells(board) as u64 + 4 * q.piece_source().sequence_len() as u64;
        match mass.checked_sub(10 * u64::from(n)) {
            None => Self::Impossible,
            Some(limit) if matches!(lines, Exact(_)) => Self::Exact(limit),
            Some(limit) => Self::AtMost(limit),
        }
    }
    pub(super) fn accepts(self, field: ForwardBoard) -> bool {
        match self {
            Self::Any => true,
            Self::Impossible => false,
            Self::AtMost(n) => cells(field) as u64 <= n,
            Self::Exact(n) => cells(field) as u64 == n,
        }
    }

    pub(super) fn remaining(self, board: ForwardBoard, left: usize) -> Option<usize> {
        let limit = match self {
            Self::Any => return Some(0),
            Self::Impossible => return None,
            Self::Exact(n) | Self::AtMost(n) => n,
        };
        let mass = cells(board) as u64 + 4 * left as u64;
        if matches!(self, Self::Exact(_)) && mass < limit {
            return None;
        }
        // Both masses have the same residue modulo the width.
        debug_assert_eq!(mass % 10, limit % 10);
        Some((mass.saturating_sub(limit) / 10) as usize)
    }
}

const COVER_LIMIT: usize = 4;

// Test the last piece before building an action, updating scoring state,
// and inserting an otherwise dead child into the seed walk's visited set.
#[derive(Clone, Copy)]
pub(in crate::search) struct LockFilter {
    need: usize,
    left: usize,
    exact: bool,
    save: Option<SpinProfileId>,
}
impl LockFilter {
    pub(super) fn new(plan: Plan, left: usize, need: usize) -> Self {
        Self {
            need,
            left,
            exact: matches!(plan.budget, LineBudget::Exact(_)),
            save: (plan.config.line_clear_policy == ForwardLineClearPolicy::PreserveBackToBack)
                .then_some(plan.config.spin_profile),
        }
    }
    pub(super) fn for_locks(self) -> Option<Self> {
        (self.exact || self.need > 0 && self.left <= COVER_LIMIT + 1).then_some(self)
    }
    // Every future deleted row is an old row plus disjoint horizontal
    // sections, or it starts blank. If the stock AFTER the chosen draw
    // cannot pay for a blank row, new rows require this lock.
    // Count those it might pay for without this piece. Only the shortfall
    // must be repaired by this particular lock. Compute it once per source.
    pub(in crate::search) fn contribution(
        self,
        board: ForwardBoard,
        active: PieceKind,
        hold: Option<PieceKind>,
        unread: &[PieceKind],
    ) -> Option<RowContribution> {
        if self.need == 0 || !(3..=COVER_LIMIT + 1).contains(&self.left) {
            return None;
        }
        let rest = demand::Gaps::from_pieces(
            std::iter::once(active).chain(hold).chain(unread.iter().copied()),
        )?;
        if rest.contains(FULL as u16) {
            return None;
        }
        let mut deficit = self.need;
        let mut rows = u32::MAX;
        for y in 0..board.occupied_height_10() {
            if rest.contains(FULL as u16 ^ board.row_10(y)) {
                deficit -= 1;
                if deficit == 0 {
                    return None;
                }
                rows &= !(1 << y);
            }
        }
        Some(RowContribution { rows, deficit, rest })
    }

    pub(in crate::search) fn admits(
        self,
        board: ForwardBoard,
        cleared: u8,
        next: Option<PieceKind>,
    ) -> bool {
        let n = usize::from(cleared);
        if n >= self.need {
            return !self.exact || n == self.need;
        }
        self.left > 2 || next.is_some_and(|p| last(board, p, self.need - n, self.save, self.exact))
    }
    pub(super) fn possible(self, key: StateKey, q: &[PieceKind]) -> bool {
        let Self {
            left,
            need,
            exact,
            save,
        } = self;
        let b = key.board;
        // Avoid combinatorial cover work on long suffixes. These cutoffs
        // disable only a negative test, never a move or a field height.
        if need.div_ceil(4) > left {
            return false;
        }
        if left > COVER_LIMIT + 1 {
            return true;
        }
        if let Some(profile @ (SpinProfileId::Disabled | SpinProfileId::TSpins
            | SpinProfileId::TSpinsPlus | SpinProfileId::TSpinSimple)) = save
        {
            // No non-T spin under these profiles. Without an intermediate
            // PC only a vertical I quad or a T clearing 1..=3 can save B2B.
            // A reachable PC requires an empty mass residue at some lock.
            // Keep even a merely arithmetically possible PC in this bound.
            let before = cells(b);
            if !(1..=left).any(|n| (before + 4 * n) % 10 == 0) {
                let mut counts = 1u32;
                for piece in residual(key, q) {
                    counts |= match piece {
                        PieceKind::I => counts << 4,
                        PieceKind::T if profile != SpinProfileId::Disabled => {
                            (counts << 1) | (counts << 2) | (counts << 3)
                        }
                        _ => 0,
                    };
                }
                if ((counts >> need) & (if exact { 1 } else { u32::MAX })) == 0 {
                    return false;
                }
            }
        }
        let gaps = demand::Gaps::from_pieces(residual(key, q)).unwrap();
        if !can_fund_rows(gaps, b, need, left) {
            return false;
        }
        if left == 1 {
            return last(b, key.active, need, save, exact);
        }
        if usize::from(b.occupied_height_10()) > ROWS || left > COVER_LIMIT {
            return true;
        }
        let mut pieces = Stock::default();
        for p in residual(key, q) {
            pieces.add(p);
        }
        let base = tiling::packed(b);
        let mut probe = Cover {
            poses: catalog(),
            pair: (left == 2).then_some((base, exact)),
            save,
            placed: [(0, PieceKind::I); COVER_LIMIT],
        };
        probe.feasible(base, pieces, need, gaps)
    }
}

pub(in crate::search) struct RowContribution {
    rows: u32,
    deficit: usize,
    rest: &'static demand::Gaps,
}

impl RowContribution {
    #[inline]
    pub(in crate::search) fn admits(&self, placed: ForwardBoard) -> bool {
        // Include originally blank rows now touched by this lock. Only
        // rows still blank cannot be completed with the remaining supply.
        let mut rows = self.rows & ((1u32 << placed.occupied_height_10()) - 1);
        let mut need = self.deficit;
        // Test before compaction. A newly completed row has gap zero and
        // is charged exactly once. Deletions never change a survivor's x.
        while rows != 0 {
            let y = rows.trailing_zeros() as u8;
            rows &= rows - 1;
            if self.rest.contains(FULL as u16 ^ placed.row_10(y)) {
                need -= 1;
                if need == 0 {
                    return true;
                }
            }
        }
        false
    }
}

// Each future cleared row is either a surviving original row (it never
// changes column), or a fresh row. Charge its missing cells to the distinct
// blocks placed there. Even the cheapest feasible set must fit in 4*left.
// This relaxes the placement, hold and simultaneous-clear constraints.
fn can_fund_rows(gaps: &demand::Gaps, b: ForwardBoard, need: usize, left: usize) -> bool {
    if need <= 1 {
        return need == 0 || gaps.clearable(b, 1) != 0;
    }
    let budget = 4 * left;
    if need > budget {
        return false;
    }
    if 10 * need <= budget {
        return usize::from(gaps.clearable(b, need as u8)) == need;
    }
    // The caller only invokes the cover relaxation for <= COVER_LIMIT+1 pieces.
    let mut cheapest = [11u8; 4 * (COVER_LIMIT + 1)];
    let slots = &mut cheapest[..need];
    if gaps.contains(FULL as u16) {
        slots.fill(10);
    }
    for y in 0..b.occupied_height_10() {
        let gap = FULL as u16 ^ b.row_10(y);
        if !gaps.contains(gap) {
            continue;
        }
        let cost = gap.count_ones() as u8;
        if cost >= slots[need - 1] {
            continue;
        }
        let mut i = need - 1;
        while i > 0 && slots[i - 1] > cost {
            slots[i] = slots[i - 1];
            i -= 1;
        }
        slots[i] = cost;
    }
    slots[need - 1] <= 10 && slots.iter().copied().map(usize::from).sum::<usize>() <= budget
}

fn residual(key: StateKey, q: &[PieceKind]) -> impl Iterator<Item = PieceKind> + '_ {
    std::iter::once(key.active)
        .chain(key.hold)
        .chain(q[key.cursor as usize..].iter().copied())
}

fn last(
    b: ForwardBoard,
    p: PieceKind,
    need: usize,
    save: Option<SpinProfileId>,
    exact: bool,
) -> bool {
    let index = demand::ClearIndex::get(p);
    let height = b.occupied_height_10();
    for y in 0..height {
        for section in &index.by_gap[usize::from(FULL as u16 ^ b.row_10(y))] {
            let Some(bottom) = y.checked_sub(section.offset) else {
                continue;
            };
            if bottom + section.span > crate::FORWARD_BOARD_HEIGHT {
                continue;
            }
            // The index owns only the lowest cleared row. Any other
            // cleared row must intersect this last piece above that row.
            if usize::from(section.span - section.offset) < need {
                continue;
            }
            let Some(n) = section.clears(demand::Section::window(b, bottom)) else {
                continue;
            };
            if usize::from(n) < need || (exact && usize::from(n) != need) {
                continue;
            }
            let Some(profile) = save else {
                return true;
            };
            if usize::from(height.max(bottom + section.span)) > ROWS {
                return true;
            }
            let before = tiling::packed(b);
            let mask = u128::from(section.mask) << (bottom * 10);
            if tiling::preservation(profile, p, before, mask, tiling::full_rows(before | mask))
                != BeforeSpinEvidenceDecision::Rejects
            {
                return true;
            }
        }
    }
    false
}

// Four bits per kind keep duplicate pieces without branching on which
// identical copy was consumed. Counts fit because the cover is bounded.
#[derive(Clone, Copy, Default)]
struct Stock {
    counts: u32,
    size: usize,
}
impl Stock {
    fn add(&mut self, p: PieceKind) {
        self.counts += 1 << (4 * piece_index(p));
        self.size += 1;
    }
    fn gaps(self) -> &'static demand::Gaps {
        demand::Gaps::from_pieces(PieceKind::STANDARD_TETROMINOES.into_iter().flat_map(|p| {
            let count = (self.counts >> (4 * piece_index(p))) & 15;
            std::iter::repeat_n(p, count as usize)
        }))
        .expect("bounded cover")
    }
}

// Every row of a tetromino is a contiguous interval. Index a translated
// pose by the first column of the section that covers the leftmost hole.
// Vertical I poses translated to the right may need as many as 40 bits.
#[derive(Clone, Copy)]
struct Part {
    mask: u64,
    offset: u8,
}
type Catalog = [[Vec<Part>; 10]; 7];
fn catalog() -> &'static Catalog {
    static TABLE: OnceLock<Catalog> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut out: Catalog = std::array::from_fn(|_| std::array::from_fn(|_| Vec::new()));
        for (i, poses) in tiling::catalog().iter().enumerate() {
            for p in poses {
                let bits = p.cells as u64;
                let width = (0..4)
                    .map(|y| 64 - ((bits >> (10 * y)) & FULL as u64).leading_zeros())
                    .max()
                    .unwrap();
                for x in 0..=10 - width {
                    let mask = bits << x;
                    for offset in [0, 10, 20, 30] {
                        let row = (mask >> offset) & FULL as u64;
                        if row != 0 {
                            out[i][row.trailing_zeros() as usize].push(Part { mask, offset });
                        }
                    }
                }
            }
        }
        out
    })
}
struct Cover {
    pair: Option<(u128, bool)>,
    poses: &'static Catalog,
    save: Option<SpinProfileId>,
    placed: [(u128, PieceKind); COVER_LIMIT],
}
impl Cover {
    // Only for a two-piece root, never for a projected row. No blank row
    // can be completed by two tetrominoes, so every first clear is visited.
    fn pair_possible(
        &self,
        base: u128,
        b: u128,
        left: Stock,
        rows: u128,
        need: usize,
        exact: bool,
    ) -> bool {
        let clears = rows.count_ones() as usize;
        let admissible = |before: u128, mask: u128, p| {
            mask & (FULL | (before << 10)) != 0
                && self.save.is_none_or(|profile| {
                    tiling::preservation(profile, p, before, mask, rows)
                        != BeforeSpinEvidenceDecision::Rejects
                })
        };
        if left.size == 0 {
            // Both tiles touch this first cleared row. Each must be
            // supported in its own turn and the first may not clear.
            return clears >= need
                && (!exact || clears == need)
                && self.placed[..2].iter().any(|&(mask, p)| {
                    let before = b ^ mask;
                    let first = before ^ base;
                    first & (FULL | (base << 10)) != 0
                        && tiling::full_rows(before) == 0
                        && admissible(before, mask, p)
                });
        }
        if clears >= need {
            if exact && clears != need {
                return false;
            }
            let (mask, p) = self.placed[0];
            return self.save.is_none_or(|profile| {
                admissible(base, mask, p)
                    || tiling::enabling_spare(
                        base,
                        mask,
                        rows,
                        p,
                        left.counts.trailing_zeros() as usize / 4,
                        profile,
                    )
            });
        }
        // Exactly one tile touches this row. If the spare completed another
        // simultaneous row, BOTH tiles touch that row (the last lock must
        // touch every cleared row), handled by the case above. Otherwise
        // the spare has to lock later, after all these rows disappear.
        let (mask, p) = self.placed[0];
        if !admissible(base, mask, p) {
            return false;
        }
        let (next, _, _) = crate::board::clear_placed_10(ROWS as u8, tiling::board(b));
        let piece = PieceKind::STANDARD_TETROMINOES[left.counts.trailing_zeros() as usize / 4];
        last(next, piece, need - clears, self.save, exact)
    }

    fn feasible(&mut self, b: u128, left: Stock, need: usize, gaps: &demand::Gaps) -> bool {
        let available = 4 * left.size;
        let mut bits = b;
        let mut shift = 0;
        let mut min = 10;
        while bits != 0 {
            let gap = (!bits & FULL) as u16;
            min = min.min(gap.count_ones() as usize);
            if gap != 0
                && gap != FULL as u16
                && gaps.contains(gap)
                && self.fill(b, left, need, shift, 0)
            {
                return true;
            }
            bits >>= 10;
            shift += 10;
        }
        // If a blank row is affordable it may be anywhere in the sky.
        gaps.contains(FULL as u16) && available >= 10 + (need - 1) * min
    }
    fn fill(&mut self, b: u128, left: Stock, need: usize, shift: u8, depth: usize) -> bool {
        let gap = (!b >> shift) & FULL;
        if gap == 0 {
            let rows = tiling::full_rows(b);
            let clears = rows.count_ones() as usize;
            if let Some((base, exact)) = self.pair {
                return self.pair_possible(base, b, left, rows, need, exact);
            }
            if left.size == 0 {
                if clears < need {
                    return false;
                }
                // No spare piece could have modified the corners before
                // the first clear. Try every possible last lock.
                if let Some(profile) = self.save {
                    return self.placed[..depth].iter().any(|&(mask, p)| {
                        tiling::preservation(profile, p, b ^ mask, mask, rows)
                            != BeforeSpinEvidenceDecision::Rejects
                    });
                }
                return true;
            }
            if clears >= need || clears > 1 {
                return true;
            }
            // Every tile not intersecting this first cleared row is
            // connected and hence entirely above or below it. Translate
            // such tiles through the deletion and allow them later,
            // ignoring order, support, kicks and all spin constraints
            // on this projection. Simultaneous clears passed above.
            let next = (b & ((1u128 << shift) - 1)) | ((b >> (shift + 10)) << shift);
            let save = self.save.take();
            let possible = self.feasible(next, left, need - 1, left.gaps());
            self.save = save;
            return possible;
        }
        if gap.count_ones() as usize > left.size * 4 {
            return false;
        }
        // Select a kind once per nonempty nibble, not once per pose.
        // The order within a kind is the original catalog order.
        let x = gap.trailing_zeros() as usize;
        let mut kinds = left.counts;
        while kinds != 0 {
            let i = kinds.trailing_zeros() as usize / 4;
            kinds &= !(15 << (4 * i));
            let rest = Stock {
                counts: left.counts - (1 << (4 * i)),
                size: left.size - 1,
            };
            for part in &self.poses[i][x] {
                if part.offset > shift {
                    continue;
                }
                let offset = shift - part.offset;
                if u32::from(offset) + (64 - part.mask.leading_zeros()) > BITS as u32 {
                    return true;
                }
                let mask = u128::from(part.mask) << offset;
                if mask & b != 0 {
                    continue;
                }
                if self.save.is_some() || self.pair.is_some() {
                    self.placed[depth] = (mask, PieceKind::STANDARD_TETROMINOES[i]);
                }
                if self.fill(b | mask, rest, need, shift, depth + 1) {
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clearra_supply::queue::queue_pattern_expression::QueuePatternExpression;
    use ForwardSpinLineRequirement::{AtLeast, Exact};

    #[test]
    fn separate_gap_witnesses_must_fit_one_shared_cell_budget() {
        let gaps = demand::Gaps::from_pieces([PieceKind::I; 2].into_iter()).unwrap();
        let board = |row: u64| ForwardBoard::from_words([row | row << 10, 0, 0, 0]);
        let short = board(0x1f);
        assert_eq!(gaps.clearable(short, 2), 2);
        assert!(!can_fund_rows(gaps, short, 2, 2));
        assert!(can_fund_rows(gaps, board(0x3f), 2, 2));
    }

    #[test]
    fn row_contribution_includes_new_rows_and_charges_only_the_deficit() {
        use PieceKind::{I, O};
        let field = |row: u64| ForwardBoard::from_words([row | (row << 10), 0, 0, 0]);
        let mut filter = LockFilter { need: 2, left: 3, exact: false, save: None };
        let pair = filter.contribution(field(0x3fe), O, None, &[O]).unwrap();
        assert!(!pair.admits(field(0x3fe)));
        assert!(pair.admits(field(0x3ff)));
        filter.need = 1;
        let blank = filter.contribution(field(0), I, None, &[I]).unwrap();
        // O followed by two horizontal I pieces along the bottom.
        assert!(blank.admits(field(3)));
        assert!(!blank.admits(field(1)));
    }

    #[test]
    fn every_pair_keeps_the_ordered_seed_witnesses() {
        // Compare before field merging. An equivalent field reached by a
        // different placement or rotation must not mask a missing witness.
        let control = ExecutionControl::default();
        use SpinProfileId::*;
        for (bits, hold, profile, save) in [
            (0x260bb7fa_u128, true, AllMiniPlus, false),
            (0x3f | (0x3f << 10), false, Disabled, true),
            (0x3f | (0x3f << 10), true, AllMini, false),
            (0x3fffcff3fc, false, TSpinSimple, true),
            (0x260bb7fa, true, TSpins, true),
            (0x40381e1fc7, false, TSpinsPlus, true),
            (0xffbfeffbfe, true, AllSpin, true),
            (0x3ffc2f, false, AllSpinPlus, true),
            (0x260bb7fa, true, AllMini, true),
            (0x260bb7fa, true, AllMiniPlus, true),
            (0xffbfe | (1 << 120), false, AllMiniPlus, false),
        ] {
            for a in PieceKind::STANDARD_TETROMINOES {
                for z in PieceKind::STANDARD_TETROMINOES {
                    let mut q = ForwardSearchQuery::new(
                        Board256Mask::from_words([bits as u64, (bits >> 64) as u64, 0, 0]),
                        crate::FORWARD_BOARD_HEIGHT,
                        vec![a, z],
                        hold,
                        RuleProfileId::SrsPlus,
                        profile,
                        None,
                        None,
                        ForwardSearchMode::MaximumDamage,
                    )
                    .with_guarantee(ForwardGuarantee {
                        kind: Kind::Build,
                        all_locks: true,
                    });
                    if save {
                        q = q.with_line_clear_policy(ForwardLineClearPolicy::PreserveBackToBack);
                    }
                    let mut engine = Engine::new(Plan::new(&q, &control).unwrap()).unwrap();
                    let mut walk = Walk::default();
                    let mut run = |query: &ForwardSearchQuery| {
                        let plan = Plan::new(query, &control).unwrap();
                        let mut paths = Vec::new();
                        walk.start(vec![a, z], None, plan, &mut engine, &control)
                            .unwrap();
                        loop {
                            match walk.step(plan, None, &mut engine, &control).unwrap() {
                                Step::Pending => {}
                                Step::Found(_) => paths.push(walk.path.clone()),
                                Step::End => break,
                            }
                        }
                        paths
                    };
                    let all = run(&q);
                    for lines in [
                        Exact(0),
                        Exact(1),
                        Exact(2),
                        AtLeast(1),
                        AtLeast(2),
                        AtLeast(4),
                    ] {
                        let actual = run(&q.clone().with_build_lines(lines));
                        let expected = all.iter().filter(|path| {
                            lines.matches(path.iter().map(|s| s.cleared_lines()).sum::<u8>())
                        });
                        assert!(
                            actual.iter().eq(expected),
                            "{bits:x} {a:?} {z:?} {profile:?} {lines:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn filtered_witnesses_match_unfiltered_builds() {
        // Compare the whole witness in DFS reduction order, including
        // holds, physical spin evidence, boards and intermediate clears.
        let mut clears_seen = [false; 5];
        for (bits, queue, hold) in [
            (0x3f, "[IO]!O", true),
            (0x3f, "IIO", true),
            (0x3f, "IO", false),
            (0xffbfeffbfe, "II", true),
            (0x260bb7fa, "[IT]!", true),
            (0x3c0f, "OOOO", false),
            (0x3ff | (0x3fu128 << 10), "IO", true),
            (0xffbfe | (1u128 << 120), "II", false),
        ] {
            for policy in [
                ForwardLineClearPolicy::Any,
                ForwardLineClearPolicy::PreserveBackToBack,
            ] {
                let query = ForwardSearchQuery::new_with_source(
                    Board256Mask::from_words([bits as u64, (bits >> 64) as u64, 0, 0]),
                    crate::FORWARD_BOARD_HEIGHT,
                    ForwardPieceSource::pattern(
                        QueuePatternExpression::parse(queue, 5040).unwrap(),
                    ),
                    hold,
                    RuleProfileId::SrsPlus,
                    SpinProfileId::AllMiniPlus,
                    None,
                    None,
                    ForwardSearchMode::MaximumDamage,
                )
                .with_guarantee(ForwardGuarantee {
                    kind: Kind::Build,
                    all_locks: true,
                })
                .with_line_clear_policy(policy);
                let control = ExecutionControl::default();
                let reference = discover_guaranteed_fields(query.clone(), &control).unwrap();
                for lines in [
                    Exact(0),
                    Exact(1),
                    Exact(2),
                    AtLeast(1),
                    AtLeast(2),
                    AtLeast(4),
                    Exact(255),
                ] {
                    let expected: Vec<_> = reference
                        .outcomes()
                        .iter()
                        .filter(|o| {
                            let count = o.path().iter().map(|s| s.cleared_lines()).sum::<u8>();
                            clears_seen[count as usize] = true;
                            lines.matches(count)
                        })
                        .cloned()
                        .collect();
                    let result =
                        discover_guaranteed_fields(query.clone().with_build_lines(lines), &control)
                            .unwrap();
                    assert_eq!(
                        result.outcomes().len(),
                        expected.len(),
                        "{bits:x} {queue} {policy:?} {lines:?}"
                    );
                    for (actual, mut expected) in result.outcomes().iter().zip(expected) {
                        expected.assign_id(actual.id());
                        assert_eq!(*actual, expected, "{bits:x} {queue} {policy:?} {lines:?}");
                    }
                }
            }
        }
        assert!(clears_seen[0] && clears_seen[1] && clears_seen[2] && clears_seen[4]);
    }
}
