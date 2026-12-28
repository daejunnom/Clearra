//! Compare operation-labelled edges, including distinct placements of the
//! same piece. Comparing piece words alone would hide swapped parent lanes.
use super::super::symbolic_prefix_orders::{SymbolicPrefixOrders, SymbolicPrefixWork};
use super::{
    fixture, physical_transitions, subset_state, ExecutionControl, KickTableProfileId, PieceKind,
    ReachabilityWorkspace,
};

#[test]
fn lijo_corridor_matches_ordered_kick_oracle_across_batches_and_clears() {
    use PieceKind::{I, J, L, O};

    let column = 1_u64 | (1 << 10) | (1 << 20) | (1 << 30);
    let square = 3_u64 | (3 << 10);
    for height in [4_u8, 6] {
        // L supports both the O and the J above it. After J locks, O can
        // enter only through the two left columns until the roof clears.
        let shift = 10 * (height - 4);
        let roof = ((7_u64 << 32) | (1 << 24)) << shift;
        let pocket = square << (12 + shift);
        let mut placements = vec![(L, (0b11100 | (1 << 14)) << shift), (J, roof), (O, pocket)];
        for x in [0, 1, 5, 6, 7, 8, 9] {
            placements.push((I, column << (x + shift)));
        }
        if height == 6 {
            // The two bottom O locks clear the initial rows, moving the
            // pocket down two rows. Twelve operations select sparse mode.
            placements.extend([(O, square << 6), (O, square << 8)]);
        }
        let (catalog, candidate) = fixture(height, &placements);
        let profile = KickTableProfileId::SrsPlus;
        let orders = SymbolicPrefixOrders::compile_product_with_workspace(
            &catalog,
            &candidate,
            profile,
            &ExecutionControl::default(),
            &mut ReachabilityWorkspace::default(),
            &mut SymbolicPrefixWork::default(),
            0,
        )
        .unwrap();
        let bit = |piece, cells| {
            let row = catalog.skeleton_id(piece, cells).unwrap();
            1_u16 << candidate.row_ids().binary_search(&row).unwrap()
        };
        let roof = bit(J, roof);
        let pocket = bit(O, pocket);
        let mut edges = physical_transitions(&catalog, &candidate, profile);
        let terminal = edges.len() - 1;
        // The product retains complete paths. First remove edges with no
        // physical continuation, then follow only paths from the empty set.
        for parent in (0..terminal).rev() {
            for op in 0..placements.len() {
                let child = parent | (1 << op);
                if child != terminal && edges[child] == 0 {
                    edges[parent] &= !(1 << op);
                }
            }
        }
        let mut reached = vec![false; edges.len()];
        reached[0] = true;
        let mut roofed = [0_usize; 2];
        for (parent, &expected) in edges.iter().enumerate() {
            if !reached[parent] {
                continue;
            }
            let subset = parent as u16;
            let (board, deleted) = subset_state(&catalog, &candidate, parent);
            let geometry = orders.geometry();
            assert_eq!(geometry.symbolic_deleted_rows(subset), deleted);
            assert_eq!(geometry.symbolic_physical_board(subset, deleted), board);
            let mut actual = 0_u16;
            for (op, _) in orders.live_operations_after(subset) {
                actual |= 1 << op;
                reached[parent | (1 << op)] = true;
            }
            assert_eq!(actual, expected, "height={height} parent={parent:#x}");
            if deleted == (1 << (height - 4)) - 1 && subset & (roof | pocket) == roof {
                roofed[usize::from(expected & pocket != 0)] += 1;
            }
        }
        assert!(reached[terminal]);
        // All 2^7 vertical-I subsets except the one clearing the roof.
        // Only the 2^5 with both left columns empty permit the slide.
        assert_eq!(roofed, [95, 32]);
    }
}
