//! Sonic-only SRS+ replay and target witnesses for the Naga Eyes lock rules.
//! Coordinates are relative to the bottom left; an SRS matrix is positioned
//! by its top-left corner, which may protrude even when all cells are legal.

#[cfg(test)]
mod single_then_double;
#[cfg(test)]
mod teal;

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
    // Canonical orientation and number of cells at each depth in the matrix.
    aliases: [usize; 4],
    rows: [[u8; 4]; 4],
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
        let normalized = offsets.map(|cells| {
            let (x0, y0) = cells[0];
            cells.map(|(x, y)| (x - x0, y - y0))
        });
        // Translation aliases (e.g. I in orientations 0 and 2) are equal
        // exactly when their sorted offsets relative to cell 0 coincide.
        let aliases =
            normalized.map(|shape| normalized.iter().position(|&other| other == shape).unwrap());
        let rows = offsets.map(|cells| {
            let mut counts = [0; 4];
            for (_, y) in cells {
                counts[(-y) as usize] += 1;
            }
            counts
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
            aliases,
            rows,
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
        if matches!(cmd, b'S' | b'H') {
            while self.fits(b, p, 0, -1) {
                p.y -= 1;
                p.turn = None;
            }
            return Some(p);
        }
        self.motion(p, cmd, |q| self.fits(b, q, 0, 0))
    }

    // Scalar replay and batched traversal use the same ordered kick rule.
    // A fit above the ceiling still consumes the first successful kick.
    #[inline]
    fn motion(&self, mut p: Pose, cmd: u8, fits: impl Fn(Pose) -> bool) -> Option<Pose> {
        let delta = match cmd {
            b'L' | b'R' => {
                p.x += if cmd == b'L' { -1 } else { 1 };
                p.turn = None;
                return fits(p).then_some(p);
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
            if fits(q) {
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

// Search boards are validated once at entry and every transition removes
// its completed row. A draw to be held also has to fit at spawn.
pub(crate) fn spawn_mask(b: &Board) -> usize {
    debug_assert!(validate_board(b).is_ok());
    RULES.iter().enumerate().fold(0, |mask, (p, piece)| {
        mask | (usize::from(piece.fits(b, piece.spawn, 0, 0)) << p)
    })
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

#[derive(Clone, Copy)]
struct Arrival {
    pose: Pose,
    parent: usize,
    via: u8,
    first_pose: bool,
}

struct Frontier {
    nodes: Vec<Arrival>,
    seen: [u64; STATES.div_ceil(64)],
}

impl Frontier {
    fn new(spawn: Pose) -> Self {
        let mut frontier = Self {
            nodes: Vec::with_capacity(128),
            seen: [0; STATES.div_ceil(64)],
        };
        frontier.enqueue(spawn, 0, 0);
        frontier
    }

    fn enqueue(&mut self, p: Pose, parent: usize, via: u8) {
        let origin = p.y as usize * (WIDTH as usize + 3) + (p.x + 3) as usize;
        let pair = (origin * 4 + p.r) * 2;
        let key = pair + usize::from(p.turn.is_some());
        let bit = 1 << (key % 64);
        if self.seen[key / 64] & bit == 0 {
            // The two arrival bits for a pose are adjacent in the same word.
            let first_pose = self.seen[key / 64] & (3 << (pair % 64)) == 0;
            self.seen[key / 64] |= bit;
            self.nodes.push(Arrival {
                pose: p,
                parent,
                via,
                first_pose,
            });
        }
    }

    #[inline]
    fn expand(
        &mut self, piece: &Piece, head: usize, motion: impl Fn(Pose, u8) -> Option<Pose>,
    ) {
        let pose = self.nodes[head].pose;
        // All O orientations occupy the same cells. Its rotations are
        // stationary and cannot earn a qualifying spin.
        let moves: &[u8] = if piece.kind == PieceKind::O {
            b"LR"
        } else {
            b"LRCA2"
        };
        for &cmd in moves {
            if let Some(next) = motion(pose, cmd) {
                self.enqueue(next, head, cmd);
            }
        }
    }

    // A positive Sonic drop overwrites the spin flag. A stationary
    // drop preserves the exact arrival, which is already in the frontier.
    fn expand_and_drop(&mut self, landings: &Landings, piece: &Piece, head: usize, distance: i8) {
        self.expand(piece, head, |p, cmd| piece.motion(p, cmd, |q| landings.fits(q)));
        if distance > 0 {
            let pose = self.nodes[head].pose;
            let drop = Pose { y: pose.y - distance, turn: None, ..pose };
            self.enqueue(drop, head, b'S');
        }
    }

    fn path(&self, mut head: usize) -> String {
        let mut path = Vec::new();
        while head != 0 {
            let node = self.nodes[head];
            path.push(node.via);
            head = node.parent;
        }
        path.reverse();
        if path.last() == Some(&b'S') {
            path.pop();
        }
        path.push(b'H');
        String::from_utf8(path).expect("ASCII movements")
    }
}

/// Necessary geometry only. When a single must be the very next move,
/// every matching pose aligns one horizontal section with the row's gap.
/// Ignore the path from spawn and the final turn. The real traversal must
/// still establish both. No ceiling or kick is treated as spin support.
pub(crate) fn possible_single(b: &Board, kinds: usize) -> bool {
    for (row, &occupied) in b.iter().enumerate() {
        let gap = FULL ^ occupied;
        let width = gap.count_ones();
        if width == 0 || width > 4 { continue; }
        let left = gap.trailing_zeros();
        if gap >> left != (1 << width) - 1 { continue; }
        let mut mask = kinds;
        while mask != 0 {
            let p = &RULES[mask.trailing_zeros() as usize];
            mask &= mask - 1;
            if p.kind == PieceKind::O { continue; }
            for r in 0..4 {
                if p.aliases[r] != r { continue; }
                for (depth, &n) in p.rows[r].iter().enumerate() {
                    if u32::from(n) != width { continue; }
                    let y = row as i8 + depth as i8;
                    let &(dx, _) = p.offsets[r].iter().find(|&&(_, dy)| dy == -(depth as i8))
                        .expect("nonempty section");
                    let q = Pose { x: left as i8 - dx, y, r, turn: None };
                    if p.fits(b, q, 0, 0) && p.spin_at(b, q) != Spin::None {
                        let cells = p.cells(q);
                        if cells.iter().all(|&(_, y)| y < HEIGHT) && paint(&mut b.clone(), cells).is_ok() {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Return one legal input sequence to these physical cells if it exists.
pub fn witness(b: &Board, p: usize, target: Cells) -> Option<Lock> {
    find_lock::<true>(b, p, target)
}

// Shared by the optimistic backward pass and the exact movement search.
// Callers supply collision-free, sorted physical cells.
pub(crate) fn possible_lock(b: &Board, p: usize, target: Cells, clear: bool) -> bool {
    grounded_origins(&RULES[p], b, target, clear).iter().any(Option::is_some)
}

fn grounded_origins(piece: &Piece, b: &Board, target: Cells, needs_spin: bool) -> [Option<(i8,i8)>;4] {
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
    origins
}

fn find_lock<const FAST: bool>(b: &Board, p: usize, mut target: Cells) -> Option<Lock> {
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
    let origins = grounded_origins(piece, b, target, needs_spin);
    if origins.iter().all(Option::is_none) {
        return None;
    }
    if FAST && !needs_spin {
        // A witnessed move is a sufficient certificate. Try a single turn,
        // horizontal travel and a hard drop before exploring kick sequences.
        // A blocked turn or any displaced landing leaves the BFS intact.
        for (r, origin) in origins.iter().enumerate() {
            let Some((x, _)) = origin else { continue };
            let mut input = [b'H'; 16];
            let mut len = 0;
            if r != 0 {
                input[0] = b"-C2A"[r];
                len += 1;
            }
            let dx = x - piece.spawn.x;
            let end = len + dx.unsigned_abs() as usize;
            input[len..end].fill(if dx < 0 { b'L' } else { b'R' });
            if let Ok(lock) = replay(b, p, std::str::from_utf8(&input[..=end]).unwrap()) {
                if lock.cells == target { return Some(lock) }
            }
        }
    }
    // Every terminal H is equivalent to S followed by a stationary H.
    let landings = Landings::new(b, piece);
    let mut frontier = Frontier::new(piece.spawn);
    let mut head = 0;
    while head < frontier.nodes.len() {
        let pose = frontier.nodes[head].pose;
        if origins[pose.r] == Some((pose.x, pose.y)) && (!needs_spin || pose.turn.is_some()) {
            let lock = replay(b, p, &frontier.path(head)).expect("target path must replay");
            assert_eq!(lock.cells, target);
            return Some(lock);
        }
        if !FAST {
            frontier.expand(piece, head, |q, cmd| piece.advance(b, q, cmd));
            let drop = piece.advance(b, pose, b'S').expect("legal pose");
            frontier.enqueue(drop, head, b'S');
        } else if frontier.nodes[head].first_pose {
            frontier.expand_and_drop(&landings, piece, head, landings.distance(pose));
        }
        head += 1;
    }
    None
}

// Adapt clearra-forward-search/src/reachability.rs (one traversal for all
// locks) and search.rs::SeenLockOutcomes (dense, normalized lock identity).
// Naga requires an actual spawn and Sonic-only paths. Product sky seeds and
// downward translations cannot be substituted for these transitions.
struct Landings {
    allowed: [[u32; WIDTH as usize + 3]; 4],
    holes: [u8; crate::HEIGHT],
    accepted: [[u32; WIDTH as usize]; 4],
}

impl Landings {
    fn new(b: &Board, piece: &Piece) -> Self {
        // Three zero columns on each side reject protruding cells. Empty
        // space extends above the ceiling for first-kick selection only.
        let mut empty = [0u32; WIDTH as usize + 6];
        empty[3..WIDTH as usize + 3].fill(u32::MAX);
        for (y, &row) in b.iter().enumerate() {
            let mut bits = row;
            while bits != 0 {
                empty[3 + bits.trailing_zeros() as usize] &= !(1 << y);
                bits &= bits - 1;
            }
        }
        // A cell at (dx,-depth) is free at origin height y exactly when
        // empty[x+dx] contains y-depth. Shifting supplies the solid floor.
        let allowed = piece.offsets.map(|shape| std::array::from_fn(|x| {
            shape.iter().fold(u32::MAX, |mask, &(dx, dy)| {
                mask & (empty[x + dx as usize] << -dy)
            })
        }));
        Self {
            allowed,
            holes: b.map(|row| (FULL ^ row).count_ones() as u8),
            accepted: [[0; WIDTH as usize]; 4],
        }
    }

    #[inline]
    fn fits(&self, p: Pose) -> bool {
        self.allowed[p.r].get((p.x + 3) as usize)
            .is_some_and(|mask| (0..32).contains(&p.y) && mask & (1 << p.y) != 0)
    }

    // The highest forbidden origin below this one stops a Sonic drop.
    #[inline]
    fn distance(&self, p: Pose) -> i8 {
        let blocked = !self.allowed[p.r][(p.x + 3) as usize] & ((1 << p.y) - 1);
        p.y - (u32::BITS - blocked.leading_zeros()) as i8
    }

    // Only called on collision-free, grounded poses. A touched row clears
    // exactly when this shape occupies all of its remaining holes.
    fn admit(
        &mut self,
        b: &Board,
        piece: &Piece,
        pose: Pose,
        cells: Cells,
    ) -> Option<(Cells, Option<usize>)> {
        let (x, y) = cells[0];
        let seen = &mut self.accepted[piece.aliases[pose.r]][x as usize];
        let bit = 1 << y;
        if *seen & bit != 0 {
            return None;
        }
        let mut cleared = None;
        for (depth, count) in piece.rows[pose.r].into_iter().enumerate() {
            if count != 0 {
                let row = pose.y as usize - depth;
                if self.holes[row] == count && cleared.replace(row).is_some() {
                    return None;
                }
            }
        }
        if cleared.is_some() && (pose.turn.is_none() || piece.spin_at(b, pose) == Spin::None) {
            return None;
        }
        // A rejected ordinary arrival must never hide a later spin.
        *seen |= bit;
        Some((cells, cleared))
    }
}

fn enumerate<T>(
    b: &Board,
    p: usize,
    mut emit: impl FnMut(Cells, Option<usize>, &Frontier, usize) -> T,
) -> Vec<T> {
    let Ok(piece) = spawned(b, p) else {
        return Vec::new();
    };
    let mut landings = Landings::new(b, piece);
    let mut frontier = Frontier::new(piece.spawn);
    let mut output = Vec::with_capacity(40);
    let mut head = 0;
    while head < frontier.nodes.len() {
        let Arrival {
            pose, first_pose, ..
        } = frontier.nodes[head];
        let distance = landings.distance(pose);
        if distance == 0 {
            if let Some((cells, row)) = landings.admit(b, piece, pose, piece.cells(pose)) {
                output.push(emit(cells, row, &frontier, head));
            }
        }
        // Every effective move overwrites or clears rotation evidence.
        // Incoming spin classes affect this lock only, never its successors.
        if first_pose {
            frontier.expand_and_drop(&landings, piece, head, distance);
        }
        head += 1;
    }
    output
}

/// Necessary landings for *discovering* endpoints. Each legal lock is in
/// fits & !fits_below. A clear must additionally be spin-shaped, but only
/// the later independent graph can establish an actual last rotation.
/// Never expose this overapproximation as a cache of legal moves.
pub(crate) fn potential(b: &Board, p: usize, mut emit: impl FnMut((Cells, Option<usize>))) {
    let piece = &RULES[p];
    let mut space = Landings::new(b, piece);
    for r in 0..4 {
        if piece.aliases[r] != r { continue; }
        let ceiling = HEIGHT - piece.offsets[r].iter().map(|c| c.1).max().unwrap();
        for ix in 0..WIDTH + 3 {
            let fits = space.allowed[r][ix as usize];
            let mut ys = fits & !(fits << 1) & ((1u32 << ceiling) - 1);
            while ys != 0 {
                let pose = Pose { x: ix - 3, y: ys.trailing_zeros() as i8, r, turn: Some((0,true)) };
                ys &= ys - 1;
                if let Some(lock) = space.admit(b, piece, pose, piece.cells(pose)) {
                    emit(lock);
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn discovery_includes_every_legal_sonic_lock() {
    let mut seed = 97u32;
    for height in 0..=crate::HEIGHT {
        let mut b = [0; crate::HEIGHT];
        for row in &mut b[..height] {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *row = ((seed >> 12) % 1023) as u16;
        }
        for p in 0..7 {
            let mut relaxed = Vec::new();
            potential(&b, p, |m| relaxed.push(m));
            for placement in placements(&b,p) {
                assert!(relaxed.contains(&placement), "{b:?} piece {p} omitted {placement:?}");
            }
        }
    }
}

/// One replayable representative per legal set of four physical cells,
/// in deterministic arrival order. Full and mini spin singles both qualify.
pub fn locks(b: &Board, p: usize) -> Vec<Lock> {
    enumerate(b, p, |cells, row, frontier, head| {
        let lock = replay(b, p, &frontier.path(head)).expect("enumerated lock must replay");
        assert_eq!((lock.cells, lock.cleared), (cells, row));
        lock
    })
}

/// Generator projection. Do not build input strings or post-clear boards for
/// all candidates before their fixed logical slots have even been checked.
pub(crate) fn placements(b: &Board, p: usize) -> Vec<(Cells, Option<usize>)> {
    enumerate(b, p, |cells, row, _, _| (cells, row))
}

#[cfg(test)]
#[test]
fn targeted_shortcuts_equal_scalar_sonic_and_full_frontier() {
    for rows in [&[0u16][..], &[1007, 64, 8, 0, 6, 8], &[1016, 712, 975, 262, 14, 59, 24, 112],
                 &[4, 0, 20, 0, 8], &[16, 1007, 71, 15], &[7, 0, 7]] {
        let mut b = [0; crate::HEIGHT];
        b[..rows.len()].copy_from_slice(rows);
        for (p, piece) in RULES.iter().enumerate() {
            for shape in piece.offsets {
                for x in -3..WIDTH {
                    for y in 0..HEIGHT {
                        let cells = shape.map(|(i, j)| (x + i, y + j));
                        if cells.iter().any(|&(x, y)| blocked(&b, x, y)) { continue; }
                        let result = |l: Lock| (l.cells, l.cleared, l.after);
                        assert_eq!(witness(&b, p, cells).map(result),
                            find_lock::<false>(&b, p, cells).map(result));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn mask_motions_match_scalar_fits_drops_and_ordered_evidence() {
    let mut seed = 23u32;
    for n in 0..40 {
        let mut b = [0; crate::HEIGHT];
        for row in &mut b[..n % (crate::HEIGHT + 1)] {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *row = ((seed >> 16) as u16 & FULL) % FULL;
        }
        for (p, piece) in RULES.iter().enumerate() {
            let landings = Landings::new(&b, piece);
            for r in 0..4 {
                for x in -5..=12 {
                    for y in -2..=30 {
                        let q = Pose { x, y, r, turn: None };
                        let fits = piece.fits(&b, q, 0, 0);
                        assert_eq!(landings.fits(q), fits, "n={n} p={p} r={r} x={x} y={y}");
                        if fits {
                            let drop = piece.advance(&b, q, b'S').unwrap();
                            assert_eq!(landings.distance(q), y - drop.y);
                        }
                    }
                }
            }
            let mut expected = Vec::new();
            if can_spawn(&b, p) {
                let mut seen = std::collections::HashSet::new();
                let mut frontier = Frontier::new(piece.spawn);
                let mut head = 0;
                while head < frontier.nodes.len() {
                    let pose = frontier.nodes[head].pose;
                    if !piece.fits(&b, pose, 0, -1) {
                        if let Ok(lock) = replay(&b, p, &frontier.path(head)) {
                            if seen.insert(lock.cells) {
                                expected.push(lock);
                            }
                        }
                    }
                    frontier.expand(piece, head, |q, cmd| piece.advance(&b, q, cmd));
                    frontier.enqueue(piece.advance(&b, pose, b'S').unwrap(), head, b'S');
                    head += 1;
                }
            }
            assert_eq!(locks(&b, p), expected, "n={n} p={p}");
        }
    }
}
