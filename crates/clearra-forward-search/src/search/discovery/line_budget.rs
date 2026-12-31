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

fn residual(key: StateKey, q: &[PieceKind]) -> impl Iterator<Item = PieceKind> + '_ {
    std::iter::once(key.active)
        .chain(key.hold)
        .chain(q[key.cursor as usize..].iter().copied())
}

pub(super) fn possible(
    plan: Plan,
    key: StateKey,
    q: &[PieceKind],
    left: usize,
    need: usize,
) -> bool {
    let b = key.board;
    // Avoid combinatorial cover work on long suffixes. These cutoffs
    // disable only a negative test, never a move or a field height.
    if need.div_ceil(4) > left {
        return false;
    }
    if left > COVER_LIMIT + 1 {
        return true;
    }
    let gaps = demand::Gaps::from_pieces(residual(key, q)).unwrap();
    if (gaps.clearable(b, need as u8) as usize) < need {
        return false;
    }
    let save = (plan.config.line_clear_policy == ForwardLineClearPolicy::PreserveBackToBack)
        .then_some(plan.config.spin_profile);
    if left == 1 {
        return last(b, key.active, need, save);
    }
    if usize::from(b.occupied_height_10()) > ROWS || left > COVER_LIMIT {
        return true;
    }
    let mut pieces = Stock::default();
    for p in residual(key, q) {
        pieces.add(p);
    }
    let mut probe = Cover {
        poses: catalog(),
        save,
        placed: [(0, PieceKind::I); COVER_LIMIT],
    };
    probe.feasible(tiling::packed(b), pieces, need, gaps)
}

fn last(b: ForwardBoard, p: PieceKind, need: usize, save: Option<SpinProfileId>) -> bool {
    let index = demand::ClearIndex::get(p);
    for y in 0..b.occupied_height_10() {
        for section in &index.by_gap[usize::from(FULL as u16 ^ b.row_10(y))] {
            let Some(bottom) = y.checked_sub(section.offset) else {
                continue;
            };
            if bottom + section.span > crate::FORWARD_BOARD_HEIGHT {
                continue;
            }
            let Some(n) = section.clears(b, bottom) else {
                continue;
            };
            if usize::from(n) < need {
                continue;
            }
            if let Some(profile) = save.filter(|_| {
                usize::from(b.occupied_height_10()) <= ROWS
                    && usize::from(bottom + section.span) <= ROWS
            }) {
                let before = tiling::packed(b);
                let mut mask = 0u128;
                for k in 0..section.span {
                    mask |= u128::from(section.rows[usize::from(k)]) << ((bottom + k) * 10);
                }
                if tiling::preservation(profile, p, before, mask, tiling::full_rows(before | mask))
                    == BeforeSpinEvidenceDecision::Rejects
                {
                    continue;
                }
            }
            return true;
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
    fn remove(self, unit: u32) -> Option<Self> {
        if self.counts & (15 * unit) == 0 {
            return None;
        }
        Some(Self {
            counts: self.counts - unit,
            size: self.size - 1,
        })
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
    unit: u32,
    piece: PieceKind,
}
type Catalog = [Vec<Part>; 10];
fn catalog() -> &'static Catalog {
    static TABLE: OnceLock<Catalog> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut out: Catalog = std::array::from_fn(|_| Vec::new());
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
                            out[row.trailing_zeros() as usize].push(Part {
                                mask,
                                offset,
                                unit: 1 << (4 * i),
                                piece: PieceKind::STANDARD_TETROMINOES[i],
                            });
                        }
                    }
                }
            }
        }
        out
    })
}
struct Cover {
    poses: &'static Catalog,
    save: Option<SpinProfileId>,
    placed: [(u128, PieceKind); COVER_LIMIT],
}
impl Cover {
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
        for part in &self.poses[gap.trailing_zeros() as usize] {
            if part.offset > shift {
                continue;
            }
            let Some(rest) = left.remove(part.unit) else {
                continue;
            };
            let offset = shift - part.offset;
            if u32::from(offset) + (64 - part.mask.leading_zeros()) > BITS as u32 {
                return true;
            }
            let mask = u128::from(part.mask) << offset;
            if mask & b != 0 {
                continue;
            }
            if self.save.is_some() {
                self.placed[depth] = (mask, part.piece);
            }
            if self.fill(b | mask, rest, need, shift, depth + 1) {
                return true;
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
    fn filtered_witnesses_match_unfiltered_builds() {
        // Compare the whole witness in DFS reduction order, including
        // holds, physical spin evidence, boards and intermediate clears.
        let mut clears_seen = [false; 5];
        for (bits, queue, hold) in [
            (0x3f, "[IO]!O", true),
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
