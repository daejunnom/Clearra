use std::{cmp::Ordering, fmt, hash::Hasher};

use crate::piece::piece_kind::PieceKind;

pub const NORMALIZED_TILING_SOLUTION_KEY_ALGORITHM: &str = "clearra-normalized-tiling-key-v1";
pub const NORMALIZED_TILING_SOLUTION_SET_HASH_ALGORITHM: &str =
    "clearra-normalized-tiling-set-fnv64-v1";
pub const STANDARD_BOARD64_TILING_MAX_PLACEMENTS: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PiecePlacementMask {
    piece: PieceKind,
    cells_mask: u64,
}

impl PiecePlacementMask {
    pub const fn new(piece: PieceKind, cells_mask: u64) -> Self {
        Self { piece, cells_mask }
    }

    pub const fn piece(self) -> PieceKind {
        self.piece
    }

    pub const fn cells_mask(self) -> u64 {
        self.cells_mask
    }
}

/// Exact colored-field identity used by static Fumen solution sets.
///
/// A colored Fumen records the union of every placement of the same tetromino
/// kind. It cannot distinguish two touching copies of that kind, so this key
/// preserves the observable color contract instead of inventing boundaries.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StandardBoard64ColoredTilingIdentity {
    initial_board_mask: u64,
    piece_masks: [u64; 7],
}

impl StandardBoard64ColoredTilingIdentity {
    pub fn from_piece_masks(
        initial_board_mask: u64,
        piece_masks: [u64; 7],
    ) -> Result<Self, NormalizedTilingSolutionError> {
        let mut occupied = initial_board_mask;
        for (piece, mask) in PieceKind::STANDARD_TETROMINOES
            .iter()
            .copied()
            .zip(piece_masks)
        {
            let area = mask.count_ones();
            if area % 4 != 0 {
                return Err(NormalizedTilingSolutionError::PlacementAreaNotFour { piece, area });
            }
            if occupied & mask != 0 {
                return Err(NormalizedTilingSolutionError::OverlappingPlacement { piece });
            }
            occupied |= mask;
        }
        Ok(Self {
            initial_board_mask,
            piece_masks,
        })
    }

    pub fn from_standard_board64_identity(identity: StandardBoard64TilingIdentity) -> Self {
        let mut piece_masks = [0u64; 7];
        for index in 0..identity.placement_count() {
            let placement = identity
                .placement(index)
                .expect("placement count bounds every identity placement");
            piece_masks[piece_sort_key(placement.piece()) as usize] |= placement.cells_mask();
        }
        Self {
            initial_board_mask: identity.initial_board_mask(),
            piece_masks,
        }
    }

    pub const fn initial_board_mask(self) -> u64 {
        self.initial_board_mask
    }

    pub const fn piece_masks(self) -> [u64; 7] {
        self.piece_masks
    }

    pub fn placement_count(self) -> usize {
        self.piece_masks
            .iter()
            .map(|mask| mask.count_ones() as usize / 4)
            .sum()
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NormalizedTilingSolutionKey(String);

impl NormalizedTilingSolutionKey {
    pub fn from_placements(
        initial_board_mask: u64,
        placements: impl IntoIterator<Item = PiecePlacementMask>,
    ) -> Result<Self, NormalizedTilingSolutionError> {
        StandardBoard64TilingIdentity::from_placements(initial_board_mask, placements)
            .map(Self::from_standard_board64_identity)
    }

    pub fn from_standard_board64_identity(identity: StandardBoard64TilingIdentity) -> Self {
        Self(identity.canonical_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Transfers the existing canonical string buffer to the caller.
    pub fn into_string(self) -> String {
        self.0
    }

    pub fn parse_canonical(value: &str) -> Result<Self, NormalizedTilingSolutionError> {
        if value.starts_with("ctk2|") {
            super::ExtendedTilingSolutionKey::parse_canonical(value)?;
            return Ok(Self(value.to_owned()));
        }
        parse_canonical_standard_board64_identity(value).map(|(_, canonical)| Self(canonical))
    }

    /// Recovers the allocation-free semantic identity carried by this
    /// canonical key. Document codecs use this instead of reparsing private
    /// string details or treating the display form as an opaque payload.
    pub fn standard_board64_identity(
        &self,
    ) -> Result<StandardBoard64TilingIdentity, NormalizedTilingSolutionError> {
        parse_standard_board64_identity(self.as_str())
    }

    /// Borrowed four-word identity. The compact accessor intentionally rejects
    /// CTK2 instead of discarding high words or inventing Board64 authority.
    pub fn extended_identity(
        &self,
    ) -> Result<super::ExtendedTilingSolutionKey<'_>, NormalizedTilingSolutionError> {
        super::ExtendedTilingSolutionKey::parse_canonical(self.as_str())
    }
}

fn parse_canonical_standard_board64_identity(
    value: &str,
) -> Result<(StandardBoard64TilingIdentity, String), NormalizedTilingSolutionError> {
    let identity = parse_standard_board64_identity(value)?;
    let canonical = identity.canonical_string();
    if canonical != value {
        return Err(NormalizedTilingSolutionError::InvalidCanonicalKey);
    }
    Ok((identity, canonical))
}

fn parse_standard_board64_identity(
    value: &str,
) -> Result<StandardBoard64TilingIdentity, NormalizedTilingSolutionError> {
    let payload = value
        .strip_prefix("ctk1|initial=")
        .ok_or(NormalizedTilingSolutionError::InvalidCanonicalKey)?;
    let (initial, placements) = payload
        .split_once("|placements=")
        .ok_or(NormalizedTilingSolutionError::InvalidCanonicalKey)?;
    if initial.len() != 16 {
        return Err(NormalizedTilingSolutionError::InvalidCanonicalKey);
    }
    let initial_board_mask = u64::from_str_radix(initial, 16)
        .map_err(|_| NormalizedTilingSolutionError::InvalidCanonicalKey)?;
    let mut parsed = Vec::new();
    if !placements.is_empty() {
        for placement in placements.split(',') {
            let (piece, mask) = placement
                .split_once(':')
                .ok_or(NormalizedTilingSolutionError::InvalidCanonicalKey)?;
            if piece.len() != 1 || mask.len() != 16 {
                return Err(NormalizedTilingSolutionError::InvalidCanonicalKey);
            }
            let piece = match piece.as_bytes()[0] {
                b'I' => PieceKind::I,
                b'O' => PieceKind::O,
                b'T' => PieceKind::T,
                b'S' => PieceKind::S,
                b'Z' => PieceKind::Z,
                b'J' => PieceKind::J,
                b'L' => PieceKind::L,
                _ => return Err(NormalizedTilingSolutionError::InvalidCanonicalKey),
            };
            let mask = u64::from_str_radix(mask, 16)
                .map_err(|_| NormalizedTilingSolutionError::InvalidCanonicalKey)?;
            parsed.push(PiecePlacementMask::new(piece, mask));
        }
    }
    StandardBoard64TilingIdentity::from_placements(initial_board_mask, parsed)
}

/// Allocation-free canonical identity for the standard tetromino Board64 fast path.
///
/// Piece codes are packed separately from masks, so all 64 occupancy bits remain
/// available. The identity is suitable for exact hash-table confirmation; hashes
/// are never used as the equality authority.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct StandardBoard64TilingIdentity {
    initial_board_mask: u64,
    placement_masks: [u64; STANDARD_BOARD64_TILING_MAX_PLACEMENTS],
    packed_piece_codes: u64,
    placement_count: u8,
}

impl StandardBoard64TilingIdentity {
    /// Validates a canonical Board64 key and returns the identity from that
    /// same parse. Callers that need its geometry do not have to construct a
    /// string key and then parse it again. CTK2 and noncanonical spellings are
    /// rejected instead of being normalized or narrowed to Board64.
    pub fn parse_canonical(value: &str) -> Result<Self, NormalizedTilingSolutionError> {
        parse_canonical_standard_board64_identity(value).map(|(identity, _)| identity)
    }

    pub fn from_placements(
        initial_board_mask: u64,
        placements: impl IntoIterator<Item = PiecePlacementMask>,
    ) -> Result<Self, NormalizedTilingSolutionError> {
        let mut masks = [0_u64; STANDARD_BOARD64_TILING_MAX_PLACEMENTS];
        let mut pieces = [0_u8; STANDARD_BOARD64_TILING_MAX_PLACEMENTS];
        let mut placement_count = 0_usize;
        let mut occupied = initial_board_mask;

        for placement in placements {
            if placement_count == STANDARD_BOARD64_TILING_MAX_PLACEMENTS {
                return Err(NormalizedTilingSolutionError::TooManyPlacements {
                    count: placement_count + 1,
                    capacity: STANDARD_BOARD64_TILING_MAX_PLACEMENTS,
                });
            }
            let mask = placement.cells_mask();
            if mask == 0 {
                return Err(NormalizedTilingSolutionError::EmptyPlacementMask);
            }
            if mask.count_ones() != 4 {
                return Err(NormalizedTilingSolutionError::PlacementAreaNotFour {
                    piece: placement.piece(),
                    area: mask.count_ones(),
                });
            }
            if occupied & mask != 0 {
                return Err(NormalizedTilingSolutionError::OverlappingPlacement {
                    piece: placement.piece(),
                });
            }
            occupied |= mask;

            let piece = piece_sort_key(placement.piece());
            let mut insertion = placement_count;
            while insertion > 0 && (pieces[insertion - 1], masks[insertion - 1]) > (piece, mask) {
                pieces[insertion] = pieces[insertion - 1];
                masks[insertion] = masks[insertion - 1];
                insertion -= 1;
            }
            pieces[insertion] = piece;
            masks[insertion] = mask;
            placement_count += 1;
        }

        let mut packed_piece_codes = 0_u64;
        for (index, piece) in pieces[..placement_count].iter().copied().enumerate() {
            packed_piece_codes |= u64::from(piece) << (index * 3);
        }
        Ok(Self {
            initial_board_mask,
            placement_masks: masks,
            packed_piece_codes,
            placement_count: placement_count as u8,
        })
    }

    pub const fn placement_count(self) -> usize {
        self.placement_count as usize
    }

    pub const fn initial_board_mask(self) -> u64 {
        self.initial_board_mask
    }

    pub const fn packed_piece_codes(self) -> u64 {
        self.packed_piece_codes
    }

    pub fn placement_masks(&self) -> &[u64] {
        &self.placement_masks[..self.placement_count()]
    }

    pub fn placement(self, index: usize) -> Option<PiecePlacementMask> {
        (index < self.placement_count()).then(|| {
            PiecePlacementMask::new(
                piece_from_sort_key(self.piece_code(index)),
                self.placement_masks[index],
            )
        })
    }

    pub fn from_compact_parts(
        initial_board_mask: u64,
        packed_piece_codes: u64,
        placement_masks: &[u64],
    ) -> Result<Self, NormalizedTilingSolutionError> {
        if placement_masks.len() > STANDARD_BOARD64_TILING_MAX_PLACEMENTS {
            return Err(NormalizedTilingSolutionError::TooManyPlacements {
                count: placement_masks.len(),
                capacity: STANDARD_BOARD64_TILING_MAX_PLACEMENTS,
            });
        }
        let mut pieces = [PieceKind::I; STANDARD_BOARD64_TILING_MAX_PLACEMENTS];
        for (index, piece) in pieces.iter_mut().enumerate().take(placement_masks.len()) {
            let piece_code = ((packed_piece_codes >> (index * 3)) & 0x7) as u8;
            if piece_code > 6 {
                return Err(NormalizedTilingSolutionError::InvalidCanonicalKey);
            }
            *piece = piece_from_sort_key(piece_code);
        }
        let placements = placement_masks
            .iter()
            .copied()
            .zip(pieces)
            .map(|(mask, piece)| PiecePlacementMask::new(piece, mask));
        let identity = Self::from_placements(initial_board_mask, placements)?;
        if identity.packed_piece_codes != packed_piece_codes {
            return Err(NormalizedTilingSolutionError::InvalidCanonicalKey);
        }
        Ok(identity)
    }

    /// Hash-table accelerator for the exact identity. Equality must still compare
    /// the complete identity because collisions are never authoritative.
    pub fn bucket_hash(self) -> u64 {
        let mut hasher = StableFnv64::default();
        hasher.write(&self.initial_board_mask.to_le_bytes());
        hasher.write(&[self.placement_count]);
        hasher.write(&self.packed_piece_codes.to_le_bytes());
        for mask in &self.placement_masks[..self.placement_count()] {
            hasher.write(&mask.to_le_bytes());
        }
        hasher.finish()
    }

    fn canonical_string(self) -> String {
        const HEADER_BYTES: usize = "ctk1|initial=".len() + 16 + "|placements=".len();
        const PLACEMENT_BYTES: usize = 1 + 1 + 16; // ASCII piece, colon, u64 hex.
        let placements = self.placement_count();
        let bytes = HEADER_BYTES + placements * PLACEMENT_BYTES + placements.saturating_sub(1);
        let mut output = String::with_capacity(bytes);
        self.write_canonical(&mut output)
            .expect("writing to String cannot fail");
        output
    }

    /// Writes the canonical key without allocating an intermediate `String`.
    ///
    /// Bounded transports use this seam to count and serialize one page under
    /// their own memory authority while this domain type remains the sole
    /// owner of the canonical key format.
    pub fn write_canonical(self, output: &mut impl fmt::Write) -> fmt::Result {
        output.write_str("ctk1|initial=")?;
        write_mask(output, self.initial_board_mask)?;
        output.write_str("|placements=")?;
        for index in 0..self.placement_count() {
            if index != 0 {
                output.write_char(',')?;
            }
            output.write_char(piece_from_sort_key(self.piece_code(index)).as_ascii())?;
            output.write_char(':')?;
            write_mask(output, self.placement_masks[index])?;
        }
        Ok(())
    }

    const fn piece_code(self, index: usize) -> u8 {
        ((self.packed_piece_codes >> (index * 3)) & 0x7) as u8
    }
}

impl Ord for StandardBoard64TilingIdentity {
    fn cmp(&self, other: &Self) -> Ordering {
        self.initial_board_mask
            .cmp(&other.initial_board_mask)
            .then_with(|| {
                let shared = self.placement_count().min(other.placement_count());
                for index in 0..shared {
                    let piece_order = piece_from_sort_key(self.piece_code(index))
                        .as_ascii()
                        .cmp(&piece_from_sort_key(other.piece_code(index)).as_ascii());
                    if piece_order != Ordering::Equal {
                        return piece_order;
                    }
                    let mask_order = self.placement_masks[index].cmp(&other.placement_masks[index]);
                    if mask_order != Ordering::Equal {
                        return mask_order;
                    }
                }
                self.placement_count.cmp(&other.placement_count)
            })
    }
}

impl PartialOrd for StandardBoard64TilingIdentity {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for NormalizedTilingSolutionKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NormalizedTilingSolutionSet {
    keys: Vec<NormalizedTilingSolutionKey>,
    hash: String,
}

impl NormalizedTilingSolutionSet {
    pub fn new(keys: impl IntoIterator<Item = NormalizedTilingSolutionKey>) -> Self {
        let mut keys = keys.into_iter().collect::<Vec<_>>();
        keys.sort_unstable();
        keys.dedup();
        let hash = stable_solution_set_hash(&keys);
        Self { keys, hash }
    }

    pub fn keys(&self) -> &[NormalizedTilingSolutionKey] {
        &self.keys
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NormalizedTilingSolutionError {
    InvalidCanonicalKey,
    EmptyPlacementMask,
    PlacementAreaNotFour { piece: PieceKind, area: u32 },
    OverlappingPlacement { piece: PieceKind },
    TooManyPlacements { count: usize, capacity: usize },
}

fn stable_solution_set_hash(keys: &[NormalizedTilingSolutionKey]) -> String {
    let mut hasher = NormalizedTilingSolutionSetHasher::default();
    for key in keys {
        hasher.update_canonical_key(key);
    }
    hasher.finish()
}

pub fn normalized_tiling_solution_set_hash_from_sorted_standard_board64_identities(
    identities: &[StandardBoard64TilingIdentity],
) -> String {
    normalized_tiling_solution_set_hash_from_sorted_standard_board64_identity_iter(
        identities.iter().copied(),
    )
}

pub fn normalized_tiling_solution_set_hash_from_sorted_standard_board64_identity_iter(
    identities: impl IntoIterator<Item = StandardBoard64TilingIdentity>,
) -> String {
    hash_sorted_identities(identities).finish()
}

/// Same canonical bytes as the identity stream, with the key-set audit
/// namespace. Keep the pre-filter audit independent of retained CTK1 text.
pub fn normalized_tiling_solution_key_set_hash_from_sorted_standard_board64_identities(
    identities: &[StandardBoard64TilingIdentity],
) -> String {
    let hash = hash_sorted_identities(identities.iter().copied());
    format!("ctks1:{:016x}", hash.hasher.finish())
}

fn hash_sorted_identities(
    identities: impl IntoIterator<Item = StandardBoard64TilingIdentity>,
) -> NormalizedTilingSolutionSetHasher {
    let mut hasher = NormalizedTilingSolutionSetHasher::default();
    for identity in identities {
        hasher.update_canonical_placements(
            identity.initial_board_mask(),
            (0..identity.placement_count()).map(|index| {
                identity
                    .placement(index)
                    .expect("placement index is in range")
            }),
        );
    }
    hasher
}

pub fn try_normalized_tiling_solution_set_hash_from_sorted_standard_board64_identity_iter<E>(
    identities: impl IntoIterator<Item = Result<StandardBoard64TilingIdentity, E>>,
) -> Result<String, E> {
    let mut hasher = NormalizedTilingSolutionSetHasher::default();
    for identity in identities {
        let identity = identity?;
        hasher.update_canonical_placements(
            identity.initial_board_mask(),
            (0..identity.placement_count()).map(|index| {
                identity
                    .placement(index)
                    .expect("placement index is in range")
            }),
        );
    }
    Ok(hasher.finish())
}

#[derive(Default)]
pub struct NormalizedTilingSolutionSetHasher {
    hasher: StableFnv64,
}

impl NormalizedTilingSolutionSetHasher {
    /// Updates the set hash with one already-canonical key without retaining
    /// that key or materializing the complete set. Callers remain responsible
    /// for the same strict sorted/deduplicated order used by
    /// `NormalizedTilingSolutionSet::new`.
    pub fn update_canonical_key(&mut self, key: &NormalizedTilingSolutionKey) {
        self.hasher.write(key.as_str().as_bytes());
        self.hasher.write(&[0]);
    }

    /// The four-word codec has already validated this borrowed identity. Do
    /// not allocate an owned key merely to hash a complete extended family.
    pub fn update_extended_canonical_key(&mut self, key: super::ExtendedTilingSolutionKey<'_>) {
        self.hasher.write(key.as_str().as_bytes());
        self.hasher.write(&[0]);
    }

    pub fn begin_canonical_identity(&mut self, initial_board_mask: u64) {
        self.hasher.write(b"ctk1|initial=");
        write_hex_u64(&mut self.hasher, initial_board_mask);
        self.hasher.write(b"|placements=");
    }

    pub fn update_canonical_placement(&mut self, placement: PiecePlacementMask, first: bool) {
        if !first {
            self.hasher.write(b",");
        }
        self.hasher
            .write(&[placement.piece().as_ascii() as u8, b':']);
        write_hex_u64(&mut self.hasher, placement.cells_mask());
    }

    pub fn end_canonical_identity(&mut self) {
        self.hasher.write(&[0]);
    }

    pub fn update_canonical_placements(
        &mut self,
        initial_board_mask: u64,
        placements: impl IntoIterator<Item = PiecePlacementMask>,
    ) {
        self.begin_canonical_identity(initial_board_mask);
        let mut first = true;
        for placement in placements {
            self.update_canonical_placement(placement, first);
            first = false;
        }
        self.end_canonical_identity();
    }

    pub fn try_update_canonical_placements<E>(
        &mut self,
        initial_board_mask: u64,
        placements: impl IntoIterator<Item = Result<PiecePlacementMask, E>>,
    ) -> Result<(), E> {
        self.begin_canonical_identity(initial_board_mask);
        let mut first = true;
        for placement in placements {
            let placement = placement?;
            self.update_canonical_placement(placement, first);
            first = false;
        }
        self.end_canonical_identity();
        Ok(())
    }

    pub fn finish(self) -> String {
        format!("cts1:{:016x}", self.hasher.finish())
    }
}

// Keep the byte spelling shared between incremental hashing and CTK1
// output. A full PC result otherwise invokes the general integer formatter
// for every placement of every solution.
fn write_mask(output: &mut impl fmt::Write, value: u64) -> fmt::Result {
    let bytes = hex_u64(value);
    output.write_str(std::str::from_utf8(&bytes).expect("lowercase ASCII hex"))
}

fn write_hex_u64(hasher: &mut StableFnv64, value: u64) {
    hasher.write(&hex_u64(value));
}

#[inline]
fn hex_u64(value: u64) -> [u8; 16] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut bytes = [0_u8; 16];
    for (index, output) in bytes.iter_mut().enumerate() {
        let shift = (15 - index) * 4;
        *output = HEX[((value >> shift) & 0xf) as usize];
    }
    bytes
}

pub fn normalized_tiling_solution_key_set_hash_from_sorted_strings(keys: &[String]) -> String {
    let mut hasher = StableFnv64::default();
    for key in keys {
        hasher.write(key.as_bytes());
        hasher.write(&[0]);
    }
    format!("ctks1:{:016x}", hasher.finish())
}

const fn piece_sort_key(piece: PieceKind) -> u8 {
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

const fn piece_from_sort_key(key: u8) -> PieceKind {
    match key {
        0 => PieceKind::I,
        1 => PieceKind::O,
        2 => PieceKind::T,
        3 => PieceKind::S,
        4 => PieceKind::Z,
        5 => PieceKind::J,
        6 => PieceKind::L,
        _ => unreachable!(),
    }
}

#[derive(Default)]
struct StableFnv64(u64);

impl Hasher for StableFnv64 {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        if self.0 == 0 {
            self.0 = 0xcbf2_9ce4_8422_2325;
        }
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

#[cfg(test)]
mod incremental_hasher_tests {
    use super::*;

    fn key(
        initial_board_mask: u64,
        placements: impl IntoIterator<Item = PiecePlacementMask>,
    ) -> NormalizedTilingSolutionKey {
        NormalizedTilingSolutionKey::from_placements(initial_board_mask, placements)
            .expect("valid normalized key")
    }

    #[test]
    fn board64_canonical_key_consumes_original_buffer_at_fixed_format_lengths() {
        let pieces = PieceKind::STANDARD_TETROMINOES;
        for (initial, count, expected_len) in [
            (u64::MAX, 0, 41),
            (1_u64 << 63, 1, 59),
            (1_u64 << 63, 10, 230),
            (0, STANDARD_BOARD64_TILING_MAX_PLACEMENTS, 344),
        ] {
            let identity = StandardBoard64TilingIdentity::from_placements(
                initial,
                (0..count).map(|index| {
                    PiecePlacementMask::new(pieces[index % pieces.len()], 0xf_u64 << (index * 4))
                }),
            )
            .expect("all placement areas are four and disjoint");
            let key = NormalizedTilingSolutionKey::from_standard_board64_identity(identity);
            assert_eq!(key.as_str().len(), expected_len);
            let placements = (0..count)
                .map(|i| {
                    let p = identity.placement(i).unwrap();
                    format!("{}:{:016x}", p.piece().as_ascii(), p.cells_mask())
                })
                .collect::<Vec<_>>()
                .join(",");
            assert_eq!(
                key.as_str(),
                format!("ctk1|initial={initial:016x}|placements={placements}")
            );
            let buffer = key.as_str().as_ptr();
            let encoded = key.into_string();
            assert_eq!(encoded.as_ptr(), buffer);
            assert_eq!(
                NormalizedTilingSolutionKey::parse_canonical(&encoded)
                    .and_then(|key| key.standard_board64_identity())
                    .expect("canonical key round trip"),
                identity,
            );
            assert_eq!(
                StandardBoard64TilingIdentity::parse_canonical(&encoded)
                    .expect("direct canonical identity round trip"),
                identity,
            );
        }
    }

    #[test]
    fn direct_board64_parse_rejects_noncanonical_and_invalid_geometry() {
        for value in [
            "ctk1|initial=000000000000000A|placements=",
            "ctk1|initial=+000000000000000|placements=",
            "ctk1|initial=000000000000000|placements=",
            "ctk1|initial=0000000000000000|placements=I:000000000000000F",
            "ctk1|initial=0000000000000000|placements=i:000000000000000f",
            "ctk1|initial=0000000000000000|placements=O:00000000000000f0,I:000000000000000f",
            "ctk1|initial=0000000000000000|placements=I:00000000000000f0,I:000000000000000f",
            "ctk1|initial=0000000000000001|placements=I:000000000000000f",
            "ctk1|initial=0000000000000000|placements=I:000000000000000f,O:000000000000000f",
            "ctk1|initial=0000000000000000|placements=I:0000000000000000",
            "ctk1|initial=0000000000000000|placements=I:0000000000000007",
            "ctk1|initial=0000000000000000|placements=I:000000000000000f,",
        ] {
            assert!(
                NormalizedTilingSolutionKey::parse_canonical(value).is_err(),
                "string key accepted {value}"
            );
            assert!(
                StandardBoard64TilingIdentity::parse_canonical(value).is_err(),
                "direct identity accepted {value}"
            );
        }

        let extended = "ctk2|height=24|initial=0000800000000000000000000000000000000000000000000000000000000000|placements=";
        assert!(NormalizedTilingSolutionKey::parse_canonical(extended).is_ok());
        assert!(StandardBoard64TilingIdentity::parse_canonical(extended).is_err());
    }

    #[test]
    fn incremental_canonical_keys_match_constructor_order_dedup_and_hash_fieldwise() {
        let first = key(0, []);
        let second = key(0, [PiecePlacementMask::new(PieceKind::I, 0x0f)]);
        let third = key(0x0f, [PiecePlacementMask::new(PieceKind::O, 0xf0)]);
        let constructed = NormalizedTilingSolutionSet::new([
            third.clone(),
            first.clone(),
            second.clone(),
            second.clone(),
        ]);

        assert_eq!(constructed.keys(), [first, second, third].as_slice());
        assert_eq!(constructed.len(), 3);
        assert!(!constructed.is_empty());

        let mut incremental = NormalizedTilingSolutionSetHasher::default();
        for canonical_key in constructed.keys() {
            incremental.update_canonical_key(canonical_key);
        }
        assert_eq!(incremental.finish(), constructed.hash());

        let empty = NormalizedTilingSolutionSet::new([]);
        assert!(empty.keys().is_empty());
        assert_eq!(
            NormalizedTilingSolutionSetHasher::default().finish(),
            empty.hash()
        );
    }
}
