//! Full one-bag supply proof for common fields. Positions are zero-based.
//! At step i, i distinct pieces have been consumed from the first i+2
//! draws. Both remaining choices are playable. Swapping the first two
//! draws preserves this invariant, including the release from hold.
use super::*;
mod coverage;
pub(super) mod opening;
pub(super) mod tiling;
use crate::reachability::piece_index;

const CLASSES: usize = 5040 / 2;
const WORDS: usize = CLASSES.div_ceil(64);
pub(super) type Missing = [u64; WORDS];

pub(super) struct OneBag {
    indices: Vec<usize>,
    initial: ForwardBoard,
    reflected: bool,
    start_cells: usize,
    initial_gaps: usize,
    initial_full_row: bool,
    #[cfg(test)]
    all_locks: bool,
    pub(super) preserve: Option<SpinProfileId>,
    ready: Box<[[[u64; 7]; 6]]>,
}

impl OneBag {
    pub(super) fn compile(
        plan: Plan,
        source: &ForwardPieceSource,
        first: &mut FirstLocks,
        control: &ExecutionControl,
    ) -> Result<Option<Self>, ForwardSearchError> {
        if plan.condition.kind != Kind::Build
            || !plan.config.hold_enabled
            || plan.total != 5040
            || source.sequence_len() != 7
        {
            return Ok(None);
        }
        // Cardinality alone is not a proof of the input universe. Check all
        // seven identities and every ordinal, including explicit unions.
        let mut seen = HashSet::with_capacity(5040);
        let mut classes = Vec::with_capacity(CLASSES);
        for index in 0..plan.total {
            if control.is_cancelled() {
                return Err(ForwardSearchError::Cancelled);
            }
            let q: [PieceKind; 7] = source
                .sequence_at(index)
                .try_into()
                .expect("validated width");
            if q.iter().fold(0u8, |m, &p| m | (1 << piece_index(p))) != 127 || !seen.insert(q) {
                return Ok(None);
            }
            if q[0] < q[1] {
                classes.push((index, q));
            }
        }
        // Interleave dissimilar prefixes so that most refutations are early.
        classes.sort_unstable_by_key(|&(i, _)| (i as u32).wrapping_mul(0x9e37_79b9));
        let mut ready = vec![[[0; 7]; 6]; WORDS].into_boxed_slice();
        let mut indices = Vec::with_capacity(CLASSES);
        for (bit, (index, q)) in classes.into_iter().enumerate() {
            first.add_input(&q, true);
            indices.push(index);
            for (i, step) in ready[bit / 64].iter_mut().enumerate() {
                for &p in &q[..i + 2] {
                    step[piece_index(p)] |= 1 << (bit % 64)
                }
            }
        }
        let height = plan.config.board.occupied_height_10();
        let mut initial_gaps = 0;
        let mut initial_full_row = false;
        for y in 0..height {
            match plan.config.board.row_10(y) {
                0 => initial_gaps += 1,
                1023 => initial_full_row = true,
                _ => {}
            }
        }
        Ok(Some(Self {
            indices,
            initial_gaps,
            initial_full_row,
            initial: plan.config.board,
            reflected: plan.mirror,
            start_cells: cells(plan.config.board),
            ready,
            #[cfg(test)]
            all_locks: plan.condition.all_locks,
            preserve: (plan.config.line_clear_policy == ForwardLineClearPolicy::PreserveBackToBack)
                .then_some(plan.config.spin_profile),
        }))
    }

    pub(super) fn suffix(&self) -> Option<opening::Suffix> {
        // A no-clear prefix adds exactly four cells per lock. Use the
        // reverse pair filter only when the initial support fits.
        if usize::from(self.initial.occupied_height_10()) > tiling::ROWS {
            return None;
        }
        let start = tiling::packed(self.initial);
        (!tiling::has_line(start))
            .then(|| opening::Suffix::for_field(start, self.reflected, self.preserve))
    }

    pub(super) fn impossible_size(&self, end: usize) -> bool {
        // With 3..5 locks and no clear, +12/+16/+20 cannot be reached
        // another way in seven locks. Subtract the invariant initial
        // coloring on each side before applying the supply contradiction.
        matches!(end.checked_sub(self.start_cells), Some(12 | 16 | 20))
            || self.start_cells == 0 && impossible(end)
    }

    pub(super) fn possible_above_frame(&self, board: ForwardBoard, end: usize) -> bool {
        !matches!(end.checked_sub(self.start_cells), Some(24 | 28))
            || opening::tall(board, self.initial, self.reflected)
    }

    pub(super) fn missing() -> Missing {
        let mut words = [u64::MAX; WORDS];
        words[WORDS - 1] >>= WORDS * 64 - CLASSES;
        words
    }

    // Reuse only the lock order. Each input can realize this order with
    // its own hold decisions, all physical poses and line events unchanged.
    pub(super) fn prove(&self, missing: &mut Missing, path: &[ForwardPathStep]) {
        self.apply(missing, path.iter().map(ForwardPathStep::piece))
    }
    fn apply(&self, missing: &mut Missing, pieces: impl Iterator<Item = PieceKind>) {
        let mut order = [0; 6];
        let mut n = 0;
        for p in pieces.take(6) {
            order[n] = piece_index(p);
            n += 1
        }
        for (word, steps) in missing.iter_mut().zip(&self.ready) {
            if *word == 0 {
                continue;
            }
            let mut ok = *word;
            for (&p, step) in order[..n].iter().zip(steps) {
                ok &= step[p];
                if ok == 0 {
                    break;
                }
            }
            *word ^= ok;
        }
    }
    pub(super) fn next(&self, missing: &Missing) -> Option<usize> {
        let word = missing.iter().position(|&v| v != 0)?;
        Some(self.indices[word * 64 + missing[word].trailing_zeros() as usize])
    }
}

// From empty, |F|=4k-10d. Two cells require a three-piece single,
// impossible if the first four inputs omit I. Six require a four-piece
// single. OSZJL forces J3+L3+2+2, OSZJT forces J3+T3+2+2. Their alternating
// column sums differ modulo four, even after reflection and line deletion.
//
// 12, 16 and 20 cells require exactly 3, 4 and 5 locks without a clear.
// A late T forces checkerboard balance, hence T must always be omitted.
// With T first, hold is then occupied and the following k draws are forced.
// Only J and L among non-T pieces contribute 2 mod 4 to alternating columns.
// Those k draws can contain one or both. The residues cannot coincide.
// Four and eight cells can also arise with two clears, so keep both routes.
pub(super) fn impossible(cells: usize) -> bool {
    matches!(cells, 2 | 6 | 12 | 16 | 20)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod small;

#[cfg(test)]
mod differential;

#[cfg(test)]
mod coverage_tests;
