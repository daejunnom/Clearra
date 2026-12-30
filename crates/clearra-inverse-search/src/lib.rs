//! Clearra Inverse Search Engine. Own the choice of closed target, the search
//! session and its retained evidence here. Both engines use the same executor
//! primitives. Neither depends on the other or on an application host.
use clearra_core_domain::execution_cancellation::ExecutionControl;
pub use clearra_core_executor::backend::InverseSearchAdvance;
use clearra_core_executor::{
    resource::WasmCpuTerminalResourceAuthority, WasmBuildProbabilitySession, WasmCpuSearchError,
    WasmCpuSearchSession, WasmSetupSearchSession,
};
use clearra_problem::{
    BuildProbabilityAggregation, BuildProbabilityField, BuildProbabilityFinesseRequest,
    SearchProblem, SetupSearchQuery,
};
use std::sync::Arc;

pub mod recovery_solution_cover;

impl InverseSearchSession {
    pub fn fill_frame(problem: &SearchProblem) -> Result<Self, WasmCpuSearchError> {
        WasmCpuSearchSession::new(problem).map(Self::FillFrame)
    }
    pub fn fill_frame_with_authority(
        problem: Arc<SearchProblem>,
        checked_external_bytes: u128,
        authority: &WasmCpuTerminalResourceAuthority,
    ) -> Result<Self, WasmCpuSearchError> {
        WasmCpuSearchSession::new_shared_under_authority(problem, checked_external_bytes, authority)
            .map(Self::FillFrame)
    }
    pub fn add_cells(
        problem: &SearchProblem,
        field: BuildProbabilityField,
        aggregation: BuildProbabilityAggregation,
        finesse: BuildProbabilityFinesseRequest,
    ) -> Result<Self, WasmCpuSearchError> {
        WasmBuildProbabilitySession::new(problem, field, aggregation, finesse).map(Self::AddCells)
    }
    pub fn add_cells_finite(
        problem: &SearchProblem,
        field: BuildProbabilityField,
        aggregation: BuildProbabilityAggregation,
        finesse: BuildProbabilityFinesseRequest,
        external_retained_owner_bytes: u128,
        returned_carrier_bytes: u128,
    ) -> Result<Self, WasmCpuSearchError> {
        WasmBuildProbabilitySession::new_finite(
            problem,
            field,
            aggregation,
            finesse,
            external_retained_owner_bytes,
            returned_carrier_bytes,
        )
        .map(Self::AddCells)
    }
    pub fn setup(query: &SetupSearchQuery) -> Result<Self, WasmCpuSearchError> {
        WasmSetupSearchSession::new(query).map(Self::Setup)
    }
}

#[allow(clippy::large_enum_variant)]
pub enum InverseSearchSession {
    FillFrame(WasmCpuSearchSession),
    AddCells(WasmBuildProbabilitySession),
    Setup(WasmSetupSearchSession),
}

impl InverseSearchSession {
    pub fn advance(
        &mut self,
        budget: usize,
        control: &ExecutionControl,
    ) -> Result<InverseSearchAdvance, WasmCpuSearchError> {
        match self {
            Self::FillFrame(s) => s.advance(budget, control),
            Self::AddCells(s) => s.advance(budget, control),
            Self::Setup(s) => s.advance(budget, control),
        }
    }
    pub fn fill_frame_evidence(&self) -> Option<&WasmCpuSearchSession> {
        if let Self::FillFrame(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn added_cells_evidence(&self) -> Option<&WasmBuildProbabilitySession> {
        if let Self::AddCells(s) = self {
            Some(s)
        } else {
            None
        }
    }
}
