mod native_search_capability;

#[cfg(feature = "native-c-core")]
pub(crate) use native_search_capability::{CNativeGpuBackendCapability, CNativeGpuDeviceRequest};
pub use native_search_capability::{
    NativeGpuCapabilityQuery, NativeGpuCapabilityQueryError, NativeGpuSearchCapability,
    NativeGpuUnavailableReason,
};
