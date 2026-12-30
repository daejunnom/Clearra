//! Shared runtime checks and managed output location for offline Hydra tests.
use std::path::{Path, PathBuf};

pub(super) fn config() -> (usize, PathBuf) {
    assert_eq!(
        std::env::var("CLEARRA_RUNTIME_SUPERVISED").as_deref(),
        Ok("1")
    );
    assert_eq!(
        std::env::var("CLEARRA_RUNTIME_PROFILE").as_deref(),
        Ok("benchmark-search")
    );
    let workers = clearra_core_domain::runtime_cpu_capacity::CpuCapacity::current().hard_limit();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../_local/artifacts/hydra-clearra");
    (workers, base)
}
