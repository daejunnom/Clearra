//! Equality of feasible suffix inventories for permutation-closed geometry.
//! The physical placement order and the target's queue membership are still
//! determined from the actual row IDs after enumeration.

use super::TargetGroup;

#[derive(Clone, Copy, Debug)]
pub(super) struct EquivalentInventory(());

impl EquivalentInventory {
    /// Recognize exactly the seven multisets consisting of two full bags
    /// and one extra piece. Never infer the family from its envelope alone.
    pub(super) fn compile(targets: &[TargetGroup]) -> Option<Self> {
        if targets.len() != 7 {
            return None;
        }
        let mut seen = 0_u8;
        for target in targets {
            let mut counts = target.key.counts();
            let bonus = counts.iter().position(|&n| n == 3)?;
            counts[bonus] = 2;
            if counts != [2; 7] || seen & (1 << bonus) != 0 {
                return None;
            }
            seen |= 1 << bonus;
        }
        Some(Self(()))
    }

    /// Once kind k has occurred three times, only target 2 + e_k remains.
    /// Its remaining counts are exactly 2 - min(used, 2) componentwise.
    /// Equal remaining cells and this same deficit admit identical suffixes.
    /// Keep this tag out of all actual inventory and supply calculations.
    #[inline]
    pub(super) fn memo_key(&self, used: [u8; 7], packed: u32) -> u32 {
        debug_assert_eq!(super::pack_piece_counts(used), packed);
        // Seven nibbles, each in 0..=3 for an admissible prefix. The spare
        // top nibble distinguishes a spent bonus from an unspent one.
        let threes = packed & (packed >> 1) & 0x0111_1111;
        if packed & !0x0333_3333 == 0 && threes.is_power_of_two() {
            (packed ^ threes) | (1 << 31)
        } else {
            packed
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::{pack_piece_counts, Arc, PatternBitSet, PieceMultisetKey};
    use super::*;

    #[test]
    fn grouped_prefixes_have_identical_complete_suffix_inventories() {
        let mut targets: [_; 7] = std::array::from_fn(|bonus| {
            let mut counts = [2; 7];
            counts[bonus] = 3;
            TargetGroup {
                key: PieceMultisetKey::from_counts(counts),
                pattern_index_id: bonus as u32,
                membership_owner: bonus as u32,
                possible_patterns: Arc::new(PatternBitSet::all(1)),
                pattern_index: None,
            }
        });
        let inventory = EquivalentInventory::compile(&targets).unwrap();
        let mut classes = BTreeMap::new();
        for encoded in 0..(1_u32 << 14) {
            let used = std::array::from_fn(|i| ((encoded >> (2 * i)) & 3) as u8);
            let packed = pack_piece_counts(used);
            let key = inventory.memo_key(used, packed);
            let mut suffixes = [u32::MAX; 7];
            let mut count = 0;
            for target in &targets {
                let required = target.key.counts();
                if (0..7).all(|i| used[i] <= required[i]) {
                    suffixes[count] =
                        pack_piece_counts(std::array::from_fn(|i| required[i] - used[i]));
                    count += 1;
                }
            }
            if count == 0 {
                assert_eq!(key, packed);
            } else if let Some(previous) = classes.insert(key, suffixes) {
                assert_eq!(previous, suffixes);
            }
        }
        // Unspent prefixes plus spent prefixes having at least one 2.
        assert_eq!(classes.len(), 2 * 3_usize.pow(7) - 2_usize.pow(7));
        let invalid = [4, 3, 0, 0, 0, 0, 0];
        let packed = pack_piece_counts(invalid);
        assert_eq!(inventory.memo_key(invalid, packed), packed);
        assert!(EquivalentInventory::compile(&targets[..6]).is_none());
        targets[0].key = targets[1].key;
        assert!(EquivalentInventory::compile(&targets).is_none());
        targets[0].key = PieceMultisetKey::from_counts([4, 1, 2, 2, 2, 2, 2]);
        assert!(EquivalentInventory::compile(&targets).is_none());
    }
}
