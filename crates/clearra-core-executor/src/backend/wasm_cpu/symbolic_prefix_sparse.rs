//! The same placement proof on a sparse subset domain. A dense matrix with
//! 15 locks would have 512 words per operation and per clear frame. Instead
//! propagate the grounded upper relation from zero, then pack only its live
//! unresolved edges into 64-lane reverse pose queries.
use super::super::{grounded_cut::Inventory, MAX_BOARD64_PIECES};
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

/// The same edge relation as the bulk compiler, consumed existentially.
/// A visited set that has failed all its successors stays dead regardless of
/// the order used to reach it. No successful path, row or rank is retained.
struct Membership<'a> {
    catalog: &'a GeometryCatalog,
    candidate: &'a GeometryCandidate,
    geometry: &'a CandidateGeometry,
    inventory: Option<Inventory>,
    control: &'a ExecutionControl,
    workspace: &'a mut ReachabilityWorkspace,
    work: &'a mut SymbolicPrefixWork,
    frames: Vec<Frame>,
    slots: [u8; MAX_FRAMES],
    dead: [u64; (1 << MAX_BOARD64_PIECES) / 64],
    full: u16,
}

pub(super) fn has_order(
    catalog: &GeometryCatalog,
    candidate: &GeometryCandidate,
    geometry: &CandidateGeometry,
    inventory: Option<Inventory>,
    workspace: &mut ReachabilityWorkspace,
    control: &ExecutionControl,
    work: &mut SymbolicPrefixWork,
) -> Result<bool, SymbolicPrefixRefusal> {
    Membership {
        catalog,
        candidate,
        geometry,
        inventory,
        control,
        workspace,
        work,
        frames: Vec::new(),
        slots: [u8::MAX; MAX_FRAMES],
        dead: [0; (1 << MAX_BOARD64_PIECES) / 64],
        full: (1 << geometry.pieces().len()) - 1,
    }
    .visit(0)
}

impl Membership<'_> {
    fn visit(&mut self, subset: u16) -> Result<bool, SymbolicPrefixRefusal> {
        if subset == self.full {
            return Ok(true);
        }
        if self.work.represented_prefixes.is_multiple_of(64) && self.control.is_cancelled() {
            return Err(Cancelled);
        }
        self.work.represented_prefixes += 1;
        let deleted = self.geometry.symbolic_deleted_rows(subset);
        let slot = &mut self.slots[usize::from(deleted)];
        if *slot == u8::MAX {
            *slot = self.frames.len() as u8;
            append(
                &mut self.frames,
                Frame::compile(
                    self.catalog,
                    self.candidate,
                    self.geometry,
                    deleted,
                    self.work,
                )?,
            )?;
        }
        let (possible, unknown) =
            self.frames[usize::from(*slot)].upper(subset, self.inventory.as_ref(), self.work);
        // Free corridors already prove exact entry. For obstructed ones
        // use the normal ordered kick solver with the actual occupancy.
        // A dead successor needs neither a new pose query nor recursion.
        for mut remaining in [possible & !unknown, unknown] {
            while remaining != 0 {
                let op = remaining.trailing_zeros() as usize;
                remaining &= remaining - 1;
                let bit = 1_u16 << op;
                let child = subset | bit;
                if self.dead[usize::from(child >> 6)] & (1_u64 << (child & 63)) != 0 {
                    continue;
                }
                if unknown & bit != 0 && !self.can_enter(subset, deleted, op)? {
                    continue;
                }
                if self.visit(child)? {
                    return Ok(true);
                }
            }
        }
        self.dead[usize::from(subset >> 6)] |= 1_u64 << (subset & 63);
        Ok(false)
    }

    fn can_enter(
        &mut self,
        subset: u16,
        deleted: u16,
        op: usize,
    ) -> Result<bool, SymbolicPrefixRefusal> {
        let locks = super::target_locks(self.catalog, self.candidate.row_ids()[op], deleted)?;
        let board = self.geometry.symbolic_physical_board(subset, deleted);
        let occupied = occupancy_planes(board, &[], &[], 1, self.work);
        self.work.target_operations += 1;
        self.workspace
            .compile_prefix_target_lanes_from_planes(
                self.catalog,
                self.geometry.pieces()[op],
                &occupied,
                1,
                &locks,
                self.control,
                &mut self.work.pose,
            )
            .map_err(map_relation_error)?
            .map(|lanes| lanes & 1 != 0)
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
        let index = self.index[usize::from(subset)] as usize;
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
            packed.geometry(),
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
        for (cells, expected) in [
            ([3 | (3 << 10), (12 << 20) | (12 << 30)], true),
            ([3 | (3 << 20), (12 << 10) | (12 << 30)], false),
        ] {
            let required = cells[0] | cells[1];
            let catalog = GeometryCatalog::compile_for_required_cells_on_dimensions(
                10,
                4,
                ((1_u64 << 40) - 1) & !required,
                required,
            )
            .unwrap();
            let rows = cells.map(|mask| catalog.skeleton_id(PieceKind::O, mask).unwrap());
            let candidate = GeometryCandidate::from_rows(&catalog, 0, &rows).unwrap();
            let geometry =
                CandidateGeometry::for_symbolic_prefix_completion(&catalog, &candidate, 0).unwrap();
            let control = ExecutionControl::default();
            let mut workspace = ReachabilityWorkspace::default();
            let mut work = SymbolicPrefixWork::default();
            let exists = has_order(
                &catalog,
                &candidate,
                &geometry,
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
            orders.geometry(),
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
