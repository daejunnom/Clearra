//! Exact PC entry by horizontal component contraction.
//!
//! In each board lane the legal anchors of one orientation at a fixed
//! height form disjoint intervals. Inside an interval all translations
//! are reversible. Contract it: any arrival can slide to any exit. The
//! only incoming arcs between intervals are falls and ordered rotations.
//!
//! For a pose q let F(q) be its free lanes. A kick p -> q at rank k
//! contributes F(p) & F(q) & !F(t0) & ... & !F(t{k-1}). In particular a
//! prior destination that is free but has no path to the lock still wins.
//! These predicates are constant on a parent, even on cyclic kick paths.
//!
//! Start with exactly the grounded requested aliases. Add predecessor
//! intervals until the least fixed point. Induction on additions proves
//! a suffix for every marked bit. Conversely split a legal path at falls
//! and rotations: every horizontal run lies in one contracted interval,
//! so reverse induction includes its starting component. Hence a lane
//! succeeds iff the closure intersects the sky. A free vertical corridor
//! is exactly a chain of fall arcs from there. Rows can be re-entered.
//! At most 4*width*height non-sky anchors per lane can acquire a bit.
//! Cancellation and capacity refusal do not establish failure.

use super::super::reverse_rotation_prior_targets;
use super::{
    ExecutionControl, Occupancy, PrefixPoseWork, ReachabilityTemplate, ReverseRelation, Seeds,
    WasmExactSearchError, CANCEL_INTERVAL, INVALID_STATE_INDEX,
};

impl<B: Occupancy> ReverseRelation<'_, B> {
    /// Entry from the sky for an already free anchor. During a reverse
    /// fall the child has already failed this test, so the parent must
    /// fail it too. Only a change of column or orientation needs a probe.
    #[inline]
    fn sky_lanes(
        &self,
        t: &ReachabilityTemplate,
        p: usize,
        lanes: u64,
        work: &mut PrefixPoseWork,
    ) -> u64 {
        if lanes == 0 {
            return 0;
        }
        let cells = t.state_masks[p];
        work.translation_terms += 1;
        if B::SINGLE {
            return u64::from(self.occupied.vertical_clear(cells, self.shadow));
        }
        // The carrier has at most six rows, even for narrow fields.
        let w = t.width;
        let mut path = cells | (cells << w);
        path |= path << (2 * w);
        path |= path << (4 * w);
        self.occupied.free_lanes(path & !cells, lanes, work)
    }

    /// Evaluate incoming fall and rotation clauses at a column of the
    /// marked interval. Only these inter-component facts need scheduling.
    #[inline]
    fn incoming(
        &mut self,
        t: &ReachabilityTemplate,
        q: usize,
        mut lanes: u64,
        work: &mut PrefixPoseWork,
        control: &ExecutionControl,
    ) -> Result<u64, WasmExactSearchError> {
        work.reached_pose_lanes += u64::from(lanes.count_ones());
        let above = t.reverse_translation_sources[q][0];
        if above != INVALID_STATE_INDEX {
            let p = usize::from(above);
            work.translation_terms += 1;
            let via_fall = lanes & self.free(t, p, work);
            if via_fall != 0 {
                self.enqueue(p, via_fall, false);
            }
        }
        let mut found = 0;
        let a = t.reverse_rotation_offsets[q] as usize;
        let b = t.reverse_rotation_offsets[q + 1] as usize;
        for (k, &edge) in t.reverse_rotation_sources[a..b].iter().enumerate() {
            if k >= CANCEL_INTERVAL && k.is_multiple_of(CANCEL_INTERVAL) && control.is_cancelled() {
                return Err(WasmExactSearchError::Cancelled);
            }
            let p = usize::from(edge.source);
            work.ordered_kick_terms += 1;
            let mut possible = lanes & self.free(t, p, work) & !self.visited(p);
            if possible == 0 {
                continue;
            }
            if edge.prior_target_count != 0 {
                for &earlier in reverse_rotation_prior_targets(t, edge) {
                    work.ordered_kick_terms += 1;
                    possible &= !self.free(t, usize::from(earlier), work);
                    if possible == 0 {
                        break;
                    }
                }
                if possible == 0 {
                    continue;
                }
            }
            let escape = self.sky_lanes(t, p, possible, work);
            found |= escape;
            lanes &= !escape;
            if lanes == 0 {
                break;
            }
            if possible != escape {
                self.enqueue(p, possible & !escape, false);
            }
        }
        Ok(found)
    }

    pub(super) fn close<const BLOCKED: bool>(
        &mut self,
        t: &ReachabilityTemplate,
        seeds: Seeds,
        control: &ExecutionControl,
        work: &mut PrefixPoseWork,
    ) -> Result<u64, WasmExactSearchError> {
        let mut reached = 0;
        let mut active = 0;
        for (seed, floor) in seeds.into_iter().flatten() {
            let mut grounded = self.free(t, seed, work);
            let down = t.translation_targets[seed][0];
            if grounded != 0 && !floor && down != INVALID_STATE_INDEX {
                work.ground_terms += 1;
                grounded &= !self.free(t, usize::from(down), work);
            }
            if !BLOCKED {
                reached |= self.sky_lanes(t, seed, grounded, work);
            }
            active |= grounded;
            self.enqueue(seed, grounded & !reached, false);
        }
        let mut steps = 0usize;
        while active != reached {
            let Some((center, bits)) = self.pop() else {
                break;
            };
            if steps.is_multiple_of(CANCEL_INTERVAL) && control.is_cancelled() {
                return Err(WasmExactSearchError::Cancelled);
            }
            steps += 1;
            work.worklist_pops += 1;
            let rest = bits & !reached;
            if rest == 0 {
                continue;
            }
            reached |= self.incoming(t, center, rest, work, control)?;
            // A ray terminates independently for each lane. Meeting an
            // existing fact is a valid stopping point: its own two rays
            // have either been discharged or are scheduled. No horizontal
            // displacement creates another worklist item.
            for direction in [1, 2] {
                let mut ray = rest & !reached;
                let mut p = center;
                while ray != 0 {
                    let next = t.reverse_translation_sources[p][direction];
                    if next == INVALID_STATE_INDEX {
                        break;
                    }
                    p = usize::from(next);
                    work.translation_terms += 1;
                    ray &= self.free(t, p, work) & !self.visited(p);
                    if ray == 0 {
                        break;
                    }
                    if B::SINGLE {
                        self.scratch.pose_bits[p / 64] |= 1u64 << (p % 64);
                    } else {
                        self.scratch.poses[p].visited |= ray;
                    }
                    reached |= self.sky_lanes(t, p, ray, work);
                    ray &= !reached;
                    if ray == 0 {
                        break;
                    }
                    reached |= self.incoming(t, p, ray, work, control)?;
                    ray &= !reached;
                }
            }
        }
        Ok(reached)
    }
}
