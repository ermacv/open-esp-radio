//! One function identity across binaries. A function's [`fingerprint`] is
//! its relocation-normalized code; [`correspond`] pairs the functions of two
//! revisions or builds by name, body, call graph, similarity and
//! neighbourhood, never by choice or by place, and names the candidates of
//! every function it leaves unpaired.

#![forbid(unsafe_code)]

pub mod correspond;
pub mod fingerprint;
