//! The same placement proof on a sparse subset domain. A dense matrix with
//! 15 locks would have 512 words per operation and per clear frame. Instead
//! propagate the grounded upper relation from zero, then pack only its live
//! unresolved edges into 64-lane reverse pose queries.
use super::super::{
    grounded_cut::{full_rows_10, original_row_support, Inventory},
    placement_poset::ValidatedPlacements,
    prefix_dependency::DependencyCatalog,
    reachability::FutureEntry,
    MAX_BOARD64_PIECES,
};
use super::{
    map_relation_error, occupancy_planes, set_bit_indices, CandidateGeometry, CatalogStaticGuard,
    ExecutionControl, ExecutorSearchStage, GeometryCandidate, GeometryCatalog, LockStatus,
    PieceKind, PieceOrderLanguageCache, ReachabilityWorkspace, SearchStageSpan,
    SymbolicPrefixRefusal, SymbolicPrefixWork, WasmExactSearchError, MAX_FRAMES,
};
use SymbolicPrefixRefusal::{Cancelled, InconsistentProjection, RelationLimit};

#[derive(PartialEq, Eq)]
pub(super) struct SparseRelation {
    // Each subset appears once in breadth-first order. Children always have
    // larger indices. Zero serves as the root and also as the unseen marker
    // since no operation has the empty set as its child.
    index: Vec<u32>,
    subsets: Vec<u16>,
    outgoing: Vec<u16>,
}

#[derive(Default)]
struct Frame {
    available: u16,
    static_ground: u16,
    static_block: u16,
    supporting: [u16; MAX_BOARD64_PIECES],
    blocking: [u16; MAX_BOARD64_PIECES],
}

impl Frame {
    fn compile(
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
        geometry: &CandidateGeometry,
        deleted: u16,
        work: &mut SymbolicPrefixWork,
    ) -> Result<Self, SymbolicPrefixRefusal> {
        let (initial, placements) = geometry.symbolic_frame(deleted);
        let placements = &placements[..geometry.pieces().len()];
        let mut frame = Self::default();
        work.frame_count += 1;
        for (op, &row) in candidate.row_ids().iter().enumerate() {
            // A deleted contributor is already placed in every prefix
            // belonging to this frame. Its remaining cells still support
            // and block other locks, but it cannot be a target.
            if placements[op].count_ones() != 4 {
                continue;
            }
            let guard = CatalogStaticGuard::compile(catalog, row, deleted, placements[op], initial);
            match guard.status {
                LockStatus::Missing => continue,
                LockStatus::Invalid => return Err(InconsistentProjection),
                LockStatus::Valid => work.projected_locks += 1,
            }
            frame.available |= 1 << op;
            if guard.static_ground {
                frame.static_ground |= 1 << op;
            }
            if guard.static_block {
                frame.static_block |= 1 << op;
            }
            (frame.supporting[op], frame.blocking[op]) = guard.owners(op, placements);
        }
        Ok(frame)
    }

    fn upper(
        &self,
        subset: u16,
        inventory: Option<&Inventory>,
        work: &mut SymbolicPrefixWork,
    ) -> (u16, u16) {
        let mut pending = self.available & !subset;
        if let Some(inventory) = inventory {
            pending = inventory.permitted(subset, pending);
        }
        let mut possible = 0;
        let mut unknown = 0;
        while pending != 0 {
            let op = pending.trailing_zeros() as usize;
            let bit = 1 << op;
            pending &= pending - 1;
            work.concrete_guards += 1;
            if self.static_ground & bit == 0 && subset & self.supporting[op] == 0 {
                work.ungrounded_rejections += 1;
                continue;
            }
            possible |= bit;
            if self.static_block & bit != 0 || subset & self.blocking[op] != 0 {
                unknown |= bit;
            } else {
                work.harddrop_certificates += 1;
            }
        }
        (possible, unknown)
    }
}

/// Only rows strictly between the lowest and highest occupied rows
/// can be gaps. In the six-row domain that leaves rows 1 through 4.
/// An unplaced skeleton still owns at least one empty cell on each of
/// its occupied rows, so none of them has been deleted. Connected
/// normalized tetrominoes have consecutive local rows: deleting all
/// gaps restores their exact shape, with any deletions below acting
/// only as a vertical translation. No movement is certified here.
///
/// Four 16-bit lanes preserve subset and inventory indices. Try the
/// lowest straight drops first, before higher locks can cover their path.
struct PlacementOrder {
    ordered: [u64; 16],
}

impl PlacementOrder {
    const COPIES: u64 = 0x0001_0001_0001_0001;

    fn new(catalog: &GeometryCatalog, candidate: &GeometryCandidate) -> Self {
        let low_first = FutureEntry::cache_bound(catalog, candidate.row_ids().len()) != 0;
        #[cfg(feature = "local-search-ab")]
        let low_first = low_first && {
            static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *ENABLED.get_or_init(|| std::env::var("CLEARRA_AB_LOW_FIRST").as_deref() != Ok("0"))
        };
        let mut requiring = [0_u16; 4];
        let mut lanes = 0u64;
        for (op, &id) in candidate.row_ids().iter().enumerate() {
            let (occupied, gaps) = catalog.deletion_edges(id);
            let lane = if low_first {
                occupied.trailing_zeros().min(3)
            } else {
                0
            };
            lanes |= 1u64 << (op as u32 + 16 * lane);
            debug_assert_eq!(gaps & !0b011110, 0);
            let mut rows = gaps >> 1;
            while rows != 0 {
                requiring[rows.trailing_zeros() as usize] |= 1 << op;
                rows &= rows - 1;
            }
        }
        let mut blocked = [0u16; 16];
        for live in 1_usize..16 {
            blocked[live] = blocked[live & (live - 1)] | requiring[live.trailing_zeros() as usize];
        }
        Self {
            ordered: blocked.map(|mask| lanes & (u64::from(!mask) * Self::COPIES)),
        }
    }

    #[inline]
    fn queue(&self, deleted: u16, pending: u16) -> u64 {
        self.ordered[usize::from((!deleted >> 1) & 15)] & (u64::from(pending) * Self::COPIES)
    }
}

// Remove full original rows from top to bottom. Deleting a higher row
// leaves every lower index unchanged, including adjacent clears.
#[inline]
fn compact_board(mut board: u64, mut deleted: u16, width: u32) -> u64 {
    while deleted != 0 {
        let row = 15 - deleted.leading_zeros();
        deleted ^= 1 << row;
        let below = (1_u64 << (width * row)) - 1;
        board = (board & below) | ((board >> width) & !below);
    }
    board
}

// A gap-free lock has an unobstructed predecessor on the empty board.
// A split lock may already be sealed by the owners of its required clears.
// Check these before either sparse traversal allocates its subset state.
fn blocked_before_search(
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
    workspace: &mut ReachabilityWorkspace,
    cut: &mut FutureEntry,
    control: &ExecutionControl,
) -> Result<bool, SymbolicPrefixRefusal> {
    for op in set_bit_indices(u64::from(cut.gapped)) {
        if control.is_cancelled() {
            return Err(Cancelled);
        }
        if !cut.refresh(catalog, candidate.row_ids(), workspace, op, 0, 0) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The same edge relation as the bulk compiler, consumed existentially.
/// A visited set that has failed all its successors stays dead regardless of
/// the order used to reach it. A live suffix needs a separate legal entry
/// from each immediate parent. No path, row or rank is retained.
struct Membership<'a> {
    future: Option<FutureEntry>,
    catalog: &'a GeometryCatalog,
    candidate: &'a GeometryCandidate,
    geometry: &'a ValidatedPlacements,
    inventory: Option<Inventory>,
    control: &'a ExecutionControl,
    workspace: &'a mut ReachabilityWorkspace,
    work: &'a mut SymbolicPrefixWork,
    order: PlacementOrder,
    live: [u64; (1 << MAX_BOARD64_PIECES) / 64],
    suffix_first: bool,
    dead: [u64; (1 << MAX_BOARD64_PIECES) / 64],
    full: u16,
}

pub(super) fn has_order(
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
    geometry: &ValidatedPlacements,
    inventory: Option<Inventory>,
    workspace: &mut ReachabilityWorkspace,
    control: &ExecutionControl,
    work: &mut SymbolicPrefixWork,
) -> Result<bool, SymbolicPrefixRefusal> {
    #[cfg(feature = "local-search-ab")]
    let suffix_first = {
        static MODE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *MODE.get_or_init(|| std::env::var("CLEARRA_AB_SUFFIX_FIRST").as_deref() != Ok("0"))
    };
    #[cfg(not(feature = "local-search-ab"))]
    let suffix_first = true;
    let mut future = FutureEntry::new(catalog, candidate);
    if let Some(cut) = &mut future {
        if blocked_before_search(catalog, candidate, workspace, cut, control)? {
            return Ok(false);
        }
        #[cfg(feature = "local-search-ab")]
        {
            static WATCH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if !*WATCH
                .get_or_init(|| std::env::var("CLEARRA_AB_WATCH_SPLITS").as_deref() != Ok("0"))
            {
                cut.gapped = 0;
            }
        }
    }
    Membership {
        future,
        catalog,
        candidate,
        geometry,
        inventory,
        control,
        workspace,
        work,
        order: PlacementOrder::new(catalog, candidate),
        live: [0; (1 << MAX_BOARD64_PIECES) / 64],
        suffix_first,
        dead: [0; (1 << MAX_BOARD64_PIECES) / 64],
        full: (1 << geometry.pieces().len()) - 1,
    }
    .visit(0, catalog.initial_board(), 0, 0)
}

impl Membership<'_> {
    fn visit(
        &mut self,
        subset: u16,
        board: u64,
        blocked: u16,
        delta: u64,
    ) -> Result<bool, SymbolicPrefixRefusal> {
        if subset == self.full {
            return Ok(true);
        }
        if self.work.represented_prefixes.is_multiple_of(64) && self.control.is_cancelled() {
            return Err(Cancelled);
        }
        self.work.represented_prefixes += 1;
        let width = u32::from(self.catalog.width());
        let deleted = if width == 10 {
            full_rows_10(board)
        } else {
            super::super::candidate_row_projection::completed_rows(
                self.catalog.width(),
                self.catalog.height(),
                super::super::extended_board::ExtendedBoard::from_words([board, 0, 0, 0]),
            ) as u16
        };
        if let Some(cut) = &mut self.future {
            if !cut.viable(
                self.catalog,
                self.candidate.row_ids(),
                self.workspace,
                subset,
                board,
                deleted,
                delta,
            ) {
                return Ok(false);
            }
        }
        let (support, mut shadow) = original_row_support(board, deleted, width);
        // Compacting the live rows preserves strict vertical order. Spread
        // each live cell down its original column, skipping no intervening
        // height. The target is unplaced and disjoint from the board.
        let mut shift = width;
        while shift < u64::BITS {
            shadow |= shadow >> shift;
            shift *= 2;
        }
        let pending = self.full & !(subset | blocked);
        debug_assert_eq!(
            pending,
            self.inventory.as_ref().map_or(self.full & !subset, |i| i
                .permitted(subset, self.full & !subset))
        );
        // Only straight drops use the tiers. Keep the exact blocked-entry pass
        // in the old order, including every slide and ordered kick.
        let mut queue = self.order.queue(deleted, pending);
        let mut obstructed = 0;
        while queue != 0 {
            let op = queue.trailing_zeros() as usize & 15;
            queue &= queue - 1;
            let bit = 1_u16 << op;
            let cells = self.geometry.cells[op];
            self.work.concrete_guards += 1;
            if cells & support == 0 {
                self.work.ungrounded_rejections += 1;
                continue;
            }
            let child = subset | bit;
            if self.dead[usize::from(child >> 6)] & (1_u64 << (child & 63)) != 0 {
                continue;
            }
            debug_assert!(self
                .catalog
                .instantiations(self.candidate.row_ids()[op], deleted)
                .next()
                .is_some());
            if shadow & cells != 0 {
                // Reject this whole subset only if no entry can ever
                // exist, even after further clears and extra blockers.
                if let Some(cut) = &self.future {
                    if cut.gapped & bit == 0
                        && self.workspace.future_blocked(
                            self.catalog,
                            self.candidate.row_ids()[op],
                            cut,
                            board,
                            deleted,
                        )
                    {
                        return Ok(false);
                    }
                }
                obstructed |= bit;
                continue;
            }
            self.work.harddrop_certificates += 1;
            if self.suffix(child, board | cells, op, blocked)? {
                return Ok(true);
            }
        }
        while obstructed != 0 {
            let op = obstructed.trailing_zeros() as usize;
            obstructed &= obstructed - 1;
            let child = subset | (1 << op);
            let next = board | self.geometry.cells[op];
            // Existence requires both predicates. A failed completion
            // eliminates *all* approaches to this child. A successful
            // completion alone never authorizes the obstructed move.
            if self.suffix_first {
                if self.suffix(child, next, op, blocked)? && self.can_enter(board, deleted, op)? {
                    return Ok(true);
                }
            } else if self.can_enter(board, deleted, op)?
                && self.suffix(child, next, op, blocked)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn suffix(
        &mut self,
        subset: u16,
        board: u64,
        op: usize,
        blocked: u16,
    ) -> Result<bool, SymbolicPrefixRefusal> {
        let word = usize::from(subset >> 6);
        let bit = 1_u64 << (subset & 63);
        if self.live[word] & bit != 0 {
            return Ok(true);
        }
        let next_blocked = self.inventory.as_ref().map_or(0, |i| {
            i.blocked_after(
                subset,
                super::super::piece_index(self.geometry.pieces()[op]),
                blocked,
            )
        });
        let found = self.visit(subset, board, next_blocked, self.geometry.cells[op])?;
        if found {
            self.live[word] |= bit;
        } else {
            self.dead[word] |= bit;
        }
        Ok(found)
    }

    fn can_enter(
        &mut self,
        board: u64,
        deleted: u16,
        op: usize,
    ) -> Result<bool, SymbolicPrefixRefusal> {
        let locks = super::target_locks(self.catalog, self.candidate.row_ids()[op], deleted)?;
        let board = compact_board(board, deleted, u32::from(self.catalog.width()));
        self.work.target_operations += 1;
        self.work.projected_locks += 1;
        let piece = self.geometry.pieces()[op];
        if piece == PieceKind::O {
            if let Some(reached) = self
                .workspace
                .sparse_o_entry(self.catalog, board, &locks[0])
            {
                return Ok(reached);
            }
        }
        self.workspace
            .compile_prefix_target_board(
                self.catalog,
                piece,
                board,
                &locks,
                self.control,
                &mut self.work.pose,
            )
            .map_err(map_relation_error)?
            .ok_or(RelationLimit)
    }
}

struct Pending {
    unknown: u16,
    // Before reverse closure this identifies the clear frame. Afterwards
    // it links the parents with pending pose queries in that same frame.
    frame_or_next: u16,
}

fn append<T>(items: &mut Vec<T>, item: T) -> Result<(), SymbolicPrefixRefusal> {
    items.try_reserve(1).map_err(|_| RelationLimit)?;
    items.push(item);
    Ok(())
}

impl SparseRelation {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn compile(
        catalog: &GeometryCatalog,
        candidate: &GeometryCandidate,
        geometry: &CandidateGeometry,
        inventory: Option<Inventory>,
        workspace: &mut ReachabilityWorkspace,
        control: &ExecutionControl,
        work: &mut SymbolicPrefixWork,
        profile_scale: u64,
    ) -> Result<Self, SymbolicPrefixRefusal> {
        let upper_span =
            SearchStageSpan::begin_scaled(ExecutorSearchStage::StrictPrefixUpper, profile_scale);
        // Before source saturation the consumer needs every successful
        // order. Only a proof ruling out the entire candidate can bypass it.
        if inventory.is_some() && candidate.ilc_dependency_checked() {
            if let Some(mut cut) = FutureEntry::new(catalog, candidate) {
                if blocked_before_search(catalog, candidate, workspace, &mut cut, control)? {
                    upper_span.finish(0);
                    return Ok(Self {
                        index: Vec::new(),
                        subsets: Vec::new(),
                        outgoing: Vec::new(),
                    });
                }
            }
        }
        let count = 1_usize << geometry.pieces().len();
        let full = (count - 1) as u16;
        let mut index = Vec::new();
        index.try_reserve_exact(count).map_err(|_| RelationLimit)?;
        index.resize(count, 0);
        let mut relation = Self {
            index,
            subsets: Vec::new(),
            outgoing: Vec::new(),
        };
        append(&mut relation.subsets, 0)?;
        let mut pending = Vec::new();
        let mut frames = Vec::new();
        let mut frame_indices = [usize::MAX; MAX_FRAMES];
        let mut cursor = 0;
        while cursor < relation.subsets.len() {
            if cursor % 64 == 0 && control.is_cancelled() {
                return Err(Cancelled);
            }
            let subset = relation.subsets[cursor];
            if subset == full {
                append(&mut relation.outgoing, 0)?;
                break;
            }
            let deleted = geometry.symbolic_deleted_rows(subset);
            let slot = &mut frame_indices[usize::from(deleted)];
            if *slot == usize::MAX {
                *slot = frames.len();
                append(
                    &mut frames,
                    Frame::compile(catalog, candidate, geometry, deleted, work)?,
                )?;
            }
            let (possible, unknown) = frames[*slot].upper(subset, inventory.as_ref(), work);
            append(
                &mut pending,
                Pending {
                    unknown,
                    frame_or_next: deleted,
                },
            )?;
            append(&mut relation.outgoing, possible)?;
            for op in set_bit_indices(u64::from(possible)) {
                let child = subset | (1 << op);
                let id = &mut relation.index[usize::from(child)];
                if *id == 0 {
                    *id = relation.subsets.len() as u32;
                    append(&mut relation.subsets, child)?;
                }
            }
            cursor += 1;
        }
        work.represented_prefixes += cursor as u64;
        drop(frames);
        if relation.index[usize::from(full)] == 0 {
            upper_span.finish(0);
            relation.clear();
            return Ok(relation);
        }

        // Remove edges with no optimistic completion, then batch the exact
        // kick checks by (deleted rows, target operation). Different board
        // states occupy different lanes even when they have the same frame.
        relation.prune_dead(full, &mut work.upper_composition_words);
        let mut head = [u16::MAX; MAX_FRAMES];
        let mut targets = [0_u16; MAX_FRAMES];
        for (parent, entry) in pending.iter_mut().enumerate() {
            let live = entry.unknown & relation.outgoing[parent];
            work.upper_pruned_unknown_edges += u64::from((entry.unknown ^ live).count_ones());
            if live != 0 {
                let frame = usize::from(entry.frame_or_next);
                work.upper_remaining_unknown_edges += u64::from(live.count_ones());
                targets[frame] |= live;
                entry.unknown = live;
                entry.frame_or_next = head[frame];
                head[frame] = parent as u16;
            }
        }
        upper_span.finish(1);
        let reverse_span =
            SearchStageSpan::begin_scaled(ExecutorSearchStage::StrictPrefixReverse, profile_scale);
        let mut changed = false;
        for (frame, operations) in targets.into_iter().enumerate().filter(|&(_, ops)| ops != 0) {
            let (initial, placements) = geometry.symbolic_frame(frame as u16);
            work.packed_frame_projections += 1;
            for op in set_bit_indices(u64::from(operations)) {
                let row = candidate.row_ids()[op];
                let locks = super::target_locks(catalog, row, frame as u16)?;
                let mut next = head[frame];
                work.upper_reloaded_placements += 1;
                while next != u16::MAX {
                    let mut parents = [0_u16; 64];
                    let mut owners = [0_u64; MAX_BOARD64_PIECES];
                    let mut lanes = 0;
                    while next != u16::MAX && lanes < 64 {
                        let parent = usize::from(next);
                        let entry = &pending[parent];
                        next = entry.frame_or_next;
                        if entry.unknown & (1 << op) == 0 {
                            continue;
                        }
                        parents[lanes] = parent as u16;
                        for owner in set_bit_indices(u64::from(relation.subsets[parent])) {
                            owners[owner] |= 1_u64 << lanes;
                        }
                        lanes += 1;
                    }
                    if lanes == 0 {
                        break;
                    }
                    let active = u64::MAX >> (64 - lanes);
                    let occupied = occupancy_planes(
                        initial,
                        &placements[..geometry.pieces().len()],
                        &owners,
                        active,
                        work,
                    );
                    work.target_operations += 1;
                    let allowed = workspace
                        .compile_prefix_target_lanes_from_planes(
                            catalog,
                            geometry.pieces()[op],
                            &occupied,
                            active,
                            &locks,
                            control,
                            &mut work.pose,
                        )
                        .map_err(map_relation_error)?
                        .ok_or(RelationLimit)?;
                    for lane in set_bit_indices(active & !allowed) {
                        relation.outgoing[usize::from(parents[lane])] &= !(1 << op);
                        changed = true;
                    }
                }
            }
        }
        reverse_span.finish(1);
        drop(pending);
        if control.is_cancelled() {
            return Err(Cancelled);
        }
        let closure_span =
            SearchStageSpan::begin_scaled(ExecutorSearchStage::StrictPrefixLanguage, profile_scale);
        if changed {
            relation.prune_dead(full, &mut work.composition_words);
        }
        relation.retain_reachable();
        closure_span.finish(1);
        Ok(relation)
    }

    fn prune_dead(&mut self, full: u16, words: &mut usize) {
        for index in (0..self.subsets.len()).rev() {
            let subset = self.subsets[index];
            *words += 1;
            for op in set_bit_indices(u64::from(self.outgoing[index])) {
                let child = subset | (1 << op);
                if child != full && self.outgoing[self.index[usize::from(child)] as usize] == 0 {
                    self.outgoing[index] &= !(1 << op);
                }
            }
        }
    }

    fn clear(&mut self) {
        self.subsets.clear();
        self.outgoing.clear();
    }

    fn retain_reachable(&mut self) {
        if self.outgoing[0] == 0 {
            self.clear();
            return;
        }
        // Use a high marker bit to discard islands disconnected by a
        // failed kick. Children occur later so compaction cannot clobber
        // a pending input or a previously published output.
        const REACHED: u32 = 1 << 31;
        self.index[0] = REACHED;
        let mut write = 0;
        for read in 0..self.subsets.len() {
            let subset = self.subsets[read];
            if self.index[usize::from(subset)] & REACHED == 0 {
                continue;
            }
            self.index[usize::from(subset)] = write as u32;
            let allowed = self.outgoing[read];
            for op in set_bit_indices(u64::from(allowed)) {
                self.index[usize::from(subset | (1 << op))] = REACHED;
            }
            self.subsets[write] = subset;
            self.outgoing[write] = allowed;
            write += 1;
        }
        self.subsets.truncate(write);
        self.outgoing.truncate(write);
    }

    pub(super) fn allowed(&self, subset: u16) -> u16 {
        let Some(&index) = self.index.get(usize::from(subset)) else {
            return 0;
        };
        let index = index as usize;
        if self.subsets.get(index) == Some(&subset) {
            self.outgoing[index]
        } else {
            0
        }
    }

    pub(super) fn language(
        &self,
        pieces: &[PieceKind],
        cache: &mut PieceOrderLanguageCache,
        work: &mut SymbolicPrefixWork,
    ) -> Result<Option<u32>, WasmExactSearchError> {
        if self.subsets.is_empty() {
            return Ok(None);
        }
        #[cfg(any(
            test,
            all(
                feature = "local-search-ab",
                feature = "parallel",
                not(target_family = "wasm")
            )
        ))]
        {
            work.language_states += self.subsets.len() as u64;
        }
        work.language_transitions += self
            .outgoing
            .iter()
            .map(|mask| mask.count_ones() as usize)
            .sum::<usize>();
        cache.compile_traversed_subset_masks(
            pieces,
            &self.subsets,
            &self.outgoing,
            &self.index,
            true,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::wasm_cpu::symbolic_prefix_orders::SymbolicPrefixOrders;
    use clearra_rules::kicks::KickTableProfileId;

    #[test]
    fn sparse_original_board_matches_every_clear_frame_and_missing_column() {
        // A hole in the tenth column leaves the lower nine bits set.
        // A hole in any other column leaves the tenth bit set.
        for deleted in 0..64_u16 {
            for hole in 0..10 {
                let mut board = 0_u64;
                let mut physical = 0_u64;
                for row in (0..6).rev() {
                    let mut cells = 0x3ff_u64;
                    if deleted & (1 << row) == 0 {
                        cells ^= 1 << ((hole + row) % 10);
                        physical = (physical << 10) | cells;
                    }
                    board = (board << 10) | cells;
                }
                assert_eq!(full_rows_10(board), deleted);
                assert_eq!(compact_board(board, deleted, 10), physical);
            }
        }
    }

    #[test]
    fn sparse_gap_blocks_match_every_unplaced_skeleton_and_clear_frame() {
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, 6, 0, (1_u64 << 60) - 1)
                .unwrap();
        for id in 0..catalog.skeleton_count() as u32 {
            let candidate = GeometryCandidate::from_rows(&catalog, 0, &[id]).unwrap();
            let order = PlacementOrder::new(&catalog, &candidate);
            for deleted in 0..64_u16 {
                if deleted & catalog.skeleton_occupied_rows(id) == 0 {
                    let queue = order.queue(deleted, 1);
                    assert!(queue.count_ones() <= 1);
                    assert_eq!(order.queue(deleted, 0), 0);
                    assert_eq!(
                        queue != 0,
                        catalog.instantiations(id, deleted).next().is_some(),
                        "row={id}, deleted={deleted}"
                    );
                }
            }
        }
    }

    #[test]
    fn sparse_tiers_preserve_each_pending_operation_once() {
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, 6, 0, (1_u64 << 60) - 1)
                .unwrap();
        let ids: Vec<_> = (0..6)
            .step_by(2)
            .flat_map(|y| {
                (0..10)
                    .step_by(2)
                    .map(move |x| (3 | (3u64 << 10)) << (10 * y + x))
            })
            .map(|cells| catalog.skeleton_id(PieceKind::O, cells).unwrap())
            .collect();
        let candidate = GeometryCandidate::from_rows(&catalog, 0, &ids).unwrap();
        let order = PlacementOrder::new(&catalog, &candidate);
        for pending in 0..(1u16 << 15) {
            let mut queue = order.queue(0, pending);
            let mut remaining = pending;
            while queue != 0 {
                let bit = 1u16 << (queue.trailing_zeros() & 15);
                assert_ne!(remaining & bit, 0);
                remaining ^= bit;
                queue &= queue - 1;
            }
            assert_eq!(remaining, 0);
        }
    }

    #[test]
    fn sparse_o_slide_and_closed_pocket_match_ordered_reverse() {
        let required = 3 | (3 << 10);
        // At x=0 the roof blocks a direct drop. An O can slide from
        // x=1 at floor height until the cell at x=2 also becomes occupied.
        for (initial, expected) in [(1 << 20, true), ((1 << 20) | 4, false)] {
            let catalog =
                GeometryCatalog::compile_for_required_cells_on_dimensions(10, 3, initial, required)
                    .unwrap();
            let id = catalog.skeleton_id(PieceKind::O, required).unwrap();
            let candidate = GeometryCandidate::from_rows(&catalog, 0, &[id]).unwrap();
            assert!(ValidatedPlacements::for_empty_finish(&catalog, &candidate).is_none());
            let geometry = CandidateGeometry::for_symbolic_prefix_completion(
                &catalog,
                &candidate,
                initial | required,
            )
            .unwrap();
            let mut workspace = ReachabilityWorkspace::default();
            workspace.configure_kick_profile(KickTableProfileId::Jstris180, false);
            let control = ExecutionControl::default();
            let mut work = SymbolicPrefixWork::default();
            let exists = has_order(
                &catalog,
                &candidate,
                &geometry.placements,
                None,
                &mut workspace,
                &control,
                &mut work,
            )
            .unwrap();
            assert_eq!(exists, expected);
            assert_eq!(work.target_operations, 1);
            let locks = super::super::target_locks(&catalog, id, 0).unwrap();
            let reference = workspace
                .compile_prefix_target_board(
                    &catalog,
                    PieceKind::O,
                    initial,
                    &locks,
                    &control,
                    &mut work.pose,
                )
                .unwrap();
            assert_eq!(reference, Some(exists));
        }
    }

    #[test]
    fn sparse_dependency_matches_packed_language_with_a_late_t_kick() {
        use PieceKind::{L, O, T};
        let initial = 0x3e0f_c3e3;
        let catalog = GeometryCatalog::compile_for_required_cells_on_dimensions(
            10,
            3,
            initial,
            ((1 << 30) - 1) & !initial,
        )
        .unwrap();
        let rows = [(O, 0x0030_0c00), (T, 0x201c), (L, 0x01c0_1000)]
            .map(|(piece, cells)| catalog.skeleton_id(piece, cells).unwrap());
        let candidate = GeometryCandidate::from_rows(&catalog, 0, &rows).unwrap();
        let control = ExecutionControl::default();
        let mut workspace = ReachabilityWorkspace::default();
        let mut work = SymbolicPrefixWork::default();
        let packed = SymbolicPrefixOrders::compile_product_with_workspace(
            &catalog,
            &candidate,
            KickTableProfileId::Srs90,
            &control,
            &mut workspace,
            &mut work,
            0,
        )
        .unwrap();
        let mut sparse_work = SymbolicPrefixWork::default();
        let sparse = SparseRelation::compile(
            &catalog,
            &candidate,
            packed.geometry(),
            None,
            &mut workspace,
            &control,
            &mut sparse_work,
            0,
        )
        .unwrap();
        assert!(sparse_work.upper_remaining_unknown_edges > 0);
        assert_ne!(sparse.allowed(0), 0);
        let mut lazy = SymbolicPrefixWork::default();
        assert!(has_order(
            &catalog,
            &candidate,
            &packed.geometry().placements,
            None,
            &mut workspace,
            &control,
            &mut lazy
        )
        .unwrap());
        assert!(lazy.target_operations > 0, "the kick is required");

        for &prefix in &sparse.subsets {
            let packed_mask = packed
                .live_operations_after(prefix)
                .fold(0, |mask, (operation, _)| mask | (1 << operation));
            assert_eq!(sparse.allowed(prefix), packed_mask);
        }
        let mut cache = PieceOrderLanguageCache::default();
        let root = packed
            .compile_product_language(&mut cache, &mut work)
            .unwrap();
        assert!(root.is_some());
        assert_eq!(
            sparse
                .language(packed.geometry().pieces(), &mut cache, &mut sparse_work)
                .unwrap(),
            root,
        );
    }

    #[test]
    fn lazy_membership_matches_sparse_completion_for_crossed_clear_dependencies() {
        for width in [8_u8, 10] {
            for (cells, expected) in [
                (
                    [3 | (3 << width), (12 << (2 * width)) | (12 << (3 * width))],
                    true,
                ),
                (
                    [3 | (3 << (2 * width)), (12 << width) | (12 << (3 * width))],
                    false,
                ),
            ] {
                let required = cells[0] | cells[1];
                let catalog = GeometryCatalog::compile_for_required_cells_on_dimensions(
                    width,
                    4,
                    ((1_u64 << (4 * width)) - 1) & !required,
                    required,
                )
                .unwrap();
                let rows = cells.map(|mask| catalog.skeleton_id(PieceKind::O, mask).unwrap());
                let candidate = GeometryCandidate::from_rows(&catalog, 0, &rows).unwrap();
                let geometry =
                    CandidateGeometry::for_symbolic_prefix_completion(&catalog, &candidate, 0)
                        .unwrap();
                let placements =
                    ValidatedPlacements::for_empty_finish(&catalog, &candidate).unwrap();
                assert_eq!(placements.pieces(), geometry.pieces());
                assert_eq!(placements.cells, geometry.placements.cells);
                let control = ExecutionControl::default();
                let mut workspace = ReachabilityWorkspace::default();
                let mut work = SymbolicPrefixWork::default();
                let exists = has_order(
                    &catalog,
                    &candidate,
                    &placements,
                    None,
                    &mut workspace,
                    &control,
                    &mut work,
                )
                .unwrap();
                let complete = SparseRelation::compile(
                    &catalog,
                    &candidate,
                    &geometry,
                    None,
                    &mut workspace,
                    &control,
                    &mut work,
                    0,
                )
                .unwrap();
                assert_eq!(exists, expected);
                assert_eq!(exists, complete.allowed(0) != 0);
            }
        }
    }

    #[test]
    fn sparse_op7p7_replays_slide_and_half_turn_after_a_clear() {
        use crate::reachability_reference::{
            reference_entry_lock_anchors, reference_spawn_lock_anchors,
            ReferenceReachabilityEntryPose,
        };
        use clearra_core_domain::piece::rotation::RotationState::{Left, Right, Two, Zero};
        use KickTableProfileId::{Jstris180, Srs90};
        use PieceKind::{I, J, L, O, S, T, Z};

        const AFTER_TOP_CLEAR: u64 = 0x0003_7fc3_f0f8_7e3f;
        // Queue O | TLZOJSI | TZISLOJ. Hold O, swap at the first bag's I,
        // swap again at the second bag's O, then release O at the end.
        // Masks use the original six rows. Rotation and anchor refer to the
        // physical board immediately before the lock, after any row clears.
        let path = [
            (T, 0x0000_0000_0000_0807, Zero, 0),
            (L, 0x0000_0000_3008_0200, Left, 8),
            (Z, 0x0000_0000_8030_0400, Right, 10),
            (O, 0x0000_0000_00c0_3000, Zero, 12),
            (J, 0x000c_0100_4000_0000, Right, 30),
            (S, 0x0000_1803_0000_0000, Zero, 32),
            (O, 0x0003_00c0_0000_0000, Zero, 38),
            (T, 0x0000_0000_0000_4038, Zero, 3), // slide left along the floor
            (Z, 0x00c0_6000_0000_0000, Zero, 44),
            (I, 0x0f00_0000_0000_0000, Zero, 56),
            (S, 0x0030_0600_0000_0000, Two, 41), // clears the top row
            (L, 0x0000_0000_0004_01c0, Zero, 6), // requires a half turn
            (I, 0x0000_8020_0802_0000, Right, 7),
            (J, 0x0000_0010_0401_8000, Left, 5),
            (O, 0x0000_000c_0300_0000, Zero, 4),
        ];
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, 6, 0, (1_u64 << 60) - 1)
                .unwrap();
        let rows = path.map(|(piece, cells, _, _)| catalog.skeleton_id(piece, cells).unwrap());
        let candidate = GeometryCandidate::from_rows(&catalog, 0, &rows).unwrap();
        let mut workspace = ReachabilityWorkspace::default();
        for profile in [Jstris180, Srs90] {
            let orders = SymbolicPrefixOrders::compile_product_with_workspace(
                &catalog,
                &candidate,
                profile,
                &ExecutionControl::default(),
                &mut workspace,
                &mut SymbolicPrefixWork::default(),
                0,
            )
            .unwrap();
            let mut prefix = 0;
            let mut filled = 0_u64;
            for (step, (piece, cells, rotation, anchor)) in path.into_iter().enumerate() {
                let op = candidate.row_ids().binary_search(&rows[step]).unwrap();
                // The 90-degree relation may prune earlier prefixes that
                // have no completion. Only compare the disputed edge there.
                if profile == Jstris180 || step == 11 {
                    let geometry = orders.geometry();
                    let deleted = geometry.symbolic_deleted_rows(prefix);
                    let board = (0..6).rev().fold(0_u64, |board, y| {
                        let row = (filled >> (10 * y)) & 0x3ff;
                        if row == 0x3ff {
                            board
                        } else {
                            (board << 10) | row
                        }
                    });
                    assert_eq!(geometry.symbolic_physical_board(prefix, deleted), board);
                    if step == 11 {
                        assert_eq!(deleted, 1 << 5);
                        assert_eq!(board, AFTER_TOP_CLEAR);
                    }
                    // Positive witnesses start upright in one open column.
                    // For rejection, allow even the entire set of sky entries.
                    let locks = if profile == Jstris180 {
                        let entry = ReferenceReachabilityEntryPose {
                            rotation: Zero,
                            x: 4,
                            y: if piece == O { 6 } else { 8 },
                        };
                        reference_entry_lock_anchors(10, 6, board, piece, profile, &[entry])
                    } else {
                        reference_spawn_lock_anchors(10, 6, board, piece, profile)
                    }
                    .unwrap();
                    let reached = locks[rotation.quarter_turns() as usize] & (1_u64 << anchor) != 0;
                    assert_eq!(reached, profile == Jstris180, "{profile:?} step {step}");
                    let allowed = orders.live_operations_after(prefix).any(|(id, _)| id == op);
                    assert_eq!(allowed, reached, "{profile:?} step {step}");
                }
                prefix |= 1 << op;
                filled |= cells;
            }
            assert_eq!(prefix, orders.terminal_prefix());
        }

        // Starting at this boundary prevents the existential search from
        // moving the L earlier. No remaining first lock is legal with SRS90.
        let tail = GeometryCatalog::compile_for_required_cells_on_dimensions(
            10,
            5,
            AFTER_TOP_CLEAR,
            ((1_u64 << 50) - 1) & !AFTER_TOP_CLEAR,
        )
        .unwrap();
        let rows = [11, 12, 13, 14].map(|step| {
            let (piece, cells, _, _) = path[step];
            let row = tail.skeleton_id(piece, cells).unwrap();
            let locks = reference_spawn_lock_anchors(10, 5, AFTER_TOP_CLEAR, piece, Srs90).unwrap();
            for lock in tail.instantiations(row, 0) {
                let anchor = lock.lock_y as usize * 10 + lock.x as usize;
                assert_eq!(
                    locks[lock.rotation.quarter_turns() as usize] & (1 << anchor),
                    0
                );
            }
            row
        });
        let candidate = GeometryCandidate::from_rows(&tail, 0, &rows).unwrap();
        let geometry =
            CandidateGeometry::for_symbolic_prefix_completion(&tail, &candidate, 0).unwrap();
        for profile in [Jstris180, Srs90] {
            workspace.configure_kick_profile(profile, false);
            let exists = has_order(
                &tail,
                &candidate,
                &geometry.placements,
                None,
                &mut workspace,
                &ExecutionControl::default(),
                &mut SymbolicPrefixWork::default(),
            )
            .unwrap();
            assert_eq!(exists, profile == Jstris180);
        }
    }

    #[test]
    fn sparse_dependency_preserves_high_operation_bits_across_row_clears() {
        // One explicit mixed tiling, no geometric family or queue enumeration.
        let catalog =
            GeometryCatalog::compile_for_required_cells_on_dimensions(10, 6, 0, (1_u64 << 60) - 1)
                .unwrap();
        let mut rows = Vec::new();
        for y in [0, 2, 4] {
            for line in y..y + 2 {
                rows.push(
                    catalog
                        .skeleton_id(PieceKind::I, 15 << (10 * line))
                        .unwrap(),
                );
            }
            for x in [4, 6, 8] {
                rows.push(
                    catalog
                        .skeleton_id(PieceKind::O, (3 | (3 << 10)) << (10 * y + x))
                        .unwrap(),
                );
            }
        }
        let candidate = GeometryCandidate::from_rows(&catalog, 0, &rows).unwrap();
        let mut work = SymbolicPrefixWork::default();
        let orders = SymbolicPrefixOrders::compile_product_with_workspace(
            &catalog,
            &candidate,
            KickTableProfileId::Srs90,
            &ExecutionControl::default(),
            &mut ReachabilityWorkspace::default(),
            &mut work,
            0,
        )
        .unwrap();
        assert_eq!(orders.terminal_prefix(), 0x7fff);
        let mut lazy = SymbolicPrefixWork::default();
        assert!(has_order(
            &catalog,
            &candidate,
            &orders.geometry().placements,
            None,
            &mut ReachabilityWorkspace::default(),
            &ExecutionControl::default(),
            &mut lazy,
        )
        .unwrap());
        assert!(lazy.represented_prefixes < work.represented_prefixes);
        let mut prefix = 0;
        for row in rows {
            let operation = candidate
                .row_ids()
                .iter()
                .position(|&id| id == row)
                .unwrap();
            assert!(orders
                .live_operations_after(prefix)
                .any(|(op, _)| op == operation));
            prefix |= 1 << operation;
        }
        assert_eq!(prefix, orders.terminal_prefix());
        assert!(work.represented_prefixes < (1 << 15) - 1);
        let mut cache = PieceOrderLanguageCache::default();
        let root = orders
            .compile_product_language(&mut cache, &mut work)
            .unwrap()
            .unwrap();
        assert_eq!(cache.node(root).unwrap().remaining_depth, 15);
    }
}
