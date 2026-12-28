//! Forward movement for the offline, free-supply field graph. Every bit is
//! the lower-left anchor of a *particular orientation*, even for I/S/Z.
//! Only the final lock is clipped to the requested height. A pose in play
//! may have cells above the board and may come back through a kick.

use super::{
    kick_profiles::builtin_kick_profile,
    movement_topology::{normalized_kick_deltas, source_ceiling},
    reachability::vertical_shadow,
};
use clearra_core_domain::piece::{piece_kind::PieceKind, rotation::RotationState};
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;
use clearra_rules::kicks::KickTableProfileId;

const ORDER: [PieceKind; 7] = [
    PieceKind::I,
    PieceKind::J,
    PieceKind::L,
    PieceKind::O,
    PieceKind::S,
    PieceKind::T,
    PieceKind::Z,
];
const ROW: u64 = 1023;
const LEFT: u64 = ((1 << 60) - 1) / ROW;
const RIGHT: u64 = LEFT << 9;

#[derive(Clone, Copy)]
struct Form {
    cells: u64,
    offsets: [u8; 4],
    width: i8,
    anchors: u64,
    inside: u64,
}

#[derive(Clone, Copy)]
struct Kick {
    sources: u64,
    shift: u32,
}

struct Turn {
    to: usize,
    ordered: Vec<Kick>,
    targets: u64,
}

impl Turn {
    // Source coordinates use two independent words: y in [0,H) and
    // y-H for the sky. An earlier valid sky destination always fits, so
    // no later kick is possible at that source. All sky poses are seeds.
    // After this elimination every remaining destination fits in 60 bits.
    fn compile(
        forms: &[Form; 4],
        from: usize,
        to: usize,
        deltas: &[(i8, i8)],
        height: i8,
        ceiling: i8,
        sky: bool,
    ) -> Self {
        let (base, end) = if sky {
            (height, ceiling + 1)
        } else {
            (0, height)
        };
        assert!(end - base <= 6);
        let mut consumed = 0;
        let mut ordered = Vec::new();
        for &(dx, dy) in deltas {
            let mut sources = 0;
            for y in base..end {
                if !(0..=ceiling).contains(&(y + dy)) {
                    continue;
                }
                for x in 0..=10 - forms[from].width {
                    if !(0..=10 - forms[to].width).contains(&(x + dx)) {
                        continue;
                    }
                    let source = 1_u64 << (10 * (y - base) + x);
                    if y + dy >= height {
                        consumed |= source;
                    } else {
                        sources |= source & !consumed;
                    }
                }
            }
            if sources != 0 {
                let shift = (i32::from(base + dy) * 10 + i32::from(dx)).rem_euclid(64) as u32;
                ordered.push(Kick { sources, shift });
            }
        }
        // Any free anchor on the top row is on a vertical ray from the
        // sky. A kick there can consume a source, but never add a pose.
        // Retain its priority whenever a later target might add a pose.
        let mut targets = 0;
        let below_top = (1u64 << (10 * (height - 1))) - 1;
        for k in ordered.iter_mut().rev() {
            let add = k.sources.rotate_left(k.shift) & below_top;
            targets |= add;
            if targets == 0 {
                k.sources = 0;
            }
        }
        ordered.retain(|k| k.sources != 0);
        Self {
            to,
            ordered,
            targets,
        }
    }

    #[inline]
    fn land(&self, mut active: u64, free: u64) -> u64 {
        let mut out = 0;
        for k in &self.ordered {
            // The static source mask excludes every wrapped coordinate.
            // A fitting destination consumes its source even if already seen.
            let ok = active & k.sources & free.rotate_right(k.shift);
            out |= ok.rotate_left(k.shift);
            active ^= ok;
            if active == 0 {
                break;
            }
        }
        out
    }
}

struct Piece {
    forms: [Form; 4],
    period: usize,
    sky: Vec<Turn>,
    turns: [Vec<Turn>; 4],
}

impl Piece {
    fn compile(height: u8, kind: PieceKind) -> Self {
        let rule = builtin_kick_profile(KickTableProfileId::Jstris180).unwrap();
        let ceiling = source_ceiling(height, kind, true, rule);
        let def = standard_tetromino_registry().get(kind).unwrap();
        let forms = RotationState::ALL.map(|r| {
            let shape = def.shape(r);
            let offsets = shape.cells().map(|p| (10 * p.y() + p.x()) as u8);
            let cells = offsets.iter().fold(0u64, |s, &i| s | (1u64 << i));
            let stripe = ((1u64 << (11 - shape.width())) - 1) * LEFT;
            let rows = (height + 1).saturating_sub(shape.height());
            Form {
                cells,
                offsets,
                width: shape.width() as i8,
                anchors: stripe & ((1u64 << (10 * height)) - 1),
                inside: stripe & ((1u64 << (10 * rows)) - 1),
            }
        });
        let kicks = normalized_kick_deltas(kind, true, rule);
        // Projections, shadows and slides agree across identical shapes.
        // Keep all four planes for rotations unless every normalized turn
        // necessarily leaves the anchor in place.
        let repeats = forms[0].cells == forms[2].cells && forms[1].cells == forms[3].cells;
        let period = if !repeats {
            4
        } else if forms[0].cells == forms[1].cells
            && kicks.iter().all(|v| v.is_empty() || v[0] == (0, 0))
        {
            1
        } else {
            2
        };
        let mut sky = Vec::new();
        let turns = std::array::from_fn(|from| {
            let mut turns = Vec::new();
            for (slot, dr) in [1, 3, 2].into_iter().enumerate() {
                let to = (from + dr) % 4;
                let deltas = kicks[from * 3 + slot].as_slice();
                for above in [false, true] {
                    let edge =
                        Turn::compile(&forms, from, to, deltas, height as i8, ceiling, above);
                    if !edge.ordered.is_empty() {
                        if above {
                            sky.push(edge);
                        } else {
                            turns.push(edge);
                        }
                    }
                }
            }
            turns
        });
        Self {
            forms,
            period,
            sky,
            turns,
        }
    }

    #[inline]
    fn locks(&self, board: u64) -> [u64; 4] {
        match self.period {
            1 => self.project::<1>(board),
            2 => self.project::<2>(board),
            _ => self.project::<4>(board),
        }
    }

    #[inline]
    fn project<const N: usize>(&self, board: u64) -> [u64; 4] {
        let mut free = [0; 4];
        let mut reached = [0; 4];
        let mut grounded = [0; 4];
        let mut blocked = 0;
        for (r, f) in self.forms[..N].iter().enumerate() {
            let [a, b, c, d] = f.offsets;
            let hits = (board >> a) | (board >> b) | (board >> c) | (board >> d);
            free[r] = f.anchors & !hits;
            reached[r] = f.anchors & !vertical_shadow(hits, 10);
            grounded[r] = free[r] & !(free[r] << 10) & f.inside;
            blocked |= grounded[r] & !reached[r];
        }
        if N == 1 {
            if blocked != 0 {
                grounded[0] &= Self::slides(reached[0], free[0]);
            }
            return [grounded[0]; 4];
        }
        if N == 2 {
            grounded[2] = grounded[0];
            grounded[3] = grounded[1];
        }
        if blocked == 0 {
            return grounded;
        }
        // Solve every translation-only pocket first. If this accounts
        // for all grounded anchors, no rotation can change the answer.
        blocked = 0;
        for r in 0..N {
            reached[r] = Self::slides(reached[r], free[r]);
            blocked |= grounded[r] & !reached[r];
        }
        if blocked == 0 {
            return grounded;
        }
        if N == 2 {
            free[2] = free[0];
            free[3] = free[1];
            reached[2] = reached[0];
            reached[3] = reached[1];
        }
        self.close(free, reached, grounded)
    }

    #[inline]
    fn slides(mut region: u64, free: u64) -> u64 {
        loop {
            let step = (region >> 10) | ((region & !LEFT) >> 1) | ((region & !RIGHT) << 1);
            let added = step & free & !region;
            if added == 0 {
                return region;
            }
            region |= added;
        }
    }

    // Every marked anchor has a path from the sky. Saturating translations
    // and scheduling each newly reached source for its first legal rotations
    // computes the least closed set. Conversely induction on the length of
    // any legal path shows its endpoint belongs to that set. Sky-to-board
    // falls start a vertical ray; sky-to-board kicks are compiled separately.
    fn close(&self, free: [u64; 4], mut reached: [u64; 4], mut grounded: [u64; 4]) -> [u64; 4] {
        let mut dirty = 0u32;
        for turn in &self.sky {
            let to = turn.to;
            if free[to] & !reached[to] & turn.targets != 0 {
                let added = turn.land(!0, free[to]) & !reached[to];
                if added != 0 {
                    reached[to] |= added;
                    dirty |= 1 << to;
                }
            }
        }
        let mut done = [0; 4];
        let mut pending = 15u32;
        while pending != 0 {
            let r = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            if dirty & (1 << r) != 0 {
                reached[r] = Self::slides(reached[r], free[r]);
                dirty &= !(1 << r);
            }
            let fresh = reached[r] & !done[r];
            done[r] = reached[r];
            if fresh == 0 {
                continue;
            }
            for turn in &self.turns[r] {
                let to = turn.to;
                if free[to] & !reached[to] & turn.targets == 0 {
                    continue;
                }
                let added = turn.land(fresh, free[to]) & !reached[to];
                if added != 0 {
                    reached[to] |= added;
                    pending |= 1 << to;
                    dirty |= 1 << to;
                }
            }
        }
        for r in 0..4 {
            grounded[r] &= reached[r];
        }
        grounded
    }
}

pub(super) struct Moves([Piece; 7]);

impl Moves {
    pub(super) fn new(height: u8) -> Self {
        assert!((1..=6).contains(&height));
        Self(ORDER.map(|kind| Piece::compile(height, kind)))
    }

    #[inline]
    pub(super) fn masks(&self, piece: usize) -> [u64; 4] {
        self.0[piece].forms.map(|f| f.cells)
    }

    #[inline]
    pub(super) fn locks(&self, board: u64, piece: usize) -> [u64; 4] {
        self.0[piece].locks(board)
    }
}

#[test]
fn hydra_bitplanes_match_independent_forward_locks() {
    use crate::reachability_reference::reference_spawn_lock_anchors;
    let mut seed = 0xcbd7_3a2e_54a1_3dc5_u64;
    for height in 1..=6 {
        let moves = Moves::new(height);
        assert_eq!(moves.0.each_ref().map(|p| p.period), [2, 4, 4, 1, 2, 4, 2]);

        let area = (1u64 << (height * 10)) - 1;
        for sample in 0..96 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let board = match sample {
                0 => 0,
                1 => area,
                2 => ROW,
                // Top-row obstruction and an open shelf on each wall.
                3 => 1 << (height * 10 - 1),
                4 => 0b0000111111 << (height * 10 - 10),
                5 => 0b1111110000 << (height * 10 - 10),
                _ => seed & area,
            };
            for (i, kind) in ORDER.into_iter().enumerate() {
                let mut expected = reference_spawn_lock_anchors(
                    10,
                    height,
                    board,
                    kind,
                    KickTableProfileId::Jstris180,
                )
                .unwrap();
                for (r, f) in moves.0[i].forms.iter().enumerate() {
                    expected[r] &= f.inside;
                }
                assert_eq!(
                    moves.locks(board, i),
                    expected,
                    "{height} {board:#x} {kind:?}"
                );
            }
        }
    }
}
