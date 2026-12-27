// SRP rationale: this module has one change reason: parsing and normalizing the queue-pattern expression language.
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    fmt,
};

use clearra_core_domain::piece::piece_kind::PieceKind;

use crate::finite_allocation::{FiniteSupplyAllocationError, FiniteSupplyAllocationTransaction};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueuePatternExpression {
    source: String,
    sequences: QueuePatternSequenceStorage,
    sequence_len: usize,
}

const FACTORIZED_PATTERN_THRESHOLD: usize = 4_096;

#[derive(Clone, Debug, Eq, PartialEq)]
enum QueuePatternSequenceStorage {
    Explicit(Vec<Vec<PieceKind>>),
    Factorized(FactorizedQueuePatternSpace),
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FactorizedQueuePatternSpace {
    atoms: Vec<FactorizedPatternAtom>,
    pattern_count: usize,
    full_sequence_len: usize,
    visible_sequence_len: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FactorizedPatternAtom {
    choices: Vec<PieceKind>,
    draw_count: usize,
    variant_count: usize,
}

/// Borrowed description of the actual ranked representation, not a claim
/// inferred from the original expression text. It preserves hidden suffix
/// multiplicity when the visible queue has been prefix-projected.
#[derive(Clone, Copy, Debug)]
pub struct FactorizedQueuePatternShape<'a> {
    space: &'a FactorizedQueuePatternSpace,
}

impl<'a> FactorizedQueuePatternShape<'a> {
    pub fn pattern_count(self) -> usize {
        self.space.pattern_count
    }
    pub fn full_sequence_len(self) -> usize {
        self.space.full_sequence_len
    }
    pub fn visible_sequence_len(self) -> usize {
        self.space.visible_sequence_len
    }
    pub fn atoms(self) -> impl ExactSizeIterator<Item = FactorizedPatternAtomShape<'a>> {
        self.space
            .atoms
            .iter()
            .map(|atom| FactorizedPatternAtomShape { atom })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FactorizedPatternAtomShape<'a> {
    atom: &'a FactorizedPatternAtom,
}

impl<'a> FactorizedPatternAtomShape<'a> {
    pub fn choices(self) -> &'a [PieceKind] {
        &self.atom.choices
    }
    pub fn draw_count(self) -> usize {
        self.atom.draw_count
    }
    pub fn variant_count(self) -> usize {
        self.atom.variant_count
    }

    pub(crate) fn write_variant_prefix(
        self,
        rank: usize,
        draws: usize,
        output: &mut Vec<PieceKind>,
    ) {
        output.clear();
        self.atom.append_variant(rank, draws, output);
    }
}

fn mirror_piece(piece: PieceKind) -> PieceKind {
    match piece {
        PieceKind::J => PieceKind::L,
        PieceKind::L => PieceKind::J,
        PieceKind::S => PieceKind::Z,
        PieceKind::Z => PieceKind::S,
        other => other,
    }
}

/// A reflection exchanges the chiral pieces without changing draw order.
pub fn fixed_sequence_is_mirror_symmetric(sequence: &[PieceKind]) -> bool {
    sequence.iter().all(|&piece| piece == mirror_piece(piece))
}

impl QueuePatternExpression {
    /// Returns whether horizontal reflection preserves the entire weighted
    /// language. Prefix projection can create duplicate sequences, so equal
    /// support alone is insufficient for probability calculations.
    pub fn try_is_mirror_closed(&self, mut cancelled: impl FnMut() -> bool) -> Option<bool> {
        if cancelled() {
            return None;
        }
        if let Some(shape) = self.factorized_shape() {
            // Every position of a visible atom admits every one of its
            // choices. Closure of each choice set is therefore necessary.
            // It is sufficient too: reflection maps every without-replacement
            // draw bijectively to another draw, including partial draws with
            // the same number of hidden completions. No ranks are expanded.
            let mut visible = shape.visible_sequence_len();
            for atom in shape.atoms() {
                if visible == 0 {
                    break;
                }
                if cancelled() {
                    return None;
                }
                let choices = atom.choices();
                if !choices
                    .iter()
                    .all(|&piece| choices.contains(&mirror_piece(piece)))
                {
                    return Some(false);
                }
                visible = visible.saturating_sub(atom.draw_count());
            }
            return Some(true);
        }
        let sequences = self.explicit_sequences().expect("nonfactorized pattern");
        if let [only] = sequences {
            return Some(fixed_sequence_is_mirror_symmetric(only));
        }
        let mut counts = HashMap::with_capacity(sequences.len());
        for sequence in sequences {
            if cancelled() {
                return None;
            }
            *counts.entry(sequence.as_slice()).or_insert(0usize) += 1;
        }
        let mut reflected = Vec::with_capacity(self.sequence_len());
        for (&sequence, count) in &counts {
            if cancelled() {
                return None;
            }
            reflected.clear();
            reflected.extend(sequence.iter().copied().map(mirror_piece));
            if counts.get(reflected.as_slice()) != Some(count) {
                return Some(false);
            }
        }
        Some(true)
    }

    /// Counts in `PieceKind::STANDARD_TETROMINOES` order when every visible
    /// queue has the same multiset, including repeated pieces.
    pub fn fixed_piece_counts(&self) -> Option<[usize; 7]> {
        fn add(counts: &mut [usize; 7], pieces: &[PieceKind]) {
            for &piece in pieces {
                counts[piece as usize] += 1;
            }
        }

        let mut counts = [0; 7];
        match &self.sequences {
            QueuePatternSequenceStorage::Explicit(sequences) => {
                let (first, rest) = sequences.split_first()?;
                add(&mut counts, first);
                for sequence in rest {
                    let mut other = [0; 7];
                    add(&mut other, sequence);
                    if other != counts {
                        return None;
                    }
                }
            }
            QueuePatternSequenceStorage::Factorized(space) => {
                // Atoms are independent draws without replacement. Any
                // nonempty proper draw can swap one visible choice for an
                // omitted choice while holding every other atom fixed.
                // A prefix can cut an otherwise complete permutation.
                let mut visible = space.visible_sequence_len;
                for atom in &space.atoms {
                    if visible == 0 {
                        break;
                    }
                    let draws = visible.min(atom.draw_count);
                    if draws != atom.choices.len() {
                        return None;
                    }
                    add(&mut counts, &atom.choices);
                    visible -= draws;
                }
            }
        }
        Some(counts)
    }

    pub fn factorized_shape(&self) -> Option<FactorizedQueuePatternShape<'_>> {
        match &self.sequences {
            QueuePatternSequenceStorage::Factorized(space) => {
                Some(FactorizedQueuePatternShape { space })
            }
            QueuePatternSequenceStorage::Explicit(_) => None,
        }
    }

    pub fn parse(source: &str, max_patterns: usize) -> Result<Self, QueuePatternParseError> {
        let normalized = source
            .chars()
            .filter(|character| !character.is_whitespace() && *character != ',')
            .flat_map(char::to_uppercase)
            .collect::<String>();
        if normalized.is_empty() {
            return Err(QueuePatternParseError::Empty);
        }

        let limit = if max_patterns == 0 {
            usize::MAX
        } else {
            max_patterns
        };
        let alternatives = split_alternatives(&normalized)?;
        let (sequences, sequence_len) = if alternatives.len() == 1 {
            let factorized = FactorizedQueuePatternSpace::parse(alternatives[0], limit)?;
            let sequence_len = factorized.visible_sequence_len;
            let sequences = if factorized.pattern_count > FACTORIZED_PATTERN_THRESHOLD {
                QueuePatternSequenceStorage::Factorized(factorized)
            } else {
                QueuePatternSequenceStorage::Explicit(
                    (0..factorized.pattern_count)
                        .map(|index| factorized.sequence(index))
                        .collect(),
                )
            };
            (sequences, sequence_len)
        } else {
            let mut unique = BTreeSet::new();
            for alternative in alternatives {
                let expanded = expand_alternative(alternative, limit)?;
                for sequence in expanded {
                    unique.insert(sequence);
                    if unique.len() > limit {
                        return Err(QueuePatternParseError::PatternLimitExceeded { limit });
                    }
                }
            }
            let sequences = unique.into_iter().collect::<Vec<_>>();
            let sequence_len = sequences
                .first()
                .map(Vec::len)
                .ok_or(QueuePatternParseError::Empty)?;
            (
                QueuePatternSequenceStorage::Explicit(sequences),
                sequence_len,
            )
        };
        if sequence_len == 0 {
            return Err(QueuePatternParseError::EmptySequence);
        }
        if sequences.has_mixed_sequence_lengths(sequence_len) {
            return Err(QueuePatternParseError::MixedSequenceLengths);
        }

        Ok(Self {
            source: normalized,
            sequences,
            sequence_len,
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn sequence_at(&self, index: usize) -> Cow<'_, [PieceKind]> {
        self.sequences.sequence_at(index)
    }

    pub fn write_sequence_at(&self, index: usize, output: &mut Vec<PieceKind>) {
        self.sequences.write_sequence_at(index, output);
    }

    pub fn first_sequence(&self) -> Cow<'_, [PieceKind]> {
        self.sequence_at(0)
    }

    pub fn explicit_sequences(&self) -> Option<&[Vec<PieceKind>]> {
        match &self.sequences {
            QueuePatternSequenceStorage::Explicit(sequences) => Some(sequences),
            QueuePatternSequenceStorage::Factorized(_) => None,
        }
    }

    pub const fn is_factorized(&self) -> bool {
        matches!(self.sequences, QueuePatternSequenceStorage::Factorized(_))
    }

    pub const fn sequence_len(&self) -> usize {
        self.sequence_len
    }

    pub fn pattern_count(&self) -> usize {
        self.sequences.len()
    }

    /// Tests one complete sequence against this expression without expanding a
    /// factorized pattern space. Setup QB conditioning uses this to intersect a
    /// canonical 7-bag universe with the observed queue language.
    pub fn matches_sequence(&self, sequence: &[PieceKind]) -> bool {
        if sequence.len() != self.sequence_len {
            return false;
        }
        match &self.sequences {
            QueuePatternSequenceStorage::Explicit(sequences) => {
                sequences.iter().any(|candidate| candidate == sequence)
            }
            QueuePatternSequenceStorage::Factorized(space) => {
                let mut cursor = 0;
                for atom in &space.atoms {
                    let end = cursor + atom.draw_count;
                    let Some(draws) = sequence.get(cursor..end) else {
                        return false;
                    };
                    let mut seen = 0_u8;
                    for piece in draws {
                        let Some(index) = PieceKind::STANDARD_TETROMINOES
                            .iter()
                            .position(|candidate| candidate == piece)
                        else {
                            return false;
                        };
                        let bit = 1_u8 << index;
                        if seen & bit != 0 || !atom.choices.contains(piece) {
                            return false;
                        }
                        seen |= bit;
                    }
                    cursor = end;
                }
                cursor == sequence.len()
            }
        }
    }

    /// Returns every heap byte retained by the expression, measured from
    /// allocation capacity. This includes source text plus explicit outer and
    /// nested sequence buffers, or the factorized atom and choice buffers. The
    /// inline `QueuePatternExpression` owner is excluded.
    pub fn checked_retained_capacity_bytes(&self) -> Option<u128> {
        let mut bytes = self.source.capacity() as u128;
        match &self.sequences {
            QueuePatternSequenceStorage::Explicit(sequences) => {
                bytes = checked_add_vec_capacity_bytes(bytes, sequences)?;
                for sequence in sequences {
                    bytes = checked_add_vec_capacity_bytes(bytes, sequence)?;
                }
            }
            QueuePatternSequenceStorage::Factorized(space) => {
                bytes = checked_add_vec_capacity_bytes(bytes, &space.atoms)?;
                for atom in &space.atoms {
                    bytes = checked_add_vec_capacity_bytes(bytes, &atom.choices)?;
                }
            }
        }
        Some(bytes)
    }

    /// Duplicates this expression under the caller's finite allocation
    /// transaction. `visible_sequence_len` changes only the visible prefix;
    /// the canonical source and factorized atom graph remain intact.
    ///
    /// This is crate-owned because every returned buffer must stay inside the
    /// same transaction until the enclosing finite PieceSource commit.
    pub(crate) fn duplicate_finite(
        &self,
        visible_sequence_len: usize,
        transaction: &mut FiniteSupplyAllocationTransaction<'_>,
    ) -> Result<Self, FiniteSupplyAllocationError> {
        debug_assert!(visible_sequence_len <= self.sequence_len);

        let mut source = transaction.try_string_with_capacity(self.source.len())?;
        source.push_str(&self.source);

        let sequences = match &self.sequences {
            QueuePatternSequenceStorage::Explicit(sequences) => {
                let mut duplicate =
                    transaction.try_vec_with_capacity::<Vec<PieceKind>>(sequences.len())?;
                for sequence in sequences {
                    let retained_len = visible_sequence_len.min(sequence.len());
                    let mut pieces =
                        transaction.try_vec_with_capacity::<PieceKind>(retained_len)?;
                    pieces.extend_from_slice(&sequence[..retained_len]);
                    duplicate.push(pieces);
                }
                QueuePatternSequenceStorage::Explicit(duplicate)
            }
            QueuePatternSequenceStorage::Factorized(space) => {
                let mut atoms = transaction
                    .try_vec_with_capacity::<FactorizedPatternAtom>(space.atoms.len())?;
                for atom in &space.atoms {
                    let mut choices =
                        transaction.try_vec_with_capacity::<PieceKind>(atom.choices.len())?;
                    choices.extend_from_slice(&atom.choices);
                    atoms.push(FactorizedPatternAtom {
                        choices,
                        draw_count: atom.draw_count,
                        variant_count: atom.variant_count,
                    });
                }
                QueuePatternSequenceStorage::Factorized(FactorizedQueuePatternSpace {
                    atoms,
                    pattern_count: space.pattern_count,
                    full_sequence_len: space.full_sequence_len,
                    visible_sequence_len,
                })
            }
        };

        Ok(Self {
            source,
            sequences,
            sequence_len: visible_sequence_len,
        })
    }

    pub(crate) fn checked_finite_duplicate_requested_bytes(
        &self,
        visible_sequence_len: usize,
    ) -> Option<u128> {
        if visible_sequence_len > self.sequence_len {
            return None;
        }
        let mut bytes = self.source.len() as u128;
        match &self.sequences {
            QueuePatternSequenceStorage::Explicit(sequences) => {
                bytes = bytes.checked_add(checked_count_bytes(
                    sequences.len() as u128,
                    core::mem::size_of::<Vec<PieceKind>>() as u128,
                )?)?;
                for sequence in sequences {
                    bytes = bytes.checked_add(checked_count_bytes(
                        visible_sequence_len.min(sequence.len()) as u128,
                        core::mem::size_of::<PieceKind>() as u128,
                    )?)?;
                }
            }
            QueuePatternSequenceStorage::Factorized(space) => {
                bytes = bytes.checked_add(checked_count_bytes(
                    space.atoms.len() as u128,
                    core::mem::size_of::<FactorizedPatternAtom>() as u128,
                )?)?;
                for atom in &space.atoms {
                    bytes = bytes.checked_add(checked_count_bytes(
                        atom.choices.len() as u128,
                        core::mem::size_of::<PieceKind>() as u128,
                    )?)?;
                }
            }
        }
        Some(bytes)
    }

    pub fn prefix(&self, sequence_len: usize) -> Self {
        let sequence_len = sequence_len.min(self.sequence_len);
        let sequences = match &self.sequences {
            QueuePatternSequenceStorage::Explicit(sequences) => {
                QueuePatternSequenceStorage::Explicit(
                    sequences
                        .iter()
                        .map(|sequence| sequence[..sequence_len].to_vec())
                        .collect(),
                )
            }
            QueuePatternSequenceStorage::Factorized(space) => {
                QueuePatternSequenceStorage::Factorized(space.prefix(sequence_len))
            }
        };
        Self {
            source: self.source.clone(),
            sequences,
            sequence_len,
        }
    }

    pub fn standard_7_bag_draw_count(source: &str) -> Option<usize> {
        let (prefix, count) = Self::standard_7_bag_with_optional_leading_piece(source)?;
        prefix.is_none().then_some(count)
    }

    pub fn standard_7_bag_with_optional_leading_piece(
        source: &str,
    ) -> Option<(Option<PieceKind>, usize)> {
        let normalized = source
            .chars()
            .filter(|character| !character.is_whitespace() && *character != ',')
            .flat_map(char::to_uppercase)
            .collect::<Vec<_>>();
        if normalized.is_empty() {
            return None;
        }

        let mut cursor = 0usize;
        let leading_piece = if normalized[cursor] == 'P' {
            None
        } else {
            let piece = PieceKind::from_ascii(normalized[cursor]).ok()?;
            cursor += 1;
            Some(piece)
        };
        let mut counts = Vec::new();
        while cursor < normalized.len() {
            if normalized[cursor] != 'P' {
                return None;
            }
            cursor += 1;
            let start = cursor;
            while normalized.get(cursor).is_some_and(char::is_ascii_digit) {
                cursor += 1;
            }
            if start == cursor {
                return None;
            }
            let count = normalized[start..cursor]
                .iter()
                .collect::<String>()
                .parse::<usize>()
                .ok()?;
            if !(1..=7).contains(&count) {
                return None;
            }
            counts.push(count);
        }
        if counts.is_empty() {
            return None;
        }
        if counts[..counts.len().saturating_sub(1)]
            .iter()
            .any(|count| *count != 7)
        {
            return None;
        }
        Some((leading_piece, counts.into_iter().sum()))
    }
}

impl QueuePatternSequenceStorage {
    fn len(&self) -> usize {
        match self {
            Self::Explicit(sequences) => sequences.len(),
            Self::Factorized(space) => space.pattern_count,
        }
    }

    fn sequence_at(&self, index: usize) -> Cow<'_, [PieceKind]> {
        match self {
            Self::Explicit(sequences) => Cow::Borrowed(&sequences[index]),
            Self::Factorized(space) => Cow::Owned(space.sequence(index)),
        }
    }

    fn write_sequence_at(&self, index: usize, output: &mut Vec<PieceKind>) {
        output.clear();
        match self {
            Self::Explicit(sequences) => output.extend_from_slice(&sequences[index]),
            Self::Factorized(space) => space.write_sequence(index, output),
        }
    }

    fn has_mixed_sequence_lengths(&self, expected: usize) -> bool {
        match self {
            Self::Explicit(sequences) => {
                sequences.iter().any(|sequence| sequence.len() != expected)
            }
            Self::Factorized(space) => space.visible_sequence_len != expected,
        }
    }
}

impl FactorizedQueuePatternSpace {
    fn parse(source: &str, limit: usize) -> Result<Self, QueuePatternParseError> {
        let characters = source.chars().collect::<Vec<_>>();
        let mut cursor = 0usize;
        let mut atoms = Vec::new();
        let mut pattern_count = 1usize;
        let mut sequence_len = 0usize;
        while cursor < characters.len() {
            let atom = parse_factorized_atom(&characters, &mut cursor)?;
            pattern_count = pattern_count
                .checked_mul(atom.variant_count)
                .ok_or(QueuePatternParseError::PatternLimitExceeded { limit })?;
            if pattern_count > limit {
                return Err(QueuePatternParseError::PatternLimitExceeded { limit });
            }
            sequence_len = sequence_len
                .checked_add(atom.draw_count)
                .ok_or(QueuePatternParseError::PatternLimitExceeded { limit })?;
            atoms.push(atom);
        }
        if atoms.is_empty() {
            return Err(QueuePatternParseError::EmptySequence);
        }
        Ok(Self {
            atoms,
            pattern_count,
            full_sequence_len: sequence_len,
            visible_sequence_len: sequence_len,
        })
    }

    fn prefix(&self, sequence_len: usize) -> Self {
        Self {
            atoms: self.atoms.clone(),
            pattern_count: self.pattern_count,
            full_sequence_len: self.full_sequence_len,
            visible_sequence_len: sequence_len.min(self.full_sequence_len),
        }
    }

    fn sequence(&self, index: usize) -> Vec<PieceKind> {
        let mut sequence = Vec::with_capacity(self.visible_sequence_len);
        self.write_sequence(index, &mut sequence);
        sequence
    }

    fn write_sequence(&self, index: usize, output: &mut Vec<PieceKind>) {
        assert!(
            index < self.pattern_count,
            "pattern index belongs to expression"
        );
        output.clear();
        output.reserve(self.visible_sequence_len);
        let mut remaining_index = index;
        let mut suffix_count = self.pattern_count;
        for atom in &self.atoms {
            suffix_count /= atom.variant_count;
            let variant = remaining_index / suffix_count;
            remaining_index %= suffix_count;
            let draws = atom
                .draw_count
                .min(self.visible_sequence_len - output.len());
            atom.append_variant(variant, draws, output);
            if output.len() == self.visible_sequence_len {
                break;
            }
        }
    }
}

impl FactorizedPatternAtom {
    fn new(
        mut choices: Vec<PieceKind>,
        draw_count: usize,
        index: usize,
    ) -> Result<Self, QueuePatternParseError> {
        choices.sort_unstable();
        choices.dedup();
        if draw_count == 0 || draw_count > choices.len() {
            return Err(QueuePatternParseError::PermutationCountOutOfRange {
                index,
                count: draw_count,
                available: choices.len(),
            });
        }
        let variant_count = falling_factorial_checked(choices.len(), draw_count)
            .ok_or(QueuePatternParseError::PatternLimitExceeded { limit: usize::MAX })?;
        Ok(Self {
            choices,
            draw_count,
            variant_count,
        })
    }

    fn append_variant(&self, mut rank: usize, draws: usize, output: &mut Vec<PieceKind>) {
        debug_assert!(rank < self.variant_count && draws <= self.draw_count);
        let mut available = [PieceKind::I; PieceKind::STANDARD_TETROMINOES.len()];
        available[..self.choices.len()].copy_from_slice(&self.choices);
        let mut available_len = self.choices.len();
        for position in 0..draws {
            let remaining = self.draw_count - position - 1;
            let branch_size = falling_factorial_checked(available_len - 1, remaining)
                .expect("validated atom variant count fits usize");
            let selected = rank / branch_size;
            rank %= branch_size;
            output.push(available[selected]);
            available.copy_within(selected + 1..available_len, selected);
            available_len -= 1;
        }
    }
}

fn split_alternatives(source: &str) -> Result<Vec<&str>, QueuePatternParseError> {
    let mut depth = 0usize;
    for (index, character) in source.char_indices() {
        match character {
            '[' => depth = depth.saturating_add(1),
            ']' if depth == 0 => {
                return Err(QueuePatternParseError::UnexpectedCharacter { index, value: ']' })
            }
            ']' => depth -= 1,
            _ => {}
        }
    }
    if depth != 0 {
        return Err(QueuePatternParseError::UnclosedGroup);
    }
    let alternatives = source.split(';').collect::<Vec<_>>();
    if alternatives
        .iter()
        .any(|alternative| alternative.is_empty())
    {
        return Err(QueuePatternParseError::EmptyAlternative);
    }
    Ok(alternatives)
}

fn expand_alternative(
    source: &str,
    limit: usize,
) -> Result<Vec<Vec<PieceKind>>, QueuePatternParseError> {
    let characters = source.chars().collect::<Vec<_>>();
    let mut cursor = 0usize;
    let mut sequences = vec![Vec::new()];
    while cursor < characters.len() {
        let atom = parse_atom(&characters, &mut cursor)?;
        let mut next = Vec::new();
        for prefix in &sequences {
            for suffix in &atom {
                if next.len() >= limit {
                    return Err(QueuePatternParseError::PatternLimitExceeded { limit });
                }
                let mut sequence = Vec::with_capacity(prefix.len() + suffix.len());
                sequence.extend_from_slice(prefix);
                sequence.extend_from_slice(suffix);
                next.push(sequence);
            }
        }
        sequences = next;
    }
    Ok(sequences)
}

fn parse_factorized_atom(
    characters: &[char],
    cursor: &mut usize,
) -> Result<FactorizedPatternAtom, QueuePatternParseError> {
    let start = *cursor;
    let value = characters[start];
    if let Ok(piece) = PieceKind::from_ascii(value) {
        *cursor += 1;
        return FactorizedPatternAtom::new(vec![piece], 1, start);
    }
    if value == 'P' {
        *cursor += 1;
        let count = parse_count(characters, cursor, start)?;
        return FactorizedPatternAtom::new(PieceKind::STANDARD_TETROMINOES.to_vec(), count, start);
    }

    let (choices, accepts_count_suffix) = match value {
        '*' => {
            *cursor += 1;
            (PieceKind::STANDARD_TETROMINOES.to_vec(), false)
        }
        '[' => (parse_group(characters, cursor)?, true),
        _ => {
            return Err(QueuePatternParseError::UnexpectedCharacter {
                index: start,
                value,
            })
        }
    };
    let (draw_count, has_explicit_suffix) = if characters.get(*cursor) == Some(&'!') {
        *cursor += 1;
        (choices.len(), true)
    } else if accepts_count_suffix && characters.get(*cursor).is_some_and(char::is_ascii_digit) {
        (parse_count(characters, cursor, start)?, true)
    } else {
        (1, false)
    };
    if !has_explicit_suffix && characters.get(*cursor) == Some(&'P') {
        return Err(QueuePatternParseError::UnexpectedCharacter {
            index: *cursor,
            value: 'P',
        });
    }
    FactorizedPatternAtom::new(choices, draw_count, start)
}

fn falling_factorial_checked(value: usize, count: usize) -> Option<usize> {
    let mut product = 1usize;
    for offset in 0..count {
        product = product.checked_mul(value - offset)?;
    }
    Some(product)
}

fn parse_atom(
    characters: &[char],
    cursor: &mut usize,
) -> Result<Vec<Vec<PieceKind>>, QueuePatternParseError> {
    let start = *cursor;
    let value = characters[start];
    if let Ok(piece) = PieceKind::from_ascii(value) {
        *cursor += 1;
        return Ok(vec![vec![piece]]);
    }

    if value == 'P' {
        *cursor += 1;
        let count = parse_count(characters, cursor, start)?;
        return permutations(&PieceKind::STANDARD_TETROMINOES, count, start);
    }

    let (choices, accepts_count_suffix) = match value {
        '*' => {
            *cursor += 1;
            (PieceKind::STANDARD_TETROMINOES.to_vec(), false)
        }
        '[' => (parse_group(characters, cursor)?, true),
        _ => {
            return Err(QueuePatternParseError::UnexpectedCharacter {
                index: start,
                value,
            })
        }
    };

    if characters.get(*cursor) == Some(&'!') {
        *cursor += 1;
        return permutations(&choices, choices.len(), start);
    }
    if accepts_count_suffix && characters.get(*cursor).is_some_and(char::is_ascii_digit) {
        let count = parse_count(characters, cursor, start)?;
        return permutations(&choices, count, start);
    }
    if characters.get(*cursor) == Some(&'P') {
        return Err(QueuePatternParseError::UnexpectedCharacter {
            index: *cursor,
            value: 'P',
        });
    }
    Ok(choices.into_iter().map(|piece| vec![piece]).collect())
}

fn parse_group(
    characters: &[char],
    cursor: &mut usize,
) -> Result<Vec<PieceKind>, QueuePatternParseError> {
    let start = *cursor;
    *cursor += 1;
    let complement = characters.get(*cursor) == Some(&'^');
    if complement {
        *cursor += 1;
    }
    let mut choices = Vec::new();
    while let Some(&value) = characters.get(*cursor) {
        if value == ']' {
            *cursor += 1;
            break;
        }
        let piece = PieceKind::from_ascii(value).map_err(|_| {
            QueuePatternParseError::UnexpectedCharacter {
                index: *cursor,
                value,
            }
        })?;
        if !choices.contains(&piece) {
            choices.push(piece);
        }
        *cursor += 1;
    }
    if *cursor > characters.len() || characters.get(cursor.saturating_sub(1)) != Some(&']') {
        return Err(QueuePatternParseError::UnclosedGroup);
    }
    if complement {
        choices = PieceKind::STANDARD_TETROMINOES
            .into_iter()
            .filter(|piece| !choices.contains(piece))
            .collect();
    }
    choices.sort_unstable();
    if choices.is_empty() {
        return Err(QueuePatternParseError::EmptyGroup { index: start });
    }
    Ok(choices)
}

fn parse_count(
    characters: &[char],
    cursor: &mut usize,
    index: usize,
) -> Result<usize, QueuePatternParseError> {
    let start = *cursor;
    while characters.get(*cursor).is_some_and(char::is_ascii_digit) {
        *cursor += 1;
    }
    if start == *cursor {
        return Err(QueuePatternParseError::MissingPermutationCount { index });
    }
    characters[start..*cursor]
        .iter()
        .collect::<String>()
        .parse::<usize>()
        .map_err(|_| QueuePatternParseError::InvalidPermutationCount { index })
}

fn permutations(
    choices: &[PieceKind],
    count: usize,
    index: usize,
) -> Result<Vec<Vec<PieceKind>>, QueuePatternParseError> {
    if count == 0 || count > choices.len() {
        return Err(QueuePatternParseError::PermutationCountOutOfRange {
            index,
            count,
            available: choices.len(),
        });
    }
    let mut output = Vec::new();
    let mut prefix = Vec::with_capacity(count);
    let mut used = vec![false; choices.len()];
    append_permutations(choices, count, &mut prefix, &mut used, &mut output);
    Ok(output)
}

fn append_permutations(
    choices: &[PieceKind],
    count: usize,
    prefix: &mut Vec<PieceKind>,
    used: &mut [bool],
    output: &mut Vec<Vec<PieceKind>>,
) {
    if prefix.len() == count {
        output.push(prefix.clone());
        return;
    }
    for index in 0..choices.len() {
        if used[index] {
            continue;
        }
        used[index] = true;
        prefix.push(choices[index]);
        append_permutations(choices, count, prefix, used, output);
        prefix.pop();
        used[index] = false;
    }
}

fn checked_vec_capacity_bytes<T>(values: &Vec<T>) -> Option<u128> {
    checked_count_bytes(values.capacity() as u128, core::mem::size_of::<T>() as u128)
}

fn checked_add_vec_capacity_bytes<T>(bytes: u128, values: &Vec<T>) -> Option<u128> {
    bytes.checked_add(checked_vec_capacity_bytes(values)?)
}

fn checked_count_bytes(count: u128, item_size: u128) -> Option<u128> {
    count.checked_mul(item_size)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QueuePatternParseError {
    Empty,
    EmptyAlternative,
    EmptySequence,
    EmptyGroup {
        index: usize,
    },
    UnclosedGroup,
    UnexpectedCharacter {
        index: usize,
        value: char,
    },
    MissingPermutationCount {
        index: usize,
    },
    InvalidPermutationCount {
        index: usize,
    },
    PermutationCountOutOfRange {
        index: usize,
        count: usize,
        available: usize,
    },
    MixedSequenceLengths,
    PatternLimitExceeded {
        limit: usize,
    },
}

impl fmt::Display for QueuePatternParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("queue pattern is empty"),
            Self::EmptyAlternative => {
                formatter.write_str("queue pattern contains an empty alternative")
            }
            Self::EmptySequence => formatter.write_str("queue pattern produces an empty sequence"),
            Self::EmptyGroup { index } => {
                write!(formatter, "queue pattern group at {index} is empty")
            }
            Self::UnclosedGroup => formatter.write_str("queue pattern group is not closed"),
            Self::UnexpectedCharacter { index, value } => {
                write!(
                    formatter,
                    "unexpected queue pattern character '{value}' at {index}"
                )
            }
            Self::MissingPermutationCount { index } => {
                write!(
                    formatter,
                    "queue permutation at {index} is missing its count"
                )
            }
            Self::InvalidPermutationCount { index } => {
                write!(
                    formatter,
                    "queue permutation at {index} has an invalid count"
                )
            }
            Self::PermutationCountOutOfRange {
                count, available, ..
            } => write!(
                formatter,
                "queue permutation count {count} exceeds the {available} available pieces"
            ),
            Self::MixedSequenceLengths => {
                formatter.write_str("queue pattern alternatives must have the same length")
            }
            Self::PatternLimitExceeded { limit } => {
                write!(
                    formatter,
                    "queue pattern expands beyond the limit of {limit}"
                )
            }
        }
    }
}

impl std::error::Error for QueuePatternParseError {}

#[cfg(test)]
mod tests {
    use clearra_core_domain::piece::piece_kind::PieceKind;

    use super::{
        checked_add_vec_capacity_bytes, checked_count_bytes, expand_alternative,
        FactorizedPatternAtom, FactorizedQueuePatternSpace, QueuePatternExpression,
        QueuePatternParseError, QueuePatternSequenceStorage,
    };

    #[test]
    fn fixed_piece_counts_respect_multiplicity_and_independent_draws() {
        let counts = |source| {
            QueuePatternExpression::parse(source, 0)
                .unwrap()
                .fixed_piece_counts()
        };
        let iosz = Some([1, 1, 0, 1, 1, 0, 0]);
        for source in ["[IOSZ]!", "[IOSZ]4", "[^TJL]!", "IOSZ;ZSOI", "[IO]![SZ]!"] {
            assert_eq!(counts(source), iosz, "{source}");
        }
        assert_eq!(counts("IIO;IOI;OII"), Some([2, 1, 0, 0, 0, 0, 0]));
        for source in ["P5", "P6", "P7P6", "[IOSZ]3", "[IO][IO]", "IIO;IOO", "*"] {
            assert_eq!(counts(source), None, "{source}");
        }
        let long = "IO".repeat(255);
        assert_eq!(counts(&format!("{long}I;{long}O")), None);
    }

    #[test]
    fn fixed_piece_counts_only_use_visible_draws() {
        let bags = QueuePatternExpression::parse("P7P7", 0).unwrap();
        assert!(bags.is_factorized());
        assert_eq!(bags.fixed_piece_counts(), Some([2; 7]));
        assert_eq!(bags.prefix(7).fixed_piece_counts(), Some([1; 7]));
        assert_eq!(bags.prefix(8).fixed_piece_counts(), None);
        let union = QueuePatternExpression::parse("IOT;OIT;IOJ", 0).unwrap();
        assert_eq!(union.fixed_piece_counts(), None);
        assert_eq!(union.prefix(2).fixed_piece_counts(), Some([1, 1, 0, 0, 0, 0, 0]));
    }

    #[test]
    fn fixed_piece_counts_match_concrete_prefixes() {
        for source in ["P7", "P6", "[IJ]!P7", "T[IO]!J", "IOT;OTI"] {
            let pattern = QueuePatternExpression::parse(source, 0).unwrap();
            for len in 0..=pattern.sequence_len() {
                let projected = pattern.prefix(len);
                let concrete = |index| {
                    let queue = projected.sequence_at(index);
                    PieceKind::STANDARD_TETROMINOES
                        .map(|piece| queue.iter().filter(|&&item| item == piece).count())
                };
                let first = concrete(0);
                let expected = (1..projected.pattern_count())
                    .all(|index| concrete(index) == first)
                    .then_some(first);
                assert_eq!(projected.fixed_piece_counts(), expected, "{source} at {len}");
            }
        }
    }

    #[test]
    fn mirror_closure_keeps_draw_order_and_weight() {
        let closed = |text| {
            QueuePatternExpression::parse(text, 0)
                .unwrap()
                .try_is_mirror_closed(|| false)
                .unwrap()
        };
        assert!(closed("ITO"));
        assert!(!closed("JL"));
        assert!(closed("JL;LJ"));
        assert!(closed("[SZ]!"));
        assert!(!closed("[ST]!"));
        let uneven = QueuePatternExpression::parse("JI;JO;LI", 0)
            .unwrap()
            .prefix(1);
        assert_eq!(uneven.try_is_mirror_closed(|| false), Some(false));
        assert_eq!(uneven.try_is_mirror_closed(|| true), None);
    }

    #[test]
    fn mirror_closure_inspects_visible_atoms_without_enumerating_bags() {
        let expression = QueuePatternExpression::parse("P7P7J", 0).unwrap();
        assert_eq!(expression.try_is_mirror_closed(|| false), Some(false));
        assert_eq!(
            expression.prefix(14).try_is_mirror_closed(|| false),
            Some(true)
        );
        assert_eq!(
            expression.prefix(8).try_is_mirror_closed(|| false),
            Some(true)
        );
        let asymmetric = QueuePatternExpression::parse("P7[IJ]!", 0).unwrap();
        assert_eq!(
            asymmetric.prefix(8).try_is_mirror_closed(|| false),
            Some(false)
        );
    }

    #[test]
    fn factorized_shape_preserves_actual_order_and_prefix_multiplicity() {
        let expression = QueuePatternExpression::parse("P7", 5040).unwrap().prefix(1);
        let shape = expression.factorized_shape().unwrap();
        assert_eq!(shape.pattern_count(), 5040);
        assert_eq!(shape.full_sequence_len(), 7);
        assert_eq!(shape.visible_sequence_len(), 1);
        assert_eq!(shape.atoms().len(), 1);
        let atom = shape.atoms().next().unwrap();
        assert_eq!(atom.draw_count(), 7);
        assert_eq!(atom.variant_count(), 5040);
        let original_choices = atom.choices().to_vec();
        let mut changed = expression.clone();
        let QueuePatternSequenceStorage::Factorized(space) = &mut changed.sequences else {
            unreachable!()
        };
        space.atoms[0].choices.swap(0, 1);
        assert_eq!(expression.source(), changed.source());
        assert_ne!(
            original_choices,
            changed
                .factorized_shape()
                .unwrap()
                .atoms()
                .next()
                .unwrap()
                .choices()
        );
        assert!(QueuePatternExpression::parse("[IO]", 2)
            .unwrap()
            .factorized_shape()
            .is_none());
    }

    #[test]
    fn permutation_count_is_not_a_set_suffix() {
        for source in ["[OISZ]p2", "*p4"] {
            assert!(matches!(
                QueuePatternExpression::parse(source, 1_000),
                Err(QueuePatternParseError::UnexpectedCharacter { value: 'P', .. })
            ));
        }
    }

    #[test]
    fn standalone_bag_permutation_and_group_all_orders_remain_available() {
        let bag = QueuePatternExpression::parse("P4", 1_000).expect("standalone P4");
        let group_count = QueuePatternExpression::parse("[OISZ]2", 1_000).expect("group count");
        let group = QueuePatternExpression::parse("[OISZ]!", 1_000).expect("group orders");

        assert_eq!(bag.sequence_len(), 4);
        assert_eq!(bag.pattern_count(), 840);
        assert_eq!(group_count.sequence_len(), 2);
        assert_eq!(group_count.pattern_count(), 12);
        assert_eq!(group.sequence_len(), 4);
        assert_eq!(group.pattern_count(), 24);
    }

    #[test]
    fn exact_sequence_matching_keeps_os_ordered() {
        let exact = QueuePatternExpression::parse("OS", 1).expect("exact OS expression");

        assert!(exact.matches_sequence(&[PieceKind::O, PieceKind::S]));
        assert!(!exact.matches_sequence(&[PieceKind::S, PieceKind::O]));
        assert!(!exact.matches_sequence(&[
            PieceKind::O,
            PieceKind::L,
            PieceKind::J,
            PieceKind::I,
            PieceKind::S,
        ]));
    }

    #[test]
    fn group_and_factorized_sequence_matching_preserve_their_languages() {
        let group = QueuePatternExpression::parse("[OS]!", 2).expect("OS group expression");
        assert!(group.matches_sequence(&[PieceKind::O, PieceKind::S]));
        assert!(group.matches_sequence(&[PieceKind::S, PieceKind::O]));

        let factorized = QueuePatternExpression::parse("P7P3", 1_058_400)
            .expect("two-bag factorized expression");
        assert!(factorized.matches_sequence(&[
            PieceKind::I,
            PieceKind::O,
            PieceKind::T,
            PieceKind::S,
            PieceKind::Z,
            PieceKind::J,
            PieceKind::L,
            PieceKind::O,
            PieceKind::S,
            PieceKind::T,
        ]));
        assert!(!factorized.matches_sequence(&[
            PieceKind::I,
            PieceKind::O,
            PieceKind::T,
            PieceKind::S,
            PieceKind::Z,
            PieceKind::J,
            PieceKind::L,
            PieceKind::O,
            PieceKind::O,
            PieceKind::T,
        ]));
    }

    #[test]
    fn completed_group_delimits_a_following_bag_permutation() {
        let expression = QueuePatternExpression::parse("[^TSZ]!P4", 20_160)
            .expect("completed group followed by an independent bag atom");

        assert!(expression.is_factorized());
        assert_eq!(expression.sequence_len(), 8);
        assert_eq!(expression.pattern_count(), 20_160);
        assert_eq!(
            expression,
            QueuePatternExpression::parse("[^tsz]!p4", 20_160)
                .expect("lowercase independent bag atom")
        );
    }

    #[test]
    fn piece_and_bag_letters_are_case_insensitive() {
        for (lowercase, uppercase) in [
            ("iotszjl", "IOTSZJL"),
            ("p4", "P4"),
            ("[oisz]2", "[OISZ]2"),
            ("[^tiz]!", "[^TIZ]!"),
        ] {
            assert_eq!(
                QueuePatternExpression::parse(lowercase, 10_000),
                QueuePatternExpression::parse(uppercase, 10_000)
            );
        }
    }

    #[test]
    fn large_single_alternative_uses_exact_factorized_sequence_space() {
        let expression = QueuePatternExpression::parse("P7[^T]4", 1_814_400)
            .expect("complete P7 followed by four non-T draws");

        assert!(expression.is_factorized());
        assert_eq!(expression.pattern_count(), 1_814_400);
        assert_eq!(expression.sequence_len(), 11);
        assert_eq!(expression.first_sequence().len(), 11);
        assert_eq!(expression.sequence_at(1_814_399).len(), 11);
    }

    #[test]
    fn factorized_rank_order_matches_explicit_cartesian_expansion() {
        let source = "P2[^T]2";
        let factorized =
            FactorizedQueuePatternSpace::parse(source, 2_000).expect("small factorized reference");
        let mut explicit = expand_alternative(source, 2_000).expect("explicit reference");
        explicit.sort_unstable();

        assert_eq!(factorized.pattern_count, explicit.len());
        for (index, expected) in explicit.into_iter().enumerate() {
            assert_eq!(factorized.sequence(index), expected);
        }
    }

    #[test]
    fn factorized_prefix_preserves_probability_multiplicity() {
        let expression = QueuePatternExpression::parse("P7[^T]4", 1_814_400)
            .expect("complete factorized expression");
        let prefix = expression.prefix(10);

        assert!(prefix.is_factorized());
        assert_eq!(prefix.pattern_count(), expression.pattern_count());
        assert_eq!(prefix.sequence_len(), 10);
        assert_eq!(prefix.first_sequence().len(), 10);
    }

    #[test]
    fn explicit_retained_capacity_counts_outer_and_nested_allocations() {
        let mut source = String::with_capacity(1_024);
        source.push('I');
        let mut sequence = Vec::with_capacity(512);
        sequence.push(PieceKind::I);
        let mut sequences = Vec::with_capacity(256);
        sequences.push(sequence);
        let expression = QueuePatternExpression {
            source,
            sequences: QueuePatternSequenceStorage::Explicit(sequences),
            sequence_len: 1,
        };

        let QueuePatternSequenceStorage::Explicit(sequences) = &expression.sequences else {
            panic!("test constructs explicit storage");
        };
        let expected = (expression.source.capacity() as u128)
            .checked_add(
                (sequences.capacity() as u128) * (core::mem::size_of::<Vec<PieceKind>>() as u128),
            )
            .and_then(|bytes| {
                bytes.checked_add(
                    (sequences[0].capacity() as u128) * (core::mem::size_of::<PieceKind>() as u128),
                )
            })
            .expect("test capacities fit u128");

        assert_eq!(expression.checked_retained_capacity_bytes(), Some(expected));
        assert!(expression.source.capacity() > expression.source.len());
        assert!(sequences.capacity() > sequences.len());
        assert!(sequences[0].capacity() > sequences[0].len());
    }

    #[test]
    fn factorized_retained_capacity_counts_atom_and_choice_allocations() {
        let mut source = String::with_capacity(1_024);
        source.push_str("P7P7P2");
        let mut choices = Vec::with_capacity(512);
        choices.push(PieceKind::I);
        let mut atoms = Vec::with_capacity(256);
        atoms.push(FactorizedPatternAtom {
            choices,
            draw_count: 1,
            variant_count: 1,
        });
        let expression = QueuePatternExpression {
            source,
            sequences: QueuePatternSequenceStorage::Factorized(FactorizedQueuePatternSpace {
                atoms,
                pattern_count: 1,
                full_sequence_len: 1,
                visible_sequence_len: 1,
            }),
            sequence_len: 1,
        };

        let QueuePatternSequenceStorage::Factorized(space) = &expression.sequences else {
            panic!("test constructs factorized storage");
        };
        let expected = (expression.source.capacity() as u128)
            .checked_add(
                (space.atoms.capacity() as u128)
                    * (core::mem::size_of::<FactorizedPatternAtom>() as u128),
            )
            .and_then(|bytes| {
                bytes.checked_add(
                    (space.atoms[0].choices.capacity() as u128)
                        * (core::mem::size_of::<PieceKind>() as u128),
                )
            })
            .expect("test capacities fit u128");

        assert_eq!(expression.checked_retained_capacity_bytes(), Some(expected));
        assert!(expression.source.capacity() > expression.source.len());
        assert!(space.atoms.capacity() > space.atoms.len());
        assert!(space.atoms[0].choices.capacity() > space.atoms[0].choices.len());
    }

    #[test]
    fn retained_capacity_arithmetic_fails_closed_on_overflow() {
        let one_piece = Vec::from([PieceKind::I]);

        assert_eq!(checked_count_bytes(u128::MAX, 1), Some(u128::MAX));
        assert_eq!(checked_count_bytes(u128::MAX, 2), None);
        assert_eq!(checked_add_vec_capacity_bytes(u128::MAX, &one_piece), None);
    }
}
