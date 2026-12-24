//! Exact reverse Boolean reachability for the realizations of one operation.
//!
//! Each lane is one immutable board and uses the template's real forward
//! transition semantics. Reaching a sky seed proves that lane. Only a fully
//! exhausted lane is an exact miss. Allocation failure refuses the relation;
//! cancellation and resource refusal are never negative movement answers.

use std::collections::VecDeque;

use clearra_core_domain::execution_cancellation::ExecutionControl;

use super::super::WasmExactSearchError;
use super::{
    InstantiatedRealization, PrefixPoseWork, ReachabilityTemplate, State, INVALID_STATE_INDEX,
    INVALID_STATE_MASK,
};

const WORD_BITS: usize = u64::BITS as usize;
const MAX_POSES: usize = u16::MAX as usize;
const CANCEL_INTERVAL: usize = 64;

// A sparse membership query already has one compact board. Keep the
// reverse traversal and its kick priority identical for both layouts.
pub(super) trait Occupancy {
    const SINGLE: bool = false;
    fn vertical_shadow(&self, _width: u8) -> u64 {
        0
    }
    #[inline]
    fn vertical_clear(&self, cells: u64, shadow: u64) -> bool {
        cells & shadow == 0
    }
    fn valid(&self, area: usize, lanes: u64, work: &mut PrefixPoseWork) -> bool;
    fn free_lanes(&self, cells: u64, lanes: u64, work: &mut PrefixPoseWork) -> u64;
}

impl Occupancy for u64 {
    const SINGLE: bool = true;

    fn vertical_shadow(&self, width: u8) -> u64 {
        // Valid compact targets have at most six rows. Project each
        // occupied cell onto every lower cell of its column once.
        let mut shadow = *self;
        for shift in [width, 2 * width, 4 * width] {
            shadow |= shadow >> shift;
        }
        shadow
    }
    fn valid(&self, area: usize, lanes: u64, work: &mut PrefixPoseWork) -> bool {
        work.plane_validation_terms += 1;
        lanes == 1 && *self >> area == 0
    }

    #[inline]
    fn free_lanes(&self, cells: u64, _: u64, work: &mut PrefixPoseWork) -> u64 {
        // A single word tests the entire footprint, including empty sky.
        work.pose_cell_terms += 1;
        u64::from(*self & cells == 0)
    }
}

impl Occupancy for [u64; WORD_BITS] {
    fn valid(&self, area: usize, lanes: u64, work: &mut PrefixPoseWork) -> bool {
        for (cell, &owners) in self.iter().enumerate() {
            work.plane_validation_terms += 1;
            let allowed = if cell < area { lanes } else { 0 };
            if owners & !allowed != 0 {
                return false;
            }
        }
        true
    }

    #[inline]
    fn free_lanes(&self, mut cells: u64, mut lanes: u64, work: &mut PrefixPoseWork) -> u64 {
        while cells != 0 && lanes != 0 {
            lanes &= !self[cells.trailing_zeros() as usize];
            cells &= cells - 1;
            work.pose_cell_terms += 1;
        }
        lanes
    }
}

#[derive(Clone, Copy, Default)]
struct Pose {
    free: u64,
    visited: u64,
    pending: u64,
}

// Compact boards and canonical target poses repeat across neighboring
// tilings and deletion frames. Cache only the Boolean on the *physical*
// board, with the immutable rule and dimensions pinned by the workspace.
// Hash collisions evict an answer; they cannot authorize a hit.
#[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
#[derive(Clone, Copy, Default)]
struct ScalarEntry {
    board: u64,
    footprint: u64,
    poses: u64,
}

#[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
impl ScalarEntry {
    // Low bit is reserved for a complete answer. Encode the exact sequence
    // of up to four (rotation,x,y) seeds, including its length and kind.
    fn key(piece: usize, board: u64, locks: &[InstantiatedRealization]) -> Option<Self> {
        if !(1..=4).contains(&locks.len()) {
            return None;
        }
        let footprint = locks[0].lock_mask;
        let mut poses = ((piece << 3) | locks.len()) as u64;
        for lock in locks {
            if lock.lock_mask != footprint
                || !(0..10).contains(&lock.x)
                || !(0..6).contains(&lock.lock_y)
            {
                return None;
            }
            poses = (poses << 9)
                | (u64::from(lock.rotation.quarter_turns()) << 7)
                | (u64::from(lock.x as u8) << 3)
                | u64::from(lock.lock_y as u8);
        }
        Some(Self {
            board,
            footprint,
            poses: poses << 1,
        })
    }

    fn lookup(self, key: Self, observed: u64) -> Option<bool> {
        ((self.board ^ key.board) & observed == 0
            && self.footprint == key.footprint
            && self.poses & !1 == key.poses)
            .then_some(self.poses & 1 != 0)
    }
}

// Record the cells needed to reproduce each collision result, including
// the earlier targets of ordered kicks. Free tests require every cell
// empty, while one occupied cell suffices to reproduce a collision.
#[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
struct GuardedBoard {
    board: u64,
    observed: std::cell::Cell<u64>,
}

#[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
impl GuardedBoard {
    #[inline]
    fn clear(&self, cells: u64) -> bool {
        let hit = cells & self.board;
        let required = if hit == 0 {
            cells
        } else {
            hit & hit.wrapping_neg()
        };
        self.observed.set(self.observed.get() | required);
        hit == 0
    }
}

#[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
impl Occupancy for GuardedBoard {
    const SINGLE: bool = true;
    #[inline]
    fn vertical_clear(&self, cells: u64, _: u64) -> bool {
        // Transpose the shadow query to the entire upward corridor.
        self.clear(super::harddrop_path_mask(cells, 10))
    }
    fn valid(&self, area: usize, lanes: u64, work: &mut PrefixPoseWork) -> bool {
        self.board.valid(area, lanes, work)
    }
    #[inline]
    fn free_lanes(&self, cells: u64, _: u64, work: &mut PrefixPoseWork) -> u64 {
        work.pose_cell_terms += 1;
        u64::from(self.clear(cells))
    }
}

#[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
#[derive(Clone, Copy, Default)]
struct EntryGuard {
    // observed & board must stay occupied, observed & !board must stay empty.
    entry: ScalarEntry,
    observed: u64,
}

/// Worker-owned storage, invalidated on dimension and profile changes.
#[derive(Default)]
pub(super) struct ReverseScratch {
    // Lanes cache free masks. For one board the collision test itself
    // is cheaper and the same bitmap records only visited poses.
    pose_bits: Vec<u64>,
    poses: Vec<Pose>,
    queue: VecDeque<u16>,
    #[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
    entry_memo: Vec<ScalarEntry>,
    #[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
    guards: Vec<[EntryGuard; 2]>,
}

impl ReverseScratch {
    #[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
    pub(super) fn clear_entries(&mut self) {
        self.entry_memo = Vec::new();
        self.guards = Vec::new();
    }

    #[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
    pub(super) fn entry_slots(width: u8, height: u8) -> (usize, usize) {
        if (width, height) != (10, 6) {
            return (0, 0);
        }
        static SLOTS: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();
        *SLOTS.get_or_init(|| {
            let slots = |name, count| {
                if std::env::var(name).as_deref() == Ok("1") {
                    count
                } else {
                    0
                }
            };
            (
                slots("CLEARRA_AB_ENTRY_MEMO", 1 << 13),
                slots("CLEARRA_AB_ENTRY_GUARD", 1 << 10),
            )
        })
    }

    #[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn memoized_entry(
        &mut self,
        template: &ReachabilityTemplate,
        piece: usize,
        board: u64,
        locks: &[InstantiatedRealization],
        control: &ExecutionControl,
        work: &mut PrefixPoseWork,
        (capacity, buckets): (usize, usize),
    ) -> Result<Option<bool>, WasmExactSearchError> {
        if control.is_cancelled() {
            return Err(WasmExactSearchError::Cancelled);
        }
        // Allocation failure and out-of-domain inputs keep the exact traversal.
        let key = ScalarEntry::key(piece, board, locks);
        let exact = key.filter(|_| capacity != 0).and_then(|key| {
            if self.entry_memo.is_empty() {
                self.entry_memo.try_reserve_exact(capacity).ok()?;
                self.entry_memo.resize(capacity, ScalarEntry::default());
            }
            let mix = board ^ key.footprint.rotate_left(21);
            let slot = (mix.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 48) as usize
                & (self.entry_memo.len() - 1);
            Some((slot, key))
        });
        if let Some((slot, key)) = exact {
            if let Some(answer) = self.entry_memo[slot].lookup(key, u64::MAX) {
                return Ok(Some(answer));
            }
        }
        let guarded = key
            .filter(|_| {
                buckets != 0 && (template.width, template.height) == (10, 6) && board >> 60 == 0
            })
            .and_then(|key| {
                if self.guards.is_empty() {
                    self.guards.try_reserve_exact(buckets).ok()?;
                    self.guards.resize(buckets, [EntryGuard::default(); 2]);
                }
                let slot = (key.poses.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 48) as usize
                    & (self.guards.len() - 1);
                Some((slot, key))
            });
        let reached = if let Some((slot, mut key)) = guarded {
            for previous in self.guards[slot] {
                if let Some(answer) = previous.entry.lookup(key, previous.observed) {
                    return Ok(Some(answer));
                }
            }
            let input = GuardedBoard {
                board,
                observed: std::cell::Cell::new(0),
            };
            let answer =
                compile_prefix_target::<true>(template, &input, 1, locks, control, work, self)?;
            if let Some(bit) = answer {
                key.poses |= bit;
                self.guards[slot] = [
                    EntryGuard {
                        entry: key,
                        observed: input.observed.get(),
                    },
                    self.guards[slot][0],
                ];
            }
            answer
        } else {
            compile_prefix_target::<true>(template, &board, 1, locks, control, work, self)?
        };
        if let (Some((slot, mut key)), Some(bit)) = (exact, reached) {
            key.poses |= bit;
            self.entry_memo[slot] = key;
        }
        Ok(reached.map(|bit| bit != 0))
    }

    pub(super) fn checked_retained_upper_bound(
        states: u128,
        width: u8,
        height: u8,
    ) -> Option<u128> {
        #[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
        let extra = {
            let (exact, guards) = Self::entry_slots(width, height);
            exact * core::mem::size_of::<ScalarEntry>()
                + guards * core::mem::size_of::<[EntryGuard; 2]>()
        };
        #[cfg(not(all(feature = "local-search-ab", feature = "placement-dependency-pc")))]
        let extra = {
            let _ = (width, height);
            0
        };
        states
            .checked_mul((core::mem::size_of::<Pose>() + 2 * core::mem::size_of::<u16>()) as u128)?
            .checked_add(
                states
                    .checked_add(63)?
                    .checked_div(64)?
                    .checked_mul(core::mem::size_of::<u64>() as u128)?,
            )?
            .checked_add(extra as u128)
    }

    pub(super) fn retained_bytes(&self) -> usize {
        #[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
        let extra = self.entry_memo.capacity() * core::mem::size_of::<ScalarEntry>()
            + self.guards.capacity() * core::mem::size_of::<[EntryGuard; 2]>();
        #[cfg(not(all(feature = "local-search-ab", feature = "placement-dependency-pc")))]
        let extra = 0;
        extra
            + self.poses.capacity() * core::mem::size_of::<Pose>()
            + self.queue.capacity() * core::mem::size_of::<u16>()
            + self.pose_bits.capacity() * core::mem::size_of::<u64>()
    }

    fn start<'a, B: Occupancy>(
        &'a mut self,
        occupied: &'a B,
        lanes: u64,
        state_count: usize,
        width: u8,
        work: &mut PrefixPoseWork,
    ) -> Option<ReverseRelation<'a, B>> {
        // A witnessed, refused, or cancelled query may have left queued
        // states. Reset its entire frontier and visibility before reuse.
        self.queue.clear();
        let word_count = state_count.div_ceil(WORD_BITS);
        if word_count > self.pose_bits.len() {
            self.pose_bits
                .try_reserve_exact(word_count - self.pose_bits.len())
                .ok()?;
            self.pose_bits.resize(word_count, 0);
        }
        self.pose_bits.fill(0);
        if !B::SINGLE && state_count > self.poses.len() {
            self.poses
                .try_reserve_exact(state_count - self.poses.len())
                .ok()?;
            self.poses.resize(state_count, Pose::default());
        }
        self.queue.try_reserve_exact(state_count).ok()?;
        work.peak_logical_bytes = work.peak_logical_bytes.max(
            core::mem::size_of::<Self>()
                + core::mem::size_of::<ReverseRelation<'_, B>>()
                + core::mem::size_of_val(occupied)
                + self.retained_bytes(),
        );
        Some(ReverseRelation {
            scratch: self,
            shadow: occupied.vertical_shadow(width),
            occupied,
            lanes,
        })
    }
}

struct ReverseRelation<'a, B> {
    scratch: &'a mut ReverseScratch,
    shadow: u64,
    occupied: &'a B,
    lanes: u64,
}

impl<B: Occupancy> ReverseRelation<'_, B> {
    #[inline]
    fn visited(&self, index: usize) -> u64 {
        if B::SINGLE {
            (self.scratch.pose_bits[index / WORD_BITS] >> (index % WORD_BITS)) & 1
        } else {
            self.scratch.poses[index].visited
        }
    }

    #[inline]
    fn free(
        &mut self,
        template: &ReachabilityTemplate,
        index: usize,
        work: &mut PrefixPoseWork,
    ) -> u64 {
        if B::SINGLE {
            let cells = template.state_masks[index];
            work.pose_domains += 1;
            return if cells == INVALID_STATE_MASK {
                0
            } else {
                self.occupied.free_lanes(cells, 1, work)
            };
        }
        let known = &mut self.scratch.pose_bits[index / WORD_BITS];
        let bit = 1_u64 << (index % WORD_BITS);
        if *known & bit == 0 {
            let cells = template.state_masks[index];
            let free = if cells == INVALID_STATE_MASK {
                0
            } else {
                self.occupied.free_lanes(cells, self.lanes, work)
            };
            // The first query of this pose initializes all of its state.
            self.scratch.poses[index] = Pose {
                free,
                ..Pose::default()
            };
            *known |= bit;
            work.pose_domains += 1;
        }
        self.scratch.poses[index].free
    }

    fn enqueue(&mut self, index: usize, lanes: u64, priority: bool) {
        if B::SINGLE {
            if lanes != 0 && self.visited(index) == 0 {
                self.scratch.pose_bits[index / WORD_BITS] |= 1_u64 << (index % WORD_BITS);
                if priority {
                    self.scratch.queue.push_front(index as u16);
                } else {
                    self.scratch.queue.push_back(index as u16);
                }
            }
            return;
        }
        // Every seed, translation and rotation computes the source's free
        // lanes first, so it cannot enqueue a pose with stale visitation.
        debug_assert_ne!(
            self.scratch.pose_bits[index / WORD_BITS] & (1_u64 << (index % WORD_BITS)),
            0
        );
        let pose = &mut self.scratch.poses[index];
        let unseen = lanes & !pose.visited;
        if unseen != 0 {
            if pose.pending == 0 {
                if priority {
                    self.scratch.queue.push_front(index as u16);
                } else {
                    self.scratch.queue.push_back(index as u16);
                }
            }
            pose.pending |= unseen;
            pose.visited |= unseen;
        }
    }

    // A horizontal or first-success kick predecessor is already free and
    // has a legal continuation to the requested lock in each input lane.
    // Test the whole vertical run here, before examining further edges.
    // A sky exit proves a forward drop plus that continuation. A blocker
    // only stops this shortcut. The ordinary queue still visits every
    // intermediate height for lateral moves and kicks.
    #[inline]
    fn discover<const SONIC: bool, const GROUND_FIRST: bool>(
        &mut self,
        template: &ReachabilityTemplate,
        index: usize,
        lanes: u64,
        work: &mut PrefixPoseWork,
    ) -> u64 {
        if !SONIC {
            self.enqueue(index, lanes, false);
            return 0;
        }
        let unseen = lanes & !self.visited(index);
        if unseen == 0 {
            return 0;
        }
        let mut vertical = unseen;
        let mut pose = index;
        // Every valid pose has the same horizontal footprint as its
        // vertical translations. The compact template admits every pose
        // above the field as a sky seed. Keep blocked poses in the queue
        // so every intermediate-height slide and kick remains reachable.
        if B::SINGLE {
            work.translation_terms += 1;
            vertical = u64::from(
                self.occupied
                    .vertical_clear(template.state_masks[index], self.shadow),
            );
        }
        while !B::SINGLE && vertical != 0 && !template.is_sky_seed(pose) {
            // Translation slot zero reverses an ordinary downward step.
            let next = template.reverse_translation_sources[pose][0];
            if next == INVALID_STATE_INDEX {
                vertical = 0;
                break;
            }
            work.translation_terms += 1;
            pose = usize::from(next);
            // An enqueued pose on this lane already failed its vertical
            // probe, or inherited that fact along free down edges.
            vertical &= self.free(template, pose, work) & !self.scratch.poses[pose].visited;
        }
        let blocked = unseen & !vertical;
        if blocked != 0 {
            // A grounded predecessor can be the landing of a sonic drop.
            // Prefer it without splitting a mixed word or requeueing an
            // existing pose. Airborne predecessors stay in the same search.
            let priority = GROUND_FIRST
                && !self.scratch.queue.is_empty()
                && (B::SINGLE || self.scratch.poses[index].pending == 0)
                && {
                    let down = template.translation_targets[index][0];
                    if down == INVALID_STATE_INDEX {
                        true
                    } else {
                        work.ground_terms += 1;
                        blocked & !self.free(template, usize::from(down), work) != 0
                    }
                };
            self.enqueue(index, blocked, priority);
        }
        vertical
    }

    fn pop(&mut self) -> Option<(usize, u64)> {
        let current = usize::from(self.scratch.queue.pop_front()?);
        let pending = if B::SINGLE {
            1
        } else {
            core::mem::take(&mut self.scratch.poses[current].pending)
        };
        Some((current, pending))
    }
}

/// BLOCKED reuses a preceding harddrop_path_mask check on every input
/// lane. Standalone callers with unknown corridors use false.
pub(super) fn compile_prefix_target<const BLOCKED: bool>(
    template: &ReachabilityTemplate,
    occupied: &impl Occupancy,
    lanes: u64,
    locks: &[InstantiatedRealization],
    control: &ExecutionControl,
    work: &mut PrefixPoseWork,
    scratch: &mut ReverseScratch,
) -> Result<Option<u64>, WasmExactSearchError> {
    #[cfg(all(feature = "local-search-ab", not(target_family = "wasm")))]
    {
        static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
        match *MODE.get_or_init(|| match std::env::var("CLEARRA_AB_SONIC_DROP").as_deref() {
            Ok("0") => 0,
            Ok("1") => 1,
            _ => 2,
        }) {
            0 => {
                return reverse_target::<false, false, false>(
                    template, occupied, lanes, locks, control, work, scratch,
                )
            }
            1 => {
                return reverse_target::<true, false, BLOCKED>(
                    template, occupied, lanes, locks, control, work, scratch,
                )
            }
            _ => (),
        }
    }
    reverse_target::<true, true, BLOCKED>(template, occupied, lanes, locks, control, work, scratch)
}

fn reverse_target<const SONIC: bool, const GROUND_FIRST: bool, const BLOCKED: bool>(
    template: &ReachabilityTemplate,
    occupied: &impl Occupancy,
    lanes: u64,
    locks: &[InstantiatedRealization],
    control: &ExecutionControl,
    work: &mut PrefixPoseWork,
    scratch: &mut ReverseScratch,
) -> Result<Option<u64>, WasmExactSearchError> {
    let check = || {
        if control.is_cancelled() {
            Err(WasmExactSearchError::Cancelled)
        } else {
            Ok(())
        }
    };
    check()?;
    work.attempted_relations += 1;
    let state_count = template.state_masks.len();
    if lanes == 0
        || !(1..=10).contains(&template.width)
        || !(1..=6).contains(&template.height)
        || !(1..=MAX_POSES).contains(&state_count)
    {
        return Ok(None);
    }
    let Some(first) = locks.first() else {
        return Ok(None);
    };
    if first.lock_mask.count_ones() != 4 {
        return Ok(None);
    }
    let mut seeds = [None; 4];
    for (i, lock) in locks.iter().enumerate() {
        if i.is_multiple_of(CANCEL_INTERVAL) {
            check()?;
        }
        // Realizations may share a result only for one concrete operation.
        // Validate each pose against that exact footprint, not just its anchor.
        if lock.lock_mask != first.lock_mask || lock.lock_y >= template.height as i8 {
            return Ok(None);
        }
        let Some(index) = super::state_index(
            template.width,
            template.ceiling,
            State {
                rotation: lock.rotation,
                x: lock.x,
                y: lock.lock_y,
            },
        ) else {
            return Ok(None);
        };
        if template.state_masks[index] != lock.lock_mask {
            return Ok(None);
        }
        let seed = &mut seeds[lock.rotation.quarter_turns() as usize];
        let pose = (index, lock.lock_y == 0);
        if seed.is_some_and(|previous| previous != pose) {
            return Ok(None);
        }
        *seed = Some(pose);
    }
    let area = usize::from(template.width) * usize::from(template.height);
    if !occupied.valid(area, lanes, work) {
        return Ok(None);
    }
    // The sparse and packed upper relations, frame queries and witness
    // replay all remove direct drops before requesting exact entry. The
    // corridor is the union of the footprint shifted by every whole row.
    // Check the precondition against this batch's actual occupancy.
    #[cfg(debug_assertions)]
    if BLOCKED {
        let corridor = super::harddrop_path_mask(first.lock_mask, template.width);
        let clear = occupied.free_lanes(corridor, lanes, &mut PrefixPoseWork::default());
        debug_assert_eq!(clear, 0, "unobstructed lane in blocked target batch");
    }
    work.lane_boards += u64::from(lanes.count_ones());
    let Some(mut relation) = scratch.start(occupied, lanes, state_count, template.width, work)
    else {
        check()?;
        return Ok(None);
    };
    let mut unresolved = 0_u64;
    let mut reached = 0_u64;
    for (seed, is_floor) in seeds.into_iter().flatten() {
        let mut grounded = relation.free(template, seed, work);
        let down = template.translation_targets[seed][0];
        if grounded != 0 && !is_floor && down != INVALID_STATE_INDEX {
            work.ground_terms += 1;
            grounded &= !relation.free(template, usize::from(down), work);
        }
        unresolved |= grounded;
        if BLOCKED {
            // Realizations were checked against exactly the same footprint.
            // This proof applies only to seeds. A lateral move or ordered
            // kick may still enter from an unobstructed column.
            relation.enqueue(seed, grounded, false);
        } else {
            reached |= relation.discover::<SONIC, false>(template, seed, grounded & !reached, work);
        }
    }
    unresolved &= !reached;

    let mut worklist_pops = 0_usize;
    let maximum_pops = state_count * lanes.count_ones() as usize;
    let mut action_terms = 0_u64;
    while unresolved != 0 {
        let Some((current, pending)) = relation.pop() else {
            // A lane with no incoming edge from outside its grounded
            // seeds ends here after just those seeds. Above, lateral and
            // ordered kick predecessors include airborne poses, so there
            // is no additional soft-drop search to perform.
            break;
        };
        if worklist_pops.is_multiple_of(CANCEL_INTERVAL) {
            check()?;
        }
        worklist_pops += 1;
        // Each enqueue contributes at least one previously unseen pose/lane.
        // This is a termination invariant, not an empirical work cutoff.
        debug_assert!(worklist_pops <= maximum_pops);
        work.worklist_pops += 1;
        let mut delta = pending & unresolved;
        if delta == 0 {
            continue;
        }
        work.reached_pose_lanes += u64::from(delta.count_ones());
        if !SONIC && template.is_sky_seed(current) {
            reached |= delta;
            unresolved &= !delta;
            continue;
        }
        // A free upward step inherits its parent's failed vertical probe.
        // Otherwise the same sky path followed by one down step would
        // have resolved the parent. Queue the step for nonvertical edges.
        // The local reference instead probes at every pop.
        let [above, left, right] = template.reverse_translation_sources[current];
        if above != INVALID_STATE_INDEX {
            let above = usize::from(above);
            work.translation_terms += 1;
            let first = delta & relation.free(template, above, work);
            let mut vertical = first;
            let mut pose = above;
            while !SONIC && vertical != 0 {
                if template.is_sky_seed(pose) {
                    reached |= vertical;
                    unresolved &= !vertical;
                    delta &= !vertical;
                    break;
                }
                let next = template.reverse_translation_sources[pose][0];
                if next == INVALID_STATE_INDEX {
                    break;
                }
                work.translation_terms += 1;
                pose = usize::from(next);
                vertical &= relation.free(template, pose, work);
            }
            if delta == 0 {
                continue;
            }
            relation.enqueue(above, first & delta, false);
        }
        for source in [left, right] {
            if source != INVALID_STATE_INDEX {
                action_terms += 1;
                work.translation_terms += 1;
                let source = usize::from(source);
                let added = delta & relation.free(template, source, work);
                let proved =
                    relation.discover::<SONIC, GROUND_FIRST>(template, source, added, work);
                reached |= proved;
                unresolved &= !proved;
                delta &= !proved;
                if delta == 0 {
                    break;
                }
            }
        }
        if delta == 0 {
            continue;
        }
        let start = template.reverse_rotation_offsets[current] as usize;
        let end = template.reverse_rotation_offsets[current + 1] as usize;
        for &rotation in &template.reverse_rotation_sources[start..end] {
            action_terms += 1;
            if action_terms.is_multiple_of(CANCEL_INTERVAL as u64) {
                check()?;
            }
            work.ordered_kick_terms += 1;
            let source = usize::from(rotation.source);
            // Each visited source already has a path to this operation
            // on that lane. Its kick priority cannot add a new path here.
            let mut added =
                delta & relation.free(template, source, work) & !relation.visited(source);
            if added == 0 {
                continue;
            }
            for &prior in super::reverse_rotation_prior_targets(template, rotation) {
                if added == 0 {
                    break;
                }
                action_terms += 1;
                if action_terms.is_multiple_of(CANCEL_INTERVAL as u64) {
                    check()?;
                }
                work.ordered_kick_terms += 1;
                // Current is already known free. Any earlier free target
                // wins, even if that earlier pose was already visited.
                added &= !relation.free(template, usize::from(prior), work);
            }
            let proved = relation.discover::<SONIC, GROUND_FIRST>(template, source, added, work);
            reached |= proved;
            unresolved &= !proved;
            delta &= !proved;
            if delta == 0 {
                break;
            }
        }
    }

    check()?;
    work.completed_relations += 1;
    Ok(Some(reached))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use clearra_core_domain::piece::piece_kind::PieceKind;
    use clearra_core_domain::piece::rotation::RotationState;
    use clearra_rules::kicks::KickTableProfileId;

    use super::*;
    use crate::reachability_reference;

    fn planes(boards: &[(usize, u64)]) -> ([u64; WORD_BITS], u64) {
        let mut occupied = [0_u64; WORD_BITS];
        let mut lanes = 0_u64;
        for &(lane, mut board) in boards {
            let bit = 1_u64 << lane;
            lanes |= bit;
            while board != 0 {
                occupied[board.trailing_zeros() as usize] |= bit;
                board &= board - 1;
            }
        }
        (occupied, lanes)
    }

    #[test]
    fn reverse_target_lanes_match_independent_primitive_across_profiles() {
        let width = 10;
        let height = 4;
        let boards = [
            (0, 0),
            (3, 0x4002),
            (8, 0x4802),
            (23, 0x03_9ff4_a4a4),
            (63, 0x3f_5022_07e7),
        ];
        let (occupied, lanes) = planes(&boards);
        let control = ExecutionControl::default();
        let mut observed_witness = false;
        let mut observed_miss = false;
        let mut observed_realization_union = false;
        let mut scratch = ReverseScratch::default();
        for profile in [
            KickTableProfileId::Srs90,
            KickTableProfileId::SrsPlus,
            KickTableProfileId::SrsX,
            KickTableProfileId::Jstris180,
            KickTableProfileId::NoKick,
        ] {
            #[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
            scratch.clear_entries();
            for piece in PieceKind::STANDARD_TETROMINOES {
                let template = ReachabilityTemplate::compile(width, height, piece, profile);
                let reference = boards.map(|(lane, board)| {
                    (
                        lane,
                        board,
                        reachability_reference::reference_spawn_lock_anchors(
                            width, height, board, piece, profile,
                        )
                        .unwrap(),
                    )
                });
                let mut targets = BTreeMap::<u64, Vec<InstantiatedRealization>>::new();
                for (index, &mask) in template.state_masks.iter().enumerate() {
                    if mask.count_ones() != 4 {
                        continue;
                    }
                    let state = super::super::state_from_index(width, template.ceiling, index);
                    targets
                        .entry(mask)
                        .or_default()
                        .push(InstantiatedRealization {
                            lock_mask: mask,
                            rotation: state.rotation,
                            x: state.x,
                            lock_y: state.y,
                        });
                }
                for locks in targets.values().step_by(7) {
                    let mut work = PrefixPoseWork::default();
                    let actual = compile_prefix_target::<false>(
                        &template,
                        &occupied,
                        lanes,
                        locks,
                        &control,
                        &mut work,
                        &mut scratch,
                    )
                    .unwrap()
                    .expect("bounded concrete operation");
                    assert_eq!(work.completed_relations, 1);
                    assert_eq!(
                        reverse_target::<false, false, false>(
                            &template,
                            &occupied,
                            lanes,
                            locks,
                            &control,
                            &mut PrefixPoseWork::default(),
                            &mut scratch,
                        )
                        .unwrap(),
                        Some(actual)
                    );
                    observed_realization_union |= locks.len() > 1;
                    for (lane, board, anchors) in reference {
                        let expected = locks.iter().any(|lock| {
                            let cell = lock.lock_y as usize * usize::from(width) + lock.x as usize;
                            anchors[lock.rotation.quarter_turns() as usize] & (1_u64 << cell) != 0
                        });
                        assert_eq!(
                            actual & (1_u64 << lane) != 0,
                            expected,
                            "{profile:?} {piece:?} lane {lane} locks {locks:?}"
                        );
                        if board & super::super::harddrop_path_mask(locks[0].lock_mask, width) != 0
                        {
                            let mut single = PrefixPoseWork::default();
                            let reached = compile_prefix_target::<true>(
                                &template,
                                &board,
                                1,
                                locks,
                                &control,
                                &mut single,
                                &mut scratch,
                            )
                            .unwrap();
                            assert_eq!(
                                reached,
                                Some(u64::from(expected)),
                                "{profile:?} {piece:?} board={board:#x}"
                            );
                            assert_eq!(single.plane_validation_terms, 1);
                            #[cfg(all(
                                feature = "local-search-ab",
                                feature = "placement-dependency-pc"
                            ))]
                            {
                                // Force every different query into one slot and
                                // require the second identical probe to hit.
                                let mut repeated = PrefixPoseWork::default();
                                for _ in 0..2 {
                                    let answer = scratch
                                        .memoized_entry(
                                            &template,
                                            super::super::piece_index(piece),
                                            board,
                                            locks,
                                            &control,
                                            &mut repeated,
                                            (1, 0),
                                        )
                                        .unwrap();
                                    assert_eq!(answer, Some(expected));
                                }
                                assert_eq!(repeated.attempted_relations, 1);
                            }
                        }
                        observed_witness |= expected;
                        observed_miss |= !expected;
                    }
                }
            }
        }
        assert!(observed_witness && observed_miss && observed_realization_union);
    }

    #[test]
    fn single_board_matches_forward_locks_across_six_rows_with_mixed_scratch() {
        // Reuse one scratch across both representations and shapes.
        // The board words include low roofs, overhangs and open sky.
        let boards = [
            (0, 0x0030_0000_4002_u64),
            (8, 0x0400_00f8_0240_0d80),
            (63, 0x05ff_0002_0048_0020),
        ];
        let (occupied, lanes) = planes(&boards);
        let control = ExecutionControl::default();
        let mut scratch = ReverseScratch::default();
        let profile = KickTableProfileId::Jstris180;
        for piece in PieceKind::STANDARD_TETROMINOES {
            let template = ReachabilityTemplate::compile(10, 6, piece, profile);
            let reference = boards.map(|(lane, board)| {
                (
                    lane,
                    board,
                    reachability_reference::reference_spawn_lock_anchors(
                        10, 6, board, piece, profile,
                    )
                    .unwrap(),
                )
            });
            for (index, &mask) in template.state_masks.iter().enumerate() {
                if mask.count_ones() != 4 {
                    continue;
                }
                let state = super::super::state_from_index(10, template.ceiling, index);
                let lock = InstantiatedRealization {
                    lock_mask: mask,
                    rotation: state.rotation,
                    x: state.x,
                    lock_y: state.y,
                };
                let packed = compile_prefix_target::<false>(
                    &template,
                    &occupied,
                    lanes,
                    &[lock],
                    &control,
                    &mut PrefixPoseWork::default(),
                    &mut scratch,
                )
                .unwrap()
                .unwrap();
                for (lane, board, anchors) in reference {
                    let expected = (anchors[state.rotation.quarter_turns() as usize]
                        >> (state.y * 10 + state.x))
                        & 1;
                    let single = compile_prefix_target::<false>(
                        &template,
                        &board,
                        1,
                        &[lock],
                        &control,
                        &mut PrefixPoseWork::default(),
                        &mut scratch,
                    )
                    .unwrap();
                    #[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
                    if board & super::super::harddrop_path_mask(mask, 10) != 0 {
                        let cached = scratch
                            .memoized_entry(
                                &template,
                                super::super::piece_index(piece),
                                board,
                                &[lock],
                                &control,
                                &mut PrefixPoseWork::default(),
                                (0, 16),
                            )
                            .unwrap();
                        assert_eq!(cached, Some(expected != 0), "{piece:?} {lock:?} {board:#x}");
                    }
                    assert_eq!((packed >> lane) & 1, expected);
                    assert_eq!(single, Some(expected), "{piece:?} {lock:?} {board:#x}");
                }
            }
        }
    }

    #[cfg(all(feature = "local-search-ab", feature = "placement-dependency-pc"))]
    #[test]
    fn entry_guards_transfer_across_boards_but_preserve_ordered_kick_changes() {
        let target = InstantiatedRealization {
            lock_mask: 0x201c,
            rotation: RotationState::Zero,
            x: 2,
            lock_y: 0,
        };
        let piece = PieceKind::T;
        let control = ExecutionControl::default();
        let mut scratch = ReverseScratch::default();
        let mut reuse = [0; 2];
        let mut seen = [false; 2];
        for profile in [
            KickTableProfileId::Srs90,
            KickTableProfileId::SrsPlus,
            KickTableProfileId::SrsX,
            KickTableProfileId::Jstris180,
            KickTableProfileId::NoKick,
        ] {
            let template = ReachabilityTemplate::compile(10, 6, piece, profile);
            scratch.clear_entries();
            // Adding the blocker at bit 11 changes the first valid kick.
            // Other changes can leave both positive and negative proofs intact.
            for bit in 0..60 {
                for base in [0x4002_u64, 0x4802] {
                    let board = base ^ (1 << bit);
                    if board & super::super::harddrop_path_mask(target.lock_mask, 10) == 0 {
                        continue;
                    }
                    let expected = compile_prefix_target::<true>(
                        &template,
                        &board,
                        1,
                        &[target],
                        &control,
                        &mut PrefixPoseWork::default(),
                        &mut ReverseScratch::default(),
                    )
                    .unwrap()
                    .unwrap()
                        != 0;
                    let mut work = PrefixPoseWork::default();
                    let result = scratch
                        .memoized_entry(
                            &template,
                            super::super::piece_index(piece),
                            board,
                            &[target],
                            &control,
                            &mut work,
                            (0, 1),
                        )
                        .unwrap();
                    assert_eq!(result, Some(expected), "{profile:?} board={board:#x}");
                    seen[expected as usize] = true;
                    if work.attempted_relations == 0 {
                        reuse[expected as usize] += 1;
                    }
                }
            }
        }
        assert_eq!(seen, [true; 2]);
        assert!(reuse.iter().all(|&n| n > 0), "{reuse:?}");
    }

    #[test]
    fn reverse_target_direct_column_stops_before_kicks_and_keeps_blocked_lanes() {
        let template =
            ReachabilityTemplate::compile(10, 6, PieceKind::T, KickTableProfileId::Srs90);
        let target = InstantiatedRealization {
            lock_mask: 0x201c,
            rotation: RotationState::Zero,
            x: 2,
            lock_y: 0,
        };
        let control = ExecutionControl::default();
        let mut scratch = ReverseScratch::default();
        for (boards, expected) in [
            (&[(9, 0)][..], 1_u64 << 9),
            (
                &[(9, 0), (0, 0x4002), (63, 0x4802)][..],
                (1_u64 << 9) | (1_u64 << 63),
            ),
        ] {
            let (occupied, lanes) = planes(boards);
            let mut work = PrefixPoseWork::default();
            assert_eq!(
                reverse_target::<true, true, false>(
                    &template,
                    &occupied,
                    lanes,
                    &[target],
                    &control,
                    &mut work,
                    &mut scratch,
                )
                .unwrap(),
                Some(expected)
            );
            if boards.len() == 1 {
                assert_eq!(work.worklist_pops, 0);
                assert_eq!(work.ordered_kick_terms, 0);
            }
        }
    }

    #[test]
    fn reverse_target_prioritizes_grounded_slide_and_exhausts_sealed_seeds() {
        let profile = KickTableProfileId::NoKick;
        let template = ReachabilityTemplate::compile(10, 6, PieceKind::O, profile);
        let locks = RotationState::ALL.map(|rotation| InstantiatedRealization {
            lock_mask: 0xc03,
            rotation,
            x: 0,
            lock_y: 0,
        });
        // Open: drop at x=2 to the floor, slide left twice under x=1.
        // Sealed: neither up nor right is free. In-place rotations only
        // connect the four seeds, so no outside predecessor can enter.
        let open = 1_u64 << 31;
        let sealed = (1_u64 << 20) | (1 << 2);
        let control = ExecutionControl::default();
        let mut scratch = ReverseScratch::default();
        for (boards, expected, visits) in [
            (&[(0, open)][..], 1, 2),
            (&[(63, sealed)][..], 0, 4),
            (&[(0, open), (63, sealed)][..], 1, 6),
        ] {
            let (occupied, lanes) = planes(boards);
            let mut work = PrefixPoseWork::default();
            assert_eq!(
                reverse_target::<true, true, true>(
                    &template,
                    &occupied,
                    lanes,
                    &locks,
                    &control,
                    &mut work,
                    &mut scratch,
                )
                .unwrap(),
                Some(expected)
            );
            assert_eq!(work.reached_pose_lanes, visits);
            if boards.len() == 1 && expected == 1 {
                let mut fifo = PrefixPoseWork::default();
                assert_eq!(
                    reverse_target::<true, false, true>(
                        &template,
                        &occupied,
                        lanes,
                        &locks,
                        &control,
                        &mut fifo,
                        &mut scratch,
                    )
                    .unwrap(),
                    Some(expected)
                );
                assert!(work.worklist_pops < fifo.worklist_pops);
            }
        }
    }

    #[test]
    fn reverse_target_sonic_preserves_intermediate_entry_and_stops_on_discovery() {
        let profile = KickTableProfileId::NoKick;
        let template = ReachabilityTemplate::compile(10, 6, PieceKind::O, profile);
        let locks = RotationState::ALL.map(|rotation| InstantiatedRealization {
            lock_mask: 0xc03,
            rotation,
            x: 0,
            lock_y: 0,
        });
        // An O must shift left at y=1 under the roof and then descend.
        // The side cell blocks the same shift at floor height. Lowering
        // the roof by one seals the only opening.
        let open = (1_u64 << 30) | (1 << 2);
        let sealed = (1_u64 << 20) | (1 << 2);
        for (board, expected) in [(open, true), (sealed, false)] {
            let anchors = reachability_reference::reference_spawn_lock_anchors(
                10,
                6,
                board,
                PieceKind::O,
                profile,
            )
            .unwrap();
            assert_eq!(anchors[0] & 1 != 0, expected);
        }
        let control = ExecutionControl::default();
        let mut scratch = ReverseScratch::default();
        for boards in [&[(0, open)][..], &[(0, open), (63, sealed)][..]] {
            let (occupied, lanes) = planes(boards);
            let mut reference = PrefixPoseWork::default();
            let mut sonic = PrefixPoseWork::default();
            assert_eq!(
                reverse_target::<false, false, false>(
                    &template,
                    &occupied,
                    lanes,
                    &locks,
                    &control,
                    &mut reference,
                    &mut scratch,
                )
                .unwrap(),
                Some(1)
            );
            assert_eq!(
                reverse_target::<true, true, true>(
                    &template,
                    &occupied,
                    lanes,
                    &locks,
                    &control,
                    &mut sonic,
                    &mut scratch,
                )
                .unwrap(),
                Some(1)
            );
            assert!(sonic.worklist_pops < reference.worklist_pops);
            assert!(sonic.ordered_kick_terms < reference.ordered_kick_terms);
        }
    }

    #[test]
    fn reverse_target_uses_first_legal_kick_per_lane_and_refuses_unbound_targets() {
        let profile = KickTableProfileId::Srs90;
        let template = ReachabilityTemplate::compile(10, 3, PieceKind::T, profile);
        let boards = [(0, 0x4002), (63, 0x4802)];
        let (occupied, lanes) = planes(&boards);
        let target = InstantiatedRealization {
            lock_mask: 0x201c,
            rotation: RotationState::Zero,
            x: 2,
            lock_y: 0,
        };
        let control = ExecutionControl::default();
        let mut work = PrefixPoseWork::default();
        let mut scratch = ReverseScratch::default();
        assert_eq!(
            compile_prefix_target::<true>(
                &template,
                &occupied,
                lanes,
                &[target],
                &control,
                &mut work,
                &mut scratch,
            )
            .unwrap(),
            Some(1_u64 << 63),
        );
        for (lane, board) in boards {
            let scalar = reachability_reference::reference_spawn_lock_anchors(
                10,
                3,
                board,
                PieceKind::T,
                profile,
            )
            .unwrap();
            assert_eq!(scalar[0] & (1 << 2) != 0, lane == 63);
            assert_eq!(
                compile_prefix_target::<true>(
                    &template,
                    &board,
                    1,
                    &[target],
                    &control,
                    &mut PrefixPoseWork::default(),
                    &mut scratch
                )
                .unwrap(),
                Some(u64::from(lane == 63))
            );
        }
        for (board, active) in [(0x4802_u64, 3), (0x4802 | (1 << 30), 1)] {
            assert_eq!(
                compile_prefix_target::<true>(
                    &template,
                    &board,
                    active,
                    &[target],
                    &control,
                    &mut work,
                    &mut scratch
                )
                .unwrap(),
                None
            );
        }
        let wrong = InstantiatedRealization {
            x: target.x + 1,
            ..target
        };
        assert_eq!(
            compile_prefix_target::<true>(
                &template,
                &occupied,
                lanes,
                &[wrong],
                &control,
                &mut work,
                &mut scratch,
            )
            .unwrap(),
            None,
        );
        assert_eq!(work.completed_relations, 1);
        control.cancellation.handle().cancel();
        assert!(matches!(
            compile_prefix_target::<true>(
                &template,
                &occupied,
                lanes,
                &[target],
                &control,
                &mut work,
                &mut scratch,
            ),
            Err(WasmExactSearchError::Cancelled),
        ));
        assert_eq!(work.completed_relations, 1);
    }

    #[test]
    fn reverse_target_reused_storage_matches_cold_queries_with_changing_lanes() {
        let template =
            ReachabilityTemplate::compile(10, 3, PieceKind::T, KickTableProfileId::Srs90);
        let target = InstantiatedRealization {
            lock_mask: 0x201c,
            rotation: RotationState::Zero,
            x: 2,
            lock_y: 0,
        };
        let control = ExecutionControl::default();
        let mut reused = ReverseScratch::default();
        assert_eq!(reused.retained_bytes(), 0);
        for (boards, expected) in [
            (&[(0, 0x4002), (63, 0x4802)][..], 1_u64 << 63),
            (&[(0, 0x4802), (11, 0x4002)][..], 1),
            (&[(0, 0x4002), (11, 0x4802)][..], 1 << 11),
            (&[(63, 0x4002)][..], 0),
        ] {
            let (occupied, lanes) = planes(boards);
            let solve = |scratch: &mut ReverseScratch| {
                let mut work = PrefixPoseWork::default();
                let result = compile_prefix_target::<true>(
                    &template,
                    &occupied,
                    lanes,
                    &[target],
                    &control,
                    &mut work,
                    scratch,
                )
                .unwrap();
                (result, work)
            };
            let mut cold = ReverseScratch::default();
            let cold_result = solve(&mut cold);
            assert_eq!(cold_result.0, Some(expected));
            assert_eq!(solve(&mut reused), cold_result);
            assert_ne!(reused.retained_bytes(), 0);
            assert_eq!(reused.retained_bytes(), cold.retained_bytes());
        }
    }
}
