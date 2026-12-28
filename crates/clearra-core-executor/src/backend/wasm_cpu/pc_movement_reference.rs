//! Pre-contraction pose traversal. Only the differential tests link this module.
use super::*;

impl<B: Occupancy> ReverseRelation<'_, B> {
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
}

pub(super) fn reverse_target<const SONIC: bool, const GROUND_FIRST: bool, const BLOCKED: bool>(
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
    let Some((mut relation, seeds)) =
        bind_target::<_, BLOCKED>(template, occupied, lanes, locks, control, work, scratch)?
    else {
        return Ok(None);
    };
    let state_count = template.state_masks.len();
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
            for &prior in super::super::reverse_rotation_prior_targets(template, rotation) {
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
