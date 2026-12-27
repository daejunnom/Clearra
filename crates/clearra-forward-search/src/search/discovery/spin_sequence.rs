//! Ordered build predicates. A prefix matching k steps dominates all smaller
//! prefixes on the same path: any remaining subsequence for j < k includes
//! a suffix for k. Consuming the first match is therefore exact.
use super::*;
use crate::{ForwardSpinKind as Kind, ForwardSpinStep};

impl ForwardSpinStep {
    #[inline]
    pub(in crate::search) fn matches(self, event: SpinEvent) -> bool {
        spin_matches(self.target(), event) && self.matches_kind(event.is_mini())
    }

    fn matches_kind(self, mini: bool) -> bool {
        match self.kind() {
            Kind::Any => true,
            Kind::Mini => mini,
            Kind::Full => !mini,
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::search) struct PendingSpin {
    pub(in crate::search) step: ForwardSpinStep,
    pub(in crate::search) forced: bool,
}

impl PendingSpin {
    pub(in crate::search) fn accepts_piece(self, p: PieceKind) -> bool {
        match self.step.target().category() {
            ForwardSpinCategory::Any => true,
            ForwardSpinCategory::T => p == PieceKind::T,
            ForwardSpinCategory::Other => p != PieceKind::T,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Need {
    pub step: ForwardSpinStep,
    pub rows: usize,
    t: usize,
    other: usize,
}

pub(super) fn compile(query: &ForwardSearchQuery) -> Arc<[Need]> {
    let profile = query.spin_profile();
    let (mut rows, mut t, mut other) = (0usize, 0usize, 0usize);
    let mut result = Vec::with_capacity(query.spin_sequence().len());
    for &step in query.spin_sequence().iter().rev() {
        let target = step.target();
        let can_t = target.category() != ForwardSpinCategory::Other
            && (profile != SpinProfileId::TSpinSimple || step.matches_kind(false));
        let can_other = target.category() != ForwardSpinCategory::T
            && profile.recognizes_non_t_immobile_spins()
            && step.matches_kind(profile.non_t_spins_score_as_t_spin_mini());
        // Narrow the geometric preimage to the actual scoring profile.
        let category = match (can_t, can_other) {
            (true, true) => ForwardSpinCategory::Any,
            (true, false) => ForwardSpinCategory::T,
            (false, true) => ForwardSpinCategory::Other,
            (false, false) => {
                // This step cannot be fulfilled in this profile.
                rows = usize::MAX;
                target.category()
            }
        };
        rows = rows.saturating_add(usize::from(target.lines().unwrap_or(0)));
        t += usize::from(!can_other);
        other += usize::from(!can_t);
        let target = ForwardSpinTarget::with_line_requirement(target.line_requirement(), category);
        let step = ForwardSpinStep::new(step.kind(), target);
        result.push(Need {
            step,
            rows,
            t,
            other,
        });
    }
    result.reverse();
    result.into()
}

impl Need {
    pub fn fits_supply(self, ts: usize, total: usize) -> bool {
        ts >= self.t && total - ts >= self.other
    }

    /// Lower bounds on supply and mass, followed by the same necessary
    /// preimage used in spin search. No assumption about the final board.
    pub fn possible(
        self,
        config: ForwardSearchConfig,
        queue: &[PieceKind],
        key: StateKey,
        needed: usize,
    ) -> bool {
        let tail = &queue[key.cursor as usize..];
        let count = tail.len() + 1 + usize::from(key.hold.is_some());
        if count < needed || self.rows > (cells(key.board) + 4 * count) / 10 {
            return false;
        }
        // Avoid a linear scan per node on long inputs. The short suffix
        // always receives the full test, even after the last hold release.
        if count > 10 {
            return true;
        }
        let ts = usize::from(key.active == PieceKind::T)
            + usize::from(key.hold == Some(PieceKind::T))
            + tail.iter().filter(|&&p| p == PieceKind::T).count();
        if !self.fits_supply(ts, count) {
            return false;
        }
        let config = ForwardSearchConfig {
            mode: ForwardSearchMode::SpinFinder(self.step.target()),
            ..config
        };
        spin_preimage::possible(config, queue, key)
    }
}

// A common field needs a witness in *every* input. Choose a provably
// impossible input first if supply or lock order already rules one out.
// Otherwise a required T in the first slot competes with hold from the
// start. This changes only seed order, never the accepted field set.
pub(super) fn choose_seed(
    plan: &mut Plan,
    source: &ForwardPieceSource,
    sequence: &[Need],
    control: &ExecutionControl,
) -> Result<(), ForwardSearchError> {
    let Some(&first) = sequence.first() else {
        return Ok(());
    };
    if !(2..=65536).contains(&plan.total) || source.sequence_len() > 10 {
        return Ok(());
    }
    let mut chosen = false;
    for i in 0..plan.total {
        if control.is_cancelled() {
            return Err(ForwardSearchError::Cancelled);
        }
        let queue = source.sequence_at(i);
        let ts = queue.iter().filter(|&&p| p == PieceKind::T).count();
        if !first.fits_supply(ts, queue.len())
            || (!plan.config.hold_enabled
                && !ordered_supply(sequence, &queue, cells(plan.config.board)))
        {
            plan.seed_index = i;
            break;
        }
        if !chosen && first.t > 0 && queue[0] == PieceKind::T {
            plan.seed_index = i;
            chosen = true;
        }
    }
    Ok(())
}

// Fixed supply: before the jth event, at least the cumulative required
// rows must have been supplied. Ignore all other clears and pose constraints.
pub(super) fn ordered_supply(sequence: &[Need], queue: &[PieceKind], start: usize) -> bool {
    let mut supply = queue.iter().copied().enumerate();
    for (pos, goal) in sequence.iter().enumerate() {
        let rows = sequence[0]
            .rows
            .saturating_sub(sequence.get(pos + 1).map_or(0, |g| g.rows));
        let pending = PendingSpin {
            step: goal.step,
            forced: false,
        };
        if !supply
            .any(|(i, piece)| (start + (i + 1) * 4) / 10 >= rows && pending.accepts_piece(piece))
        {
            return false;
        }
    }
    true
}
