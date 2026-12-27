//! The web host uses independent Wasm memories. Send a legal first lock
//! once, then reuse each worker's proof, reachability cache and failed set.
//! Every root checks the full source, never a subset of the requested queues.
use super::*;

pub(crate) struct FieldPartitions(Discovery);

impl FieldPartitions {
    pub(crate) fn coordinator(query: &ForwardSearchQuery) -> Result<Self, ForwardSearchError> {
        Ok(Self(Discovery::new(query, &ExecutionControl::default())?))
    }

    pub(crate) fn worker(
        query: &ForwardSearchQuery,
        control: &ExecutionControl,
    ) -> Result<Self, ForwardSearchError> {
        let mut job = Discovery::prepare(query, control)?;
        job.seed.queue = query.piece_source().sequence_at(job.plan.seed_index);
        Ok(Self(job))
    }

    pub(crate) fn remaining(&self) -> usize {
        self.0.seed.stack.last().map_or(0, Vec::len)
    }

    pub(crate) fn next(&mut self) -> Option<ExpandedAction> {
        self.0.seed.stack.last_mut()?.pop()
    }

    pub(crate) fn run(
        &mut self,
        query: &ForwardSearchQuery,
        action: ExpandedAction,
        control: &ExecutionControl,
    ) -> Result<ForwardSearchReport, ForwardSearchError> {
        let job = &mut self.0;
        job.run_root(query, action, control)?;
        let fields = std::mem::take(&mut job.fields);
        let report = job.report(1, fields.into_values());
        job.engine.metrics = Metrics::default();
        Ok(report)
    }

    // The coordinator retires packets in DFS seed order. Keep the first
    // witness per (possibly mirrored) board, just like the serial walk.
    pub(crate) fn merge(
        &mut self,
        mut report: ForwardSearchReport,
        control: &ExecutionControl,
    ) -> Result<(), ForwardSearchError> {
        let job = &mut self.0;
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
                || outcome.source_queue() != job.seed.queue
                || outcome.path().last().map(ForwardPathStep::board_after)
                    != Some(outcome.final_board())
            {
                return Err(ForwardSearchError::UnsupportedRuleProfile(
                    "field partition witness mismatch",
                ));
            }
            let key = plan.orientations(ForwardBoard::from_words(outcome.final_board()))[0];
            job.fields.entry(key).or_insert(outcome);
        }
        Ok(())
    }

    pub(crate) fn finish(&mut self, workers: usize) -> ForwardSearchReport {
        let fields = std::mem::take(&mut self.0.fields);
        self.0.report(workers, fields.into_values())
    }
}

impl Discovery {
    pub(super) fn run_root(
        &mut self,
        query: &ForwardSearchQuery,
        action: ExpandedAction,
        control: &ExecutionControl,
    ) -> Result<(), ForwardSearchError> {
        self.seed.pending = 1;
        let mut root = self.seed.free.pop().unwrap_or_default();
        root.clear();
        root.push(action);
        self.seed.stack.push(root);
        self.seed.seen.clear();
        while !self.tick(query, control)? {}
        Ok(())
    }
}
