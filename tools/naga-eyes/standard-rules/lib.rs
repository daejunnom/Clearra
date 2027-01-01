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
