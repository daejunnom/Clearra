//! Sonic-only SRS+ replay and target witnesses for the Naga Eyes lock rules.
//! Coordinates are relative to the bottom left; an SRS matrix is positioned
//! by its top-left corner, which may protrude even when all cells are legal.

use std::sync::LazyLock;

use clearra_core_domain::piece::{piece_kind::PieceKind, rotation::RotationState};
use clearra_piece_registry::standard::tetromino_registry::standard_tetromino_registry;

use crate::{kind, PIECES};
use naga_standard_rules::{
    kick_table::{normalized_kick_delta, KickOffsetSequence, KickTransition},
    spawn_profile::SpawnProfile,
    srs_kicks::SrsKicks,
};

const WIDTH: i8 = 10;
const HEIGHT: i8 = crate::HEIGHT as i8;
const FULL: u16 = (1 << WIDTH) - 1;
pub type Board = [u16; crate::HEIGHT];
pub type Cells = [(i8, i8); 4];

#[derive(Clone, Debug, Eq, PartialEq, Default)]
pub struct Lock {
    pub cells: Cells,
    pub after: Board,
    /// Physical row before compaction.
    pub cleared: Option<usize>,
    pub spin: bool,
    pub rotation: usize,
    pub inputs: String,
    pub mini: bool,
    /// Zero-based kick test of the last effective rotation, if still valid.
    pub kick: Option<usize>,
}

#[derive(Clone, Copy)]
struct Pose {
    x: i8,
    y: i8,
    r: usize,
    // (kick index, quarter turn) only while the rotation evidence survives.
    turn: Option<(usize, bool)>,
}

struct Piece {
    kind: PieceKind,
    spawn: Pose,
    offsets: [Cells; 4],
    kicks: [[KickOffsetSequence; 4]; 4],
}

static RULES: LazyLock<[Piece; PIECES.len()]> = LazyLock::new(|| {
    let registry = standard_tetromino_registry();
    let profile = SrsKicks::srs_plus_profile();
    let spawn = SpawnProfile::STANDARD_10;
    std::array::from_fn(|id| {
        let kind = kind(id);
        let def = registry.get(kind).expect("standard tetromino");
        let offsets = RotationState::ALL.map(|r| {
            // The spawn bounding box starts one row below the matrix top.
            // A zero-kick turn gives the displacement of its normalized anchor.
            let (dx, dy) = normalized_kick_delta(kind, RotationState::Zero, r, 0, 0);
            let mut cells = def.shape(r).cells().map(|c| (c.x() + dx, c.y() + dy - 1));
            cells.sort_unstable();
            cells
        });
        let kicks = RotationState::ALL.map(|from| {
            RotationState::ALL.map(|to| {
                if from == to {
                    return KickOffsetSequence::new(Vec::new());
                }
                // Clearra omits the redundant O half-turn. The replay alphabet
                // allows it explicitly, with exactly one stationary attempt.
                if kind == PieceKind::O && from.rotated_180() == to {
                    return KickOffsetSequence::no_kick();
                }
                profile
                    .sequence_for(KickTransition::new(kind, from, to))
                    .expect("SRS+ rotation")
                    .clone()
            })
        });
        Piece {
            kind,
            spawn: Pose {
                x: spawn.x() as i8 - i8::from(kind != PieceKind::O),
                y: spawn.y() as i8 + 2,
                r: 0,
                turn: None,
            },
            offsets,
            kicks,
        }
    })
});

/// The ceiling is fatal, but never supplies collision or spin support.
fn blocked(b: &Board, x: i8, y: i8) -> bool {
    !(0..WIDTH).contains(&x) || y < 0 || (y < HEIGHT && b[y as usize] & (1 << x) != 0)
}

#[derive(PartialEq)]
enum Spin {
    None,
    Mini,
    Full,
}

impl Piece {
    fn cells(&self, p: Pose) -> Cells {
        self.offsets[p.r].map(|(x, y)| (x + p.x, y + p.y))
    }

    fn fits(&self, b: &Board, p: Pose, dx: i8, dy: i8) -> bool {
        self.offsets[p.r]
            .iter()
            .all(|&(x, y)| !blocked(b, p.x + x + dx, p.y + y + dy))
    }

    /// Classify a rotation ending here. Corners run clockwise from NW, so
    /// the front pair starts at r. The fifth-kick override is 90 degrees only.
    fn spin_at(&self, b: &Board, p: Pose) -> Spin {
        if self.kind == PieceKind::O || self.fits(b, p, 0, -1) {
            return Spin::None;
        }
        if self.kind == PieceKind::T {
            let corners = [
                blocked(b, p.x, p.y),
                blocked(b, p.x + 2, p.y),
                blocked(b, p.x + 2, p.y - 2),
                blocked(b, p.x, p.y - 2),
            ];
            if corners.iter().filter(|&&c| c).count() >= 3 {
                let front = corners[p.r] && corners[(p.r + 1) % 4];
                return if front || p.turn == Some((4, true)) {
                    Spin::Full
                } else {
                    Spin::Mini
                };
            }
        }
        if self.fits(b, p, -1, 0) || self.fits(b, p, 1, 0) || self.fits(b, p, 0, 1) {
            Spin::None
        } else {
            Spin::Mini
        }
    }

    fn advance(&self, b: &Board, mut p: Pose, cmd: u8) -> Option<Pose> {
        let delta = match cmd {
            b'L' | b'R' => {
                p.x += if cmd == b'L' { -1 } else { 1 };
                p.turn = None;
                return self.fits(b, p, 0, 0).then_some(p);
            }
            b'S' | b'H' => {
                while self.fits(b, p, 0, -1) {
                    p.y -= 1;
                    p.turn = None;
                }
                return Some(p);
            }
            b'C' => 1,
            b'A' => 3,
            b'2' => 2,
            _ => return None,
        };
        let to = (p.r + delta) % 4;
        for (index, kick) in self.kicks[p.r][to].offsets().iter().enumerate() {
            let q = Pose {
                x: p.x + kick.dx(),
                y: p.y + kick.dy(),
                r: to,
                turn: Some((index, delta != 2)),
            };
            if self.fits(b, q, 0, 0) {
                // Once a kick physically fits, leaving the ceiling kills this
                // route even if a later offset would have stayed inside.
                return self.offsets[to]
                    .iter()
                    .all(|&(_, y)| q.y + y < HEIGHT)
                    .then_some(q);
            }
        }
        None
    }
}

pub fn validate_board(b: &Board) -> Result<(), String> {
    if b.iter().any(|&row| row >= FULL) {
        return Err("invalid or complete board row".into());
    }
    Ok(())
}

fn spawned(b: &Board, p: usize) -> Result<&'static Piece, String> {
    validate_board(b)?;
    let piece = RULES.get(p).ok_or("unknown piece")?;
    if !piece.fits(b, piece.spawn, 0, 0) {
        return Err("blocked spawn".into());
    }
    Ok(piece)
}

pub fn can_spawn(b: &Board, p: usize) -> bool {
    spawned(b, p).is_ok()
}

// The cells have already passed bounds, overlap and uniqueness checks.
fn paint(b: &mut Board, cells: Cells) -> Result<Option<usize>, String> {
    let mut row = None;
    for (x, y) in cells {
        let y = y as usize;
        b[y] |= 1 << x;
        if b[y] == FULL && row.replace(y).is_some() {
            return Err("multiple lines cleared".into());
        }
    }
    Ok(row)
}

/// Replay a single lock from spawn, independently of the target solver.
pub fn replay(b: &Board, p: usize, inputs: &str) -> Result<Lock, String> {
    let piece = spawned(b, p)?;
    if !inputs.ends_with('H') || inputs.find('H') != Some(inputs.len() - 1) {
        return Err("expected a single final hard drop".into());
    }
    let mut pose = piece.spawn;
    for cmd in inputs.bytes() {
        pose = piece.advance(b, pose, cmd).ok_or("illegal movement")?;
    }
    // Only stationary drops preserve rotation evidence. The board has not
    // changed, so a retained rotation is classified exactly at lock time.
    let spin = if pose.turn.is_some() {
        piece.spin_at(b, pose)
    } else {
        Spin::None
    };
    let cells = piece.cells(pose);
    let mut after = *b;
    let cleared = paint(&mut after, cells)?;
    if let Some(y) = cleared {
        if spin == Spin::None {
            return Err("non-spin single".into());
        }
        after.copy_within(y + 1.., y);
        after[HEIGHT as usize - 1] = 0;
    }
    Ok(Lock {
        cells,
        after,
        cleared,
        spin: spin != Spin::None,
        rotation: pose.r,
        inputs: inputs.to_owned(),
        mini: spin == Spin::Mini,
        kick: pose.turn.map(|t| t.0),
    })
}

// A 4x4 matrix can protrude by up to three cells. Equal poses with and
// without a last rotation are separate states. Mini and full both qualify.
const STATES: usize = (WIDTH as usize + 3) * (HEIGHT as usize + 3) * 4 * 2;

struct Frontier {
    nodes: Vec<(Pose, usize, u8)>,
    seen: [u64; STATES.div_ceil(64)],
}

impl Frontier {
    fn enqueue(&mut self, p: Pose, parent: usize, via: u8) {
        let origin = p.y as usize * (WIDTH as usize + 3) + (p.x + 3) as usize;
        let key = (origin * 4 + p.r) * 2 + usize::from(p.turn.is_some());
        let bit = 1 << (key % 64);
        if self.seen[key / 64] & bit == 0 {
            self.seen[key / 64] |= bit;
            self.nodes.push((p, parent, via));
        }
    }

    fn path(&self, mut head: usize) -> String {
        let mut path = Vec::new();
        while head != 0 {
            let (_, parent, via) = self.nodes[head];
            path.push(via);
            head = parent;
        }
        path.reverse();
        if path.last() == Some(&b'S') {
            path.pop();
        }
        path.push(b'H');
        String::from_utf8(path).expect("ASCII movements")
    }
}

/// Return one legal input sequence to these physical cells if it exists.
pub fn witness(b: &Board, p: usize, mut target: Cells) -> Option<Lock> {
    let piece = spawned(b, p).ok()?;
    if target.iter().any(|&(x, y)| y >= HEIGHT || blocked(b, x, y)) {
        return None;
    }
    target.sort_unstable();
    if target.windows(2).any(|w| w[0] == w[1]) {
        return None;
    }
    let mut occupied = *b;
    let needs_spin = paint(&mut occupied, target).ok()?.is_some();
    // Multiple orientations can occupy the same four cells. Keep every
    // matching, grounded pose capable of satisfying the clear obligation.
    let mut origins = [None; 4];
    for (r, origin) in origins.iter_mut().enumerate() {
        let (dx, dy) = piece.offsets[r][0];
        let q = Pose {
            x: target[0].0 - dx,
            y: target[0].1 - dy,
            r,
            turn: None,
        };
        if piece.cells(q) == target
            && !piece.fits(b, q, 0, -1)
            && (!needs_spin || piece.spin_at(b, q) != Spin::None)
        {
            *origin = Some((q.x, q.y));
        }
    }
    if origins.iter().all(Option::is_none) {
        return None;
    }
    // Every terminal H is equivalent to S followed by a stationary H.
    let mut frontier = Frontier {
        nodes: Vec::new(),
        seen: [0; STATES.div_ceil(64)],
    };
    frontier.enqueue(piece.spawn, 0, 0);
    let mut head = 0;
    while head < frontier.nodes.len() {
        let pose = frontier.nodes[head].0;
        if origins[pose.r] == Some((pose.x, pose.y)) && (!needs_spin || pose.turn.is_some()) {
            let lock = replay(b, p, &frontier.path(head)).expect("target path must replay");
            assert_eq!(lock.cells, target);
            return Some(lock);
        }
        for &cmd in b"LRCA2S" {
            if let Some(next) = piece.advance(b, pose, cmd) {
                frontier.enqueue(next, head, cmd);
            }
        }
        head += 1;
    }
    None
}
