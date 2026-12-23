use clearra_core_domain::piece::piece_kind::PieceKind;
use clearra_coverage::pattern::pattern_bitset::PatternBitSet;

use crate::queue::queue_pattern_expression::FactorizedQueuePatternShape;

use super::materialized_pattern_universe::{
    MaterializedPatternUniverse, MaterializedPatternUniverseStructure, UniformCompactPatternSource,
};

const STANDARD_PIECE_COUNT: usize = PieceKind::STANDARD_TETROMINOES.len();
const WORD_BITS: usize = u64::BITS as usize;

#[derive(Clone, Debug, Eq, PartialEq)]
enum PatternIds {
    Range { first: usize, count: usize },
    Sparse(Vec<u32>),
}

impl PatternIds {
    fn len(&self) -> usize {
        match self {
            Self::Range { count, .. } => *count,
            Self::Sparse(ids) => ids.len(),
        }
    }

    fn at(&self, local: usize) -> usize {
        match self {
            Self::Range { first, .. } => first + local,
            Self::Sparse(ids) => ids[local] as usize,
        }
    }
}

/// For a contiguous mixed-radix range a position either repeats whole
/// bitplane words, or stays constant for at least one word per atom rank.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PositionLayout {
    Words {
        base: usize,
        width: usize,
    },
    Runs {
        base: usize,
        stride: usize,
        phase: usize,
        runs: usize,
    },
}

/// Immutable bit-sliced view of a concrete pattern subset.
///
/// Local bits are dense within one packing multiset group. The global pattern
/// ids are retained separately, so BuildOrder/Hold traversal avoids scanning
/// unrelated multiset groups and can still publish the canonical universe bit
/// ordering without copying queue suffixes into worker state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PatternPiecePositionIndex {
    global_pattern_count: usize,
    ids: PatternIds,
    sequence_len: usize,
    word_count: usize,
    position_piece_words: Vec<u64>,
    layouts: Vec<PositionLayout>,
}

pub enum PatternPiecePositionIndexCompileAdvance {
    Pending,
    Complete(PatternPiecePositionIndex),
}

enum PatternPiecePositionIndexCompileStage {
    ScanSequenceLength { next_pattern: usize },
    Allocate,
    Populate { next_pattern: usize },
    Finished,
}

/// Bounded compiler for the bit-sliced pattern-position index.
///
/// Large factorized setup universes contain millions of logical patterns.
/// Keeping their expansion behind an explicit cursor lets cooperative hosts
/// yield between bounded batches without changing canonical pattern ordering.
pub struct PatternPiecePositionIndexCompileSession {
    universe: MaterializedPatternUniverse,
    ids: PatternIds,
    pattern_count: usize,
    sequence_len: usize,
    word_count: usize,
    position_piece_words: Vec<u64>,
    layouts: Vec<PositionLayout>,
    sequence: Vec<PieceKind>,
    stage: PatternPiecePositionIndexCompileStage,
}

impl PatternPiecePositionIndexCompileSession {
    pub fn new(
        universe: MaterializedPatternUniverse,
    ) -> Result<Self, PatternPiecePositionIndexError> {
        let count = universe.pattern_count();
        Self::from_selection(universe, PatternIds::Range { first: 0, count })
    }

    /// Compile a checked contiguous group without first expanding its ids.
    pub fn new_for_pattern_range(
        universe: &MaterializedPatternUniverse,
        start: usize,
        count: usize,
    ) -> Result<Self, PatternPiecePositionIndexError> {
        Self::from_selection(
            universe.clone(),
            PatternIds::Range {
                first: start,
                count,
            },
        )
    }

    pub fn new_for_pattern_ids(
        universe: MaterializedPatternUniverse,
        local_pattern_ids: Vec<u32>,
    ) -> Result<Self, PatternPiecePositionIndexError> {
        if !local_pattern_ids.windows(2).all(|ids| ids[0] < ids[1])
            || local_pattern_ids
                .last()
                .is_some_and(|id| *id as usize >= universe.pattern_count())
        {
            return Err(PatternPiecePositionIndexError::PatternIdSelectionInvalid);
        }
        let count = local_pattern_ids.len();
        let first = local_pattern_ids.first().copied().unwrap_or(0) as usize;
        // Strict ordering above makes the endpoints a proof of density.
        let ids = if count == 0 || local_pattern_ids[count - 1] as usize - first == count - 1 {
            PatternIds::Range { first, count }
        } else {
            PatternIds::Sparse(local_pattern_ids)
        };
        Self::from_selection(universe, ids)
    }

    fn from_selection(
        universe: MaterializedPatternUniverse,
        ids: PatternIds,
    ) -> Result<Self, PatternPiecePositionIndexError> {
        if let PatternIds::Range { first, count } = ids {
            let end = first
                .checked_add(count)
                .filter(|&end| end <= universe.pattern_count())
                .ok_or(PatternPiecePositionIndexError::PatternIdSelectionInvalid)?;
            if count != 0 {
                u32::try_from(end - 1)
                    .map_err(|_| PatternPiecePositionIndexError::PatternIdCapacityExceeded)?;
            }
        }
        let pattern_count = ids.len();
        let (sequence_len, stage) = if pattern_count == 0 {
            (0, PatternPiecePositionIndexCompileStage::Allocate)
        } else {
            match universe.structure() {
                MaterializedPatternUniverseStructure::Explicit => (
                    0,
                    PatternPiecePositionIndexCompileStage::ScanSequenceLength { next_pattern: 0 },
                ),
                MaterializedPatternUniverseStructure::Standard7BagLexicographic {
                    sequence_len,
                }
                | MaterializedPatternUniverseStructure::FactorizedQueueExpression {
                    sequence_len,
                }
                | MaterializedPatternUniverseStructure::ObservedStandard7BagLexicographic {
                    sequence_len,
                    ..
                } => (
                    usize::from(sequence_len),
                    PatternPiecePositionIndexCompileStage::Allocate,
                ),
            }
        };
        Ok(Self {
            universe,
            ids,
            pattern_count,
            sequence_len,
            word_count: pattern_count.div_ceil(u64::BITS as usize),
            position_piece_words: Vec::new(),
            layouts: Vec::new(),
            sequence: Vec::new(),
            stage,
        })
    }

    pub fn completed_patterns(&self) -> usize {
        match self.stage {
            PatternPiecePositionIndexCompileStage::ScanSequenceLength { next_pattern }
            | PatternPiecePositionIndexCompileStage::Populate { next_pattern } => next_pattern,
            PatternPiecePositionIndexCompileStage::Allocate => 0,
            PatternPiecePositionIndexCompileStage::Finished => self.pattern_count,
        }
    }

    pub const fn pattern_count(&self) -> usize {
        self.pattern_count
    }

    pub fn advance(
        &mut self,
        work_budget: usize,
    ) -> Result<PatternPiecePositionIndexCompileAdvance, PatternPiecePositionIndexError> {
        let budget = work_budget.max(1);
        let stage = core::mem::replace(
            &mut self.stage,
            PatternPiecePositionIndexCompileStage::Finished,
        );
        match stage {
            PatternPiecePositionIndexCompileStage::ScanSequenceLength { mut next_pattern } => {
                let end = next_pattern.saturating_add(budget).min(self.pattern_count);
                while next_pattern < end {
                    let pattern_id = self.ids.at(next_pattern);
                    self.sequence_len = self
                        .sequence_len
                        .max(self.universe.sequence_len_at(pattern_id));
                    next_pattern += 1;
                }
                self.stage = if next_pattern == self.pattern_count {
                    PatternPiecePositionIndexCompileStage::Allocate
                } else {
                    PatternPiecePositionIndexCompileStage::ScanSequenceLength { next_pattern }
                };
                Ok(PatternPiecePositionIndexCompileAdvance::Pending)
            }
            PatternPiecePositionIndexCompileStage::Allocate => {
                let storage_len = if let Some(shape) = compact_shape(&self.universe, &self.ids) {
                    self.layouts
                        .try_reserve_exact(self.sequence_len)
                        .map_err(|_| PatternPiecePositionIndexError::StorageUnavailable)?;
                    range_layout(shape, self.ids.at(0), self.pattern_count, |layout| {
                        self.layouts.push(layout)
                    })
                } else {
                    self.sequence_len
                        .checked_mul(STANDARD_PIECE_COUNT)
                        .and_then(|count| count.checked_mul(self.word_count))
                }
                .ok_or(PatternPiecePositionIndexError::StorageOverflow)?;
                self.position_piece_words
                    .try_reserve_exact(storage_len)
                    .map_err(|_| PatternPiecePositionIndexError::StorageUnavailable)?;
                self.position_piece_words.resize(storage_len, 0);
                self.sequence
                    .try_reserve_exact(self.sequence_len)
                    .map_err(|_| PatternPiecePositionIndexError::StorageUnavailable)?;
                self.stage = PatternPiecePositionIndexCompileStage::Populate { next_pattern: 0 };
                Ok(PatternPiecePositionIndexCompileAdvance::Pending)
            }
            PatternPiecePositionIndexCompileStage::Populate { next_pattern } => {
                let end = next_pattern.saturating_add(budget).min(self.pattern_count);
                if self.layouts.is_empty() {
                    self.populate_individually(next_pattern, end);
                } else {
                    self.populate_factorized(next_pattern, end);
                }
                if end != self.pattern_count {
                    self.stage =
                        PatternPiecePositionIndexCompileStage::Populate { next_pattern: end };
                    return Ok(PatternPiecePositionIndexCompileAdvance::Pending);
                }
                Ok(PatternPiecePositionIndexCompileAdvance::Complete(
                    PatternPiecePositionIndex {
                        global_pattern_count: self.universe.pattern_count(),
                        ids: core::mem::replace(
                            &mut self.ids,
                            PatternIds::Range { first: 0, count: 0 },
                        ),
                        layouts: core::mem::take(&mut self.layouts),
                        sequence_len: self.sequence_len,
                        word_count: self.word_count,
                        position_piece_words: core::mem::take(&mut self.position_piece_words),
                    },
                ))
            }
            PatternPiecePositionIndexCompileStage::Finished => {
                Err(PatternPiecePositionIndexError::CompileSessionFinished)
            }
        }
    }

    fn populate_individually(&mut self, start: usize, end: usize) {
        for local in start..end {
            self.universe
                .write_sequence_at(self.ids.at(local), &mut self.sequence);
            let bit = 1_u64 << (local % WORD_BITS);
            for (position, &piece) in self.sequence.iter().enumerate() {
                let plane = position * STANDARD_PIECE_COUNT + standard_piece_index(piece);
                self.position_piece_words[plane * self.word_count + local / WORD_BITS] |= bit;
            }
        }
    }

    fn populate_factorized(&mut self, start: usize, end: usize) {
        let first = self.ids.at(0);
        let shape = compact_shape(&self.universe, &self.ids).expect("allocated factorized layout");
        let mut suffix = shape.pattern_count();
        let mut position = 0;
        for atom in shape.atoms() {
            if position == self.sequence_len {
                break;
            }
            let draws = atom.draw_count().min(self.sequence_len - position);
            suffix /= atom.variant_count();
            let seed_end = end.min(match self.layouts[position] {
                PositionLayout::Words { width, .. } => width.saturating_mul(WORD_BITS),
                PositionLayout::Runs { phase, runs, .. } => runs * suffix - phase,
            });
            let mut local = start;
            while local < seed_end {
                let global = first + local;
                let rank = global / suffix % atom.variant_count();
                let stop = seed_end.min(local.saturating_add(suffix - global % suffix));
                atom.write_variant_prefix(rank, draws, &mut self.sequence);
                for (offset, &piece) in self.sequence.iter().enumerate() {
                    let piece = standard_piece_index(piece);
                    match self.layouts[position + offset] {
                        PositionLayout::Words { base, width } => {
                            let begin = base + piece * width;
                            set_bit_run(
                                &mut self.position_piece_words[begin..begin + width],
                                local,
                                stop,
                            );
                        }
                        PositionLayout::Runs { base, phase, .. } => {
                            self.position_piece_words[base + (phase + local) / suffix] =
                                piece as u64;
                        }
                    }
                }
                local = stop;
            }
            position += draws;
        }
    }
}

fn compact_shape<'a>(
    universe: &'a MaterializedPatternUniverse,
    ids: &PatternIds,
) -> Option<FactorizedQueuePatternShape<'a>> {
    let PatternIds::Range { count, .. } = ids else {
        return None;
    };
    let Some(UniformCompactPatternSource::FactorizedExpression(shape)) =
        universe.uniform_compact_source()
    else {
        return None;
    };
    // The descriptors fit in the previous global-id allocation. Tiny ranges
    // stay flat, and sparse selections keep their original rank mapping.
    (*count != 0
        && shape.visible_sequence_len() * size_of::<PositionLayout>()
            <= count.saturating_mul(size_of::<u32>()))
    .then_some(shape)
}

/// Layout and admission share exactly the same mixed-radix arithmetic.
/// Hidden suffix atoms still contribute to the stride of every visible atom.
fn range_layout(
    shape: FactorizedQueuePatternShape<'_>,
    first: usize,
    count: usize,
    mut emit: impl FnMut(PositionLayout),
) -> Option<usize> {
    let mut remaining = shape.visible_sequence_len();
    let mut suffix = shape.pattern_count();
    let mut base = 0usize;
    for atom in shape.atoms() {
        if remaining == 0 {
            break;
        }
        let draws = atom.draw_count().min(remaining);
        let period = suffix;
        suffix /= atom.variant_count();
        let phase = first % suffix;
        let runs = ((phase + (count - 1)) / suffix + 1).min(atom.variant_count());
        // At most two long runs can intersect a word. For shorter runs
        // store the smallest whole-word period, lcm(period, 64) / 64.
        let width = if runs == 1 {
            1
        } else {
            (period >> period.trailing_zeros().min(WORD_BITS.ilog2()))
                .min(count.div_ceil(WORD_BITS))
        };
        for _ in 0..draws {
            if suffix >= WORD_BITS && runs > 1 {
                emit(PositionLayout::Runs {
                    base,
                    stride: suffix,
                    phase,
                    runs,
                });
                base = base.checked_add(runs)?;
            } else {
                emit(PositionLayout::Words { base, width });
                base = base.checked_add(width.checked_mul(STANDARD_PIECE_COUNT)?)?;
            }
        }
        remaining -= draws;
    }
    Some(base)
}

fn set_bit_run(words: &mut [u64], start: usize, end: usize) {
    let first = start / WORD_BITS;
    let last = (end - 1) / WORD_BITS;
    let lower = u64::MAX << (start % WORD_BITS);
    let upper = u64::MAX >> (WORD_BITS - 1 - (end - 1) % WORD_BITS);
    if first == last {
        words[first] |= lower & upper;
    } else {
        words[first] |= lower;
        words[first + 1..last].fill(u64::MAX);
        words[last] |= upper;
    }
}

impl PatternPiecePositionIndex {
    /// Heap payload of a factorized range, excluding the index itself and
    /// the existing single-sequence compiler scratch.
    pub fn range_payload_upper_bound(
        universe: &MaterializedPatternUniverse,
        start: usize,
        count: usize,
    ) -> Option<u128> {
        let end = start.checked_add(count)?;
        if end > universe.pattern_count() {
            return None;
        }
        let MaterializedPatternUniverseStructure::FactorizedQueueExpression { sequence_len } =
            universe.structure()
        else {
            return None;
        };
        if count == 0 {
            return Some(0);
        }
        u32::try_from(end - 1).ok()?;
        let positions = sequence_len as u128;
        let ids = PatternIds::Range {
            first: start,
            count,
        };
        if let Some(shape) = compact_shape(universe, &ids) {
            let words = range_layout(shape, start, count, |_| {})?;
            Some(
                words as u128 * size_of::<u64>() as u128
                    + positions * size_of::<PositionLayout>() as u128,
            )
        } else {
            Some(
                positions
                    * STANDARD_PIECE_COUNT as u128
                    * count.div_ceil(WORD_BITS) as u128
                    * size_of::<u64>() as u128,
            )
        }
    }

    pub fn compile(
        universe: &MaterializedPatternUniverse,
    ) -> Result<Self, PatternPiecePositionIndexError> {
        Self::finish(PatternPiecePositionIndexCompileSession::new(
            universe.clone(),
        )?)
    }

    fn finish(
        mut session: PatternPiecePositionIndexCompileSession,
    ) -> Result<Self, PatternPiecePositionIndexError> {
        loop {
            match session.advance(usize::MAX)? {
                PatternPiecePositionIndexCompileAdvance::Pending => {}
                PatternPiecePositionIndexCompileAdvance::Complete(index) => return Ok(index),
            }
        }
    }

    pub fn compile_subset_before(
        universe: &MaterializedPatternUniverse,
        patterns: &PatternBitSet,
        end_exclusive: usize,
    ) -> Result<Self, PatternPiecePositionIndexError> {
        if patterns.pattern_count() != universe.pattern_count() {
            return Err(PatternPiecePositionIndexError::UniverseMismatch);
        }
        let limit = end_exclusive.min(universe.pattern_count());
        if limit == universe.pattern_count() {
            if let Some(range) = patterns.contiguous_range() {
                return Self::finish(
                    PatternPiecePositionIndexCompileSession::new_for_pattern_range(
                        universe,
                        range.start,
                        range.len(),
                    )?,
                );
            }
        }
        let mut pattern_ids = Vec::new();
        pattern_ids
            .try_reserve_exact(patterns.count_ones() as usize)
            .map_err(|_| PatternPiecePositionIndexError::StorageUnavailable)?;
        for pattern in patterns.covered_patterns_before(limit) {
            pattern_ids.push(
                u32::try_from(pattern.index())
                    .map_err(|_| PatternPiecePositionIndexError::PatternIdCapacityExceeded)?,
            );
        }
        Self::finish(
            PatternPiecePositionIndexCompileSession::new_for_pattern_ids(
                universe.clone(),
                pattern_ids,
            )?,
        )
    }

    pub const fn global_pattern_count(&self) -> usize {
        self.global_pattern_count
    }

    pub fn local_pattern_count(&self) -> usize {
        self.ids.len()
    }

    pub const fn sequence_len(&self) -> usize {
        self.sequence_len
    }

    pub const fn word_count(&self) -> usize {
        self.word_count
    }

    pub fn global_pattern_index(&self, local_pattern_index: usize) -> Option<usize> {
        (local_pattern_index < self.ids.len()).then(|| self.ids.at(local_pattern_index))
    }

    /// Returns the dense local bit index for a canonical global pattern id.
    pub fn local_pattern_index(&self, global_pattern_index: usize) -> Option<usize> {
        match &self.ids {
            PatternIds::Range { first, count } => global_pattern_index
                .checked_sub(*first)
                .filter(|local| local < count),
            PatternIds::Sparse(ids) => ids
                .binary_search(&u32::try_from(global_pattern_index).ok()?)
                .ok(),
        }
    }

    pub fn active_word(&self, word_index: usize) -> u64 {
        if word_index >= self.word_count {
            return 0;
        }
        if word_index + 1 != self.word_count {
            return u64::MAX;
        }
        let remainder = self.ids.len() % WORD_BITS;
        if remainder == 0 {
            u64::MAX
        } else {
            (1_u64 << remainder) - 1
        }
    }

    #[inline]
    pub fn piece_word(&self, position: usize, piece_code: u8, word_index: usize) -> u64 {
        if position >= self.sequence_len
            || !(1..=STANDARD_PIECE_COUNT as u8).contains(&piece_code)
            || word_index >= self.word_count
        {
            return 0;
        }
        let piece_index = usize::from(piece_code - 1);
        let words = &self.position_piece_words;
        let bits = match self.layouts.get(position).copied() {
            None => {
                return words[((position * STANDARD_PIECE_COUNT + piece_index) * self.word_count)
                    + word_index]
            }
            Some(PositionLayout::Words { base, width }) => {
                let offset = if word_index < width {
                    word_index
                } else if width == 1 {
                    0
                } else {
                    word_index % width
                };
                words[base + piece_index * width + offset]
            }
            Some(PositionLayout::Runs {
                base,
                stride,
                phase,
                runs,
            }) => {
                let start = word_index * WORD_BITS + phase;
                let run = start / stride;
                let run = if run < runs { run } else { run % runs };
                let remaining = stride - start % stride;
                let current = u64::from(words[base + run] == piece_index as u64).wrapping_neg();
                if remaining >= WORD_BITS {
                    current
                } else {
                    let next = if run + 1 == runs { 0 } else { run + 1 };
                    let following =
                        u64::from(words[base + next] == piece_index as u64).wrapping_neg();
                    let lower = (1_u64 << remaining) - 1;
                    (current & lower) | (following & !lower)
                }
            }
        };
        bits & self.active_word(word_index)
    }

    pub fn piece_word_with_projected_standard_bag_lookahead(
        &self,
        position: usize,
        piece_code: u8,
        word_index: usize,
        projects_standard_bag_lookahead: bool,
    ) -> u64 {
        if position < self.sequence_len || !projects_standard_bag_lookahead {
            return self.piece_word(position, piece_code, word_index);
        }
        if position != self.sequence_len
            || self.sequence_len % STANDARD_PIECE_COUNT != STANDARD_PIECE_COUNT - 1
            || !(1..=STANDARD_PIECE_COUNT as u8).contains(&piece_code)
            || word_index >= self.word_count
        {
            return 0;
        }

        let current_bag_start = self.sequence_len - (STANDARD_PIECE_COUNT - 1);
        let mut present = 0_u64;
        for source_position in current_bag_start..self.sequence_len {
            present |= self.piece_word(source_position, piece_code, word_index);
        }
        self.active_word(word_index) & !present
    }

    pub fn expand_coverage_words(
        &self,
        local_words: &[u64],
    ) -> Result<PatternBitSet, PatternPiecePositionIndexError> {
        if local_words.len() != self.word_count {
            return Err(PatternPiecePositionIndexError::CoverageWordCountMismatch);
        }
        let covered_count = local_words
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum::<usize>();
        let mut global_pattern_ids = Vec::new();
        global_pattern_ids
            .try_reserve_exact(covered_count)
            .map_err(|_| PatternPiecePositionIndexError::StorageUnavailable)?;
        for (word_index, source_word) in local_words.iter().copied().enumerate() {
            let mut word = source_word & self.active_word(word_index);
            while word != 0 {
                let bit = word.trailing_zeros() as usize;
                word &= word - 1;
                let local_pattern_id = word_index * u64::BITS as usize + bit;
                global_pattern_ids.push(self.ids.at(local_pattern_id) as u32);
            }
        }
        PatternBitSet::from_pattern_indices(self.global_pattern_count, global_pattern_ids)
            .map_err(|_| PatternPiecePositionIndexError::CoverageWordCountMismatch)
    }

    pub fn retained_bytes(&self) -> usize {
        self.position_piece_words
            .capacity()
            .saturating_mul(core::mem::size_of::<u64>())
            .saturating_add(
                self.layouts
                    .capacity()
                    .saturating_mul(size_of::<PositionLayout>()),
            )
            .saturating_add(match &self.ids {
                PatternIds::Range { .. } => 0,
                PatternIds::Sparse(ids) => ids.capacity().saturating_mul(size_of::<u32>()),
            })
    }
}

const fn standard_piece_index(piece: PieceKind) -> usize {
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PatternPiecePositionIndexError {
    UniverseMismatch,
    PatternIdCapacityExceeded,
    CoverageWordCountMismatch,
    StorageOverflow,
    StorageUnavailable,
    PatternIdSelectionInvalid,
    CompileSessionFinished,
}

#[cfg(test)]
mod tests {
    use clearra_core_domain::{
        piece::piece_kind::PieceKind, probability::probability_value::ProbabilityValue,
    };
    use clearra_coverage::universe::{
        pattern_universe_id::PatternUniverseId, pattern_weight_model_id::PatternWeightModelId,
    };

    use crate::{
        pattern_universe::PatternUniverseMaterializer,
        queue::queue_pattern_expression::QueuePatternExpression,
    };

    use super::{
        MaterializedPatternUniverse, PatternPiecePositionIndex,
        PatternPiecePositionIndexCompileAdvance, PatternPiecePositionIndexCompileSession,
    };

    fn explicit_universe() -> MaterializedPatternUniverse {
        MaterializedPatternUniverse::from_sequences(
            PatternUniverseId::new(1),
            PatternWeightModelId::new(2),
            vec![
                vec![PieceKind::I, PieceKind::O],
                vec![PieceKind::O, PieceKind::I],
                vec![PieceKind::I, PieceKind::I],
            ],
            vec![
                ProbabilityValue::new(0.25).expect("weight"),
                ProbabilityValue::new(0.25).expect("weight"),
                ProbabilityValue::new(0.5).expect("weight"),
            ],
            3,
            true,
            None,
        )
        .expect("explicit universe")
    }

    #[test]
    fn bounded_compiler_preserves_explicit_pattern_order_and_yields() {
        let mut session =
            PatternPiecePositionIndexCompileSession::new(explicit_universe()).expect("compiler");
        let mut pending = 0;
        let index = loop {
            match session.advance(1).expect("compile step") {
                PatternPiecePositionIndexCompileAdvance::Pending => pending += 1,
                PatternPiecePositionIndexCompileAdvance::Complete(index) => break index,
            }
        };

        assert!(pending > 1);
        assert_eq!(index.global_pattern_count(), 3);
        assert_eq!(index.local_pattern_count(), 3);
        assert_eq!(index.sequence_len(), 2);
        assert_eq!(index.word_count(), 1);
        assert_eq!(index.piece_word(0, 1, 0), 0b101);
        assert_eq!(index.piece_word(0, 2, 0), 0b010);
        assert_eq!(index.piece_word(1, 1, 0), 0b110);
        assert_eq!(index.piece_word(1, 2, 0), 0b001);
    }

    #[test]
    fn empty_selected_subset_keeps_the_legacy_zero_length_shape() {
        let mut session = PatternPiecePositionIndexCompileSession::new_for_pattern_ids(
            explicit_universe(),
            Vec::new(),
        )
        .expect("empty subset compiler");
        let index = loop {
            match session.advance(1).expect("compile step") {
                PatternPiecePositionIndexCompileAdvance::Pending => {}
                PatternPiecePositionIndexCompileAdvance::Complete(index) => break index,
            }
        };

        assert_eq!(index.global_pattern_count(), 3);
        assert_eq!(index.local_pattern_count(), 0);
        assert_eq!(index.sequence_len(), 0);
        assert_eq!(index.word_count(), 0);
    }

    #[test]
    fn factorized_planes_match_ranked_sequences_across_group_and_budget_boundaries() {
        let check = |source: &str, visible: usize, ids: Option<Vec<u32>>, budget: usize| {
            let expression = QueuePatternExpression::parse(source, 0).unwrap();
            let universe = PatternUniverseMaterializer::queue_pattern_expression(
                &expression.prefix(visible),
                17,
            )
            .unwrap();
            let mut session = match &ids {
                Some(ids) => PatternPiecePositionIndexCompileSession::new_for_pattern_ids(
                    universe,
                    ids.clone(),
                ),
                None => PatternPiecePositionIndexCompileSession::new(universe),
            }
            .unwrap();
            let index = loop {
                let before = session.completed_patterns();
                let step = session.advance(budget).unwrap();
                assert!(session.completed_patterns() - before <= budget);
                if let PatternPiecePositionIndexCompileAdvance::Complete(index) = step {
                    break index;
                }
            };
            let ids = ids.unwrap_or_else(|| (0..expression.pattern_count() as u32).collect());
            assert_eq!(index.local_pattern_count(), ids.len());
            assert_eq!(index.global_pattern_count(), expression.pattern_count());
            assert_eq!(index.sequence_len(), visible);
            let mut expected =
                vec![0_u64; visible * super::STANDARD_PIECE_COUNT * index.word_count()];
            for (local, &global) in ids.iter().enumerate() {
                assert_eq!(index.global_pattern_index(local), Some(global as usize));
                assert_eq!(index.local_pattern_index(global as usize), Some(local));
                let sequence = expression.sequence_at(global as usize);
                for (position, &piece) in sequence[..visible].iter().enumerate() {
                    let plane =
                        position * super::STANDARD_PIECE_COUNT + super::standard_piece_index(piece);
                    expected[plane * index.word_count() + local / 64] |= 1_u64 << (local % 64);
                }
            }
            for (plane, words) in expected.chunks_exact(index.word_count()).enumerate() {
                let position = plane / super::STANDARD_PIECE_COUNT;
                let piece = (plane % super::STANDARD_PIECE_COUNT + 1) as u8;
                for (word, &expected) in words.iter().enumerate() {
                    assert_eq!(
                        index.piece_word(position, piece, word),
                        expected,
                        "{source} position {position} piece {piece} word {word}"
                    );
                }
            }
        };

        // Cross the leading choice boundary and more than two word-aligned
        // periods of the trailing 5,040 permutations without expanding 178M ids.
        let first = 5_040 * 5_040 - 67;
        let ids = (first..first + 44_257).collect::<Vec<u32>>();
        check("P1P7P7", 15, Some(ids.clone()), 8_192);
        check("P1P7P7", 11, Some(ids), 1_031);
        check("P1P4", 5, None, usize::MAX);
        check("P1P4", 3, Some((17..45).collect()), 1);
        check("P1P1P3", 5, Some((95..10_111).collect()), 137);
        check("P5[OT]!", 7, None, usize::MAX);
        check("P1P4", 4, Some((0..5_880).step_by(3).collect()), 137);
    }

    #[test]
    fn coverage_expansion_preserves_selected_ids_and_clips_the_last_word() {
        let expression = QueuePatternExpression::parse("P1P4", 0).unwrap();
        let universe =
            PatternUniverseMaterializer::queue_pattern_expression(&expression, 5).unwrap();
        let selected = super::PatternBitSet::from_pattern_indices(
            universe.pattern_count(),
            (91..501).collect(),
        )
        .unwrap();
        for limit in [usize::MAX, 456] {
            let index =
                PatternPiecePositionIndex::compile_subset_before(&universe, &selected, limit)
                    .unwrap();
            let expanded = index
                .expand_coverage_words(&vec![u64::MAX; index.word_count()])
                .unwrap();
            assert!(expanded
                .covered_patterns_before(usize::MAX)
                .eq(selected.covered_patterns_before(limit)));
        }
    }

    #[test]
    fn factorized_range_bounds_the_real_two_bag_group_without_expanding_ids() {
        let expression = QueuePatternExpression::parse("P1P7P7", 0).unwrap();
        let universe =
            PatternUniverseMaterializer::queue_pattern_expression(&expression, 19).unwrap();
        let count = 5_040 * 5_040;
        let first = count * 6;
        let projected =
            PatternPiecePositionIndex::range_payload_upper_bound(&universe, first, count).unwrap();
        assert!(projected < 512 * 1024);
        let mut session =
            PatternPiecePositionIndexCompileSession::new_for_pattern_range(&universe, first, count)
                .unwrap();
        let index = loop {
            let before = session.completed_patterns();
            let step = session.advance(8_192).unwrap();
            assert!(session.completed_patterns() - before <= 8_192);
            if let PatternPiecePositionIndexCompileAdvance::Complete(index) = step {
                break index;
            }
        };
        assert_eq!(index.retained_bytes() as u128, projected);
        assert_eq!(index.local_pattern_index(first - 1), None);
        assert_eq!(index.global_pattern_index(count), None);
        for local in [0, 63, 5_039, 5_040, 20_160, count - 1] {
            let global = first + local;
            assert_eq!(index.global_pattern_index(local), Some(global));
            for (position, &piece) in expression.sequence_at(global).iter().enumerate() {
                let code = super::standard_piece_index(piece) as u8 + 1;
                assert_ne!(
                    index.piece_word(position, code, local / 64) & (1 << (local % 64)),
                    0
                );
            }
        }
        assert!(
            PatternPiecePositionIndexCompileSession::new_for_pattern_range(
                &universe,
                first + 1,
                count
            )
            .is_err()
        );
        assert_eq!(
            PatternPiecePositionIndex::range_payload_upper_bound(&universe, first + 1, count),
            None
        );
    }

    #[test]
    fn global_pattern_lookup_uses_the_dense_sorted_subset_index() {
        let index = PatternPiecePositionIndex {
            global_pattern_count: 12,
            ids: super::PatternIds::Sparse(vec![1, 4, 7, 11]),
            layouts: Vec::new(),
            sequence_len: 0,
            word_count: 1,
            position_piece_words: Vec::new(),
        };

        assert_eq!(index.local_pattern_index(1), Some(0));
        assert_eq!(index.local_pattern_index(7), Some(2));
        assert_eq!(index.local_pattern_index(11), Some(3));
        assert_eq!(index.local_pattern_index(6), None);
        assert_eq!(index.local_pattern_index(usize::MAX), None);
    }
}
