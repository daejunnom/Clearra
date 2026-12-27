//! Shared CLI and desktop request rules for forward search.

use clearra_scoring::profile::SpinProfileId;

use crate::{
    ForwardGuarantee, ForwardGuaranteeKind, ForwardSearchMode, ForwardSearchQuery,
    ForwardSpinCategory, ForwardSpinKind, ForwardSpinLineRequirement, ForwardSpinStep,
    ForwardSpinTarget,
};

impl ForwardGuarantee {
    /// Build requires a shared field, optionally reached via an ordered spin
    /// sequence. Damage and terminal-spin goals are separate guarantees.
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
    /// Each comma-separated step must occur on the same witness, in order.
    /// An omitted option leaves the unrestricted build path untouched.
    pub fn with_spin_sequence_option(self, raw: Option<&str>) -> Result<Self, &'static str> {
        let Some(raw) = raw else {
            return Ok(self);
        };
        if self.guarantee().map(|goal| goal.kind) != Some(ForwardGuaranteeKind::Build) {
            return Err("--spin-sequence requires --guarantee build");
        }
        let profile = self.spin_profile();
        if profile == SpinProfileId::Disabled {
            return Err("--spin-sequence requires an enabled --spin-profile");
        }
        let mut steps = Vec::new();
        for step in raw.split(',') {
            let mut parts = step.split(':');
            let (Some(kind), Some(lines), Some(category), None) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                return Err("--spin-sequence requires comma-separated kind:lines:category steps");
            };
            let kind = match kind {
                "any" => ForwardSpinKind::Any,
                "full" => ForwardSpinKind::Full,
                "mini" => ForwardSpinKind::Mini,
                _ => return Err("--spin-sequence kind must be any, full or mini"),
            };
            let requirement = ForwardSpinLineRequirement::parse_option(lines)
                .ok_or("--spin-sequence lines must be any, 0..4 or 1+..4+")?;
            let category = ForwardSpinCategory::parse_option(category)
                .ok_or("--spin-sequence category must be any, t or other")?;
            if category == ForwardSpinCategory::Other && !profile.recognizes_non_t_immobile_spins()
            {
                return Err("--spin-sequence other requires an all-spin or all-mini spin profile");
            }
            steps.push(ForwardSpinStep::new(
                kind,
                ForwardSpinTarget::with_line_requirement(requirement, category),
            ));
        }
        Ok(self.with_spin_sequence(steps))
    }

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

impl ForwardSpinLineRequirement {
    /// Canonical values shared by spin-finder and build sequences.
    pub fn parse_option(value: &str) -> Option<Self> {
        match value.as_bytes() {
            b"any" => Some(Self::Any),
            [digit @ b'0'..=b'4'] => Some(Self::Exact(*digit - b'0')),
            [digit @ b'1'..=b'4', b'+'] => Some(Self::AtLeast(*digit - b'0')),
            _ => None,
        }
    }
}

impl ForwardSpinCategory {
    pub fn parse_option(value: &str) -> Option<Self> {
        match value {
            "any" => Some(Self::Any),
            "t" => Some(Self::T),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}
