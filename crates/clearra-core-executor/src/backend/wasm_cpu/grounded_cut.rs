//! Cheap necessary lock orders. Every allowed lock ignores the entire
//! approach path, including every spin, kick and possible obstruction.
use super::{
    catalog::GeometryCatalog, geometry::GeometryCandidate, piece_index,
    prefix_dependency::DependencyCatalog, supply_cut::SupplyCut, MAX_BOARD64_PIECES,
};
use crate::performance::{ExecutorSearchStage, SearchStageSpan};
use clearra_problem::SearchProblem;

const FLOOR: u64 = 0x3ff;

#[derive(Clone, Copy, Default)]
struct Operation {
    cells: u64,
    rows: u16,
    gaps: u16,
    kind: usize,
}

// Operation masks belong to exactly one candidate. Reuse them when
// expanding the same candidate's concrete graph after the bounded search.
#[derive(Clone, Copy)]
pub(super) struct Inventory {
    kinds: [u16; 7],
    supply: [u8; 7],
    depth: usize,
}

impl Inventory {
    pub(super) fn permitted(&self, placed: u16, mut pending: u16) -> u16 {
        if (placed.count_ones() as usize) < self.depth {
            for (&mask, &limit) in self.kinds.iter().zip(&self.supply) {
                if (placed & mask).count_ones() >= u32::from(limit) {
                    pending &= !mask;
                }
            }
        }
        pending
    }
}

struct Prefix {
    operations: [Operation; MAX_BOARD64_PIECES],
    inventory: Inventory,
    all: u16,
    stop: usize,
    // A collision evicts the previous entry. An exact subset determines
    // the same target cells, deleted rows and placed piece inventory.
    failed: [u16; 64],
    budget: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Impossible,
    // A relaxed prefix exists. Never use this as a build witness.
    Possible,
    // Unsupported geometry or exhausted budget. Continue exact search.
    Unknown,
}

pub(super) fn screen(
    problem: &SearchProblem,
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
) -> (Decision, Option<Inventory>) {
    // Local comparison only. 0 bypasses the screen, 1 stops at the
    // bag boundary, 2 also tests grounding to the end. Production (3)
    // stops at the boundary and reuses the inventory in the exact graph.
    #[cfg(feature = "local-search-ab")]
    let mode = *{
        static MODE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        MODE.get_or_init(|| {
            std::env::var("CLEARRA_AB_GROUNDED_CUT")
                .ok()
                .and_then(|x| x.parse().ok())
                .unwrap_or(3)
        })
    };
    #[cfg(not(feature = "local-search-ab"))]
    let mode = 3;
    if mode == 0 {
        return (Decision::Unknown, None);
    }
    let Some(cut) = SupplyCut::for_problem(problem) else {
        return (Decision::Unknown, None);
    };
    let span = SearchStageSpan::begin(ExecutorSearchStage::WasmCandidateGroundedCut);
    let (decision, inventory) = decide(catalog, candidate, cut, mode == 2, 128);
    span.finish(u64::from(decision == Decision::Impossible));
    (decision, if mode >= 3 { inventory } else { None })
}

pub(super) fn decide(
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
    cut: SupplyCut,
    complete: bool,
    budget: usize,
) -> (Decision, Option<Inventory>) {
    let rows = candidate.row_ids();
    if catalog.width() != 10 || catalog.height() > 6 || rows.len() > 15 || rows.len() <= cut.depth {
        return (Decision::Unknown, None);
    }
    // Preserve the exact verifier's preclear-normalization error.
    let initial = catalog.initial_board();
    if initial != 0 && (0..catalog.height()).any(|y| (initial >> (10 * y)) & FLOOR == FLOOR) {
        return (Decision::Unknown, None);
    }
    let mut totals = [0; 7];
    let mut prefix = Prefix {
        operations: [Operation::default(); MAX_BOARD64_PIECES],
        inventory: Inventory {
            kinds: [0; 7],
            supply: [0; 7],
            depth: cut.depth,
        },
        all: (1 << rows.len()) - 1,
        stop: if complete { rows.len() } else { cut.depth },
        failed: [0; 64],
        budget,
    };
    for (index, &id) in rows.iter().enumerate() {
        let row = catalog.skeleton(id);
        let kind = piece_index(row.piece);
        totals[kind] += 1;
        prefix.inventory.kinds[kind] |= 1 << index;
        let (occupied, gaps) = catalog.deletion_edges(id);
        prefix.operations[index] = Operation {
            cells: row.cells,
            rows: occupied as u16,
            gaps: gaps as u16,
            kind,
        };
    }
    let Some(counts) = cut.counts_for(totals) else {
        return (Decision::Unknown, None);
    };
    prefix.inventory.supply = counts;
    (prefix.visit(0, initial, 0, 0, 0), Some(prefix.inventory))
}

impl Prefix {
    fn visit(
        &mut self,
        used: u16,
        board: u64,
        deleted: u16,
        blocked: u16,
        depth: usize,
    ) -> Decision {
        if depth == self.stop {
            return Decision::Possible;
        }
        let slot = usize::from(used.wrapping_mul(40_503) >> 10);
        if used != 0 && self.failed[slot] == used {
            return Decision::Impossible;
        }
        if self.budget == 0 {
            return Decision::Unknown;
        }
        self.budget -= 1;
        let mut pending = self.all & !used;
        if depth < self.inventory.depth {
            pending &= !blocked;
        }
        // Coordinates stay in the original field. Propagate support through
        // deleted rows from bottom to top, including consecutive line clears.
        let mut support = (board << 10) | FLOOR;
        let mut gone = deleted;
        while gone != 0 {
            let lane = FLOOR << (gone.trailing_zeros() * 10);
            gone &= gone - 1;
            support = (support & !(lane << 10)) | ((support & lane) << 10);
        }
        while pending != 0 {
            let bit = pending & pending.wrapping_neg();
            pending ^= bit;
            let op = self.operations[bit.trailing_zeros() as usize];
            if op.gaps & !deleted != 0 || op.cells & support == 0 {
                continue;
            }
            let child = used | bit;
            let same = self.inventory.kinds[op.kind];
            let unavailable = if depth < self.inventory.depth
                && (child & same).count_ones() >= u32::from(self.inventory.supply[op.kind])
            {
                blocked | same
            } else {
                blocked
            };
            let next = board | op.cells;
            let mut lines = deleted;
            let mut touched = op.rows;
            while touched != 0 {
                let row = touched.trailing_zeros();
                touched &= touched - 1;
                if (next >> (row * 10)) & FLOOR == FLOOR {
                    lines |= 1 << row;
                }
            }
            let result = self.visit(child, next, lines, unavailable, depth + 1);
            if result != Decision::Impossible {
                return result;
            }
        }
        self.failed[slot] = used;
        Decision::Impossible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_bag_mask_expires_at_the_boundary_and_respects_extra_draws() {
        // Three instances of one kind (two available), two of another
        // (one available). A swap changes the order but never these bounds.
        let inventory = Inventory {
            kinds: [0b00111, 0b11000, 0, 0, 0, 0, 0],
            supply: [2, 1, 1, 1, 1, 1, 1],
            depth: 3,
        };
        assert_eq!(inventory.permitted(0b00001, 0b11110), 0b11110);
        assert_eq!(inventory.permitted(0b00011, 0b11100), 0b11000);
        assert_eq!(inventory.permitted(0b01001, 0b10110), 0b00110);
        assert_eq!(inventory.permitted(0b01011, 0b10100), 0b10100);
    }
}
