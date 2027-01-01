// Compile the standard rule modules verbatim. No need to pull in custom
// rule imports, FFI, or a network dependency in this offline research crate.
#[path = "../../../crates/clearra-rules/src/profile/rule_profile.rs"]
pub mod rule_profile;
pub mod profile {
    pub use crate::rule_profile;
}
#[path = "../../../crates/clearra-rules/src/rotation/mod.rs"]
pub mod rotation;
#[path = "../../../crates/clearra-rules/src/kicks/kick_table.rs"]
pub mod kick_table;
#[path = "../../../crates/clearra-rules/src/kicks/srs_offsets.rs"]
mod srs_offsets;
#[path = "../../../crates/clearra-rules/src/kicks/srs_kicks.rs"]
pub mod srs_kicks;
#[path = "../../../crates/clearra-rules/src/spawn/spawn_profile.rs"]
pub mod spawn_profile;

// Import the product's actual 35-triple / 60-tail transfer kernel. Its
// no-clear support and reflected-union methods are deliberately unused.
// The adapter supplies the two constants used by those methods.
mod tiling {
    pub(super) const BAG: u8 = 127;
}
mod opening {
    pub(super) const MIRROR: [usize; 7] = [0, 1, 2, 4, 3, 6, 5];
}
#[allow(dead_code)]
#[path = "../../../crates/clearra-forward-search/src/search/discovery/one_bag/coverage.rs"]
mod coverage;

/// Necessary order coverage of one complete plan. Ignoring active block-out
/// and the exit mode can only add paths. Never mix plans or use this result
/// as a certificate. Physical positions come from the subset, not u128.
pub fn possible_orders(
    first: u8,
    second: &[u8; 7],
    mut allowed: impl FnMut(usize, usize) -> bool,
) -> bool {
    let mut union = coverage::Coverage::default();
    union.include(
        tiling::BAG,
        0,
        &[0; 7],
        &mut [0; 128],
        |used, _| {
            let (ready, pending) = match used.count_ones() {
                0 => (first, 0),
                1 => (second[used.trailing_zeros() as usize], 0),
                _ => (0, tiling::BAG & !used),
            };
            coverage::Choices { ready, pending, parent: used as usize }
        },
        |&used, piece| allowed(used, piece),
    )
}
