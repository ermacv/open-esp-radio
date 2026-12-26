//! The lists of the rules' debts, each row with the request that ends it or why it stays.

use crate::hal::HAL_SEQUENCE_REMOVAL;
use crate::lints::DEFERRED_BOOL_LINTS;
use crate::source::{
    AttributeFinder, Finder, Seen, by_file, count_differences, group_at, ident_at, path_owner,
    punct_at, scan_hits, walk_file,
};
use crate::state::{HIDDEN_BOOL_PARAMETERS, HIDDEN_FLAGS, OPTION_SLOTS};
use crate::tree::{TREE, tree};
use oer_os_files::Memory;
use oer_tools_test_layers::is_a_request;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::BTreeMap;
use std::path::Path;

/// The packages of the scans of production code: `portable/`, `ip/`,
/// `protocols/`, `soc/` and the entry, but testing packages and models.
fn product_code(path: &str) -> bool {
    (["portable/", "ip/", "protocols/", "soc/"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
        || path == "oer")
        && !path.split('/').any(|part| part == "testing")
        && !path.ends_with("/model")
}

/// An enum at `at` (`enum Name … { … }`): its name and its variants' names.
fn enum_at(tokens: &[TokenTree], at: usize) -> Option<(String, Vec<String>)> {
    if ident_at(tokens, at)? != "enum" {
        return None;
    }
    let name = ident_at(tokens, at + 1)?;
    let body = tokens
        .iter()
        .skip(at + 2)
        .take_while(|token| !matches!(token, TokenTree::Punct(end) if end.as_char() == ';'))
        .find_map(|token| match token {
            TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => Some(group),
            _ => None,
        })?;
    let body = body.stream().into_iter().collect::<Vec<_>>();
    let mut variants = Vec::new();
    let mut start = true;
    let mut index = 0;
    while let Some(token) = body.get(index) {
        match token {
            TokenTree::Punct(hash) if hash.as_char() == '#' => index += 1,
            TokenTree::Punct(comma) if comma.as_char() == ',' => start = true,
            TokenTree::Ident(word) if start => {
                variants.push(word.to_string());
                start = false;
            }
            _ => start = false,
        }
        index += 1;
    }
    Some((name, variants))
}

/// S1: the packages of the claims: the chip's and the probes'.
pub(crate) fn claims_scope(path: &str) -> bool {
    (path.starts_with("soc/") && product_code(path)) || path.starts_with("hil/probes/")
}

/// S1: a place claimed at run time: `try_take`, `try_init`, `try_init_with`,
/// `try_uninit` called, or a `take()`, an option's or a type's one claim, answered by a
/// refusal (`ok_or`, `ok_or_else`, or a `let … else`), or a cell filled once,
/// `set(…)` or `install(…)` answered by one (`is_err`, `map_err`).
fn claim_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let word = ident_at(tokens, at)?;
    let called = group_at(tokens, at + 1, Delimiter::Parenthesis).is_some();
    if ["try_take", "try_init", "try_init_with", "try_uninit"].contains(&word.as_str()) && called {
        return Some(word);
    }
    let before = at.checked_sub(1)?;
    if ["set", "install"].contains(&word.as_str())
        && called
        && punct_at(tokens, before, '.')
        && punct_at(tokens, at + 2, '.')
        && ident_at(tokens, at + 3).is_some_and(|next| next == "is_err" || next == "map_err")
    {
        return Some(std::format!("{word} refused"));
    }
    if word == "take"
        && (punct_at(tokens, before, '.') || punct_at(tokens, before, ':'))
        && group_at(tokens, at + 1, Delimiter::Parenthesis)
            .is_some_and(|args| args.stream().is_empty())
    {
        let refused = (punct_at(tokens, at + 2, '.')
            && ident_at(tokens, at + 3)
                .is_some_and(|next| next == "ok_or" || next == "ok_or_else"))
            || ident_at(tokens, at + 2).is_some_and(|next| next == "else");
        return refused.then(|| "take refused".to_owned());
    }
    None
}

/// S3: a name of an error type.
fn error_name(name: &str) -> bool {
    [
        "Error",
        "Refused",
        "Refusal",
        "Failure",
        "Fault",
        "Unavailable",
    ]
    .iter()
    .any(|end| name.ends_with(end))
}

/// S3: a variant that names the caller's state.
fn caller_state(variant: &str) -> bool {
    variant.starts_with("Already")
        || [
            "Stopped",
            "Started",
            "Running",
            "Connected",
            "Installed",
            "Registered",
        ]
        .iter()
        .any(|state| variant.strip_prefix("Not") == Some(state))
        || ["Running", "Stopped", "Closed", "Open", "Active"].contains(&variant)
}

/// S3: an error enum with variants that name the caller's state.
fn error_state_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let (name, variants) = enum_at(tokens, at)?;
    let states = variants
        .iter()
        .filter(|variant| caller_state(variant))
        .cloned()
        .collect::<Vec<_>>();
    (error_name(&name) && !states.is_empty()).then(|| format!("{name}: {}", states.join(" ")))
}

/// S4: a name of a status.
fn status_name(name: &str) -> bool {
    [
        "Step",
        "Phase",
        "State",
        "Progress",
        "Poll",
        "Collected",
        "Selection",
    ]
    .iter()
    .any(|end| name.ends_with(end))
}

/// S4: a variant that is a failure.
fn failure_variant(variant: &str) -> bool {
    [
        "Error",
        "Failed",
        "Failure",
        "Fault",
        "Refused",
        "Invalid",
        "Timeout",
        "TimedOut",
        "Rejected",
        "Violation",
        "Lost",
        "Corrupt",
        "Unsupported",
        "Denied",
        "Aborted",
        "Overflow",
        "Unconfirmed",
        "Mismatch",
        "Broken",
        "Missing",
        "Unavailable",
    ]
    .iter()
    .any(|word| variant.contains(word))
}

/// S4: a status enum with a failure among its variants.
fn status_failure_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let (name, variants) = enum_at(tokens, at)?;
    let failures = variants
        .iter()
        .filter(|variant| failure_variant(variant))
        .cloned()
        .collect::<Vec<_>>();
    (status_name(&name) && !error_name(&name) && !failures.is_empty())
        .then(|| format!("{name}: {}", failures.join(" ")))
}

/// S5: a refusal let go in an arm of nothing, at its `Err`: `Ok(…) | Err(_) => {}`
/// in either order, `Err(_) => {}` alone, and `if let Err(name) = … { drop(name) }`.
fn dropped_refusal_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    if ident_at(tokens, at)? != "Err" {
        return None;
    }
    let refused = group_at(tokens, at + 1, Delimiter::Parenthesis)?;
    let named = refused.stream().to_string();
    let arrow = (at + 2..tokens.len())
        .take_while(|&end| !punct_at(tokens, end, ',') && !punct_at(tokens, end, ';'))
        .find(|&end| punct_at(tokens, end, '=') && punct_at(tokens, end + 1, '>'));
    if named == "_"
        && let Some(arrow) = arrow
        && group_at(tokens, arrow + 2, Delimiter::Brace)
            .is_some_and(|body| body.stream().is_empty())
    {
        return Some("Err(_) => {}".to_owned());
    }
    let bound = at
        .checked_sub(1)
        .and_then(|before| ident_at(tokens, before));
    if bound.as_deref() == Some("let") && punct_at(tokens, at + 2, '=') {
        let body =
            (at + 3..tokens.len()).find_map(|end| group_at(tokens, end, Delimiter::Brace))?;
        let whole = body.stream().to_string();
        let whole = whole.trim_end_matches(';').trim();
        return (whole == std::format!("drop ({named})") || whole == std::format!("drop({named})"))
            .then(|| "if let Err(…) { drop(…) }".to_owned());
    }
    None
}

/// S5: a result dropped or replaced: a statement `.ok();`, an
/// `unwrap_or_default()`, an `unwrap_or_else(|_| …)`, and a refusal let go
/// ([`dropped_refusal_at`], `let (… | Err(_)) = …;`).
fn dropped_result_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let word = ident_at(tokens, at)?;
    if word == "Err" {
        return dropped_refusal_at(tokens, at);
    }
    // `let (Ok(()) | Err(_)) = f();`, a pattern that takes either.
    if word == "let" && punct_at(tokens, at + 2, '=') {
        let pattern = group_at(tokens, at + 1, Delimiter::Parenthesis)?
            .stream()
            .into_iter()
            .collect::<Vec<_>>();
        let either = (0..pattern.len()).any(|at| {
            ident_at(&pattern, at).as_deref() == Some("Err")
                && group_at(&pattern, at + 1, Delimiter::Parenthesis)
                    .is_some_and(|refused| refused.stream().to_string() == "_")
        });
        return either.then(|| "let (… | Err(_)) =".to_owned());
    }
    // `_ = f();`, the assignment that drops what `let _ = f();` may not.
    if word == "_"
        && punct_at(tokens, at + 1, '=')
        && !punct_at(tokens, at + 2, '>')
        && at
            .checked_sub(1)
            .is_none_or(|before| ident_at(tokens, before).as_deref() != Some("let"))
    {
        return Some("_ = ".to_owned());
    }
    let args = group_at(tokens, at + 1, Delimiter::Parenthesis)?;
    let empty = args.stream().is_empty();
    match word.as_str() {
        "ok" if empty
            && punct_at(tokens, at.checked_sub(1)?, '.')
            && punct_at(tokens, at + 2, ';') =>
        {
            Some(".ok();".to_owned())
        }
        "unwrap_or_default" if empty => Some(word),
        "unwrap_or_else" => {
            let mut inner = args.stream().into_iter();
            let closure = matches!(
                (inner.next(), inner.next(), inner.next()),
                (Some(TokenTree::Punct(a)), Some(TokenTree::Ident(underscore)), Some(TokenTree::Punct(b)))
                    if a.as_char() == '|' && underscore == "_" && b.as_char() == '|'
            );
            closure.then(|| "unwrap_or_else(|_|".to_owned())
        }
        _ => None,
    }
}

/// S5: a value bound to a name that says it is unused, `let _name = …;`: the
/// binding's name. An initializer that ends in `?` passes its error up, and
/// is not one; nor is a scope's `let _ = …;`, which a lint holds.
fn named_discard_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    if ident_at(tokens, at)? != "let" {
        return None;
    }
    let mutable = usize::from(ident_at(tokens, at + 1).is_some_and(|word| word == "mut"));
    let pattern = at + 1 + mutable;
    let name = ident_at(tokens, pattern).filter(|name| name.len() > 1 && name.starts_with('_'))?;
    if !punct_at(tokens, pattern + 1, '=') && !punct_at(tokens, pattern + 1, ':') {
        return None;
    }
    let end = (pattern + 1..tokens.len()).find(|&end| punct_at(tokens, end, ';'))?;
    let given = (pattern + 1..end).any(|equals| punct_at(tokens, equals, '='));
    (given && !punct_at(tokens, end - 1, '?')).then_some(name)
}

/// S5: the named discards of product code, keyed by the file and the name.
fn named_discards() -> Vec<(String, String)> {
    scan_hits(&product_code, &named_discard_at, NO_ATTRIBUTE)
        .into_iter()
        .map(|(file, name)| (format!("{file}::{name}"), name))
        .collect()
}

/// S6: memory kept out of its owner, and a quarantine by name.
fn kept_out_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let word = ident_at(tokens, at)?;
    let owner = path_owner(tokens, at);
    let found = word == "ManuallyDrop"
        || (word == "forget" && owner.as_deref() == Some("mem"))
        || (word == "leak" && owner.as_deref() == Some("Box"))
        || ["Poison", "Quarantin", "ResetRequired", "Unfinished"]
            .iter()
            .any(|prefix| word.starts_with(prefix));
    found.then_some(word)
}

/// S7: a compatibility layer: a renamed re-export, `pub use … as …`. A
/// publication of a generated name (a path from a PAC crate, `…_pac::`) is
/// the HAL's API taking that name, not a layer kept for old callers.
fn compatibility_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    if ident_at(tokens, at)? != "use" {
        return None;
    }
    // The registers' generated names, a PAC's or a unit's, under the HAL's own.
    let generated = ident_at(tokens, at + 1).is_some_and(|root| {
        root.ends_with("_pac")
            || (root.starts_with("oer_ip_")
                && root.ends_with("_block")
                && ident_at(tokens, at + 4).is_some_and(|module| module == "registers"))
    });
    if generated {
        return None;
    }
    let public = ident_at(tokens, at.checked_sub(1)?).is_some_and(|word| word == "pub")
        || (group_at(tokens, at - 1, Delimiter::Parenthesis).is_some()
            && at >= 2
            && ident_at(tokens, at - 2).is_some_and(|word| word == "pub"));
    if !public {
        return None;
    }
    let renamed = tokens
        .iter()
        .skip(at + 1)
        .take_while(|token| !matches!(token, TokenTree::Punct(end) if end.as_char() == ';'))
        .any(|token| {
            fn has_as(token: &TokenTree) -> bool {
                match token {
                    TokenTree::Ident(word) => word == "as",
                    TokenTree::Group(group) => group.stream().into_iter().any(|t| has_as(&t)),
                    _ => false,
                }
            }
            has_as(token)
        });
    renamed.then(|| "pub use … as".to_owned())
}

/// S7: a compatibility attribute: `serde(default)`, `serde(alias)`,
/// `deprecated`.
fn compatibility_attribute(attribute: &TokenStream) -> Option<String> {
    let mut tokens = attribute.clone().into_iter();
    match (tokens.next(), tokens.next()) {
        (Some(TokenTree::Ident(word)), _) if word == "deprecated" => Some("deprecated".to_owned()),
        (Some(TokenTree::Ident(word)), Some(TokenTree::Group(args))) if word == "serde" => {
            args.stream().into_iter().find_map(|token| match token {
                TokenTree::Ident(word) if word == "default" || word == "alias" => {
                    Some(format!("serde({word})"))
                }
                _ => None,
            })
        }
        _ => None,
    }
}

/// S8b: the protocol packages, the wire crates among them: the one place a
/// frame's bytes are reached by hand is `oer-portable-values-wire`, outside them.
fn protocol_code(path: &str) -> bool {
    path.starts_with("protocols/")
        && !path.split('/').any(|part| part == "testing")
        && !path.ends_with("/model")
}

/// S8b: a byte conversion (`from_le_bytes`, `from_be_bytes`, `to_le_bytes`,
/// `to_be_bytes`), or an index or a range of a slice of bytes by name (a
/// name ending in `bytes`, or `frame`, `body`, `payload`, `buffer`, `buf`,
/// `data`, `memory`).
fn raw_bytes_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let word = ident_at(tokens, at)?;
    // A lifetime (`&'frame [u8]`) names no value: the slice after it is a
    // type, not an index.
    if at
        .checked_sub(1)
        .is_some_and(|before| punct_at(tokens, before, '\''))
    {
        return None;
    }
    if [
        "from_le_bytes",
        "from_be_bytes",
        "to_le_bytes",
        "to_be_bytes",
    ]
    .contains(&word.as_str())
        && group_at(tokens, at + 1, Delimiter::Parenthesis).is_some()
    {
        return Some(word);
    }
    let bytes = word.ends_with("bytes")
        || [
            "frame", "body", "payload", "buffer", "buf", "data", "memory",
        ]
        .contains(&word.as_str());
    (bytes && group_at(tokens, at + 1, Delimiter::Bracket).is_some()).then(|| "index".to_owned())
}

/// An owner its destructor gives away through `&mut self`, the one use of an
/// `Option` as a slot that the rule leaves.
pub(crate) const BY_DROP: &str =
    "correct: the owner its destructor gives away through `&mut self`, as its site says";

/// An `Option` that is a datum: a diagnostic, or what a run tells the host.
pub(crate) const RECORD: &str = "correct: a record of what was seen, absent until it is; assigned, never taken, and no transition reads it";

/// The host tests' own scaffold behind `test-support`: no image has it.
const BY_TESTS: &str = "correct: a host test's value for its thread's life, behind `test-support`";

/// S1: what is handed out once and asked for at run time, in the chip's code and
/// the probes' (`try_take`, `try_init`, `try_uninit`, a `take()` answered by a
/// refusal, a cell filled once), by file with their count. The list only
/// shrinks.
const CLAIMS: &[(&str, usize, &str)] = &[
    ("hil/probes/esp32s31-case-c-sender/src/image.rs", 1, "757/1"),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/queues.rs",
        3,
        "757/1",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/stream.rs",
        1,
        "757/1",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/transmit.rs",
        4,
        "757/1",
    ),
    ("hil/probes/esp32s31-ecc-facts/src/clocks.rs", 1, "734/P8"),
    ("hil/probes/esp32s31-rx-ring/src/image.rs", 1, "757/1"),
    ("hil/probes/esp32s31-rx-ring/src/receive.rs", 6, "757/1"),
    (
        "soc/espressif/esp32s31/composition/src/sampler.rs",
        2,
        "742/E",
    ),
    (
        "soc/espressif/family/platform/runtime/src/secondary.rs",
        1,
        "764/4",
    ),
];
/// S3: error types that name the caller's state (an enum named `…Error`,
/// `…Refused`, `…Refusal`, `…Failure`, `…Fault` or `…Unavailable` with a
/// variant `Already…`, `Not…` of a state, `Running`, `Stopped`, `Closed`,
/// `Open` or `Active`), by file with their count of such variants. The list
/// only shrinks.
const ERROR_STATES: &[(&str, usize, &str)] = &[
    ("soc/espressif/esp32s31/hal/src/system/cores.rs", 2, "764/4"),
    ("protocols/ieee80211/core/arbiter/src/lib.rs", 1, "758/17"),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/commands.rs",
        1,
        "758/17",
    ),
    ("protocols/network/runtime/src/local.rs", 1, "759/1"),
    ("protocols/network/runtime/src/socket.rs", 1, "759/1"),
];
/// S4: statuses that hold a failure and are no outcome (an enum named
/// `…Step`, `…Phase`, `…State`, `…Progress`, `…Poll`, `…Collected` or
/// `…Selection` with a failure among its variants), by file with their
/// count of failure variants. The list only shrinks.
const STATUS_FAILURES: &[(&str, usize, &str)] = &[
    ("protocols/ieee80211/core/roles/sta/src/ftm.rs", 1, "758/17"),
    (
        "protocols/ieee80211/core/roles/sta/src/join/association.rs",
        1,
        "758/17",
    ),
];
/// S5: results dropped or replaced (a statement `.ok();`, an
/// `unwrap_or_default()`, an `unwrap_or_else(|_| …)`, a refusal let go in an
/// arm or a pattern of nothing), by file with their count. The list only shrinks; each site is read by the inventory.
const DROPPED_RESULTS: &[(&str, usize, &str)] = &[
    (
        "soc/espressif/family/platform/bootstrap/src/startup.rs",
        2,
        "761/4",
    ),
    (
        "soc/espressif/family/platform/runtime/src/panic.rs",
        2,
        "760/2",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs",
        1,
        "758/17",
    ),
    ("protocols/network/runtime/src/service.rs", 1, "759/2"),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/group_keys.rs",
        1,
        "758/17",
    ),
    ("protocols/network/runtime/src/boundary.rs", 1, "759/2"),
];
/// S5: values bound to a name that says they are unused (`let _name = …;`),
/// by file and name with their count, so a rename is a new entry. A dropped
/// result names the step that writes its code last; a correct binding says
/// what it holds. The list only shrinks.
const NAMED_DISCARDS: &[(&str, usize, &str)] = &[
    (
        "soc/espressif/esp32s31/hal/src/system/cores.rs::_clock",
        1,
        "760/2",
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/platform/interrupt_controller.rs::_index",
        1,
        "correct: evaluates the const proof that the line's byte lies in the CLIC",
    ),
    (
        "soc/espressif/family/platform/executor/src/level/place.rs::_installed",
        1,
        "742/G",
    ),
    (
        "soc/espressif/esp32s31/composition/src/exception.rs::_written",
        1,
        "760/2",
    ),
    (
        "soc/espressif/esp32s31/composition/src/reset_causes.rs::_reported",
        1,
        "760/2",
    ),
    (
        "soc/espressif/esp32s31/composition/src/sampler.rs::_stale",
        1,
        "correct: the observation of an interrupt from before the timer's program: acknowledging it is the effect",
    ),
    (
        "soc/espressif/family/platform/bootstrap/src/line.rs::_counted",
        1,
        "correct: a start's line reports nothing that is kept, and the writer counts and tells what it dropped",
    ),
    (
        "soc/espressif/family/platform/runtime/src/panic.rs::_reported",
        2,
        "760/2",
    ),
    (
        "soc/espressif/family/platform/runtime/src/secondary.rs::_never",
        1,
        "764/4",
    ),
    (
        "soc/espressif/family/radio/ieee80211/policy/src/rate_selection.rs::_unavailable",
        1,
        "758/15",
    ),
    (
        "soc/espressif/family/interrupt-table/src/context_cell.rs::_borrow",
        1,
        "correct: a guard held to the end of its scope: it clears the borrow flag",
    ),
    (
        "portable/machine/riscv/src/instructions.rs::_restore",
        1,
        "correct: a guard held to the end of its scope: it restores the interrupt enable",
    ),
    (
        "protocols/bridges/ieee80211-ethernet/src/port.rs::_sent",
        1,
        "correct: the answers' lane has a cell for each buffer that the lane down can bring",
    ),
    (
        "protocols/bridges/ieee80211-ethernet/src/radio.rs::_sent",
        2,
        "correct: the lane has a cell for each link, unit, copy and buffer, the way home one for each place, and an engine that lends more buffers does not build",
    ),
    (
        "protocols/ieee80211/runtime/src/installation.rs::_released",
        1,
        "764/4",
    ),
    (
        "protocols/network/runtime/src/service.rs::_first",
        1,
        "correct: which of the two waits ended first: what waits is read after it",
    ),
    (
        "protocols/network/runtime/src/service.rs::_ready",
        1,
        "724/6",
    ),
    (
        "protocols/network/runtime/src/service.rs::_room_is_proven",
        2,
        "724/6",
    ),
    (
        "protocols/network/runtime/src/service.rs::_socket_closed",
        1,
        "759/1",
    ),
    (
        "protocols/network/runtime/src/socket.rs::_any",
        2,
        "correct: which of the waits ended first: what waits is read after it",
    ),
    (
        "protocols/network/runtime/src/socket.rs::_either",
        1,
        "correct: which of the waits ended first: what waits is read after it",
    ),
    (
        "protocols/network/runtime/src/socket.rs::_first_use",
        1,
        "759/1",
    ),
    (
        "protocols/network/runtime/src/socket/lent.rs::_any",
        1,
        "correct: which of the waits ended first: what waits is read after it",
    ),
];
/// S6: memory kept out of its owner and quarantines by name
/// (`ManuallyDrop`, `mem::forget`, `Box::leak`, a name `Poison…`,
/// `Quarantin…`, `ResetRequired…`, `Unfinished…`), mentions by file. The
/// list only shrinks.
///
/// It knows words. A quarantine by meaning has none of them and stands here
/// nowhere: the arbiter's `FailedArbiter` and `IncompleteArbiter`, a spent `LaunchPermit`.
const KEPT_OUT: &[(&str, usize, &str)] = &[
    (
        "soc/espressif/family/platform/executor/src/given.rs",
        1,
        "correct: the handle's one word, spent by the take that gives its start to the caller; nothing is kept",
    ),
    (
        "portable/memory/placement/src/occupied.rs",
        1,
        "correct: the handle's one word, spent by the vacating that gives its value and its place to the caller; nothing is kept",
    ),
    (
        "soc/espressif/family/interrupt-table/src/signal.rs",
        7,
        BY_TESTS,
    ),
];
/// S7: compatibility layers (`#[serde(default)]`, `#[serde(alias)]`,
/// `#[deprecated]`, a renamed re-export `pub use … as …`), by file with
/// their count. The list only shrinks.
const COMPATIBILITY: &[(&str, usize, &str)] = &[
    (
        "soc/espressif/esp32s31/drivers/radio/phy/src/lib.rs",
        1,
        "762/7",
    ),
    (
        "soc/espressif/esp32s31/drivers/radio/phy/src/tracking.rs",
        1,
        "762/7",
    ),
    (
        "soc/espressif/family/platform/executor/src/lib.rs",
        1,
        "764/4",
    ),
    (
        "soc/espressif/family/platform/runtime/src/lib.rs",
        3,
        "760/2",
    ),
    (
        "soc/espressif/family/contracts/layout/src/statics.rs",
        1,
        "correct: what the statics' macros name in their caller",
    ),
    (
        "oer/src/print.rs",
        1,
        "correct: what `println!` names in its caller",
    ),
];
/// S8b: byte conversions and indexing of bytes by name in the protocol
/// packages, the `wire` crates among them, by file with their count: an
/// air format reaches its bytes by hand only through these, and only
/// `oer-portable-values-wire` may. It misses an index
/// of a slice of bytes named otherwise. The list only shrinks.
const RAW_BYTES: &[(&str, usize, &str)] = &[
    (
        "protocols/ieee80211/core/security/rsn/src/sa_query.rs",
        1,
        "correct: four random octets are one number, reduced to an identifier; no format",
    ),
    (
        "protocols/network/wire/src/checksum.rs",
        2,
        "correct: the sum's words are numbers made of two octets, not a format (RFC 1071, 1)",
    ),
];

/// The hits of a scan against its list: a new file, a grown count and an
/// entry whose file has no hits all fail.
fn scan_differences(hits: &[(String, String)], list: &[(&str, usize, &str)]) -> Vec<String> {
    let known = list
        .iter()
        .map(|(file, count, _)| (*file, *count))
        .collect::<Vec<_>>();
    count_differences(&by_file(hits), &known)
}

pub(crate) fn assert_scan(hits: &[(String, String)], list: &[(&str, usize, &str)]) {
    let differences = scan_differences(hits, list);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

pub(crate) const NO_ATTRIBUTE: &AttributeFinder = &|_| None;

#[test]
fn places_claimed_at_run_time_are_listed_and_only_shrink() {
    assert_scan(&scan_hits(&claims_scope, &claim_at, NO_ATTRIBUTE), CLAIMS);
}

#[test]
fn error_types_that_name_the_callers_state_are_listed_and_only_shrink() {
    assert_scan(
        &scan_hits(&product_code, &error_state_at, NO_ATTRIBUTE),
        ERROR_STATES,
    );
}

#[test]
fn statuses_that_hold_a_failure_are_listed_and_only_shrink() {
    assert_scan(
        &scan_hits(&product_code, &status_failure_at, NO_ATTRIBUTE),
        STATUS_FAILURES,
    );
}

#[test]
fn results_dropped_or_replaced_are_listed_and_only_shrink() {
    assert_scan(
        &scan_hits(&product_code, &dropped_result_at, NO_ATTRIBUTE),
        DROPPED_RESULTS,
    );
}

#[test]
fn named_discards_are_listed_and_only_shrink() {
    assert_scan(&named_discards(), NAMED_DISCARDS);
}

#[test]
fn memory_kept_out_and_quarantines_are_listed_and_only_shrink() {
    assert_scan(
        &scan_hits(&product_code, &kept_out_at, NO_ATTRIBUTE),
        KEPT_OUT,
    );
}

#[test]
fn raw_byte_access_in_protocols_is_listed_and_only_shrinks() {
    assert_scan(
        &scan_hits(&protocol_code, &raw_bytes_at, NO_ATTRIBUTE),
        RAW_BYTES,
    );
}

#[test]
fn compatibility_layers_are_listed_and_only_shrink() {
    assert_scan(
        &scan_hits(&product_code, &compatibility_at, &compatibility_attribute),
        COMPATIBILITY,
    );
}

/// Whether a row says what it must: the request that removes it, or, behind `correct: `,
/// why it stays.
fn names_its_request_or_why_it_stays(why: &str) -> bool {
    is_a_request(why)
        || why
            .strip_prefix("correct: ")
            .is_some_and(|reason| !reason.is_empty())
}

#[test]
fn a_request_is_told_from_a_step_and_a_task() {
    for request in ["758/17", "742/E", "734/P5"] {
        assert!(names_its_request_or_why_it_stays(request), "{request}");
    }
    assert!(names_its_request_or_why_it_stays("correct: a number"));
    for vague in [
        "",
        "step 16",
        concat!("tas", "ks/733"),
        concat!("tas", "ks/733, request 3"),
        "758/",
        "758/17: the roles",
        "correct: ",
    ] {
        assert!(!names_its_request_or_why_it_stays(vague), "{vague}");
    }
}

/// Every entry of the lists names what removes it, and the scan's
/// differences name each kind.
#[test]
fn the_rule_lists_name_their_removers() {
    for list in [
        CLAIMS,
        ERROR_STATES,
        STATUS_FAILURES,
        DROPPED_RESULTS,
        NAMED_DISCARDS,
        KEPT_OUT,
        COMPATIBILITY,
        RAW_BYTES,
        HIDDEN_FLAGS,
        HIDDEN_BOOL_PARAMETERS,
    ] {
        for (entry, _, why) in list {
            assert!(names_its_request_or_why_it_stays(why), "{entry}: {why}");
        }
    }
    for (entry, why) in OPTION_SLOTS {
        assert!(names_its_request_or_why_it_stays(why), "{entry}: {why}");
    }
    for (entry, .., why) in DEFERRED_BOOL_LINTS {
        assert!(is_a_request(why), "{entry}: {why}");
    }
    for (prefix, why) in HAL_SEQUENCE_REMOVAL {
        assert!(is_a_request(why), "{prefix}: {why}");
    }
    let hits = [
        ("a.rs".to_owned(), "x".to_owned()),
        ("b.rs".to_owned(), "y".to_owned()),
    ];
    assert_eq!(
        scan_differences(&hits, &[("a.rs", 2, ""), ("c.rs", 1, "")]),
        [
            "lower the entry: a.rs (2 -> 1)",
            "new: b.rs (1)",
            "gone, drop the entry: c.rs"
        ]
    );
}

/// A named discard is found by its form, and a renamed one is not the entry
/// it was.
#[test]
fn a_named_discard_is_found_and_a_rename_is_a_new_one() {
    let found = |source: &str| {
        let fs = tree(&[("lib.rs", source)]);
        let mut hits = Vec::new();
        walk_file(&fs, &Path::new(TREE).join("lib.rs"), &mut |_: &Path,
                                                              seen: Seen<
            '_,
        >| {
            if let Seen::Token(tokens, at) = seen
                && let Some(name) = named_discard_at(tokens, at)
            {
                hits.push((format!("lib.rs::{name}"), name));
            }
        });
        hits
    };
    let names = |source: &str| {
        found(source)
            .into_iter()
            .map(|(_, name)| name)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(
            "fn f() -> R {
                let _fits = list.push(1);
                let mut _guard = lock();
                let _typed: Result<u8, E> = made();
                let _asked = made()?.then();
                let _block = { made()? };
                if ready { let _inner = made(); }
                let _up = made()?;
                let _ = made();
                let _late;
                let kept = made();
                let (_one, two) = made();
            }
            #[cfg(test)]
            mod tests { fn t() { let _fits = made(); } }"
        ),
        ["_fits", "_guard", "_typed", "_asked", "_block", "_inner"]
    );
    let list = [("lib.rs::_fits", 1, "")];
    let before = found("fn f() { let _fits = list.push(1); }");
    assert!(scan_differences(&before, &list).is_empty());
    let renamed = found("fn f() { let _room = list.push(1); }");
    assert_eq!(
        scan_differences(&renamed, &list),
        [
            "new: lib.rs::_room (1)",
            "gone, drop the entry: lib.rs::_fits"
        ]
    );
}

/// The finders take their shapes in production code and skip what tests
/// hold.
#[test]
fn the_rule_scans_find_their_shapes_and_skip_tests() {
    let fs = Memory::new();
    let source = Path::new(TREE).join("lib.rs");
    fs.put(
        &source,
        br#"
pub enum StartError { AlreadyRunning, NotStarted, Device }
pub enum PollStep { Done, Failed }
pub enum Quiet { Running }
pub use inner::Thing as Other;
pub use oer_soc_espressif_esp32s31_pac::wifi_mac::dictionaries::Interface as MacInterface;
#[serde(default)]
pub struct Config { #[deprecated] old: u8 }
fn f(cell: &mut Option<u8>, r: Result<u8, ()>) -> Result<u8, ()> {
    let _claimed = place.try_take();
    let value = cell.take().ok_or(())?;
    r.ok();
    let _ = r.unwrap_or_default();
    let _ = r.unwrap_or_else(|_| 0);
    let _kept = core::mem::ManuallyDrop::new(value);
    let _gone = Box::leak(Box::new(1));
    let _word = Field::from_bits(value).bits();
    _ = report(value);
    match value { _ => {} }
    let whole = Root::take().ok_or(())?;
    if self.cell.set(value).is_err() { stop(); }
    self.slot.install(value).map_err(|_| ())?;
    match lane.send(value) { Ok(()) | Err(_) => {} }
    match lane.send(value) { Ok(_) => note(), Err(_) => {} }
    match lane.send(value) { Ok(_) => {}, Err(_) => note() }
    if let Err(refused) = lane.send(value) { drop(refused); }
    if let Err(refused) = lane.send(value) { keep(refused); }
    let (Ok(()) | Err(_)) = keys.push(value);
    let _wide = u16::from_le_bytes([payload[0], value]);
    Ok(value)
}
fn g<'frame>(frame: &'frame [u8]) -> u8 { frame[1] }
#[cfg(test)]
mod tests {
    pub enum TestError { AlreadyRunning }
    fn t(r: Result<u8, ()>) { r.ok(); }
}
"#,
    )
    .expect("source");
    let mut found = BTreeMap::<&str, Vec<String>>::new();
    let finders: [(&str, &Finder); 7] = [
        ("claims", &claim_at),
        ("errors", &error_state_at),
        ("statuses", &status_failure_at),
        ("dropped", &dropped_result_at),
        ("kept", &kept_out_at),
        ("compatibility", &compatibility_at),
        ("bytes", &raw_bytes_at),
    ];
    walk_file(&fs, &source, &mut |_: &Path, seen: Seen<'_>| match seen {
        Seen::Token(tokens, at) => {
            for (name, find) in &finders {
                if let Some(hit) = find(tokens, at) {
                    found.entry(name).or_default().push(hit);
                }
            }
        }
        Seen::Attribute(attribute) => {
            if let Some(hit) = compatibility_attribute(attribute) {
                found.entry("compatibility").or_default().push(hit);
            }
        }
        Seen::Unreadable => panic!("readable"),
    });
    assert_eq!(
        found["claims"],
        [
            "try_take",
            "take refused",
            "take refused",
            "set refused",
            "install refused"
        ]
    );
    assert_eq!(found["errors"], ["StartError: AlreadyRunning NotStarted"]);
    assert_eq!(found["statuses"], ["PollStep: Failed"]);
    assert_eq!(
        found["dropped"],
        [
            ".ok();",
            "unwrap_or_default",
            "unwrap_or_else(|_|",
            "_ = ",
            "Err(_) => {}",
            "Err(_) => {}",
            "if let Err(…) { drop(…) }",
            "let (… | Err(_)) ="
        ]
    );
    assert_eq!(found["kept"], ["ManuallyDrop", "leak"]);
    assert_eq!(
        found["compatibility"],
        ["pub use … as", "serde(default)", "deprecated"]
    );
    assert_eq!(found["bytes"], ["from_le_bytes", "index", "index"]);
}
