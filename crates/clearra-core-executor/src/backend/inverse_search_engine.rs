//! Clearra Inverse Search Engine. Normalized closed goals and staged PC
//! families share an advancing session and transfer the exact result once.
//! Only the selected evidence owner is retained, without heap indirection.
use super::{
    WasmBuildProbabilitySession, WasmCpuSearchError, WasmCpuSearchSession, WasmSetupSearchSession,
};
use crate::CoreExecutionResult;
use clearra_core_domain::execution_cancellation::ExecutionControl;

#[derive(Clone, Debug, Eq, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum InverseSearchAdvance {
    Pending,
    Completed(CoreExecutionResult),
    Cancelled,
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
