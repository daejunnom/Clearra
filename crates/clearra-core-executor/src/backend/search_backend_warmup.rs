use clearra_pc_graph::request::GpuDeviceSelection;

use crate::performance::{host_elapsed_ns, host_now, HostInstant};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GpuSearchWarmupReport {
    connected: bool,
    device_index: Option<u8>,
    device_name: Option<String>,
    session_reused: bool,
    initialization_elapsed_ns: u64,
    unavailable_reason: Option<String>,
}

impl GpuSearchWarmupReport {
    pub const fn connected(&self) -> bool {
        self.connected
    }

    pub const fn device_index(&self) -> Option<u8> {
        self.device_index
    }

    pub fn device_name(&self) -> Option<&str> {
        self.device_name.as_deref()
    }

    pub fn unavailable_reason(&self) -> Option<&str> {
        self.unavailable_reason.as_deref()
    }

    pub const fn session_reused(&self) -> bool {
        self.session_reused
    }

    pub const fn initialization_elapsed_ns(&self) -> u64 {
        self.initialization_elapsed_ns
    }

    fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            connected: false,
            device_index: None,
            device_name: None,
            session_reused: false,
            initialization_elapsed_ns: 0,
            unavailable_reason: Some(reason.into()),
        }
    }

    fn with_elapsed(mut self, started_at: HostInstant) -> Self {
        self.initialization_elapsed_ns = host_elapsed_ns(started_at);
        self
    }
}

/// Compatibility response for clients that still request GPU warmup.
pub fn prewarm_gpu_search(_device: GpuDeviceSelection) -> GpuSearchWarmupReport {
    let started_at = host_now();
    GpuSearchWarmupReport::unavailable("webgpu_search_not_connected").with_elapsed(started_at)
}
