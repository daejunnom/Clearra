// SRP rationale: this module has one behavior-level change reason: compiling and evaluating
// conservative additive projections of the exact ILC Geometry row catalog.
use std::collections::{HashMap, HashSet};

use clearra_core_domain::piece::piece_kind::PieceKind;

use super::{
    catalog::SkeletonRow, extended_board::ExtendedBoard,
    extended_inverse_catalog::ExtendedSkeletonRow, geometry::TargetGroup, mix_digest, piece_index,
};

const MAX_REACHABLE_PROJECTIONS: usize = 262_144;
const MAX_ADAPTIVE_PROJECTION_COMBINATIONS: usize = 16_384;
const CHECKER_OFFSET: i8 = 32;
const MAX_EXACT_CHECKER_PIECES: u16 = 16;

#[derive(Clone, Debug)]
pub(super) struct ProjectionCatalog {
    width: u8,
    height: u8,
    bits_per_column: u8,
    column_value_mask: u64,
    first_column: u64,
    checker_even: u64,
    column_capacity_floor: Option<[u8; 7]>,
    piece_options: [Vec<u64>; 7],
    piece_minimum: [Vec<u8>; 7],
    piece_maximum: [Vec<u8>; 7],
    piece_checker_options: [u8; 7],
    piece_column_mod_four_options: [u8; 7],
    piece_column_checker_options: [u32; 7],
    standard_checker_rule_certified: bool,
    identity_digest: u64,
}

#[derive(Debug)]
enum ProjectionCacheEntry {
    Complete {
        signatures: Box<[u64]>,
        checker_domain: u128,
    },
    Unavailable,
}

#[derive(Debug, Default)]
pub(super) struct ProjectionReachabilityCache {
    entries: HashMap<u64, ProjectionCacheEntry>,
}

#[derive(Clone, Copy)]
struct ProjectedRow {
    piece: PieceKind,
    signature: u64,
    checker_delta: i8,
    column_mod_four_residue: u8,
    columns: [u8; 10],
}

#[derive(Clone, Copy)]
struct ResidualProjection {
    signature: u64,
    checker_delta: i8,
    column_mod_four_residue: u8,
}

impl ProjectionCatalog {
    pub fn compile(width: u8, height: u8, rows: &[SkeletonRow]) -> Option<Self> {
        let mut projected_rows = Vec::new();
        projected_rows.try_reserve_exact(rows.len()).ok()?;
        for row in rows {
            let mut columns = [0_u8; 10];
            let mut checker_delta = 0_i8;
            let mut column_mod_four_residue = 0_u8;
            let mut cells = row.cells;
            while cells != 0 {
                let cell = cells.trailing_zeros() as u8;
                cells &= cells - 1;
                let x = cell % width;
                let y = cell / width;
                columns[x as usize] += 1;
                checker_delta += if (x + y).is_multiple_of(2) { 1 } else { -1 };
                column_mod_four_residue = (column_mod_four_residue + x) & 3;
            }
            projected_rows.push(ProjectedRow {
                piece: row.piece,
                signature: pack_cells(width, projection_bits(height), row.cells),
                checker_delta,
                column_mod_four_residue,
                columns,
            });
        }
        Self::compile_projected(width, height, &projected_rows)
    }

    pub fn compile_extended(width: u8, height: u8, rows: &[ExtendedSkeletonRow]) -> Option<Self> {
        let mut projected_rows = Vec::new();
        projected_rows.try_reserve_exact(rows.len()).ok()?;
        for row in rows {
            let mut columns = [0_u8; 10];
            let mut checker_delta = 0_i8;
            let mut column_mod_four_residue = 0_u8;
            for cell in row.cells.cells() {
                let x = (cell % u16::from(width)) as u8;
                let y = (cell / u16::from(width)) as u8;
                columns[x as usize] += 1;
                checker_delta += if (x + y).is_multiple_of(2) { 1 } else { -1 };
                column_mod_four_residue = (column_mod_four_residue + x) & 3;
            }
            projected_rows.push(ProjectedRow {
                piece: row.piece,
                signature: pack_extended_cells(width, projection_bits(height), row.cells),
                checker_delta,
                column_mod_four_residue,
                columns,
            });
        }
        Self::compile_projected(width, height, &projected_rows)
    }

    fn compile_projected(width: u8, height: u8, rows: &[ProjectedRow]) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let bits_per_column = projection_bits(height);
        if usize::from(width) * usize::from(bits_per_column) > u64::BITS as usize {
            return None;
        }
        let column_value_mask = (1_u64 << bits_per_column) - 1;
        let mut row_signatures = Vec::new();
        row_signatures.try_reserve_exact(rows.len()).ok()?;
        let mut piece_options: [Vec<u64>; 7] = core::array::from_fn(|_| Vec::new());
        let mut piece_option_counts = [0_usize; 7];
        for row in rows {
            piece_option_counts[piece_index(row.piece)] =
                piece_option_counts[piece_index(row.piece)].checked_add(1)?;
        }
        for (options, count) in piece_options.iter_mut().zip(piece_option_counts) {
            options.try_reserve_exact(count).ok()?;
        }
        let mut piece_minimum: [Vec<u8>; 7] =
            core::array::from_fn(|_| vec![u8::MAX; width as usize]);
        let mut piece_maximum: [Vec<u8>; 7] = core::array::from_fn(|_| vec![0; width as usize]);
        let mut piece_checker_options = [0_u8; 7];
        let mut piece_column_mod_four_options = [0_u8; 7];
        let mut piece_column_checker_options = [0_u32; 7];

        for row in rows {
            let signature = row.signature;
            row_signatures.push(row.signature);
            let piece = piece_index(row.piece);
            piece_options[piece].push(signature);
            for x in 0..width as usize {
                piece_minimum[piece][x] = piece_minimum[piece][x].min(row.columns[x]);
                piece_maximum[piece][x] = piece_maximum[piece][x].max(row.columns[x]);
            }
            let checker_index = row.checker_delta.div_euclid(2) + 2;
            if (0..5).contains(&checker_index) {
                piece_checker_options[piece] |= 1_u8 << checker_index;
                let joint_index = u32::from(row.column_mod_four_residue) * 5
                    + u32::try_from(checker_index).ok()?;
                piece_column_checker_options[piece] |= 1_u32 << joint_index;
            }
            piece_column_mod_four_options[piece] |= 1_u8 << row.column_mod_four_residue;
        }
        for options in &mut piece_options {
            options.sort_unstable();
            options.dedup();
        }
        for minimums in &mut piece_minimum {
            for minimum in minimums {
                if *minimum == u8::MAX {
                    *minimum = 0;
                }
            }
        }

        let mut identity_digest = mix_digest(0, u64::from(width));
        identity_digest = mix_digest(identity_digest, u64::from(height));
        identity_digest = mix_digest(identity_digest, u64::from(bits_per_column));
        for (row_id, signature) in row_signatures.iter().copied().enumerate() {
            identity_digest = mix_digest(identity_digest, row_id as u64);
            identity_digest = mix_digest(identity_digest, signature);
        }
        for (piece, options) in piece_options.iter().enumerate() {
            identity_digest = mix_digest(identity_digest, piece as u64);
            identity_digest = mix_digest(identity_digest, u64::from(piece_checker_options[piece]));
            for option in options {
                identity_digest = mix_digest(identity_digest, *option);
            }
        }

        let standard_checker_rule_certified =
            piece_checker_options
                .iter()
                .enumerate()
                .all(|(piece, options)| {
                    if piece == 2 {
                        *options & !((1_u8 << 1) | (1_u8 << 3)) == 0
                    } else {
                        *options & !(1_u8 << 2) == 0
                    }
                });

        let mut first_column = 0_u64;
        let mut checker_even = 0_u64;
        for cell in 0..64_u8 {
            let x = cell % width;
            let y = cell / width;
            if x == 0 {
                first_column |= 1_u64 << cell;
            }
            if (x + y).is_multiple_of(2) {
                checker_even |= 1_u64 << cell;
            }
        }
        let column_capacity_floor = piece_minimum.iter().flatten().all(|&n| n == 0).then(|| {
            core::array::from_fn(|piece| piece_maximum[piece].iter().copied().min().unwrap_or(0))
        });
        Some(Self {
            width,
            height,
            bits_per_column,
            column_value_mask,
            first_column,
            checker_even,
            column_capacity_floor,
            piece_options,
            piece_minimum,
            piece_maximum,
            piece_checker_options,
            piece_column_mod_four_options,
            piece_column_checker_options,
            standard_checker_rule_certified,
            identity_digest,
        })
    }

    #[inline]
    fn residual_residues(&self, cells: u64) -> (i8, u8) {
        let checker = (cells & self.checker_even).count_ones() as i8
            - (cells & !self.checker_even).count_ones() as i8;
        // x mod 4 needs only bits 0 and 1 of x. Replicate the two
        // width-bit row patterns at the starts of all rows. The copies
        // are disjoint, so the multiplication has no carries between
        // rows and wrapping discards only cells above the board.
        let row = u64::MAX >> (64 - self.width);
        let ones = self.first_column.wrapping_mul(row & 0xaaaa_aaaa_aaaa_aaaa);
        let twos = self.first_column.wrapping_mul(row & 0xcccc_cccc_cccc_cccc);
        let residue = (cells & ones).count_ones() + 2 * (cells & twos).count_ones();
        (checker, (residue & 3) as u8)
    }

    fn column_signature(&self, cells: u64) -> u64 {
        let mut signature = 0;
        for x in 0..self.width {
            let count = (cells & (self.first_column << x)).count_ones();
            signature += u64::from(count) << (x * self.bits_per_column);
        }
        signature
    }

    fn project_residual(&self, cells: u64) -> ResidualProjection {
        let (checker_delta, column_mod_four_residue) = self.residual_residues(cells);
        ResidualProjection {
            signature: self.column_signature(cells),
            checker_delta,
            column_mod_four_residue,
        }
    }

    fn project_extended_residual(&self, cells: ExtendedBoard) -> ResidualProjection {
        let mut signature = 0_u64;
        let mut checker_delta = 0_i8;
        let mut column_mod_four_residue = 0_u8;
        for cell in cells.cells() {
            let x = (cell % u16::from(self.width)) as u8;
            let y = (cell / u16::from(self.width)) as u8;
            signature += 1_u64 << (usize::from(x) * usize::from(self.bits_per_column));
            checker_delta += if (x + y).is_multiple_of(2) { 1 } else { -1 };
            column_mod_four_residue = (column_mod_four_residue + x) & 3;
        }
        ResidualProjection {
            signature,
            checker_delta,
            column_mod_four_residue,
        }
    }

    pub const fn identity_digest(&self) -> u64 {
        self.identity_digest
    }

    #[cfg(test)]
    pub const fn standard_checker_rule_certified(&self) -> bool {
        self.standard_checker_rule_certified
    }

    pub fn retained_bytes(&self) -> usize {
        self.piece_options
            .iter()
            .map(|options| options.capacity() * core::mem::size_of::<u64>())
            .sum::<usize>()
            + self
                .piece_minimum
                .iter()
                .chain(&self.piece_maximum)
                .map(|values| values.capacity() * core::mem::size_of::<u8>())
                .sum::<usize>()
    }

    /// Conservative peak while the projected-row scratch, signature scratch,
    /// and retained per-piece option arrays coexist. All counts are checked;
    /// the bound intentionally includes pre-dedup option slots.
    pub fn checked_compile_peak_upper_bound(row_count: usize, width: u8) -> Option<u128> {
        let row_count = row_count as u128;
        row_count
            .checked_mul(core::mem::size_of::<ProjectedRow>() as u128)?
            .checked_add(row_count.checked_mul(core::mem::size_of::<u64>() as u128)?)?
            .checked_add(row_count.checked_mul(core::mem::size_of::<u64>() as u128)?)?
            .checked_add(
                u128::from(width)
                    .checked_mul(14)?
                    .checked_mul(core::mem::size_of::<u8>() as u128)?,
            )
    }

    fn cheap_bounds_allow(&self, counts: [u8; 7], signature: impl FnOnce() -> u64) -> bool {
        // With every minimum zero, a lower bound on the upper capacity
        // covering the entire height proves every actual column fits.
        if let Some(floor) = self.column_capacity_floor {
            let capacity = counts
                .iter()
                .zip(floor)
                .map(|(&n, f)| u16::from(n) * u16::from(f))
                .sum::<u16>();
            if capacity >= u16::from(self.height) {
                return true;
            }
        }
        let demand = signature();
        for x in 0..self.width as usize {
            let requested =
                ((demand >> (x * self.bits_per_column as usize)) & self.column_value_mask) as u16;
            let mut minimum = 0_u16;
            let mut maximum = 0_u16;
            for (piece, count) in counts.iter().copied().enumerate() {
                minimum += u16::from(count) * u16::from(self.piece_minimum[piece][x]);
                maximum += u16::from(count) * u16::from(self.piece_maximum[piece][x]);
            }
            if requested < minimum || requested > maximum {
                return false;
            }
        }
        true
    }

    /// Returns every reachable value of `sum(x) mod 4` for the remaining
    /// piece multiset. On a tetromino-aligned residual, its low bit is exactly
    /// the vertical-parity projection, so that rule is intentionally not
    /// computed a second time.
    fn column_mod_four_domain(&self, counts: [u8; 7]) -> u8 {
        let mut domain = 1_u8;
        for (piece, count) in counts.into_iter().enumerate() {
            for _ in 0..count {
                domain = convolve_mod_four(domain, self.piece_column_mod_four_options[piece]);
                if domain == 0 {
                    return 0;
                }
                if domain == 0b1111 {
                    return domain;
                }
            }
        }
        domain
    }

    /// Computes the exact additive `(sum(x) mod 4, checker delta / 2)`
    /// domain of the remaining piece multiset over this catalog's rows.
    ///
    /// This is an over-approximation of tilings because row choices are
    /// convolved without requiring them to be spatially disjoint. It is still
    /// a necessary condition: every valid completion chooses one catalog row
    /// for every remaining piece, so its pair must occur in this domain. The
    /// joint state is strictly at least as strong as intersecting the two
    /// marginal domains because it preserves correlations between residues.
    /// Six-line, ten-wide PC targets need at most fifteen tetrominoes. The
    /// sixteenth slot is retained for the compact-board boundary; larger
    /// extended searches fail open to the independent modulo-four filter.
    fn column_checker_domain(&self, counts: [u8; 7]) -> Option<[u128; 4]> {
        let piece_count = counts
            .iter()
            .try_fold(0_u16, |sum, count| sum.checked_add(u16::from(*count)))?;
        if piece_count > MAX_EXACT_CHECKER_PIECES || !self.standard_checker_rule_certified {
            return None;
        }

        // In a certified standard catalog only T (piece index 2) can change
        // checker imbalance. Fold all non-T M4 options with the four-bit fast
        // path, then retain the T residue/sign correlation in the joint state.
        // This avoids paying a 20-state convolution for the common non-T rows.
        let mut neutral_mod_four_domain = 1_u8;
        for (piece, count) in counts.into_iter().enumerate() {
            if piece == 2 {
                continue;
            }
            for _ in 0..count {
                neutral_mod_four_domain = convolve_mod_four(
                    neutral_mod_four_domain,
                    self.piece_column_mod_four_options[piece],
                );
            }
        }

        let mut t_domain = [0_u128; 4];
        t_domain[0] = 1_u128 << CHECKER_OFFSET;
        for _ in 0..counts[2] {
            t_domain = convolve_column_checker(t_domain, self.piece_column_checker_options[2]);
        }
        let mut domain = [0_u128; 4];
        for neutral_residue in 0..4_u8 {
            if neutral_mod_four_domain & (1_u8 << neutral_residue) == 0 {
                continue;
            }
            for t_residue in 0..4_u8 {
                domain[usize::from((neutral_residue + t_residue) & 3)] |=
                    t_domain[usize::from(t_residue)];
            }
        }
        Some(domain)
    }

    fn cheap_counts_may_match(&self, counts: [u8; 7], demand: ResidualProjection) -> bool {
        self.cheap_counts_with_signature(
            counts,
            demand.checker_delta,
            demand.column_mod_four_residue,
            || demand.signature,
        )
    }

    #[inline]
    fn cheap_counts_with_signature(
        &self,
        counts: [u8; 7],
        checker_delta: i8,
        column_mod_four_residue: u8,
        signature: impl FnOnce() -> u64,
    ) -> bool {
        if crate::search_prune_policy::additive_parity_enabled() {
            if checker_delta % 2 != 0 {
                return false;
            }
            if let Some(domain) = self.column_checker_domain(counts) {
                let checker_bit = i16::from(checker_delta.div_euclid(2) + CHECKER_OFFSET);
                if !(0..128).contains(&checker_bit)
                    || domain[usize::from(column_mod_four_residue)] & (1_u128 << checker_bit as u32)
                        == 0
                {
                    return false;
                }
            } else if self.column_mod_four_domain(counts) & (1_u8 << column_mod_four_residue) == 0 {
                return false;
            }
        }
        self.cheap_bounds_allow(counts, signature)
    }

    fn add_projection(&self, left: u64, right: u64) -> Option<u64> {
        let mut result = 0_u64;
        for x in 0..self.width as usize {
            let shift = x * self.bits_per_column as usize;
            let value = ((left >> shift) & self.column_value_mask)
                + ((right >> shift) & self.column_value_mask);
            if value > u64::from(self.height) {
                return None;
            }
            result |= value << shift;
        }
        Some(result)
    }

    fn checker_domain(&self, counts: [u8; 7]) -> u128 {
        let mut domain = 1_u128 << CHECKER_OFFSET;
        for (piece, count) in counts.into_iter().enumerate() {
            for _ in 0..count {
                let mut next = 0_u128;
                let options = self.piece_checker_options[piece];
                for option_index in 0..5_i8 {
                    if options & (1_u8 << option_index) == 0 {
                        continue;
                    }
                    let delta = option_index - 2;
                    next |= if delta >= 0 {
                        domain.checked_shl(delta as u32).unwrap_or(0)
                    } else {
                        domain.checked_shr((-delta) as u32).unwrap_or(0)
                    };
                }
                domain = next;
            }
        }
        domain
    }

    fn exact_projection_is_budgeted(&self, counts: [u8; 7]) -> bool {
        let mut combinations = 1_usize;
        for (piece, count) in counts.into_iter().enumerate() {
            for _ in 0..count {
                combinations = combinations.saturating_mul(self.piece_options[piece].len());
                if combinations > MAX_ADAPTIVE_PROJECTION_COMBINATIONS {
                    return false;
                }
            }
        }
        true
    }
}

impl ProjectionReachabilityCache {
    /// Upper bound for one extended adaptive evaluation's new cache entries
    /// and the coexisting current/next projection sets. The existing adaptive
    /// combination ceiling bounds each set; this is not measured peak memory.
    pub fn checked_extended_future_bytes(
        &self,
        catalog: &ProjectionCatalog,
        targets: &[[u8; 7]],
        used_counts: [u8; 7],
    ) -> Option<u128> {
        let mut future = 0_u128;
        let mut new_entries = 0_usize;
        for target in targets.iter().copied() {
            if !counts_dominate(target, used_counts) {
                continue;
            }
            let counts = core::array::from_fn(|piece| target[piece] - used_counts[piece]);
            if self.entries.contains_key(&pack_projection_counts(counts))
                || !catalog.exact_projection_is_budgeted(counts)
            {
                continue;
            }
            let mut combinations = 1_u128;
            for (piece, count) in counts.into_iter().enumerate() {
                for _ in 0..count {
                    combinations =
                        combinations.checked_mul(catalog.piece_options[piece].len() as u128)?;
                }
            }
            // Hash-table control/slack, both convolution sets, collected Vec,
            // boxed final signatures, and table growth can coexist transiently.
            future = future.checked_add(combinations.checked_mul(128)?.checked_add(64)?)?;
            new_entries = new_entries.checked_add(1)?;
        }
        if new_entries != 0 {
            let projected_entries = self.entries.len().checked_add(new_entries)?;
            future = future.checked_add((projected_entries as u128).checked_mul(
                (4 * (core::mem::size_of::<u64>()
                    + core::mem::size_of::<ProjectionCacheEntry>()
                    + 1)) as u128,
            )?)?;
        }
        Some(future)
    }

    /// Cheap, allocation-free negative filter shared by ordinary and extended
    /// ILC geometry. It uses the residual target-frame cells and only residue
    /// options compiled from rows that the active catalog can actually emit.
    /// Any valid completion partitions `remaining` into these catalog rows,
    /// and `sum(x) mod 4` is additive across that partition. Consequently line
    /// count, an existing field, kick rules, and temporal skeleton
    /// normalization are already represented by the caller/catalog; the
    /// filter never assumes a blank even-line opening.
    pub fn cheap_residual_impossible(
        catalog: &ProjectionCatalog,
        targets: &[TargetGroup],
        used_counts: [u8; 7],
        remaining: u64,
    ) -> bool {
        let (checker_delta, residue) = catalog.residual_residues(remaining);
        // Materialize at most once for all compatible inventories, and
        // only if the capacity certificate needs explicit column demand.
        let mut signature = None;
        if crate::search_prune_policy::additive_parity_enabled() && checker_delta % 2 != 0 {
            return true;
        }
        let mut saw_target = false;
        for target in targets {
            let counts = target.key.counts();
            if !counts_dominate(counts, used_counts) {
                continue;
            }
            saw_target = true;
            let residual_counts = core::array::from_fn(|piece| counts[piece] - used_counts[piece]);
            if catalog.cheap_counts_with_signature(residual_counts, checker_delta, residue, || {
                *signature.get_or_insert_with(|| catalog.column_signature(remaining))
            }) {
                return false;
            }
        }
        saw_target
    }

    pub fn extended_cheap_residual_impossible(
        catalog: &ProjectionCatalog,
        targets: &[[u8; 7]],
        used_counts: [u8; 7],
        remaining: ExtendedBoard,
    ) -> bool {
        let demand = catalog.project_extended_residual(remaining);
        if crate::search_prune_policy::additive_parity_enabled() && demand.checker_delta % 2 != 0 {
            return true;
        }
        let mut saw_target = false;
        for counts in targets.iter().copied() {
            if !counts_dominate(counts, used_counts) {
                continue;
            }
            saw_target = true;
            let residual_counts = core::array::from_fn(|piece| counts[piece] - used_counts[piece]);
            if catalog.cheap_counts_may_match(residual_counts, demand) {
                return false;
            }
        }
        saw_target
    }

    /// Exact column/checker refinement. Callers run the cheap residue filter
    /// first; this method is reserved for nodes admitted to the bounded exact
    /// projection cache.
    pub fn exact_residual_impossible(
        &mut self,
        catalog: &ProjectionCatalog,
        targets: &[TargetGroup],
        used_counts: [u8; 7],
        remaining: u64,
    ) -> bool {
        let demand = catalog.project_residual(remaining);
        let checker_delta = demand.checker_delta;
        if checker_delta % 2 != 0 {
            return true;
        }
        let checker_bit = i16::from(checker_delta.div_euclid(2) + CHECKER_OFFSET);
        if !(0..128).contains(&checker_bit) {
            return true;
        }

        let mut saw_target = false;
        for target in targets {
            let counts = target.key.counts();
            if !counts_dominate(counts, used_counts) {
                continue;
            }
            saw_target = true;
            let residual_counts = core::array::from_fn(|piece| counts[piece] - used_counts[piece]);
            if self.counts_may_match(
                catalog,
                residual_counts,
                demand.signature,
                Some(checker_bit as u32),
            ) {
                return false;
            }
        }
        saw_target
    }

    pub fn extended_exact_residual_impossible(
        &mut self,
        catalog: &ProjectionCatalog,
        targets: &[[u8; 7]],
        used_counts: [u8; 7],
        remaining: ExtendedBoard,
    ) -> bool {
        let demand = catalog.project_extended_residual(remaining);
        let checker_delta = demand.checker_delta;
        if checker_delta % 2 != 0 {
            return true;
        }
        let checker_bit = i16::from(checker_delta.div_euclid(2) + CHECKER_OFFSET);
        let checker_bit = (0..128)
            .contains(&checker_bit)
            .then_some(checker_bit as u32);
        let mut saw_target = false;
        for counts in targets.iter().copied() {
            if !counts_dominate(counts, used_counts) {
                continue;
            }
            saw_target = true;
            let residual_counts = core::array::from_fn(|piece| counts[piece] - used_counts[piece]);
            // The u128 checker domain is centered at 32. Up to 16 tetrominoes,
            // every possible intermediate +/-2 transfer remains representable.
            // Larger residuals still use exact column projection, but checker
            // parity cannot safely authorize a prune because a valid sum may
            // leave this window and return later.
            let exact_checker_domain = residual_counts
                .iter()
                .map(|count| u16::from(*count))
                .sum::<u16>()
                <= MAX_EXACT_CHECKER_PIECES;
            if self.counts_may_match(
                catalog,
                residual_counts,
                demand.signature,
                checker_bit.filter(|_| exact_checker_domain),
            ) {
                return false;
            }
        }
        saw_target
    }

    pub fn retained_bytes(&self) -> usize {
        self.entries.capacity().saturating_mul(8).div_ceil(7)
            * (core::mem::size_of::<(u64, ProjectionCacheEntry)>() + 1)
            + 16
            + self
                .entries
                .values()
                .map(|entry| match entry {
                    ProjectionCacheEntry::Complete { signatures, .. } => {
                        signatures.len() * core::mem::size_of::<u64>()
                    }
                    ProjectionCacheEntry::Unavailable => 0,
                })
                .sum::<usize>()
    }

    fn entry<'a>(
        &'a mut self,
        catalog: &ProjectionCatalog,
        counts: [u8; 7],
    ) -> &'a ProjectionCacheEntry {
        let key = pack_projection_counts(counts);
        self.entries
            .entry(key)
            .or_insert_with(|| compile_reachable_projections(catalog, counts))
    }

    fn counts_may_match(
        &mut self,
        catalog: &ProjectionCatalog,
        counts: [u8; 7],
        demand: u64,
        checker_bit: Option<u32>,
    ) -> bool {
        if !catalog.exact_projection_is_budgeted(counts) {
            return true;
        }
        match self.entry(catalog, counts) {
            ProjectionCacheEntry::Complete {
                signatures,
                checker_domain,
            } => {
                checker_bit.is_none_or(|bit| checker_domain & (1_u128 << bit) != 0)
                    && signatures.binary_search(&demand).is_ok()
            }
            ProjectionCacheEntry::Unavailable => true,
        }
    }
}

fn convolve_mod_four(domain: u8, options: u8) -> u8 {
    let domain = domain & 0b1111;
    (if options & 0b0001 != 0 { domain } else { 0 })
        | (if options & 0b0010 != 0 {
            ((domain << 1) | (domain >> 3)) & 0b1111
        } else {
            0
        })
        | (if options & 0b0100 != 0 {
            ((domain << 2) | (domain >> 2)) & 0b1111
        } else {
            0
        })
        | (if options & 0b1000 != 0 {
            ((domain << 3) | (domain >> 1)) & 0b1111
        } else {
            0
        })
}

fn convolve_column_checker(domain: [u128; 4], options: u32) -> [u128; 4] {
    let mut next = [0_u128; 4];
    let mut options = options;
    while options != 0 {
        let option_index = options.trailing_zeros();
        options &= options - 1;
        let option_residue = option_index / 5;
        let checker_delta = (option_index % 5) as i8 - 2;
        for source_residue in 0..4_u32 {
            let shifted = if checker_delta >= 0 {
                domain[source_residue as usize]
                    .checked_shl(checker_delta as u32)
                    .unwrap_or(0)
            } else {
                domain[source_residue as usize]
                    .checked_shr((-checker_delta) as u32)
                    .unwrap_or(0)
            };
            next[((source_residue + option_residue) & 3) as usize] |= shifted;
        }
    }
    next
}

fn compile_reachable_projections(
    catalog: &ProjectionCatalog,
    counts: [u8; 7],
) -> ProjectionCacheEntry {
    let checker_domain = catalog.checker_domain(counts);
    let mut current = HashSet::new();
    if current.try_reserve(1).is_err() {
        return ProjectionCacheEntry::Unavailable;
    }
    current.insert(0_u64);
    for (piece, count) in counts.into_iter().enumerate() {
        if count != 0 && catalog.piece_options[piece].is_empty() {
            return ProjectionCacheEntry::Complete {
                signatures: Box::new([]),
                checker_domain: 0,
            };
        }
        for _ in 0..count {
            let mut next = HashSet::new();
            let reserve = current
                .len()
                .saturating_mul(catalog.piece_options[piece].len())
                .min(MAX_REACHABLE_PROJECTIONS);
            if next.try_reserve(reserve).is_err() {
                return ProjectionCacheEntry::Unavailable;
            }
            for left in current.iter().copied() {
                for right in catalog.piece_options[piece].iter().copied() {
                    let Some(signature) = catalog.add_projection(left, right) else {
                        continue;
                    };
                    next.insert(signature);
                    if next.len() > MAX_REACHABLE_PROJECTIONS {
                        return ProjectionCacheEntry::Unavailable;
                    }
                }
            }
            current = next;
            if current.is_empty() {
                break;
            }
        }
    }
    let mut signatures = current.into_iter().collect::<Vec<_>>();
    signatures.sort_unstable();
    ProjectionCacheEntry::Complete {
        signatures: signatures.into_boxed_slice(),
        checker_domain,
    }
}

fn pack_cells(width: u8, bits_per_column: u8, mut cells: u64) -> u64 {
    let mut signature = 0_u64;
    while cells != 0 {
        let cell = cells.trailing_zeros() as u8;
        cells &= cells - 1;
        let shift = usize::from(cell % width) * usize::from(bits_per_column);
        signature += 1_u64 << shift;
    }
    signature
}

fn pack_extended_cells(width: u8, bits_per_column: u8, cells: ExtendedBoard) -> u64 {
    let mut signature = 0_u64;
    for cell in cells.cells() {
        let shift = usize::from(cell % u16::from(width)) * usize::from(bits_per_column);
        signature += 1_u64 << shift;
    }
    signature
}

const fn projection_bits(height: u8) -> u8 {
    (u8::BITS - height.leading_zeros()) as u8
}

fn pack_projection_counts(counts: [u8; 7]) -> u64 {
    counts
        .into_iter()
        .enumerate()
        .fold(0_u64, |packed, (piece, count)| {
            packed | (u64::from(count) << (piece * 8))
        })
}

fn counts_dominate(counts: [u8; 7], used_counts: [u8; 7]) -> bool {
    (0..7).all(|piece| counts[piece] >= used_counts[piece])
}

#[cfg(test)]
#[path = "geometry_projection_checker_proof_tests.rs"]
mod checker_proof_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn projected_row(piece: PieceKind, cells: &[(u8, u8)]) -> ProjectedRow {
        let mut columns = [0_u8; 10];
        let mut checker_delta = 0_i8;
        let mut column_mod_four_residue = 0_u8;
        let mut mask = 0_u64;
        for &(x, y) in cells {
            columns[usize::from(x)] += 1;
            checker_delta += if (x + y).is_multiple_of(2) { 1 } else { -1 };
            column_mod_four_residue = (column_mod_four_residue + x) & 3;
            mask |= 1_u64 << (u64::from(y) * 10 + u64::from(x));
        }
        ProjectedRow {
            piece,
            signature: pack_cells(10, projection_bits(6), mask),
            checker_delta,
            column_mod_four_residue,
            columns,
        }
    }

    fn counts(piece: PieceKind, count: u8) -> [u8; 7] {
        let mut counts = [0_u8; 7];
        counts[piece_index(piece)] = count;
        counts
    }

    fn projection_from_signature(
        catalog: &ProjectionCatalog,
        signature: u64,
    ) -> ResidualProjection {
        let mut column_mod_four_residue = 0_u8;
        for x in 0..usize::from(catalog.width) {
            let count = ((signature >> (x * usize::from(catalog.bits_per_column)))
                & catalog.column_value_mask) as u8;
            column_mod_four_residue = (column_mod_four_residue + ((x as u8 & 3) * (count & 3))) & 3;
        }
        ResidualProjection {
            signature,
            checker_delta: 0,
            column_mod_four_residue,
        }
    }

    fn legacy_identity_digest(width: u8, height: u8, rows: &[ProjectedRow]) -> u64 {
        let bits_per_column = projection_bits(height);
        let mut piece_options: [Vec<u64>; 7] = core::array::from_fn(|_| Vec::new());
        let mut piece_checker_options = [0_u8; 7];
        for row in rows {
            let piece = piece_index(row.piece);
            piece_options[piece].push(row.signature);
            let checker_index = row.checker_delta.div_euclid(2) + 2;
            if (0..5).contains(&checker_index) {
                piece_checker_options[piece] |= 1_u8 << checker_index;
            }
        }
        for options in &mut piece_options {
            options.sort_unstable();
            options.dedup();
        }

        let mut digest = mix_digest(0, u64::from(width));
        digest = mix_digest(digest, u64::from(height));
        digest = mix_digest(digest, u64::from(bits_per_column));
        for (row_id, row) in rows.iter().enumerate() {
            digest = mix_digest(digest, row_id as u64);
            digest = mix_digest(digest, row.signature);
        }
        for (piece, options) in piece_options.iter().enumerate() {
            digest = mix_digest(digest, piece as u64);
            digest = mix_digest(digest, u64::from(piece_checker_options[piece]));
            for option in options {
                digest = mix_digest(digest, *option);
            }
        }
        digest
    }

    fn brute_force_column_checker_domain(rows: &[ProjectedRow], counts: [u8; 7]) -> [u128; 4] {
        fn visit(
            rows: &[ProjectedRow],
            copies: &[usize],
            cursor: usize,
            residue: u8,
            checker_units: i8,
            domain: &mut [u128; 4],
        ) {
            if cursor == copies.len() {
                let checker_bit = i16::from(checker_units) + i16::from(CHECKER_OFFSET);
                if (0..128).contains(&checker_bit) {
                    domain[usize::from(residue)] |= 1_u128 << checker_bit as u32;
                }
                return;
            }
            for row in rows
                .iter()
                .filter(|row| piece_index(row.piece) == copies[cursor])
            {
                visit(
                    rows,
                    copies,
                    cursor + 1,
                    (residue + row.column_mod_four_residue) & 3,
                    checker_units + row.checker_delta.div_euclid(2),
                    domain,
                );
            }
        }

        let mut copies = Vec::new();
        for (piece, count) in counts.into_iter().enumerate() {
            copies.extend(core::iter::repeat_n(piece, usize::from(count)));
        }
        let mut domain = [0_u128; 4];
        visit(rows, &copies, 0, 0, 0, &mut domain);
        domain
    }

    fn assert_all_count_vectors_match_brute_force(
        catalog: &ProjectionCatalog,
        rows: &[ProjectedRow],
        counts: &mut [u8; 7],
        piece: usize,
        remaining_budget: u8,
    ) {
        if piece == counts.len() {
            assert_eq!(
                catalog.column_checker_domain(*counts),
                Some(brute_force_column_checker_domain(rows, *counts)),
                "joint domain diverged for {counts:?}"
            );
            return;
        }
        for count in 0..=remaining_budget {
            counts[piece] = count;
            assert_all_count_vectors_match_brute_force(
                catalog,
                rows,
                counts,
                piece + 1,
                remaining_budget - count,
            );
        }
        counts[piece] = 0;
    }

    #[test]
    fn column_mod_four_rejects_a_residual_that_column_bounds_cannot_distinguish() {
        let rows = [
            projected_row(PieceKind::I, &[(0, 0), (0, 1), (2, 0), (2, 1)]),
            projected_row(PieceKind::I, &[(1, 0), (1, 1), (3, 0), (3, 1)]),
        ];
        let catalog = ProjectionCatalog::compile_projected(10, 6, &rows).expect("catalog");
        let demand_cells = 0b1111_u64;
        let demand = catalog.project_residual(demand_cells);

        assert!(catalog.cheap_bounds_allow(counts(PieceKind::I, 1), || demand.signature));
        assert_eq!(
            catalog.column_mod_four_domain(counts(PieceKind::I, 1)),
            0b0001
        );
        assert!(!catalog.cheap_counts_may_match(counts(PieceKind::I, 1), demand));
    }

    #[test]
    fn derived_column_mod_four_options_preserve_the_legacy_catalog_identity() {
        let rows = [
            projected_row(PieceKind::I, &[(0, 0), (1, 0), (2, 0), (3, 0)]),
            projected_row(PieceKind::T, &[(4, 0), (5, 0), (6, 0), (5, 1)]),
            projected_row(PieceKind::O, &[(7, 0), (8, 0), (7, 1), (8, 1)]),
        ];
        let catalog = ProjectionCatalog::compile_projected(10, 6, &rows).expect("catalog");

        assert_eq!(
            catalog.identity_digest(),
            legacy_identity_digest(10, 6, &rows)
        );
    }

    #[test]
    fn optimized_mod_four_convolution_matches_the_exhaustive_definition() {
        for domain in 0..16_u8 {
            for options in 0..16_u8 {
                let mut expected = 0_u8;
                for left in 0..4_u8 {
                    for right in 0..4_u8 {
                        if domain & (1_u8 << left) != 0 && options & (1_u8 << right) != 0 {
                            expected |= 1_u8 << ((left + right) & 3);
                        }
                    }
                }
                assert_eq!(convolve_mod_four(domain, options), expected);
            }
        }
    }

    #[test]
    fn compact_residues_cover_every_width_and_partial_top_row() {
        for width in 1..=10u8 {
            let catalog = ProjectionCatalog::compile_projected(width, 1, &[]).unwrap();
            for cell in 0..64u8 {
                let x = cell % width;
                let y = cell / width;
                let sign = if (x + y).is_multiple_of(2) { 1 } else { -1 };
                assert_eq!(catalog.residual_residues(1 << cell), (sign, x & 3));
            }
        }
    }

    #[test]
    fn capacity_certificate_defers_the_packed_column_demand() {
        let rows: Vec<_> = (0..10)
            .map(|x| projected_row(PieceKind::I, &[(x, 0), (x, 1), (x, 2), (x, 3)]))
            .collect();
        let catalog = ProjectionCatalog::compile_projected(10, 6, &rows).unwrap();
        assert!(catalog.cheap_bounds_allow(counts(PieceKind::I, 2), || unreachable!()));
        // One I has capacity four per column. Five cells in a column
        // require the explicit signature, which must reject this demand.
        assert!(!catalog.cheap_bounds_allow(counts(PieceKind::I, 1), || 5));
    }

    #[test]
    fn compact_projection_matches_per_cell_demands_and_column_bounds() {
        for (width, height) in [(4, 5), (7, 4), (10, 6), (8, 8)] {
            let full = u64::MAX >> (64 - width * height);
            let catalog =
                super::super::catalog::GeometryCatalog::compile_for_required_cells_on_dimensions(
                    width, height, 0, full,
                )
                .unwrap();
            let projection = catalog.projection_catalog();
            for cells in [
                0,
                full,
                full & 0xe52b_033f_22e8_a580,
                1,
                1 << (width * height - 1),
            ] {
                let demand = projection.project_residual(cells);
                let mut columns = [0_u8; 10];
                let mut checker = 0_i8;
                let mut residue = 0_u8;
                for cell in 0..width * height {
                    if cells & (1 << cell) != 0 {
                        let x = cell % width;
                        columns[usize::from(x)] += 1;
                        checker += if (x + cell / width).is_multiple_of(2) {
                            1
                        } else {
                            -1
                        };
                        residue = (residue + x) & 3;
                    }
                }
                assert_eq!(
                    demand.signature,
                    pack_cells(width, projection_bits(height), cells)
                );
                assert_eq!(demand.checker_delta, checker);
                assert_eq!(demand.column_mod_four_residue, residue);
                for counts in [[0; 7], [1; 7], [0, 1, 2, 0, 0, 0, 0]] {
                    let reference = (0..width as usize).all(|x| {
                        let max = (0..7)
                            .map(|p| counts[p] * projection.piece_maximum[p][x])
                            .sum::<u8>();
                        let min = (0..7)
                            .map(|p| counts[p] * projection.piece_minimum[p][x])
                            .sum::<u8>();
                        (min..=max).contains(&columns[x])
                    });
                    assert_eq!(
                        projection.cheap_bounds_allow(counts, || demand.signature),
                        reference
                    );
                }
            }
        }
    }

    #[test]
    fn joint_column_checker_convolution_matches_bounded_brute_force() {
        let rows = [
            projected_row(PieceKind::I, &[(0, 0), (1, 0), (2, 0), (3, 0)]),
            projected_row(PieceKind::I, &[(0, 0), (0, 1), (0, 2), (0, 3)]),
            projected_row(PieceKind::O, &[(0, 0), (1, 0), (0, 1), (1, 1)]),
            projected_row(PieceKind::T, &[(0, 0), (1, 0), (2, 0), (1, 1)]),
            projected_row(PieceKind::T, &[(0, 1), (0, 2), (0, 3), (1, 2)]),
            projected_row(PieceKind::S, &[(1, 0), (2, 0), (0, 1), (1, 1)]),
            projected_row(PieceKind::S, &[(0, 0), (0, 1), (1, 1), (1, 2)]),
            projected_row(PieceKind::Z, &[(0, 0), (1, 0), (1, 1), (2, 1)]),
            projected_row(PieceKind::Z, &[(1, 0), (0, 1), (1, 1), (0, 2)]),
            projected_row(PieceKind::J, &[(0, 0), (0, 1), (1, 1), (2, 1)]),
            projected_row(PieceKind::J, &[(0, 0), (1, 0), (0, 1), (0, 2)]),
            projected_row(PieceKind::L, &[(2, 0), (0, 1), (1, 1), (2, 1)]),
            projected_row(PieceKind::L, &[(0, 0), (1, 0), (1, 1), (1, 2)]),
        ];
        let catalog = ProjectionCatalog::compile_projected(10, 6, &rows).expect("catalog");

        assert_all_count_vectors_match_brute_force(&catalog, &rows, &mut [0; 7], 0, 4);
    }

    #[test]
    fn joint_domain_fails_open_outside_its_certified_window() {
        let standard_rows = [projected_row(
            PieceKind::I,
            &[(0, 0), (1, 0), (2, 0), (3, 0)],
        )];
        let standard_catalog =
            ProjectionCatalog::compile_projected(10, 6, &standard_rows).expect("catalog");
        assert!(
            standard_catalog
                .column_checker_domain(counts(PieceKind::I, 17))
                .is_none(),
            "larger extended domains must fall back instead of truncating checker states"
        );

        let uncertified_rows = [projected_row(
            PieceKind::I,
            &[(0, 0), (1, 0), (2, 0), (1, 1)],
        )];
        let uncertified_catalog =
            ProjectionCatalog::compile_projected(10, 6, &uncertified_rows).expect("catalog");
        assert!(!uncertified_catalog.standard_checker_rule_certified());
        assert!(
            uncertified_catalog
                .column_checker_domain(counts(PieceKind::I, 1))
                .is_none(),
            "a non-standard checker catalog must keep the independent safe fallback"
        );
    }

    #[test]
    fn joint_domain_rejects_a_correlation_lost_by_independent_filters() {
        let rows = [
            // (M4 0, checker +2)
            projected_row(PieceKind::T, &[(0, 0), (1, 0), (2, 0), (1, 1)]),
            // (M4 1, checker -2)
            projected_row(PieceKind::T, &[(0, 1), (0, 2), (0, 3), (1, 2)]),
        ];
        let catalog = ProjectionCatalog::compile_projected(10, 6, &rows).expect("catalog");
        let remaining = (1_u64 << 10) | (1_u64 << 1) | (1_u64 << 21) | (1_u64 << 2);
        let demand = catalog.project_residual(remaining);
        let piece_counts = counts(PieceKind::T, 1);
        let checker_bit = u32::try_from(demand.checker_delta.div_euclid(2) + CHECKER_OFFSET)
            .expect("checker bit");

        assert_eq!(demand.column_mod_four_residue, 0);
        assert_eq!(demand.checker_delta, -2);
        assert!(
            catalog.column_mod_four_domain(piece_counts) & (1_u8 << demand.column_mod_four_residue)
                != 0,
            "the independent M4 projection admits the demand"
        );
        assert!(
            catalog.checker_domain(piece_counts) & (1_u128 << checker_bit) != 0,
            "the independent checker projection admits the demand"
        );
        assert!(catalog.cheap_bounds_allow(piece_counts, || demand.signature));
        assert!(
            !catalog.cheap_counts_may_match(piece_counts, demand),
            "the joint projection must retain the row-level correlation"
        );
    }

    #[test]
    fn mod_four_domain_also_enforces_vertical_parity_without_a_second_rule() {
        let rows = [
            projected_row(PieceKind::I, &[(0, 0), (0, 1), (0, 2), (0, 3)]),
            projected_row(PieceKind::I, &[(0, 0), (1, 0), (2, 0), (3, 0)]),
        ];
        let catalog = ProjectionCatalog::compile_projected(10, 6, &rows).expect("catalog");
        let domain = catalog.column_mod_four_domain(counts(PieceKind::I, 1));

        assert_eq!(domain, 0b0101);
        assert_eq!(
            domain & 0b1010,
            0,
            "odd vertical-parity residues stay impossible"
        );
    }

    #[test]
    fn every_catalog_row_combination_remains_admissible() {
        let rows = [
            projected_row(PieceKind::I, &[(0, 0), (1, 0), (2, 0), (3, 0)]),
            projected_row(PieceKind::I, &[(4, 0), (4, 1), (4, 2), (4, 3)]),
            projected_row(PieceKind::T, &[(5, 0), (6, 0), (7, 0), (6, 1)]),
            projected_row(PieceKind::T, &[(8, 0), (8, 1), (8, 2), (9, 1)]),
        ];
        let catalog = ProjectionCatalog::compile_projected(10, 6, &rows).expect("catalog");
        let mut residual_counts = counts(PieceKind::I, 1);
        residual_counts[piece_index(PieceKind::T)] = 1;

        for i_row in &rows[..2] {
            for t_row in &rows[2..] {
                let demand = catalog
                    .add_projection(i_row.signature, t_row.signature)
                    .expect("rows fit height");
                let demand = ResidualProjection {
                    signature: demand,
                    checker_delta: i_row.checker_delta + t_row.checker_delta,
                    column_mod_four_residue: (i_row.column_mod_four_residue
                        + t_row.column_mod_four_residue)
                        & 3,
                };
                assert!(
                    catalog.cheap_counts_may_match(residual_counts, demand),
                    "an exact catalog-row sum must never be rejected"
                );
            }
        }
    }

    #[test]
    fn normalized_residuals_cover_one_through_six_line_targets() {
        let mut rows = Vec::new();
        for y in [0_u8, 2, 4] {
            for x in [0_u8, 2, 4, 6, 8] {
                rows.push(projected_row(
                    PieceKind::O,
                    &[(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)],
                ));
            }
        }
        let catalog = ProjectionCatalog::compile_projected(10, 6, &rows).expect("catalog");

        for lines in 1..=6_u8 {
            // A 10-wide target can have two pre-filled cells on odd line counts.
            // The projection sees only the normalized residual required cells.
            let piece_count = (10 * lines) / 4;
            let mut demand = 0_u64;
            for index in 0..piece_count {
                demand = catalog
                    .add_projection(demand, rows[usize::from(index)].signature)
                    .expect("selected rows fit the six-line projection");
            }
            let demand = projection_from_signature(&catalog, demand);
            assert!(
                catalog.cheap_counts_may_match(counts(PieceKind::O, piece_count), demand),
                "{lines}L normalized residual was rejected"
            );
        }
    }

    #[test]
    fn joint_domain_preserves_normalized_nonempty_fields_for_one_through_six_lines() {
        for lines in 1..=6_u8 {
            let target = if lines == 6 {
                (1_u64 << 60) - 1
            } else {
                (1_u64 << (10 * lines)) - 1
            };
            let initial = if lines.is_multiple_of(2) {
                (1_u64 << 8) | (1_u64 << 9) | (1_u64 << 18) | (1_u64 << 19)
            } else {
                (1_u64 << (10 * (lines - 1) + 8)) | (1_u64 << (10 * (lines - 1) + 9))
            };
            assert_ne!(initial, 0);
            for y in 0..lines {
                assert_ne!((initial >> (10 * y)) & 0x3ff, 0x3ff);
            }
            let remaining = target & !initial;

            let mut rows = Vec::new();
            let paired_line_count = if lines.is_multiple_of(2) {
                lines
            } else {
                lines - 1
            };
            for y in (0..paired_line_count).step_by(2) {
                for x in (0..10_u8).step_by(2) {
                    if lines.is_multiple_of(2) && x == 8 && y == 0 {
                        continue;
                    }
                    rows.push(projected_row(
                        PieceKind::O,
                        &[(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)],
                    ));
                }
            }
            if !lines.is_multiple_of(2) {
                let y = lines - 1;
                rows.push(projected_row(
                    PieceKind::I,
                    &[(0, y), (1, y), (2, y), (3, y)],
                ));
                rows.push(projected_row(
                    PieceKind::I,
                    &[(4, y), (5, y), (6, y), (7, y)],
                ));
            }

            let catalog = ProjectionCatalog::compile_projected(10, 6, &rows).expect("catalog");
            let mut piece_counts = [0_u8; 7];
            for row in &rows {
                piece_counts[piece_index(row.piece)] += 1;
            }
            assert_eq!(
                remaining.count_ones(),
                u32::from(4 * piece_counts.iter().sum::<u8>())
            );
            assert!(
                catalog.cheap_counts_may_match(piece_counts, catalog.project_residual(remaining)),
                "{lines}L normalized nonempty initial field was rejected"
            );
        }
    }

    #[test]
    fn extended_residual_above_compact_storage_uses_the_same_safe_residue_rule() {
        let rows: Vec<_> = (0_u8..9)
            .map(|x| projected_row(PieceKind::O, &[(x, 0), (x + 1, 0), (x, 1), (x + 1, 1)]))
            .collect();
        let catalog = ProjectionCatalog::compile_projected(10, 8, &rows).expect("catalog");
        let targets = [counts(PieceKind::O, 2)];

        let board = |cells: &[(u16, u16)]| {
            let mut board = ExtendedBoard::EMPTY;
            for &(x, y) in cells {
                assert!(board.insert(y * 10 + x));
            }
            board
        };
        let reachable = board(&[
            (0, 6),
            (1, 6),
            (2, 6),
            (3, 6),
            (0, 7),
            (1, 7),
            (2, 7),
            (3, 7),
        ]);
        let residue_impossible = board(&[
            (0, 6),
            (1, 6),
            (3, 6),
            (4, 6),
            (0, 7),
            (1, 7),
            (3, 7),
            (5, 7),
        ]);

        assert!(
            !ProjectionReachabilityCache::extended_cheap_residual_impossible(
                &catalog, &targets, [0; 7], reachable,
            )
        );
        let demand = catalog.project_extended_residual(residue_impossible);
        assert!(catalog.cheap_bounds_allow(targets[0], || demand.signature));
        assert!(
            ProjectionReachabilityCache::extended_cheap_residual_impossible(
                &catalog,
                &targets,
                [0; 7],
                residue_impossible,
            )
        );
    }
}
