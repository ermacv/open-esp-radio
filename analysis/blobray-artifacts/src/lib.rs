//! Streaming structural inventory over captured byte sources. No path access.
//! Archive framing and ELF inspection have one implementation each; consumers
//! choose storage or presentation through synchronous borrowed-record ports.
#![cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "host tool: the rule covers the code an image reaches"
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
