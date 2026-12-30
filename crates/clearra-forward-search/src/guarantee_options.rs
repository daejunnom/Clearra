//! Shared CLI and desktop request rules for forward search.

use crate::{
    ForwardGuarantee, ForwardGuaranteeKind, ForwardPieceSource, ForwardSearchMode,
    ForwardSearchQuery,
};

impl ForwardGuarantee {
    /// The build goal only needs a shared field. The score and spin goals
    /// additionally require the corresponding event on each concrete queue.
    pub fn parse_options(
        mode: ForwardSearchMode,
        kind: Option<&str>,
        depth: Option<&str>,
    ) -> Result<Option<Self>, &'static str> {
        let kind = match (mode, kind) {
            (_, None) if depth.is_some() => {
                return Err("--guarantee-depth requires --guarantee");
            }
            (_, None) => return Ok(None),
            (ForwardSearchMode::MaximumRen, _) => {
                return Err("--guarantee requires damage or spin-finder");
            }
            (_, Some("build")) => ForwardGuaranteeKind::Build,
            (ForwardSearchMode::DamageAtLeast(1..), Some("damage")) => ForwardGuaranteeKind::Damage,
            (_, Some("damage")) => {
                return Err("--guarantee damage requires damage with a positive --minimum-damage");
            }
            (ForwardSearchMode::SpinFinder(_), Some("spin")) => ForwardGuaranteeKind::Spin,
            (_, Some("spin")) => return Err("--guarantee spin requires spin-finder"),
            _ => return Err("--guarantee accepts build, damage or spin"),
        };
        let all_locks = match depth {
            None => kind == ForwardGuaranteeKind::Build,
            Some("within") if kind == ForwardGuaranteeKind::Build => {
                return Err("build requires every supplied piece to be locked");
            }
            Some("within") => false,
            Some("all") => true,
            _ => return Err("--guarantee-depth accepts within or all"),
        };
        Ok(Some(Self { kind, all_locks }))
    }
}

impl ForwardSearchQuery {
    // This is an admission rule for universal searches, not an inference
    // about whether two arbitrary queues could share a shorter prefix.
    pub(crate) fn validate_guarantee_supply(
        &self,
        guarantee: Option<ForwardGuarantee>,
    ) -> Result<(), &'static str> {
        if let (Some(_), ForwardPieceSource::Pattern(pattern)) = (guarantee, self.piece_source()) {
            if pattern.fixed_piece_counts().is_none() {
                return Err("--guarantee requires the same count of each piece in every queue");
            }
        }
        Ok(())
    }

    pub fn with_forward_options(
        self,
        guarantee: Option<ForwardGuarantee>,
        representative: bool,
    ) -> Result<Self, &'static str> {
        if representative && (guarantee.is_some() || !self.piece_source().is_pattern()) {
            return Err("--representative-per-queue requires --patterns without --guarantee");
        }
        self.validate_guarantee_supply(guarantee)?;
        Ok(match guarantee {
            Some(goal) => self.with_guarantee(goal),
            None => self.with_representative_per_queue(representative),
        })
    }
}
