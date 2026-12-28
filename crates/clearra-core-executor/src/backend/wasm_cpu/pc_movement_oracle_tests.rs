//! Check both PC entry points against the independent forward interpreter.
//! It reads shape cells and the ordered kick sequences directly.

use super::*;
use crate::reachability_reference::reference_spawn_lock_anchors;

fn compare_entries(
    workspace: &mut ReachabilityWorkspace,
    catalog: &GeometryCatalog,
    profile: KickTableProfileId,
    piece: PieceKind,
    target: u64,
    boards: &[u64],
    lengths: &[usize],
) -> Vec<bool> {
    let width = catalog.width();
    let height = catalog.height();
    let row = catalog.skeleton_id(piece, target).unwrap();
    let locks = catalog.instantiations(row, 0).collect::<Vec<_>>();
    assert!(!locks.is_empty());
    workspace.configure_kick_profile(profile, false);
    let control = ExecutionControl::default();
    let mut work = PrefixPoseWork::default();
    let mut answers = Vec::new();
    for &board in boards {
        assert_eq!(target & board, 0);
        assert!(target.trailing_zeros() < u32::from(width) || (target >> width) & board != 0);
        assert!((1..height).any(|dy| (board >> (dy * width)) & target != 0));
        let anchors = reference_spawn_lock_anchors(width, height, board, piece, profile).unwrap();
        let expected = locks.iter().any(|pose| {
            let index = pose.lock_y as usize * usize::from(width) + pose.x as usize;
            anchors[pose.rotation.quarter_turns() as usize] & (1 << index) != 0
        });
        let scalar = workspace
            .compile_prefix_target_board(catalog, piece, board, &locks, &control, &mut work)
            .unwrap();
        assert_eq!(scalar, Some(expected), "{profile:?} {piece:?} {board:#x}");
        answers.push(expected);
    }

    for &len in lengths {
        for (word, group) in boards[..len].chunks(64).enumerate() {
            let mut occupied = [0; 64];
            let mut lanes = 0;
            let mut expected = 0;
            for (i, &board) in group.iter().enumerate() {
                // Even the singleton that spills into a second word uses bit 63.
                let lane = 1_u64 << (63 - i);
                lanes |= lane;
                if answers[64 * word + i] {
                    expected |= lane;
                }
                for (cell, plane) in occupied.iter_mut().enumerate() {
                    if board & (1 << cell) != 0 {
                        *plane |= lane;
                    }
                }
            }
            let packed = workspace
                .compile_prefix_target_lanes_from_planes(
                    catalog, piece, &occupied, lanes, &locks, &control, &mut work,
                )
                .unwrap();
            assert_eq!(packed, Some(expected), "{profile:?} {piece:?} {len} {word}");
        }
    }
    answers
}

#[test]
fn earlier_kick_blocker_can_open_an_entry_across_word_boundary() {
    let target = 0x201c;
    let catalog =
        GeometryCatalog::compile_for_required_cells_on_dimensions(10, 3, 0, target).unwrap();
    let boards: Vec<_> = (0..65)
        .map(|i| {
            let subset = (i + 2) % 65;
            let mut board = 0x4002_u64;
            for (bit, cell) in [11, 0, 5, 6, 10, 12, 15].into_iter().enumerate() {
                if subset & (1 << bit) != 0 {
                    board |= 1 << cell;
                }
            }
            board
        })
        .collect();
    let answers = compare_entries(
        &mut ReachabilityWorkspace::default(),
        &catalog,
        KickTableProfileId::Srs90,
        PieceKind::T,
        target,
        &boards,
        &[1, 63, 64, 65],
    );
    // The extra cell at (1, 1) forces the later Right -> Zero kick.
    assert_eq!(&boards[63..], &[0x4002, 0x4802]);
    assert_eq!(&answers[63..], &[false, true]);
}

#[test]
fn supported_raised_locks_match_forward_oracle_across_profiles() {
    let catalog =
        GeometryCatalog::compile_for_required_cells_on_dimensions(6, 6, 0, (1 << 36) - 1).unwrap();
    let mut workspace = ReachabilityWorkspace::default();
    let mut seed = 0x41b1_f0c9_592a_ce3d_u64;
    let profiles = [
        KickTableProfileId::Srs90,
        KickTableProfileId::SrsPlus,
        KickTableProfileId::SrsX,
        KickTableProfileId::Jstris180,
        KickTableProfileId::NoKick,
    ];
    for (i, profile) in profiles.into_iter().enumerate() {
        for piece in PieceKind::STANDARD_TETROMINOES {
            let shape = standard_tetromino_registry()
                .get(piece)
                .unwrap()
                .shape(RotationState::ALL[i % 4]);
            let mut target = 0_u64;
            for cell in shape.cells() {
                target |= 1 << (1 + cell.x() + 6 * (1 + cell.y()));
            }
            // Support one bottom cell from below and obstruct its column
            // at the ceiling. Column five stays empty to prevent full rows.
            let support = 1_u64 << (target.trailing_zeros() - 6);
            let fixed = support | (support << 30);
            let mut boards = [fixed; 8];
            for board in &mut boards[1..] {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                *board |= seed & seed.rotate_left(19) & 0x0007_df7d_f7df & !target;
            }
            let answers = compare_entries(
                &mut workspace,
                &catalog,
                profile,
                piece,
                target,
                &boards,
                &[boards.len()],
            );
            assert!(answers[0], "clear approach for {piece:?} under {profile:?}");
        }
    }
}

#[test]
fn same_footprint_keeps_opposite_alias_answers_and_rule_scopes() {
    let catalog = GeometryCatalog::compile_for_required_cells_on_dimensions(10, 2, 0, 0xf).unwrap();
    let piece = PieceKind::I;
    let row = catalog.skeleton_id(piece, 0xf).unwrap();
    let mut poses = catalog.instantiations(row, 0).collect::<Vec<_>>();
    poses.sort_by_key(|pose| pose.rotation.quarter_turns());
    assert_eq!(poses.len(), 2);
    let board = 0xf87f0;
    let mut w = ReachabilityWorkspace::default();
    let control = ExecutionControl::default();
    for profile in [
        KickTableProfileId::Srs90,
        KickTableProfileId::NoKick,
        KickTableProfileId::Srs90,
    ] {
        w.configure_kick_profile(profile, false);
        let anchors = reference_spawn_lock_anchors(10, 2, board, piece, profile).unwrap();
        if profile == KickTableProfileId::Srs90 {
            assert_eq!((anchors[0] & 1, anchors[2] & 1), (0, 1));
        }
        let mut work = PrefixPoseWork::default();
        for locks in [&poses[..1], &poses[1..], &poses[..], &poses[..1]] {
            let expected = locks
                .iter()
                .any(|p| anchors[p.rotation.quarter_turns() as usize] & 1 != 0);
            assert_eq!(
                w.compile_prefix_target_board(&catalog, piece, board, locks, &control, &mut work)
                    .unwrap(),
                Some(expected)
            );
            let occupied = std::array::from_fn(|i| 0u64.wrapping_sub((board >> i) & 1));
            assert_eq!(
                w.compile_prefix_target_lanes_from_planes(
                    &catalog,
                    piece,
                    &occupied,
                    u64::MAX,
                    locks,
                    &control,
                    &mut work
                )
                .unwrap(),
                Some(if expected { u64::MAX } else { 0 })
            );
        }
        if ReverseScratch::entry_slots(10, 2).1 != 0 {
            assert!(work.reused_lanes >= 4 * 64);
        }
    }
}

// Keep the full truth-table comparison out of normal short test runs.
// No movement classes are sampled. The precondition of the PC kernel
// excludes unblocked direct drops, which are already accepted by its caller.
#[test]
#[ignore = "all compact 4x3 boards, all target poses and all built-in profiles"]
fn exhaustive_component_truth_table() {
    assert_eq!(component_truth_table(4, 3), (84_945, 30_144));
}

#[test]
#[ignore = "all 4x4 boards, including vertical I and higher entry corridors"]
fn exhaustive_square_component_truth_table() {
    assert_eq!(component_truth_table(4, 4), (2_833_185, 640_047));
}

fn component_truth_table(width: u8, height: u8) -> (u64, u64) {
    use std::collections::BTreeMap;
    let area = usize::from(width) * usize::from(height);
    let end = 1u64 << area;
    let catalog =
        GeometryCatalog::compile_for_required_cells_on_dimensions(width, height, 0, end - 1)
            .unwrap();
    let mut w = ReachabilityWorkspace::default();
    let control = ExecutionControl::default();
    let mut work = PrefixPoseWork::default();
    let mut checked = 0;
    let mut successes = 0;
    for profile in [
        KickTableProfileId::Srs90,
        KickTableProfileId::SrsPlus,
        KickTableProfileId::SrsX,
        KickTableProfileId::Jstris180,
        KickTableProfileId::NoKick,
    ] {
        w.configure_kick_profile(profile, false);
        for piece in PieceKind::STANDARD_TETROMINOES {
            let t = ReachabilityTemplate::compile(width, height, piece, profile);
            let mut targets = BTreeMap::<u64, Vec<InstantiatedRealization>>::new();
            for (p, &cells) in t.state_masks.iter().enumerate() {
                if cells.count_ones() != 4 {
                    continue;
                }
                let state = state_from_index(width, t.ceiling, p);
                targets
                    .entry(cells)
                    .or_default()
                    .push(InstantiatedRealization {
                        lock_mask: cells,
                        rotation: state.rotation,
                        x: state.x,
                        lock_y: state.y,
                    });
            }
            let reference: Vec<_> = (0..end)
                .map(|b| reference_spawn_lock_anchors(width, height, b, piece, profile).unwrap())
                .collect();
            for (&footprint, aliases) in &targets {
                let corridor = harddrop_path_mask(footprint, width);
                let eligible: Vec<_> = (0..end)
                    .filter(|b| b & footprint == 0 && b & corridor != 0)
                    .collect();
                let singles = aliases.iter().map(std::slice::from_ref);
                for locks in singles.chain((aliases.len() > 1).then_some(aliases.as_slice())) {
                    for boards in eligible.chunks(64) {
                        let mut expected = 0;
                        let mut occupied = [0; 64];
                        let mut active = 0;
                        for (lane, &board) in boards.iter().enumerate() {
                            let bit = 1u64 << lane;
                            active |= bit;
                            let ok = locks.iter().any(|lock| {
                                let cell =
                                    usize::from(width) * lock.lock_y as usize + lock.x as usize;
                                reference[board as usize][lock.rotation.quarter_turns() as usize]
                                    & (1 << cell)
                                    != 0
                            });
                            if ok {
                                expected |= bit;
                                successes += 1;
                            }
                            for (i, cell) in occupied[..area].iter_mut().enumerate() {
                                if board & (1 << i) != 0 {
                                    *cell |= bit;
                                }
                            }
                            assert_eq!(
                                w.compile_prefix_target_board(
                                    &catalog, piece, board, locks, &control, &mut work
                                )
                                .unwrap(),
                                Some(ok),
                                "{profile:?} {piece:?} {board:#x} {locks:?}"
                            );
                            checked += 1;
                        }
                        assert_eq!(
                            w.compile_prefix_target_lanes_from_planes(
                                &catalog, piece, &occupied, active, locks, &control, &mut work
                            )
                            .unwrap(),
                            Some(expected),
                            "{profile:?} {piece:?} {locks:?}"
                        );
                    }
                }
            }
        }
    }
    eprintln!(
        "{width}x{height} component truth table: {checked} board-target pairs, {successes} reachable, {} reused lanes",
        work.reused_lanes
    );
    (checked, successes)
}
