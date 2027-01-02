//! One-bag generation, ordered chain search and independent Naga Eyes proofs.
use clearra_core_domain::piece::piece_kind::PieceKind;

pub mod proof;
pub mod field_proof;
pub mod physics;
pub use physics::{Board, Cells, Lock, can_spawn, replay, validate_board, witness};
pub mod direct;
pub use direct::{audit, check_route, direct, direct_stops, reference};
mod bag;
mod bounds;
mod generate;
mod spin_order;
pub use bag::{compile, permutations, verify};
pub use generate::{field_coverage, field_layouts, audit_field, Advance, Candidate, Generator, Stats, chain};

pub const PIECES: &[u8; 7] = b"IOTSZJL";
pub const KINDS: usize = 7;
pub const HEIGHT: usize = 24;
pub const E: usize = 0;
pub const H: usize = 1;
pub const ALL: usize = 127;
pub const RANKS: usize = 5040;
pub const GOAL: usize = 40;
pub const WORDS: usize = RANKS.div_ceil(64);

pub fn kind(p: usize) -> PieceKind {
    PieceKind::STANDARD_TETROMINOES[p]
}

pub type Queue = [usize; 7];
pub type Mask = [u64; WORDS];
pub type Coverage = [[Mask; 2]; 2];
pub fn contains(mask: &Mask, rank: usize) -> bool {
    mask[rank / 64] & (1 << (rank % 64)) != 0
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub start: Board,
    pub slots: [Option<Cells>; 7],
    pub progress: usize,
    pub lines: usize,
}
impl Plan {
    pub fn terminal(&self) -> bool {
        self.progress.checked_add(self.lines) == Some(GOAL)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Node {
    pub board: Board,
    pub deleted: u32,
    pub spawns: usize,
    pub edges: [Option<Lock>; 7],
    pub accepting: bool,
    pub present: bool,
}

pub type Graph = [Node; 128];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Step {
    pub piece: usize,
    pub action: char,
}
pub type Route = Vec<Step>;
pub type Paths = [Option<Route>; 2];

/// Allowed modes at a bag boundary. A plan must cover every requested entry,
/// but may choose a different allowed exit for each permutation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Modes {
    Empty,
    Held,
    Both,
}

impl Modes {
    pub fn indices(self) -> &'static [usize] {
        match self {
            Self::Empty => &[E],
            Self::Held => &[H],
            Self::Both => &[E, H],
        }
    }
}

pub fn accepted(row: &[Mask; 2], exits: Modes) -> Mask {
    match exits {
        Modes::Empty => row[E],
        Modes::Held => row[H],
        Modes::Both => std::array::from_fn(|i| row[E][i] | row[H][i]),
    }
}

/// A complete last word has 48 low bits and 16 padding bits.
pub fn first_missing(mask: &Mask) -> Option<usize> {
    mask.iter().enumerate().find_map(|(word, bits)| {
        (*bits != u64::MAX).then(|| word * 64 + bits.trailing_ones() as usize)
    }).filter(|&rank| rank < RANKS)
}

pub fn count(mask: &Mask) -> usize {
    mask.iter().map(|word| word.count_ones() as usize).sum()
}

pub fn universal(c: &Coverage, entries: Modes, exits: Modes) -> bool {
    entries.indices().iter().all(|&m| count(&accepted(&c[m], exits)) == RANKS)
}

/// For a nonterminal bag, discard a strict superset only if a smaller set of
/// exits suffices for every requested entry and permutation.
pub fn minimal_exits(c: &Coverage, entries: Modes) -> Vec<Modes> {
    let mut choices = Vec::new();
    for exits in [Modes::Empty, Modes::Held] {
        if universal(c, entries, exits) {
            choices.push(exits);
        }
    }
    if choices.is_empty() && universal(c, entries, Modes::Both) {
        choices.push(Modes::Both);
    }
    choices
}

#[cfg(test)]
pub(crate) fn fixture(text: &str, progress: usize) -> Plan {
    let mut plan = Plan { progress, lines: 1, ..Plan::default() };
    let mut sizes = [0; KINDS];
    for (y, row) in text.lines().rev().enumerate() {
        for (x, ch) in row.bytes().enumerate() {
            if ch == b'#' {
                plan.start[y] |= 1 << x;
            } else if ch != b'.' {
                let p = PIECES.iter().position(|&piece| piece == ch).unwrap();
                let cells = plan.slots[p].get_or_insert([(0, 0); 4]);
                cells[sizes[p]] = (x as i8, y as i8);
                sizes[p] += 1;
            }
        }
    }
    plan
}
