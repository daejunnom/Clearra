use clearra_core_domain::board::standard_pc_board::Board256Mask;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ForwardBoard {
    words: [u64; 4],
}

pub(crate) struct BoardCatalog<Key> {
    values: BoardValueArena<Key>,
    slots: Vec<u32>,
}

const BOARD_VALUE_CHUNK_SHIFT: usize = 16;
const BOARD_VALUE_CHUNK_LEN: usize = 1 << BOARD_VALUE_CHUNK_SHIFT;
const BOARD_VALUE_CHUNK_MASK: usize = BOARD_VALUE_CHUNK_LEN - 1;

struct BoardValueArena<Key> {
    chunks: Vec<Vec<Key>>,
    len: usize,
}

impl<Key: Copy> BoardValueArena<Key> {
    fn push(&mut self, value: Key) {
        let chunk_index = self.len >> BOARD_VALUE_CHUNK_SHIFT;
        if chunk_index == self.chunks.len() {
            self.chunks.push(Vec::with_capacity(BOARD_VALUE_CHUNK_LEN));
        }
        self.chunks[chunk_index].push(value);
        self.len += 1;
    }

    fn get(&self, index: usize) -> Key {
        self.chunks[index >> BOARD_VALUE_CHUNK_SHIFT][index & BOARD_VALUE_CHUNK_MASK]
    }

    const fn len(&self) -> usize {
        self.len
    }

    fn iter(&self) -> impl Iterator<Item = Key> + '_ {
        self.chunks.iter().flat_map(|chunk| chunk.iter().copied())
    }
}

impl<Key> Default for BoardValueArena<Key> {
    fn default() -> Self {
        Self {
            chunks: Vec::new(),
            len: 0,
        }
    }
}

pub(crate) trait BoardCatalogKey: Copy + Eq {
    fn catalog_hash(self) -> u64;
}

impl BoardCatalogKey for u64 {
    fn catalog_hash(self) -> u64 {
        mix_board_word(0x9e37_79b9_7f4a_7c15, self)
    }
}

impl BoardCatalogKey for [u64; 2] {
    fn catalog_hash(self) -> u64 {
        mix_board_word(mix_board_word(0x9e37_79b9_7f4a_7c15, self[0]), self[1])
    }
}

impl BoardCatalogKey for [u64; 4] {
    fn catalog_hash(self) -> u64 {
        self.into_iter().fold(0x9e37_79b9_7f4a_7c15, mix_board_word)
    }
}

fn mix_board_word(hash: u64, word: u64) -> u64 {
    (hash ^ word.wrapping_add(0x9e37_79b9_7f4a_7c15))
        .rotate_left(27)
        .wrapping_mul(0x94d0_49bb_1331_11eb)
}

impl<Key: BoardCatalogKey> BoardCatalog<Key> {
    fn new() -> Self {
        Self {
            values: BoardValueArena::default(),
            slots: vec![0; 16],
        }
    }

    fn intern(&mut self, key: Key) -> u32 {
        if (self.values.len() + 1) * 10 > self.slots.len() * 7 {
            self.grow();
        }
        let mut slot = key.catalog_hash() as usize & (self.slots.len() - 1);
        loop {
            let encoded = self.slots[slot];
            if encoded == 0 {
                let id =
                    u32::try_from(self.values.len()).expect("forward board catalog exceeds u32");
                self.values.push(key);
                self.slots[slot] = id + 1;
                return id;
            }
            let id = encoded - 1;
            if self.values.get(id as usize) == key {
                return id;
            }
            slot = (slot + 1) & (self.slots.len() - 1);
        }
    }

    fn get(&self, id: u32) -> Key {
        self.values.get(id as usize)
    }

    fn grow(&mut self) {
        self.slots.resize(self.slots.len() * 2, 0);
        self.slots.fill(0);
        for (id, key) in self.values.iter().enumerate() {
            let mut slot = key.catalog_hash() as usize & (self.slots.len() - 1);
            while self.slots[slot] != 0 {
                slot = (slot + 1) & (self.slots.len() - 1);
            }
            self.slots[slot] = id as u32 + 1;
        }
    }
}

pub(crate) enum ForwardBoardCatalog {
    Board64(BoardCatalog<u64>),
    Board128(BoardCatalog<[u64; 2]>),
    Board256(BoardCatalog<[u64; 4]>),
}

impl ForwardBoardCatalog {
    pub(crate) fn new(height: u8) -> Self {
        match height {
            0..=6 => Self::Board64(BoardCatalog::new()),
            7..=12 => Self::Board128(BoardCatalog::new()),
            _ => Self::Board256(BoardCatalog::new()),
        }
    }

    pub(crate) fn intern(&mut self, board: ForwardBoard) -> u32 {
        match self {
            Self::Board64(catalog) => {
                assert!(
                    (board.words[1] | board.words[2] | board.words[3]) == 0,
                    "64-bit forward board contains out-of-tier cells"
                );
                catalog.intern(board.words[0])
            }
            Self::Board128(catalog) => {
                assert!(
                    (board.words[2] | board.words[3]) == 0,
                    "128-bit forward board contains out-of-tier cells"
                );
                catalog.intern([board.words[0], board.words[1]])
            }
            Self::Board256(catalog) => catalog.intern(board.words),
        }
    }

    pub(crate) fn get(&self, id: u32) -> ForwardBoard {
        match self {
            Self::Board64(catalog) => ForwardBoard::from_words([catalog.get(id), 0, 0, 0]),
            Self::Board128(catalog) => {
                let words = catalog.get(id);
                ForwardBoard::from_words([words[0], words[1], 0, 0])
            }
            Self::Board256(catalog) => ForwardBoard::from_words(catalog.get(id)),
        }
    }
}

impl ForwardBoard {
    pub const EMPTY: Self = Self { words: [0; 4] };

    pub const fn from_mask(mask: Board256Mask) -> Self {
        Self {
            words: mask.words(),
        }
    }

    pub const fn from_words(words: [u64; 4]) -> Self {
        Self { words }
    }

    pub const fn words(self) -> [u64; 4] {
        self.words
    }

    /// First row above every occupied cell on a ten-column field.
    #[inline]
    pub(crate) fn occupied_height_10(self) -> u8 {
        for (index, word) in self.words.into_iter().enumerate().rev() {
            if word != 0 {
                let highest = index * 64 + 63 - word.leading_zeros() as usize;
                return (highest / 10 + 1) as u8;
            }
        }
        0
    }

    pub const fn is_empty(self) -> bool {
        self.words[0] == 0 && self.words[1] == 0 && self.words[2] == 0 && self.words[3] == 0
    }

    #[inline]
    pub fn intersects_words<const ACTIVE_WORDS: usize>(self, other: Self) -> bool {
        debug_assert!((1..=4).contains(&ACTIVE_WORDS));
        self.words[..ACTIVE_WORDS]
            .iter()
            .zip(&other.words[..ACTIVE_WORDS])
            .any(|(left, right)| left & right != 0)
    }

    pub const fn union(self, other: Self) -> Self {
        Self::from_words([
            self.words[0] | other.words[0],
            self.words[1] | other.words[1],
            self.words[2] | other.words[2],
            self.words[3] | other.words[3],
        ])
    }

    #[inline]
    pub fn union_for_height(self, other: Self, height: u8) -> Self {
        match height {
            0..=6 => Self::from_words([self.words[0] | other.words[0], 0, 0, 0]),
            7..=12 => Self::from_words([
                self.words[0] | other.words[0],
                self.words[1] | other.words[1],
                0,
                0,
            ]),
            _ => self.union(other),
        }
    }

    pub const fn contains(self, index: u16) -> bool {
        if index >= 256 {
            return false;
        }
        self.words[index as usize / 64] & (1_u64 << (index as usize % 64)) != 0
    }

    pub fn insert(&mut self, index: u16) -> bool {
        if index >= 256 {
            return false;
        }
        self.words[index as usize / 64] |= 1_u64 << (index as usize % 64);
        true
    }

    #[inline]
    pub(crate) fn row_10(self, row: u8) -> u16 {
        read_packed_row_10::<4>(self.words, row)
    }

    // The field was validated on input and each surviving row has exactly
    // ten columns. Reverse the occupied rows, including cross-word rows.
    pub(crate) fn reflected_10(self) -> Self {
        let mut result = [0; 4];
        for y in 0..self.occupied_height_10() {
            write_packed_row_10::<4>(&mut result, y, self.row_10(y).reverse_bits() >> 6);
        }
        Self::from_words(result)
    }

    pub fn row_bits(self, width: u8, row: u8) -> u16 {
        let mut bits = 0_u16;
        for x in 0..width {
            if self.contains(u16::from(row) * u16::from(width) + u16::from(x)) {
                bits |= 1_u16 << x;
            }
        }
        bits
    }
}

// Six ten-bit rows start at bits 10*i. The multiplier copies each full
// row marker i to positions 10*i + 45 - 9*j. Only j == i lands in 45..51,
// and the 36 sums are distinct, so there is no carry into another marker.
#[inline]
pub(crate) fn full_rows_6(bits: u64) -> u32 {
    const STARTS: u64 = 1 | 1 << 10 | 1 << 20 | 1 << 30 | 1 << 40 | 1 << 50;
    const GATHER: u64 = 1 | 1 << 9 | 1 << 18 | 1 << 27 | 1 << 36 | 1 << 45;
    let pairs = bits & (bits >> 1);
    let fours = pairs & (pairs >> 2);
    let eights = fours & (fours >> 4);
    let starts = eights & (pairs >> 8) & STARTS;
    (starts.wrapping_mul(GATHER) >> 45) as u32 & 63
}

// Remove the highest full row first. Lower indices stay unchanged, including
// when the removed row straddles two words. Read the next word before it moves.
fn compact_rows<const WORDS: usize>(mut board: ForwardBoard, mut rows: u32) -> ForwardBoard {
    while rows != 0 {
        let y = 31 - rows.leading_zeros();
        rows ^= 1 << y;
        let bit = y as usize * 10;
        let first = bit / 64;
        let below = (1_u64 << (bit % 64)) - 1;
        let keep = board.words[first] & below;
        for i in first..WORDS {
            let mut shifted = board.words[i] >> 10;
            if i + 1 < WORDS {
                shifted |= board.words[i + 1] << 54;
            }
            board.words[i] = shifted;
        }
        board.words[first] = keep | (board.words[first] & !below);
    }
    board
}

// Movement already clipped every accepted footprint to the query height.
// Re-align each six-row band once instead of rescanning rows on a hit.
#[inline]
pub(crate) fn clear_placed_10(height: u8, board: ForwardBoard) -> (ForwardBoard, u32, u8) {
    debug_assert!(height <= 24 && board.occupied_height_10() <= height);
    let [a, b, c, d] = board.words;
    let mut rows = full_rows_6(a);
    if height > 6 {
        rows |= full_rows_6((a >> 60) | (b << 4)) << 6;
    }
    if height > 12 {
        rows |= full_rows_6((b >> 56) | (c << 8)) << 12;
    }
    if height > 18 {
        rows |= full_rows_6((c >> 52) | (d << 12)) << 18;
    }
    if rows == 0 {
        return (board, 0, 0);
    }
    let compacted = match height {
        0..=6 => compact_rows::<1>(board, rows),
        7..=12 => compact_rows::<2>(board, rows),
        _ => compact_rows::<4>(board, rows),
    };
    (compacted, rows, rows.count_ones() as u8)
}

pub(crate) fn place_and_clear(
    width: u8,
    height: u8,
    board: ForwardBoard,
) -> (ForwardBoard, u32, u8) {
    if width == 10 && height <= 24 && board.occupied_height_10() <= height {
        return clear_placed_10(height, board);
    }
    // Inputs still requiring clipping, and other field dimensions.
    place_and_clear_cells(width, height, board)
}

#[inline]
fn read_packed_row_10<const ACTIVE_WORDS: usize>(words: [u64; 4], row: u8) -> u16 {
    let bit = usize::from(row) * 10;
    let word = bit / 64;
    debug_assert!(word < ACTIVE_WORDS);
    let shift = bit % 64;
    let mut packed = words[word] >> shift;
    if shift > 54 && word + 1 < ACTIVE_WORDS {
        packed |= words[word + 1] << (64 - shift);
    }
    (packed & 0x3ff) as u16
}

#[inline]
fn write_packed_row_10<const ACTIVE_WORDS: usize>(words: &mut [u64; 4], row: u8, bits: u16) {
    let bit = usize::from(row) * 10;
    let word = bit / 64;
    debug_assert!(word < ACTIVE_WORDS);
    let shift = bit % 64;
    words[word] |= u64::from(bits) << shift;
    if shift > 54 && word + 1 < ACTIVE_WORDS {
        words[word + 1] |= u64::from(bits) >> (64 - shift);
    }
}

// All one-clear inverse images of a board. Lift once, then exchange
// the full row with its neighbor by toggling just their differing bits.
pub(crate) fn restored_rows(
    board: ForwardBoard,
    height: u8,
) -> impl Iterator<Item = (u8, ForwardBoard)> {
    let mut words = [0u64; 4];
    for y in 1..height {
        write_packed_row_10::<4>(&mut words, y, board.row_10(y - 1));
    }
    words[0] |= 1023;
    (0..height).map(move |row| {
        let image = ForwardBoard::from_words(words);
        if row + 1 < height {
            let start = usize::from(row) * 10;
            let shift = start % 64;
            let diff = u64::from(1023 ^ board.row_10(row));
            let change = diff | (diff << 10);
            words[start / 64] ^= change << shift;
            if shift > 44 {
                words[start / 64 + 1] ^= change >> (64 - shift);
            }
        }
        (row, image)
    })
}

fn place_and_clear_cells(width: u8, height: u8, board: ForwardBoard) -> (ForwardBoard, u32, u8) {
    let full_row = (1_u16 << width) - 1;
    let mut compacted = ForwardBoard::EMPTY;
    let mut cleared_rows = 0_u32;
    let mut output_row = 0_u8;
    for input_row in 0..height {
        let row = board.row_bits(width, input_row);
        if row == full_row {
            cleared_rows |= 1_u32 << input_row;
            continue;
        }
        for x in 0..width {
            if row & (1_u16 << x) != 0 {
                compacted.insert(u16::from(output_row) * u16::from(width) + u16::from(x));
            }
        }
        output_row += 1;
    }
    (compacted, cleared_rows, cleared_rows.count_ones() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_reflection_matches_the_domain_on_all_240_basis_cells() {
        for i in 0..240 {
            let mut board = ForwardBoard::EMPTY;
            board.insert(i);
            let expected = Board256Mask::from_words(board.words())
                .mirrored_horizontally(10, 24)
                .unwrap();
            assert_eq!(board.reflected_10().words(), expected.words());
            assert_eq!(board.reflected_10().reflected_10(), board);
        }
    }

    #[test]
    fn one_row_inverse_matches_individual_rows() {
        let f = ForwardBoard::from_words([
            0x1b0536167e9,
            0xaf8c239146d0b7c1,
            0xded841e4552e251f,
            0x4d699d05d0ad,
        ]);
        for h in 1..=24 {
            for (r, b) in restored_rows(f, h) {
                for y in 0..24 {
                    let expected = if y >= h {
                        0
                    } else if y == r {
                        1023
                    } else {
                        f.row_10(y - u8::from(y > r))
                    };
                    assert_eq!(b.row_10(y), expected, "inverse row {r}, height {h}");
                }
            }
        }
    }

    #[test]
    fn packed_clear_preserves_original_indices_for_simultaneous_rows() {
        for height in 1..=24 {
            for bits in 0..64_u32 {
                let mut words = [0; 4];
                for y in 0..height {
                    // Exercise each marker pattern at every band, including
                    // nonadjacent deletions and runs across word boundaries.
                    let row = if bits & (1 << (y % 6)) != 0 {
                        1023
                    } else {
                        1 + u16::from(y) * 37
                    };
                    write_packed_row_10::<4>(&mut words, y, row);
                }
                let board = ForwardBoard::from_words(words);
                assert_eq!(
                    clear_placed_10(height, board),
                    place_and_clear_cells(10, height, board),
                    "height={height}, bits={bits}"
                );
            }
        }
    }

    #[test]
    fn packed_clear_matches_cell_reference_across_word_boundaries() {
        let mut random = 91239921_u64;
        for height in 1..=24_u8 {
            for row in 0..=height {
                for gaps in [0, 1, 2, 8, 16, 256, 512, 1023] {
                    let mut board = ForwardBoard::EMPTY;
                    for i in 0..u16::from(height) * 10 {
                        random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
                        if i / 10 != u16::from(row) && random >> 63 != 0 {
                            board.insert(i);
                        }
                    }
                    for bit in 0..10 {
                        if gaps & (1 << bit) == 0 {
                            board.insert(u16::from(row) * 10 + bit);
                        }
                    }
                    assert_eq!(
                        place_and_clear(10, height, board),
                        place_and_clear_cells(10, height, board)
                    );
                }
            }
        }
    }
}
