//! A state is a sum: the flags, the parameters and the slots that are not.

use crate::debts::{BY_DROP, NO_ATTRIBUTE, RECORD, assert_scan, claims_scope};
use crate::hal::production_files;
use crate::lints::chip_table;
use crate::roles::unit_code;
use crate::source::{
    Finder, Seen, Select, group_at, ident_at, punct_at, scan_hits, test_only, walk_crate_root,
    walk_file,
};
use crate::tree::{TREE, crate_roots, packages, root};
use oer_os_files::{Host, Memory};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::BTreeSet;
use std::path::Path;

/// `Trait::method` of each method of a trait in `tokens` whose return type
/// is `bool`; items configured for tests are skipped.
fn bool_trait_methods(tokens: TokenStream, found: &mut BTreeSet<String>) {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    let mut index = 0;
    let mut test = false;
    while let Some(token) = tokens.get(index) {
        index += 1;
        match token {
            TokenTree::Punct(hash) if hash.as_char() == '#' => {
                if let Some(TokenTree::Group(attribute)) = tokens.get(index)
                    && attribute.delimiter() == Delimiter::Bracket
                {
                    test |= test_only(&attribute.stream());
                    index += 1;
                }
                continue;
            }
            TokenTree::Ident(word) if word == "trait" && !test => {
                let Some(TokenTree::Ident(name)) = tokens.get(index) else {
                    continue;
                };
                // The trait's body: its first brace group.
                let body = tokens.iter().skip(index).find_map(|token| match token {
                    TokenTree::Group(body) if body.delimiter() == Delimiter::Brace => Some(body),
                    _ => None,
                });
                if let Some(body) = body {
                    bool_methods(&name.to_string(), body.stream(), found);
                }
            }
            TokenTree::Group(group) if !test => bool_trait_methods(group.stream(), found),
            _ => {}
        }
        if !matches!(token, TokenTree::Ident(word) if word == "pub") {
            test = false;
        }
    }
}

/// The methods of trait `name`'s `body` that return `bool`.
fn bool_methods(name: &str, body: TokenStream, found: &mut BTreeSet<String>) {
    let tokens = body.into_iter().collect::<Vec<_>>();
    let mut test = false;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            TokenTree::Group(attribute)
                if attribute.delimiter() == Delimiter::Bracket
                    && matches!(index.checked_sub(1).and_then(|at| tokens.get(at)), Some(TokenTree::Punct(hash)) if hash.as_char() == '#') =>
            {
                test |= test_only(&attribute.stream());
            }
            TokenTree::Ident(word) if word == "fn" => {
                let method = tokens.get(index + 1);
                // `-> bool` ends the signature: before `;`, `{` or `where`.
                let mut at = index + 2;
                let mut returns_bool = false;
                while let Some(token) = tokens.get(at) {
                    match token {
                        TokenTree::Punct(end) if end.as_char() == ';' => break,
                        TokenTree::Group(body) if body.delimiter() == Delimiter::Brace => break,
                        TokenTree::Punct(dash)
                            if dash.as_char() == '-'
                                && matches!(tokens.get(at + 1), Some(TokenTree::Punct(arrow)) if arrow.as_char() == '>') =>
                        {
                            returns_bool = matches!(tokens.get(at + 2), Some(TokenTree::Ident(ty)) if ty == "bool")
                                && !matches!(tokens.get(at + 3), Some(TokenTree::Punct(more)) if more.as_char() == ':' || more.as_char() == '<');
                            break;
                        }
                        _ => {}
                    }
                    at += 1;
                }
                if let (Some(TokenTree::Ident(method)), true, false) = (method, returns_bool, test)
                {
                    found.insert(format!("{name}::{method}"));
                }
                test = false;
            }
            TokenTree::Punct(end) if end.as_char() == ';' => test = false,
            _ => {}
        }
    }
}

/// The methods of a trait in production code of `protocols/` and `soc/`
/// that answer a bare `bool`, each a predicate of one fact (which stays) or
/// a decision with the package that removes it. The list only shrinks.
/// A register or hardware port's sampled bit: a predicate of one fact.
const SAMPLED_BIT: &str = "predicate: a sampled bit of the hardware";

const BOOL_TRAIT_METHODS: &[(&str, &str)] = &[
    ("Count::on", "predicate: the switchable diagnostics are on"),
    (
        "ContextProof::is_current",
        "predicate: the proof's context runs now; `Entered` is the proof itself",
    ),
    ("CounterLatch::valid", SAMPLED_BIT),
    (
        "Diagnostics::on",
        "predicate: the switchable diagnostics are on",
    ),
    ("ExecutorPlatform::debugger_connected", SAMPLED_BIT),
    (
        "ExecutionContext::running",
        "predicate: the context runs now; `Entered::enter` answers with the proof",
    ),
    ("PbusContext::wifi_baseband_enabled", SAMPLED_BIT),
    ("Registers::rtc_wake_pending", SAMPLED_BIT),
    ("RuntimeRegisters::held", SAMPLED_BIT),
    ("RuntimeRegisters::is_stalled", SAMPLED_BIT),
    (
        "SequenceSpace::precedes",
        "predicate: sequence-number order (IEEE 802.11 modulo arithmetic)",
    ),
    ("SharedPhyAccess::tx_dc_measurement_is_ready", SAMPLED_BIT),
];

#[test]
fn the_bool_scan_takes_trait_methods_and_leaves_tests_free_functions_and_other_types() {
    let source = r#"
pub trait Port {
    fn ready(&self) -> bool;
    fn taken(&mut self) -> Result<bool, ()>;
    fn proof(&self) -> Option<Proof>;
    #[cfg(test)]
    fn fixture(&self) -> bool;
    fn with_default(&self) -> bool { true }
    fn generic<T>(&self, value: T) -> bool where T: Copy;
}
pub fn free() -> bool { false }
impl Port for Thing { fn ready(&self) -> bool { true } }
#[cfg(test)]
trait Fake { fn fake(&self) -> bool; }
mod inner { pub(crate) trait Nested { fn nested(&self) -> bool; } }
"#;
    let mut found = BTreeSet::new();
    bool_trait_methods(source.parse().expect("tokens"), &mut found);
    assert_eq!(
        found.into_iter().collect::<Vec<_>>(),
        [
            "Nested::nested",
            "Port::generic",
            "Port::ready",
            "Port::with_default"
        ]
    );
}

#[test]
fn contracts_answer_no_bare_yes_or_no() {
    let root = root();
    let mut found = BTreeSet::new();
    for (path, manifest) in packages(&root).into_iter().filter(|(path, _)| {
        path.starts_with("protocols/") || path.starts_with("soc/") || unit_code(path)
    }) {
        for crate_root in crate_roots(&root.join(&path), &manifest) {
            for file in production_files(&root, &crate_root) {
                let tokens = std::fs::read_to_string(root.join(&file))
                    .ok()
                    .and_then(|source| source.parse::<TokenStream>().ok());
                match tokens {
                    Some(tokens) => bool_trait_methods(tokens, &mut found),
                    None => panic!("unreadable production file {file}"),
                }
            }
        }
    }
    let known = BOOL_TRAIT_METHODS
        .iter()
        .map(|(method, _)| (*method).to_owned())
        .collect::<BTreeSet<_>>();
    let new = found.difference(&known).collect::<Vec<_>>();
    let gone = known.difference(&found).collect::<Vec<_>>();
    assert!(
        new.is_empty() && gone.is_empty(),
        "new: {new:?}\ngone, drop the entry: {gone:?}"
    );
}

// ---- K0: a state is a sum, and one function calls a port's transition -----

/// K0's packages: the protocols, the Wi-Fi radio crates, the units of hardware, the applications'
/// entries and `oer`, but testing packages and models.
pub(crate) fn state_code(path: &str) -> bool {
    let wifi = path.starts_with("soc/") && path.contains("/radio/ieee80211");
    (path.starts_with("protocols/") || wifi || unit_code(path) || chip_table(path) || path == "oer")
        && !path.split('/').any(|part| part == "testing")
        && !path.ends_with("/model")
}

/// The packages of the scan of filled-and-taken slots: K0's, and with them all
/// of the chip's and the probes'.
fn slot_code(path: &str) -> bool {
    state_code(path) || claims_scope(path)
}

/// The parts of `tokens` between top-level commas, the angle brackets of a
/// type counted (an arrow's `>` is not one).
fn comma_parts(tokens: &[TokenTree]) -> Vec<&[TokenTree]> {
    let mut parts = Vec::new();
    let mut depth = 0_i32;
    let mut start = 0;
    for (index, token) in tokens.iter().enumerate() {
        if let TokenTree::Punct(punct) = token {
            let arrow = index
                .checked_sub(1)
                .is_some_and(|before| punct_at(tokens, before, '-'));
            match punct.as_char() {
                '<' => depth += 1,
                '>' if !arrow => depth -= 1,
                ',' if depth == 0 => {
                    parts.extend(tokens.get(start..index));
                    start = index + 1;
                }
                _ => {}
            }
        }
    }
    if start < tokens.len() {
        parts.extend(tokens.get(start..));
    }
    parts
}

/// The attributes and the visibility at the start of a field, a variant or
/// a parameter, passed over: the index after them.
fn past_attributes(part: &[TokenTree]) -> usize {
    let mut at = 0;
    loop {
        match part.get(at) {
            Some(TokenTree::Punct(hash)) if hash.as_char() == '#' => at += 2,
            Some(TokenTree::Ident(word)) if word == "pub" || word == "mut" => {
                at += 1;
                if group_at(part, at, Delimiter::Parenthesis).is_some() {
                    at += 1;
                }
            }
            _ => return at,
        }
    }
}

/// A named field or a parameter: its name and its type's tokens.
fn named_part(part: &[TokenTree]) -> Option<(String, &[TokenTree])> {
    let at = past_attributes(part);
    let name = ident_at(part, at)?;
    (punct_at(part, at + 1, ':') && !punct_at(part, at + 2, ':'))
        .then(|| (name, part.get(at + 2..).unwrap_or(&[])))
}

/// Whether a type's tokens are `bool`, the one spelling the lints count.
fn is_bool(ty: &[TokenTree]) -> bool {
    matches!(ty, [TokenTree::Ident(word)] if word == "bool")
}

/// Whether a type's tokens mention `bool` anywhere but as a function's
/// result (after `->`): `bool`, `Option<bool>`, `Cell<bool>`, `[bool; N]`,
/// a tuple with one. Groups are searched.
fn mentions_bool(ty: &[TokenTree]) -> bool {
    let mut depth = 0_i32;
    let mut skip_from: Option<i32> = None;
    for (index, token) in ty.iter().enumerate() {
        match token {
            TokenTree::Punct(punct) => {
                let arrow = index
                    .checked_sub(1)
                    .is_some_and(|before| punct_at(ty, before, '-'));
                match punct.as_char() {
                    '>' if arrow => {
                        skip_from.get_or_insert(depth);
                    }
                    '<' => depth += 1,
                    '>' => {
                        depth -= 1;
                        if skip_from.is_some_and(|from| depth < from) {
                            skip_from = None;
                        }
                    }
                    ',' if skip_from == Some(depth) => skip_from = None,
                    _ => {}
                }
            }
            _ if skip_from.is_some() => {}
            TokenTree::Ident(word) if word == "bool" => return true,
            TokenTree::Group(group)
                if mentions_bool(&group.stream().into_iter().collect::<Vec<_>>()) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Whether a type's tokens are an `Option<…>`.
fn is_option(ty: &[TokenTree]) -> bool {
    let words = ty
        .iter()
        .take_while(|token| !matches!(token, TokenTree::Punct(punct) if punct.as_char() == '<'))
        .filter_map(|token| match token {
            TokenTree::Ident(word) => Some(word.to_string()),
            _ => None,
        })
        .collect::<Vec<_>>();
    words.last().is_some_and(|word| word == "Option")
        && ty
            .iter()
            .any(|token| matches!(token, TokenTree::Punct(punct) if punct.as_char() == '<'))
}

/// Whether a type holds options in a row: an array or a slice of them, one of such arrays, or a
/// `Vec` of them.
fn is_option_row(ty: &[TokenTree]) -> bool {
    let holds = |tokens: &[TokenTree]| {
        let end = tokens
            .iter()
            .position(|token| matches!(token, TokenTree::Punct(punct) if punct.as_char() == ';'))
            .unwrap_or(tokens.len());
        tokens
            .get(..end)
            .is_some_and(|element| is_option(element) || is_option_row(element))
    };
    ty.iter().enumerate().any(|(at, token)| match token {
        TokenTree::Group(group) if group.delimiter() == Delimiter::Bracket => {
            holds(&group.stream().into_iter().collect::<Vec<_>>())
        }
        TokenTree::Ident(word) if word == "Vec" => ty.get(at + 2..).is_some_and(|inner| {
            punct_at(ty, at + 1, '<')
                && comma_parts(inner)
                    .first()
                    .is_some_and(|element| is_option(element))
        }),
        _ => false,
    })
}

/// The item named after the keyword `keyword` at `at`, and its first group
/// after its name and generics, before a `;` or a body of another kind.
fn item_group<'t>(
    tokens: &'t [TokenTree],
    at: usize,
    keyword: &str,
) -> Option<(String, &'t proc_macro2::Group)> {
    if ident_at(tokens, at)? != keyword {
        return None;
    }
    let name = ident_at(tokens, at + 1)?;
    // A group inside the angle brackets is a parameter's: `C = ()`.
    let mut depth = 0_i32;
    for (index, token) in tokens.iter().enumerate().skip(at + 2) {
        match token {
            TokenTree::Group(group)
                if depth == 0
                    && matches!(group.delimiter(), Delimiter::Brace | Delimiter::Parenthesis) =>
            {
                return Some((name, group));
            }
            TokenTree::Punct(punct) => match punct.as_char() {
                ';' if depth == 0 => return None,
                '<' => depth += 1,
                '>' if !punct_at(tokens, index - 1, '-') => depth -= 1,
                _ => {}
            },
            _ => {}
        }
    }
    None
}

/// The fields of a body (a struct's or a variant's), named or not: each
/// with its name (`0`, `1`, … for a tuple's) and its type.
fn body_fields(body: &proc_macro2::Group) -> Vec<(String, Vec<TokenTree>)> {
    let tokens = body.stream().into_iter().collect::<Vec<_>>();
    comma_parts(&tokens)
        .into_iter()
        .enumerate()
        .filter_map(|(index, part)| match body.delimiter() {
            Delimiter::Brace => named_part(part).map(|(name, ty)| (name, ty.to_vec())),
            _ => Some((
                index.to_string(),
                part.get(past_attributes(part)..)?.to_vec(),
            )),
        })
        .collect()
}

/// A struct's name and its fields.
type Fields = (String, Vec<(String, Vec<TokenTree>)>);

/// The fields of the struct at `at`, named or a tuple's.
fn struct_fields(tokens: &[TokenTree], at: usize) -> Option<Fields> {
    let (name, body) = item_group(tokens, at, "struct")?;
    Some((name, body_fields(body)))
}

/// The number of a body's flags (fields whose type mentions `bool`), when
/// no lint sees them: two or more, and at most one a plain `bool`
/// (`struct_excessive_bools` counts plain `bool` fields of a struct, and
/// sees no enum's variant).
/// The body whose flags are counted: a struct's, whose plain `bool` fields
/// the lint counts, or an enum variant's, which it does not see.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Body {
    Struct,
    Variant,
}

fn unseen_flags(fields: &[(String, Vec<TokenTree>)], body: Body) -> Option<usize> {
    let flags = fields.iter().filter(|(_, ty)| mentions_bool(ty)).count();
    let plain = fields.iter().filter(|(_, ty)| is_bool(ty)).count();
    (flags >= 2 && !(body == Body::Struct && plain >= 2)).then_some(flags)
}

/// `STATE_FLAGS`: what `struct_excessive_bools` does not see of a state kept
/// as flags: a struct's or an enum variant's fields that mention `bool`,
/// two or more, as `Name N` or `Enum::Variant N`.
fn state_flags_at(tokens: &[TokenTree], at: usize) -> Vec<String> {
    if let Some((name, fields)) = struct_fields(tokens, at) {
        return unseen_flags(&fields, Body::Struct)
            .map(|flags| std::format!("{name} {flags}"))
            .into_iter()
            .collect();
    }
    let Some((name, body)) = item_group(tokens, at, "enum") else {
        return Vec::new();
    };
    let variants = body.stream().into_iter().collect::<Vec<_>>();
    comma_parts(&variants)
        .into_iter()
        .filter_map(|variant| {
            let at = past_attributes(variant);
            let variant_name = ident_at(variant, at)?;
            let fields = match variant.get(at + 1) {
                Some(TokenTree::Group(group)) => body_fields(group),
                _ => return None,
            };
            unseen_flags(&fields, Body::Variant)
                .map(|flags| std::format!("{name}::{variant_name} {flags}"))
        })
        .collect()
}

/// `BOOL_PARAMETERS`: what `fn_params_excessive_bools` does not see of a
/// parameter that selects behaviour: one whose type mentions `bool` but is
/// not a plain `bool`, as `name N`.
fn bool_parameter_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    let (name, parameters) = item_group(tokens, at, "fn")?;
    if parameters.delimiter() != Delimiter::Parenthesis {
        return None;
    }
    let parameters = parameters.stream().into_iter().collect::<Vec<_>>();
    let unseen = comma_parts(&parameters)
        .into_iter()
        .filter_map(named_part)
        .filter(|(_, ty)| mentions_bool(ty) && !is_bool(ty))
        .count();
    (unseen > 0).then(|| std::format!("{name} {unseen}"))
}

/// `bool_parameter_at`, as the counted scans read it.
fn bool_parameters_at(tokens: &[TokenTree], at: usize) -> Vec<String> {
    bool_parameter_at(tokens, at).into_iter().collect()
}

/// What a slot's use at `at` does to the field it names: `.field.take()`,
/// `.replace(…)`, `.insert(…)`, `.get_or_insert…`; any assignment
/// `.field = …`; and `&mut ….field`, what `mem::take`, `mem::replace` and an
/// alias go through.
fn slot_use_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    if punct_at(tokens, at, '&') && ident_at(tokens, at + 1).is_some_and(|word| word == "mut") {
        // The place borrowed: its last field.
        let mut index = at + 2;
        let mut field = None;
        while ident_at(tokens, index).is_some() {
            if punct_at(tokens, index + 1, '.') {
                index += 2;
                field = ident_at(tokens, index).or(field);
            } else {
                break;
            }
        }
        return field;
    }
    if !punct_at(tokens, at, '.') {
        return None;
    }
    let field = ident_at(tokens, at + 1)?;
    if punct_at(tokens, at + 2, '.') {
        let method = ident_at(tokens, at + 3)?;
        let fills = ["take", "replace", "insert"].contains(&method.as_str())
            || method.starts_with("get_or_insert");
        return (fills && group_at(tokens, at + 4, Delimiter::Parenthesis).is_some())
            .then_some(field);
    }
    let assigns = matches!(
        tokens.get(at + 2),
        Some(TokenTree::Punct(equals)) if equals.as_char() == '='
            && equals.spacing() == proc_macro2::Spacing::Alone
    );
    assigns.then_some(field)
}

/// The production code of the packages `select` takes, by crate: what
/// `find` reports of each token, with its file below the root.
fn crate_hits(select: &Select, find: &Finder) -> Vec<Vec<(String, String)>> {
    let root = root();
    let mut crates = Vec::new();
    for (path, manifest) in packages(&root) {
        if !select(&path) {
            continue;
        }
        for crate_root in crate_roots(&root.join(&path), &manifest) {
            let mut hits = Vec::new();
            walk_crate_root(&Host, &crate_root, &mut |file: &Path, seen: Seen<'_>| {
                let file = file.strip_prefix(&root).map_or_else(
                    |_| file.display().to_string(),
                    |file| file.display().to_string(),
                );
                if let Seen::Token(tokens, at) = seen
                    && let Some(what) = find(tokens, at)
                {
                    hits.push((file, what));
                }
            });
            crates.push(hits);
        }
    }
    crates
}

/// `OPTION_SLOTS`: an `Option` field its own crate fills, takes, assigns or
/// borrows `&mut`, as `file::Struct.field`.
fn option_slots(select: &Select) -> BTreeSet<String> {
    let fields: &Finder = &|tokens, at| {
        let (name, fields) = struct_fields(tokens, at)?;
        let options = fields
            .iter()
            .filter(|(_, ty)| is_option(ty))
            .map(|(field, _)| field.as_str())
            .collect::<Vec<_>>();
        (!options.is_empty()).then(|| std::format!("{name} {}", options.join(" ")))
    };
    let uses: &Finder = &|tokens, at| slot_use_at(tokens, at).map(|field| std::format!(".{field}"));
    let both: &Finder = &|tokens, at| fields(tokens, at).or_else(|| uses(tokens, at));
    let mut slots = BTreeSet::new();
    for hits in crate_hits(select, both) {
        let used = hits
            .iter()
            .filter_map(|(_, what)| what.strip_prefix('.'))
            .collect::<BTreeSet<_>>();
        for (file, what) in &hits {
            let mut words = what.split(' ');
            let Some(name) = words.next().filter(|name| !name.starts_with('.')) else {
                continue;
            };
            for field in words.filter(|field| used.contains(field)) {
                slots.insert(std::format!("{file}::{name}.{field}"));
            }
        }
    }
    slots
}

/// `OPTION_ROWS`: a field that holds options in a row, a struct's or an enum variant's, as
/// `file::Struct.field` or `file::Enum::Variant.field`.
fn option_rows_at(tokens: &[TokenTree], at: usize) -> Vec<String> {
    let rows = |name: &str, fields: Vec<(String, Vec<TokenTree>)>| {
        fields
            .into_iter()
            .filter(|(_, ty)| is_option_row(ty))
            .map(|(field, _)| std::format!("{name}.{field}"))
            .collect::<Vec<_>>()
    };
    if let Some((name, fields)) = struct_fields(tokens, at) {
        return rows(&name, fields);
    }
    let Some((name, body)) = item_group(tokens, at, "enum") else {
        return Vec::new();
    };
    let variants = body.stream().into_iter().collect::<Vec<_>>();
    comma_parts(&variants)
        .into_iter()
        .filter_map(|variant| {
            let at = past_attributes(variant);
            let TokenTree::Group(group) = variant.get(at + 1)? else {
                return None;
            };
            let variant = ident_at(variant, at)?;
            Some(rows(&std::format!("{name}::{variant}"), body_fields(group)))
        })
        .flatten()
        .collect()
}

/// The hits of a finder that reports `name N`, as `file::name` repeated `N`
/// times: a list of paths with their counts, where a path gaining one
/// fails as a file gaining a hit does.
fn counted_paths(
    select: &Select,
    find: fn(&[TokenTree], usize) -> Vec<String>,
) -> Vec<(String, String)> {
    let finder: &Finder = &move |tokens, at| {
        let found = find(tokens, at);
        (!found.is_empty()).then(|| found.join("\n"))
    };
    let mut hits = Vec::new();
    for (file, found) in scan_hits(select, finder, NO_ATTRIBUTE) {
        for entry in found.lines() {
            let Some((name, count)) = entry.rsplit_once(' ') else {
                continue;
            };
            for _ in 0..count.parse::<usize>().unwrap_or(1) {
                hits.push((std::format!("{file}::{name}"), String::new()));
            }
        }
    }
    hits
}

/// The paths of a scan against its list: a new one and an entry with no
/// hit both fail.
fn assert_paths(found: &BTreeSet<String>, list: &[(&str, &str)]) {
    let listed = list.iter().map(|(path, _)| *path).collect::<BTreeSet<_>>();
    let new = found
        .iter()
        .filter(|path| !listed.contains(path.as_str()))
        .map(|path| std::format!("new: {path}"));
    let gone = listed
        .iter()
        .filter(|path| !found.contains(**path))
        .map(|path| std::format!("gone, remove its entry: {path}"));
    let differences = new.chain(gone).collect::<Vec<_>>();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn hidden_flags_are_listed_and_only_shrink() {
    assert_scan(&counted_paths(&state_code, state_flags_at), HIDDEN_FLAGS);
}

#[test]
fn hidden_bool_parameters_are_listed_and_only_shrink() {
    assert_scan(
        &counted_paths(&state_code, bool_parameters_at),
        HIDDEN_BOOL_PARAMETERS,
    );
}

#[test]
fn option_slots_are_listed_and_only_shrink() {
    assert_paths(&option_slots(&slot_code), OPTION_SLOTS);
}

#[test]
fn rows_of_options_are_each_judged() {
    let finder: &Finder = &|tokens, at| {
        let found = option_rows_at(tokens, at);
        (!found.is_empty()).then(|| found.join("\n"))
    };
    let found = crate_hits(&slot_code, finder)
        .into_iter()
        .flatten()
        .flat_map(|(file, found)| {
            found
                .lines()
                .map(|row| std::format!("{file}::{row}"))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_paths(&found, OPTION_ROWS);
}

/// The K0 finders on a source of each shape, its tests skipped.
#[test]
fn the_state_scans_find_their_shapes_and_skip_tests() {
    let fs = Memory::new();
    let source = Path::new(TREE).join("lib.rs");
    fs.put(
        &source,
        br#"
pub struct Plain { a: bool, b: bool }
pub struct Hidden { running: Option<bool>, stopping: core::cell::Cell<bool>, one: bool }
pub struct Tuple(bool, [bool; 2]);
pub enum Phase { Idle, Busy { started: bool, stopped: Option<bool> }, Done(bool, (u8, bool)) }
pub struct Calls { f: fn(u8) -> bool, g: Option<fn() -> bool> }
pub struct Slots { taken: Option<u8>, set: Option<u8>, borrowed: Option<u8>, read: Option<u8> }
pub struct Rows<'a, C = ()> { array: [[Option<C>; 2]; 2], slice: &'a mut [Option<u8>], list: heapless::Vec<Option<u8>, 4>, plain: [u8; 2], one: Option<[u8; 2]>, call: fn([Option<u8>; 2]) }
pub enum Row { Of { row: [Option<u8>; 3] }, None }
fn f(this: &mut Slots, on: Option<bool>, plain: bool, cb: fn(u8) -> bool, v: Option<u8>) {
    let _ = this.taken.take();
    this.set = v;
    let _ = core::mem::take(&mut this.borrowed);
    let _ = this.read.as_ref();
}
#[cfg(test)]
mod tests {
    struct T { a: Option<bool>, b: Option<bool> }
    fn t(x: Option<bool>) {}
}
"#,
    )
    .expect("source");
    let mut flags = Vec::new();
    let mut parameters = Vec::new();
    let mut uses = Vec::new();
    let mut rows = Vec::new();
    walk_file(&fs, &source, &mut |_: &Path, seen: Seen<'_>| {
        if let Seen::Token(tokens, at) = seen {
            flags.extend(state_flags_at(tokens, at));
            parameters.extend(bool_parameter_at(tokens, at));
            uses.extend(slot_use_at(tokens, at));
            rows.extend(option_rows_at(tokens, at));
        }
    });
    // `Plain` is the lint's; a function's result is no flag.
    assert_eq!(
        flags,
        ["Hidden 3", "Tuple 2", "Phase::Busy 2", "Phase::Done 2"]
    );
    assert_eq!(parameters, ["f 1"]);
    assert_eq!(uses, ["taken", "set", "borrowed"]);
    assert_eq!(
        rows,
        ["Rows.array", "Rows.slice", "Rows.list", "Row::Of.row"]
    );
}

/// K0, `HIDDEN_FLAGS`: what `struct_excessive_bools` does not see of a state
/// kept as flags (an enum variant's fields; a struct's fields whose type
/// mentions `bool` without being it), by `file::Struct` or
/// `file::Enum::Variant` with the number of flags. It misses a flag behind
/// a type alias (`type Flag = bool`). The list only shrinks.
pub(crate) const HIDDEN_FLAGS: &[(&str, usize, &str)] = &[];

/// K0, `HIDDEN_BOOL_PARAMETERS`: what `fn_params_excessive_bools` does not
/// see of a parameter that selects behaviour (a type that mentions `bool`
/// without being it), by `file::function` with their number. It misses a
/// `bool` behind a type alias, and a closure's parameter. The list only
/// shrinks.
pub(crate) const HIDDEN_BOOL_PARAMETERS: &[(&str, usize, &str)] = &[];

/// The reasons that several rows of `OPTION_ROWS` share.
const LINK: &str =
    "correct: a link by its peer's number, absent for a number without one; assigned whole";
const LIST: &str = "correct: a list no longer than the row; behind its end nothing stands";
const AMPDU: &str = "correct: the longest aggregate of a rate, absent for a rate that sends none; a table of constants";
const WINDOW: &str = "correct: the agreement of a TID, absent for a TID without one";
const SET: &str = "correct: a set of so many members: one place holds one, or is free";
const LISTENER: &str =
    "correct: a listener by its number, absent for a number that nobody listens by";
const POINT: &str =
    "correct: a point of a fit, absent until it is measured; the three are read whole";

/// K0, `OPTION_ROWS`: a field that holds options in a row (an array, a slice or a `Vec` of them),
/// by `file::Struct.field` or `file::Enum::Variant.field`, each judged: what an absent one means,
/// once, or the request that makes one enum of it and of the field that it depends on. It misses
/// an `Option` behind a type alias.
pub(crate) const OPTION_ROWS: &[(&str, &str)] = &[
    (
        "hil/probes/esp32s31-port/src/ends.rs::Net.peers",
        "correct: a peer's address by its number, absent for a number that nobody has",
    ),
    (
        "hil/probes/esp32s31-port/src/network.rs::Network.peers",
        "correct: a peer's address by its number, absent for a number that nobody has",
    ),
    (
        "protocols/bridges/ieee80211-ethernet/src/lanes.rs::Marks.links",
        LINK,
    ),
    (
        "protocols/bridges/ieee80211-ethernet/src/port.rs::Port.links",
        LINK,
    ),
    ("protocols/host-link/line/src/path.rs::DiagPath.names", LIST),
    ("protocols/host-link/line/src/path.rs::DiagPath.words", LIST),
    (
        "protocols/host-link/wire/src/body.rs::LaneNames.lanes",
        LIST,
    ),
    (
        "protocols/ieee80211/contracts/lower-mac/src/extensions.rs::AmpduLengthTable.he",
        AMPDU,
    ),
    (
        "protocols/ieee80211/contracts/lower-mac/src/extensions.rs::AmpduLengthTable.ht",
        AMPDU,
    ),
    (
        "protocols/ieee80211/contracts/lower-mac/src/tx.rs::RetryPlan.rest",
        LIST,
    ),
    (
        "protocols/ieee80211/core/datapath/src/engine/receive/pressure.rs::Slots.behind",
        "757/6",
    ),
    (
        "protocols/ieee80211/core/datapath/src/engine/senders.rs::Sender.windows",
        WINDOW,
    ),
    (
        "protocols/ieee80211/core/datapath/src/own.rs::Publication.going",
        "correct: how the frame of a line goes now, absent for a line whose frame does not; read alone",
    ),
    (
        "protocols/ieee80211/core/datapath/src/plane.rs::PeerLink.windows",
        WINDOW,
    ),
    (
        "protocols/ieee80211/core/security/rsn/src/pmksa.rs::PmksaCache.entries",
        LIST,
    ),
    (
        "protocols/ieee80211/core/upper-mac/src/block_ack/reorder.rs::RxReorderBuffer.slots",
        "correct: the MPDU at a sequence number of the window, absent where it is missing: the gap is what the window waits for",
    ),
    (
        "protocols/ieee80211/core/upper-mac/src/duplicate.rs::RxDuplicateFilter.last",
        "correct: the last MPDU of a traffic class, absent before the first; assigned, never taken",
    ),
    (
        "protocols/ieee80211/core/upper-mac/src/rate_control/legacy.rs::NegotiatedLegacyRates.constrained",
        "correct: what a rate is replaced by, absent for one that goes as it is; made once",
    ),
    ("protocols/network/core/src/echo.rs::Echoes.owed", SET),
    (
        "protocols/network/runtime/src/service.rs::Bound.commands",
        SET,
    ),
    (
        "protocols/network/runtime/src/service.rs::Service.bound",
        "correct: a socket's side by its number, absent for a number that no socket has",
    ),
    (
        "protocols/network/runtime/src/streams/seats.rs::SeatStorage.listeners",
        LISTENER,
    ),
    (
        "protocols/network/runtime/src/streams/seats.rs::Seats.listeners",
        LISTENER,
    ),
    (
        "soc/espressif/esp32s31/drivers/radio/phy/src/tx/dc_parabola.rs::Phase::Moving.have",
        POINT,
    ),
    (
        "soc/espressif/esp32s31/drivers/radio/phy/src/tx/dc_parabola.rs::Phase::Opening.have",
        POINT,
    ),
    (
        "soc/espressif/esp32s31/hal/src/system/cores.rs::StopTheWorld.stopped",
        "correct: the proof that a hart stopped, absent for the one that stops the others",
    ),
    (
        "soc/espressif/family/interrupt-table/src/lib.rs::FakeController.routes",
        "correct: a source's line in the tests' controller, absent before it is routed",
    ),
];

/// K0, `OPTION_SLOTS`: an `Option` field its own crate takes, replaces,
/// inserts into, assigns or borrows `&mut`, by `file::Struct.field`: a slot
/// filled and taken. It names a field by its name in the crate, so a field
/// of another struct of that name counts it; it misses a slot filled
/// through a method of the field's own type that takes `&mut self` (an
/// `Option` wrapped in a newtype). The list only shrinks.
pub(crate) const OPTION_SLOTS: &[(&str, &str)] = &[
    (
        "protocols/hil/agent/src/lent.rs::Line.end",
        "correct: as the line's below, whose answers lie in a place",
    ),
    (
        "protocols/hil/agent/src/line.rs::Line.end",
        "correct: the asking end a poll gives away through `&mut self` and puts back in the same poll, as its site says; the console lends its commanding value by reference",
    ),
    (
        "soc/espressif/esp32s31/drivers/radio/ieee80211/src/transmit.rs::TxAir.anomaly",
        "correct: the diagnostic of the last anomaly, absent before the first; assigned, never taken, and no transition reads it",
    ),
    (
        "protocols/ieee80211/core/arbiter/src/coordinator.rs::ChannelCoordinator.last_follow",
        "758/17",
    ),
    (
        "protocols/ieee80211/core/arbiter/src/lib.rs::Visit.access_point",
        "758/17",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Connected.background",
        "758/17",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Connected.rsn",
        "758/17",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::ConnectedRsn.management",
        "758/17",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Scan.access_point",
        "758/17",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine.rs::Station.profile",
        "758/17",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/management.rs::ManagementProtection.group",
        "758/17",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/management.rs::ManagementProtection.request",
        "758/17",
    ),
    (
        "protocols/ieee80211/core/roles/sta/src/machine/management.rs::ManagementProtection.response",
        "758/17",
    ),
    (
        "protocols/ieee80211/wire/src/scan.rs::ScanRecord.ds_channel",
        "correct: a beacon's DS Parameter Set, absent when it carries none",
    ),
    (
        "protocols/ieee80211/wire/src/scan.rs::ScanRecord.ht_capability_ie",
        "correct: a beacon's HT Capabilities element, absent when it carries none",
    ),
    (
        "protocols/ieee80211/wire/src/scan.rs::ScanRecord.ht_operation_ie",
        "correct: a beacon's HT Operation element, absent when it carries none",
    ),
    (
        "protocols/ieee80211/wire/src/security.rs::RsnAssociation.pmkid",
        "correct: the PMKSA an association resumes, absent when it resumes none",
    ),
    ("protocols/network/core/src/block.rs::Block.place", BY_DROP),
    (
        "protocols/network/core/src/owner.rs::Transmitted.ended",
        "correct: the declared work that ended with this frame, absent when none did",
    ),
    (
        "protocols/network/runtime/src/service.rs::Service.pressure_at",
        "correct: when the oldest possible victim may go, absent without pressure; assigned, never taken",
    ),
    (
        "protocols/network/runtime/src/service.rs::Service.watch",
        "correct: who hears of the interface's address, absent where nobody asked to; assigned, never taken",
    ),
    (
        "protocols/network/runtime/src/socket.rs::Socket.side",
        BY_DROP,
    ),
    (
        "protocols/network/runtime/src/streams/seat.rs::Seat.side",
        BY_DROP,
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/queues.rs::Running.ended",
        "757/1",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/stream.rs::Rates.aggregate",
        "757/1",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/stream.rs::Told.aggregate",
        "757/1",
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/transmit.rs::Changes.first",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-case-c-sender/src/image/transmit.rs::Ended.again",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/image.rs::PortStored.first_words",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/image.rs::PortStored.sender",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/image.rs::PortStored.stop_words",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/image.rs::Pace.last",
        "757/1",
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/image.rs::Pace.units",
        "757/1",
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/phy.rs::PowerRecord.last_down",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/phy.rs::PowerRecord.last_up",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/phy.rs::PowerRecord.woken",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/session.rs::Stored.between",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/session.rs::Stored.brought",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/session.rs::Stored.last_pass",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/session.rs::Stored.powered",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/session.rs::Stored.taken_down",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/session.rs::Stored.turned",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-rx-ring/src/session.rs::TakenDown.record",
        RECORD,
    ),
    (
        "hil/probes/esp32s31-timer-facts/src/trial.rs::Seen.first",
        RECORD,
    ),
    (
        "ip/espressif/aes/driver/src/lib.rs::AesBlocks.last_stop",
        RECORD,
    ),
    (
        "ip/espressif/sha/driver/src/lib.rs::ShaBlocks.last_stop",
        RECORD,
    ),
    (
        "ip/espressif/ecc/driver/src/lib.rs::EccCurve.last_stop",
        RECORD,
    ),
    (
        "ip/espressif/ecc/driver/src/lib.rs::Products.last_stop",
        RECORD,
    ),
    (
        "ip/espressif/ecc/driver/src/lib.rs::Running.last_stop",
        RECORD,
    ),
    (
        "soc/espressif/esp32s31/drivers/radio/phy/src/state.rs::PhyState.tracked_at",
        "correct: the instant of the last tracking pass, absent before the first; assigned, never taken",
    ),
    (
        "soc/espressif/esp32s31/hal/src/radio/domain.rs::SharedRadioState.last_phy_take_down",
        RECORD,
    ),
    (
        "soc/espressif/family/platform/executor/src/task.rs::Root.future",
        "correct: the root's future, absent once it finished: how the root stands is read of it alone",
    ),
];
