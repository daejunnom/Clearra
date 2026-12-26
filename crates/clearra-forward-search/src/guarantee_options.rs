//! Shared CLI and desktop request rules for forward search.

use crate::{ForwardGuarantee, ForwardGuaranteeKind, ForwardSearchMode, ForwardSearchQuery};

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
        let all_locks = match depth.unwrap_or("within") {
            "within" => false,
            "all" => true,
            _ => return Err("--guarantee-depth accepts within or all"),
        };
        Ok(Some(Self { kind, all_locks }))
    }
}

impl ForwardSearchQuery {
    pub fn with_forward_options(
        self,
        guarantee: Option<ForwardGuarantee>,
        representative: bool,
    ) -> Result<Self, &'static str> {
        if representative && (guarantee.is_some() || !self.piece_source().is_pattern()) {
            return Err("--representative-per-queue requires --patterns without --guarantee");
        }
        Ok(match guarantee {
            Some(goal) => self.with_guarantee(goal),
            None => self.with_representative_per_queue(representative),
        })
    }
}
