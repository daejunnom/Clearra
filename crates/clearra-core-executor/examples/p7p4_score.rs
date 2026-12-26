//! Exact bounded P7P4 benchmark. Supply the verified inventory file followed
//! by a new directory for the reduction, optionally a diagnostic prefix length.
//! A full run writes the joined TSVs automatically. Passing "finish" instead
//! of a prefix length joins completed worker logs into a fresh results folder.
//! Worker logs preserve equal maxima. Only the final reducer may publish them.
#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
#[path = "support/p7p4_score_run.rs"]
mod run;
#[cfg(all(feature = "parallel", not(target_family = "wasm")))]
fn main() {
    run::execute().expect("incomplete P7P4 score reduction")
}
#[cfg(not(all(feature = "parallel", not(target_family = "wasm"))))]
fn main() {
    panic!("native parallel support required")
}
