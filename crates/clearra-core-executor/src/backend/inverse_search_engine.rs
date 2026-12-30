//! PC, Build and Setup return the same value without depending on their caller.
use crate::CoreExecutionResult;

#[derive(Clone, Debug, Eq, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum InverseSearchAdvance {
    Pending,
    Completed(CoreExecutionResult),
    Cancelled,
}
