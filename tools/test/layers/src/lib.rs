//! Tests of package naming, the unsafe boundary, layer roles and their
//! dependencies, and the root's atoms (`README.md`).

#![forbid(unsafe_code)]

/// Whether `why` is a request alone, as a row of debt names what ends it: its task's
/// number, a slash and its own name.
pub fn is_a_request(why: &str) -> bool {
    why.split_once('/').is_some_and(|(task, request)| {
        task.len() == 3
            && task.bytes().all(|digit| digit.is_ascii_digit())
            && !request.is_empty()
            && request.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}
