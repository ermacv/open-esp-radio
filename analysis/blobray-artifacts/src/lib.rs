//! Streaming structural inventory over captured byte sources. No path access.
//! Archive framing and ELF inspection have one implementation each; consumers
//! choose storage or presentation through synchronous borrowed-record ports.
#![expect(
    clippy::cast_possible_truncation,
    reason = "the sites are the host line's debt"
)]
#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "the sites are the host line's debt"
)]
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "the sites are the host line's debt"
    )
)]
#![forbid(unsafe_code)]
use oer_analysis_blobray_domain::*;
use oer_analysis_riscv_model::*;
mod meter;
mod stream;
pub use stream::{inspect_payload, inspect_source, profile};

fn diagnostic(
    code: DiagnosticCode,
    context: impl Into<String>,
    message: impl ToString,
) -> Diagnostic {
    Diagnostic {
        code,
        context: context.into(),
        message: message.to_string(),
    }
}

mod function;
pub use function::{
    DataView, FunctionView, PreparedKind, PreparedObject, prepare_captured, with_prepared_object,
};
