use super::super::{GeometryCatalog, KickTableProfileId, PieceKind, ReachabilityWorkspace};
use super::FutureEntry;
use crate::reachability_reference::reference_spawn_lock_anchors;

fn catalog() -> GeometryCatalog {
    GeometryCatalog::compile_for_required_cells_on_dimensions(10, 6, 0, (1_u64 << 60) - 1).unwrap()
}

#[test]
fn future_entry_preserves_later_kick_in_every_two_row_frame() {
    let catalog = catalog();
    let profile = KickTableProfileId::Srs90;
    let mut w = ReachabilityWorkspace::default();
    w.configure_kick_profile(profile, false);
    // The extra blocker at (1, 1) forces a later Right -> Zero kick into (2, 0).
    let reaches = |board| {
        reference_spawn_lock_anchors(10, 6, board, PieceKind::T, profile).unwrap()[0] & (1 << 2)
            != 0
    };
    assert!(!reaches(0x4002));
    assert!(reaches(0x4802));

    // Lift that witness to every pair of surviving rows. Neither a pending
    // deletion nor a still-missing blocker can justify pruning the prefix.
    for lo in 0..5 {
        for hi in lo + 1..6 {
            let bottom = 1_u64 << (10 * lo);
            let top = 1_u64 << (10 * hi);
            let target = catalog
                .skeleton_id(PieceKind::T, (28 * bottom) | (8 * top))
                .unwrap();
            let cut = FutureEntry::from_rows(&catalog, &[target]);
            let surviving = (1_u16 << lo) | (1_u16 << hi);
            for deleted in (0_u16..64).filter(|&d| d & surviving == 0) {
                let full = (0..6)
                    .filter(|&y| deleted & (1_u16 << y) != 0)
                    .fold(0_u64, |board, y| board | (1023_u64 << (10 * y)));
                for upper in [16_u64, 18] {
                    let board = full | (2 * bottom) | (upper * top);
                    assert!(
                        !w.future_blocked(&catalog, target, &cut, board, deleted),
                        "lo={lo}, hi={hi}, board={board:#x}, deleted={deleted:#x}"
                    );
                }
            }
        }
    }
}

#[test]
fn future_entry_rejects_sealed_o_only_when_roof_cannot_clear_first() {
    let catalog = catalog();
    let mut w = ReachabilityWorkspace::default();
    w.configure_kick_profile(KickTableProfileId::Jstris180, false);
    let id = |piece, cells| catalog.skeleton_id(piece, cells).unwrap();
    let target = id(PieceKind::O, 3 | (3 << 10));
    let wall = 12 | (12 << 10);
    let roof = 15 << 20;
    let side = id(PieceKind::O, wall);
    let lid = id(PieceKind::I, roof);
    let open = FutureEntry::from_rows(&catalog, &[target, side, lid]);
    assert!(!w.future_blocked(&catalog, target, &open, wall | roof, 0));

    // The split O must fill row 2, but it needs row 1 gone first. Row 1
    // includes the target, so the roof must still be present at entry.
    let split = id(PieceKind::O, 48 | (48 << 20));
    let sealed = FutureEntry::from_rows(&catalog, &[target, side, lid, split]);
    assert!(w.future_blocked(&catalog, target, &sealed, wall | roof, 0));
}

#[test]
fn watched_split_matches_fresh_search_across_siblings_and_clears() {
    let catalog = catalog();
    let mut w = ReachabilityWorkspace::default();
    w.configure_kick_profile(KickTableProfileId::Jstris180, false);
    let id = |piece, cells| catalog.skeleton_id(piece, cells).unwrap();
    // Without the other split, the lid could clear before the target.
    let rows = [
        id(PieceKind::O, 3 | (3 << 20)),
        id(PieceKind::O, 48 | (48 << 30)),
        id(PieceKind::O, 12 | (12 << 20)),
        id(PieceKind::I, 15 << 30),
    ];
    let mut cut = FutureEntry::from_rows(&catalog, &rows);
    for op in [0, 1, 2] {
        assert!(cut.refresh(&catalog, &rows, &mut w, op, 0, 0));
    }
    let mut seen = [false; 2];
    for deleted in [0, 2, 0] {
        let base = if deleted == 0 { 0 } else { 1023 << 10 };
        for (a, b) in [(2, 3), (3, 2)] {
            let mut board = base;
            let mut subset = 0;
            for op in [a, b] {
                let added = catalog.skeleton(rows[op]).cells;
                board |= added;
                subset |= 1 << op;
                let expected = (0..3).all(|i| {
                    subset & (1 << i) != 0
                        || !w.future_blocked(&catalog, rows[i], &cut, board, deleted)
                });
                seen[usize::from(expected)] = true;
                assert_eq!(
                    cut.viable(&catalog, &rows, &mut w, subset, board, deleted, added),
                    expected
                );
                if !expected {
                    break;
                }
            }
        }
    }
    assert!(seen.into_iter().all(|v| v));
}

#[test]
fn future_entry_accounts_for_owners_that_must_fill_a_gap() {
    let catalog = catalog();
    let mut w = ReachabilityWorkspace::default();
    w.configure_kick_profile(KickTableProfileId::Jstris180, false);
    let id = |piece, cells| catalog.skeleton_id(piece, cells).unwrap();
    let target = id(PieceKind::O, 3 | (3 << 20));
    // Row 1 must clear before the target enters. Its L contributor
    // occupies both entrances, unless the roof on row 3 can clear.
    let corner = id(PieceKind::L, (4 << 10) | (4 << 20) | (6 << 30));
    let split = id(PieceKind::O, 48 | (48 << 30));
    let mut blocked = |rows: &[u32]| {
        w.future_blocked(
            &catalog,
            target,
            &FutureEntry::from_rows(&catalog, rows),
            0,
            0,
        )
    };
    assert!(!blocked(&[target, corner]));
    assert!(!blocked(&[target, split]));
    assert!(blocked(&[target, corner, split]));
    assert!(w.future_sources.retained_bytes() <= super::SourceCache::upper_bound());
    w.configure_kick_profile(KickTableProfileId::Srs90, false);
    assert_eq!(w.future_sources.retained_bytes(), 0);
}

#[test]
fn jstris180_ordered_i_entry_can_differ_across_mirrored_prefixes() {
    let catalog = catalog();
    let profile = KickTableProfileId::Jstris180;
    let mut w = ReachabilityWorkspace::default();
    w.configure_kick_profile(profile, false);
    // Hard-drop O at x=6 and a down-facing T at x=0, then mirror both.
    // On the left, two counterclockwise turns reach the horizontal I.
    for (board, x, expected) in [(0x31cc2, 2, true), (0xe310c, 4, false)] {
        let anchors = reference_spawn_lock_anchors(10, 6, board, PieceKind::I, profile).unwrap();
        assert_eq!((anchors[0] | anchors[2]) & (1_u64 << x) != 0, expected);
        let row = catalog.skeleton_id(PieceKind::I, 15_u64 << x).unwrap();
        let locks = catalog.instantiations(row, 0).collect::<Vec<_>>();
        assert_eq!(locks.len(), 2);
        let reached = w
            .compile_prefix_target_board(
                &catalog,
                PieceKind::I,
                board,
                &locks,
                &Default::default(),
                &mut Default::default(),
            )
            .unwrap();
        assert_eq!(reached, Some(expected));
    }
}
