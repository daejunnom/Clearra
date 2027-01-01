//! A field task owns a contiguous part of the seed's DFS order. It checks
//! the complete source against each candidate, never a subset of the queues.
use super::*;

// Bound the hints on the wire even if a request has millions of winners.
pub(crate) const MAX_RETIRED: usize = 16;

pub(crate) struct FieldTask {
    pub(crate) retired: Vec<ForwardBoard>,
    pub(crate) action: ExpandedAction,
    pub(crate) part: u8,
    pub(crate) parts: u8,
}

fn field_parts(roots: usize, queue_len: usize, workers: usize) -> u8 {
    if workers <= 1 || queue_len < 2 || roots == 0 {
        return 1;
    }
    // Short continuations only need enough claims to fill available slots.
    // Longer ones need spare waves for skew. Each pair of additional locks
    // raises the wave budget, without exceeding the 64-way wire limit.
    let waves = if queue_len < 4 {
        1
    } else {
        crate::parallel::TARGET_ADAPTIVE_BATCHES_PER_WORKER
            .saturating_mul((queue_len - 2).div_ceil(2))
    };
    workers
        .saturating_mul(waves)
        .div_ceil(roots)
        .min(if queue_len <= 4 { workers } else { 64 })
        .min(64) as u8
}

// Shard long continuations without materializing their children on the
// coordinating thread. These are scheduling choices only: every second
// lock is owned by exactly one part, regardless of the number of locks.
pub(super) fn field_tasks(
    roots: Vec<ExpandedAction>,
    queue_len: usize,
    workers: usize,
) -> Vec<FieldTask> {
    // Budget packets over the entire frontier. Applying the desired wave
    // count independently to every root creates many empty intervals and
    // pays the durable worker round trip even when a lock has no children.
    let steady = usize::from(field_parts(roots.len(), queue_len, workers));
    // Like the other adaptive frontiers, shrink packets for the last
    // two waves. A worker cannot hand off a suspended DFS. Split only
    // at whole root boundaries so ranks and retirement stay in DFS order.
    // Short suffixes cannot amortize another journal round trip.
    let budget = if queue_len > 4 && workers > 1 {
        workers.saturating_mul(2)
    } else {
        0
    };
    let tail = (budget / steady).max(1).min(roots.len());
    let extra = steady.min(budget).min(64 - steady);
    let mut tasks = Vec::with_capacity(roots.len() * steady + tail * extra);
    for (index, action) in roots.into_iter().enumerate().rev() {
        let parts = (steady + if index < tail { extra } else { 0 }) as u8;
        if let ExpandedAction::Child {
            key,
            damage_state,
            step,
        } = &action
        {
            for part in 0..parts - 1 {
                tasks.push(FieldTask {
                    retired: Vec::new(),
                    action: ExpandedAction::Child {
                        key: *key,
                        damage_state: *damage_state,
                        step: step.clone(),
                    },
                    part,
                    parts,
                });
            }
            tasks.push(FieldTask {
                retired: Vec::new(),
                action,
                part: parts - 1,
                parts,
            });
        } else {
            tasks.push(FieldTask {
                retired: Vec::new(),
                action,
                part: 0,
                parts: 1,
            });
        }
    }
    tasks
}

// A packet already contains only its first witness for each canonical
// board. The public ID is assigned by report() after reduction, so the
// same slot can carry its packet's DFS rank until then.
pub(super) fn merge_field(
    fields: &mut Fields,
    rank: u64,
    key: ForwardBoard,
    mut outcome: ForwardSearchOutcome,
) {
    use std::collections::btree_map::Entry;
    outcome.assign_id(rank);
    match fields.entry(key) {
        Entry::Vacant(e) => {
            e.insert(outcome);
        }
        Entry::Occupied(mut e) if rank < e.get().id() => {
            e.insert(outcome);
        }
        _ => {}
    }
}

pub(crate) struct FieldPartitions {
    job: Discovery,
    tasks: std::vec::IntoIter<FieldTask>,
}

impl FieldPartitions {
    pub(crate) fn coordinator(
        query: &ForwardSearchQuery,
        workers: usize,
    ) -> Result<Self, ForwardSearchError> {
        let mut job = Discovery::new(query, &ExecutionControl::default())?;
        let roots = job.seed.stack.pop().expect("started field walk");
        let tasks = field_tasks(roots, job.seed.queue.len(), workers).into_iter();
        Ok(Self { job, tasks })
    }

    pub(crate) fn worker(
        query: &ForwardSearchQuery,
        control: &ExecutionControl,
    ) -> Result<Self, ForwardSearchError> {
        let mut job = Discovery::prepare(query, control)?;
        job.seed.queue = query.piece_source().sequence_at(job.plan.seed_index);
        Ok(Self {
            job,
            tasks: Vec::new().into_iter(),
        })
    }

    pub(crate) fn remaining(&self) -> usize {
        self.tasks.len()
    }

    pub(crate) fn next(&mut self) -> Option<FieldTask> {
        let mut task = self.tasks.next()?;
        // Each already merged result has a lower DFS rank than a task
        // still being dispatched. Send only exact canonical boards and
        // limit both the scan and the message. PC is first if present.
        let job = &self.job;
        if job.proof.memo.admits(0) {
            task.retired.extend(
                job.fields
                    .keys()
                    .take(MAX_RETIRED)
                    .copied()
                    .filter(|&key| job.proof.memo.admits(cells(key))),
            );
        }
        Some(task)
    }

    pub(crate) fn start(
        &mut self,
        query: &ForwardSearchQuery,
        rank: u64,
        task: FieldTask,
        control: &ExecutionControl,
    ) -> Result<(), ForwardSearchError> {
        self.job.packet_rank = usize::try_from(rank).ok();
        if let Some(rank) = self.job.packet_rank {
            for &key in &task.retired {
                self.job.proof.memo.retired_before(key, rank);
            }
        }
        self.job.start_root(query, task, control)
    }

    pub(crate) fn work(&self) -> (u64, u64) {
        let m = &self.job.engine.metrics;
        (m.visited, m.locks)
    }

    pub(crate) fn advance(
        &mut self,
        query: &ForwardSearchQuery,
        budget: usize,
        control: &ExecutionControl,
    ) -> Result<Option<ForwardSearchReport>, ForwardSearchError> {
        let job = &mut self.job;
        if !job.advance_root(query, budget, control)? {
            return Ok(None);
        }
        let fields = std::mem::take(&mut job.fields);
        let report = job.report(1, fields.into_values());
        job.engine.metrics = Metrics::default();
        Ok(Some(report))
    }

    pub(crate) fn merge(
        &mut self,
        rank: u64,
        mut report: ForwardSearchReport,
        control: &ExecutionControl,
    ) -> Result<(), ForwardSearchError> {
        let job = &mut self.job;
        let plan = job.plan;
        job.engine.metrics.merge(Metrics {
            visited: report.visited_states(),
            locks: report.generated_locks(),
            peak: report.peak_frontier(),
        });
        for outcome in report.outcomes_mut().drain(..) {
            if control.is_cancelled() {
                return Err(ForwardSearchError::Cancelled);
            }
            if outcome.source_pattern_index() as usize != plan.seed_index
                || !plan
                    .budget
                    .accepts(ForwardBoard::from_words(outcome.final_board()))
                || outcome.source_queue() != job.seed.queue
                || (plan.condition.all_locks && outcome.path().len() != job.seed.queue.len())
                || outcome.path().last().map(ForwardPathStep::board_after)
                    != Some(outcome.final_board())
            {
                return Err(ForwardSearchError::UnsupportedRuleProfile(
                    "field partition witness mismatch",
                ));
            }
            let key = plan.orientations(ForwardBoard::from_words(outcome.final_board()))[0];
            merge_field(&mut job.fields, rank, key, outcome);
        }
        Ok(())
    }

    pub(crate) fn finish(&mut self, workers: usize) -> ForwardSearchReport {
        let fields = std::mem::take(&mut self.job.fields);
        self.job.report(workers, fields.into_values())
    }
}

// A worker may receive several intervals of the same root. Keep just its
// unconsumed second locks. A gap belongs to another worker, and a late
// lower interval can always rebuild the original expansion.
pub(super) struct SecondLocks {
    parent: (StateKey, TetrioDamageState),
    total: usize,
    remaining: Vec<ExpandedAction>,
}

impl SecondLocks {
    fn take(&mut self, part: u8, parts: u8, output: &mut Vec<ExpandedAction>) -> bool {
        // DFS pops from the back. Offsets always refer to the *original*
        // length, including when intervening parts ran on other workers.
        let n = self.total;
        let parts = usize::from(parts);
        let offset = |i: usize| n / parts * i + (n % parts).min(i);
        let part = usize::from(part);
        let end = n - offset(part);
        if end > self.remaining.len() {
            return false;
        }
        self.remaining.truncate(end);
        output.clear();
        output.extend(self.remaining.drain(n - offset(part + 1)..));
        true
    }
}

impl Discovery {
    pub(super) fn run_root(
        &mut self,
        query: &ForwardSearchQuery,
        task: FieldTask,
        control: &ExecutionControl,
        #[cfg(test)] window: Option<p7_profile::Window>,
    ) -> Result<(), ForwardSearchError> {
        self.start_root(query, task, control)?;
        #[cfg(test)]
        if let Some(w) = window {
            self.seed.suffixes.partition(None);
            return w.finish(self, query, control);
        }
        while !self.advance_root(query, usize::MAX, control)? {}
        Ok(())
    }

    // Yield only between complete discovery ticks. A suspended candidate
    // keeps its DFS, proof state and caches on the same worker.
    fn advance_root(
        &mut self,
        query: &ForwardSearchQuery,
        budget: usize,
        control: &ExecutionControl,
    ) -> Result<bool, ForwardSearchError> {
        for _ in 0..budget {
            if self.tick(query, control)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn start_root(
        &mut self,
        query: &ForwardSearchQuery,
        task: FieldTask,
        control: &ExecutionControl,
    ) -> Result<(), ForwardSearchError> {
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled);
        }
        let mut root = self.seed.free.pop().unwrap_or_default();
        root.clear();
        self.seed.seen.clear();
        self.seed.suffixes.partition(self.packet_rank);
        let parent = match &task.action {
            ExpandedAction::Child {
                key,
                damage_state,
                step,
            } if task.parts > 1 => {
                let parent = (*key, *damage_state);
                // Only part zero may check the first lock as a target.
                // A later part can resume directly after that lock. Keep
                // its actual step for the hold transcript and witness.
                // No descendant can revisit the parent: each lock consumes
                // one more piece, even when the last piece came from hold.
                if task.part != 0
                    && self.plan.condition.all_locks
                    && self.second_locks.as_mut().is_some_and(|cache| {
                        cache.parent == parent && cache.take(task.part, task.parts, &mut root)
                    })
                {
                    self.seed.path.clear();
                    self.seed.path.push(step.clone());
                    self.seed.pending = root.len();
                    let mut exhausted = self.seed.free.pop().unwrap_or_default();
                    exhausted.clear();
                    self.seed.stack.push(exhausted);
                    self.seed.stack.push(root);
                    return Ok(());
                }
                Some(parent)
            }
            _ => None,
        };
        self.seed.pending = 1;
        root.push(task.action);
        self.seed.stack.push(root);
        if let Some(parent) = parent {
            if task.part == 0 {
                self.tick(query, control)?;
            } else {
                self.seed.step(self.plan, None, &mut self.engine, control)?;
            }
            if let Some(actions) = self.seed.stack.get_mut(1) {
                let mut cache = SecondLocks {
                    parent,
                    total: actions.len(),
                    remaining: std::mem::take(actions),
                };
                if let Some(previous) = self.second_locks.take() {
                    *actions = previous.remaining;
                }
                let present = cache.take(task.part, task.parts, actions);
                debug_assert!(present);
                self.seed.pending = actions.len();
                self.second_locks = Some(cache);
            }
        }
        Ok(())
    }
}
