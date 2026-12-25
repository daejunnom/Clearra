use std::sync::{Mutex, MutexGuard, PoisonError};

static EXECUTION_RESOURCE_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Serializes CLI tests that enter the process-wide App execution-resource
/// authority. The production authority correctly rejects overlapping owners;
/// unrelated test cases must therefore not manufacture contention by running
/// those complete product executions in parallel.
pub(crate) fn execution_resource_test_guard() -> MutexGuard<'static, ()> {
    EXECUTION_RESOURCE_TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

// These tests enter AppContext directly, bypassing registration in main.
// Keep the two-worker route and isolate recovery from user journals.
#[cfg(feature = "wasm-cpu-runtime")]
pub(crate) fn register_build_test_host() {
    use clearra_app::{
        register_native_build_probability_host, NativeBuildProbabilityHostRegistration,
        SystemNativeBuildProbabilityAdmissionProvider,
    };
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let boot = format!(
            "{:08x}-{:04x}-4000-8000-{:012x}",
            std::process::id(),
            (nonce >> 48) & 0xffff,
            nonce & 0xffff_ffff_ffff
        );
        let root = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("build-artifact-journals-{boot}"));
        let host = NativeBuildProbabilityHostRegistration::new(
            SystemNativeBuildProbabilityAdmissionProvider,
            root,
            boot,
        )
        .expect("isolated Build test host");
        register_native_build_probability_host(host).expect("verified native Build test host");
    });
}
