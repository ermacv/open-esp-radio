//! The sources as the rules read them: the walk of a crate's modules, and a scan of its tokens.

use crate::tree::{crate_roots, kind, packages, read_to_string, root};
use crate::waits::WAITING;
use oer_host_os_files::{FileSystem, Host, Kind};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::BTreeMap;
use std::path::Path;

/// Whether an outer attribute's tokens configure its item for tests only:
/// `cfg(test)` or a `cfg(all(test, ...))`.
pub(crate) fn test_only(attribute: &TokenStream) -> bool {
    let mut tokens = attribute.clone().into_iter();
    let (Some(TokenTree::Ident(name)), Some(TokenTree::Group(arguments))) =
        (tokens.next(), tokens.next())
    else {
        return false;
    };
    if name != "cfg" {
        return false;
    }
    let mut predicate = arguments.stream().into_iter();
    match (predicate.next(), predicate.next()) {
        (Some(TokenTree::Ident(test)), None) => test == "test",
        (Some(TokenTree::Ident(all)), Some(TokenTree::Group(terms))) if all == "all" => terms
            .stream()
            .into_iter()
            .any(|term| matches!(term, TokenTree::Ident(term) if term == "test")),
        _ => false,
    }
}

/// The `#[path = "..."]` of an outer attribute.
pub(crate) fn path_attribute(attribute: &TokenStream) -> Option<String> {
    let mut tokens = attribute.clone().into_iter();
    match (tokens.next(), tokens.next(), tokens.next()) {
        (
            Some(TokenTree::Ident(name)),
            Some(TokenTree::Punct(equals)),
            Some(TokenTree::Literal(path)),
        ) if name == "path" && equals.as_char() == '=' => {
            Some(path.to_string().trim_matches('"').to_owned())
        }
        _ => None,
    }
}

/// Whether an identifier marks waiting or sequencing for a scan. It is
/// asked of each identifier, and of `Type::name` where the identifier
/// follows a path's `::` after another one.
type Marker = dyn Fn(&str) -> bool;

/// What a walk of production code shows its visitor: a token at its index
/// in its group, the attribute of a production item, or a module file it
/// could not read.
pub(crate) enum Seen<'a> {
    Token(&'a [TokenTree], usize),
    Attribute(&'a TokenStream),
    Unreadable,
}

/// A walk's visitor: what it was shown, with the file it is in.
type Visit<'v> = dyn FnMut(&Path, Seen<'_>) + 'v;

/// Walk the production tokens of one module body: items configured for
/// tests are skipped; out-of-line production modules are followed from
/// `directory`. A `#[path]` at the top of a file is relative to the file's
/// own directory, inside an inline module to that module's directory. Each
/// token is shown to `visit` before its group is walked, and each attribute
/// of a production item before the item.
/// Where a walked module body is: a file's top, whose `#[path]` is relative
/// to the file's own directory, or an inline module.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Nesting {
    FileTop,
    Inline,
}

fn walk(
    fs: &dyn FileSystem,
    tokens: TokenStream,
    directory: &Path,
    file: &Path,
    nesting: Nesting,
    visit: &mut Visit<'_>,
) {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    let mut index = 0;
    let mut attributes = Vec::new();
    while let Some(token) = tokens.get(index) {
        index += 1;
        match token {
            TokenTree::Punct(hash) if hash.as_char() == '#' => {
                if let Some(TokenTree::Group(attribute)) = tokens.get(index)
                    && attribute.delimiter() == Delimiter::Bracket
                {
                    attributes.push(attribute.stream());
                    index += 1;
                    continue;
                }
            }
            // A visibility keeps the item's attributes: `#[cfg(test)] pub mod`.
            TokenTree::Ident(word) if word == "pub" => {
                if let Some(TokenTree::Group(scope)) = tokens.get(index)
                    && scope.delimiter() == Delimiter::Parenthesis
                {
                    index += 1;
                }
                continue;
            }
            TokenTree::Ident(word) if word == "mod" => {
                let test = attributes.iter().any(test_only);
                let path = attributes.iter().find_map(path_attribute);
                if !test {
                    for attribute in &attributes {
                        visit(file, Seen::Attribute(attribute));
                    }
                }
                attributes.clear();
                let (Some(TokenTree::Ident(name)), Some(body)) =
                    (tokens.get(index), tokens.get(index + 1))
                else {
                    continue;
                };
                index += 2;
                if test {
                    continue;
                }
                match body {
                    TokenTree::Group(inline) if inline.delimiter() == Delimiter::Brace => {
                        walk(
                            fs,
                            inline.stream(),
                            &directory.join(name.to_string()),
                            file,
                            Nesting::Inline,
                            visit,
                        );
                    }
                    _ => {
                        let child = match path {
                            Some(path) if nesting == Nesting::FileTop => {
                                file.parent().unwrap_or(directory).join(path)
                            }
                            Some(path) => directory.join(path),
                            None if kind(fs, &directory.join(format!("{name}.rs")))
                                == Some(Kind::File) =>
                            {
                                directory.join(format!("{name}.rs"))
                            }
                            None => directory.join(name.to_string()).join("mod.rs"),
                        };
                        walk_file(fs, &child, visit);
                    }
                }
                continue;
            }
            _ => {}
        }
        if attributes.iter().any(test_only) {
            // Skip the test-only item: through its first brace body or `;`.
            let mut current = Some(token);
            while let Some(token) = current {
                match token {
                    TokenTree::Group(body) if body.delimiter() == Delimiter::Brace => break,
                    TokenTree::Punct(end) if end.as_char() == ';' => break,
                    _ => {}
                }
                current = tokens.get(index);
                index += 1;
            }
            attributes.clear();
            continue;
        }
        for attribute in &attributes {
            visit(file, Seen::Attribute(attribute));
        }
        attributes.clear();
        visit(file, Seen::Token(&tokens, index - 1));
        // Item bodies (`impl`, `fn`, blocks) skip their test-only items too.
        if let TokenTree::Group(group) = token {
            walk(fs, group.stream(), directory, file, Nesting::Inline, visit);
        }
    }
}

/// Walk a module file: `lib.rs` and `mod.rs` own their directory; another
/// file `name.rs` owns `name/`.
pub(crate) fn walk_file(fs: &dyn FileSystem, file: &Path, visit: &mut Visit<'_>) {
    let tokens = read_to_string(fs, file)
        .ok()
        .and_then(|source| source.parse::<TokenStream>().ok());
    let (Some(tokens), Some(stem), Some(parent)) = (tokens, file.file_stem(), file.parent()) else {
        // A module the scan cannot read is reported, never skipped.
        visit(file, Seen::Unreadable);
        return;
    };
    let stem = stem.to_string_lossy();
    let directory = if ["lib", "mod", "main"].contains(&stem.as_ref()) {
        parent.to_path_buf()
    } else {
        parent.join(stem.as_ref())
    };
    walk(fs, tokens, &directory, file, Nesting::FileTop, visit);
}

/// Walk a crate root: it owns its directory, whatever its name (a binary's
/// `src/hardware.rs` declares its modules beside it).
pub(crate) fn walk_crate_root(fs: &dyn FileSystem, file: &Path, visit: &mut Visit<'_>) {
    let tokens = read_to_string(fs, file)
        .ok()
        .and_then(|source| source.parse::<TokenStream>().ok());
    let (Some(tokens), Some(parent)) = (tokens, file.parent()) else {
        visit(file, Seen::Unreadable);
        return;
    };
    walk(fs, tokens, parent, file, Nesting::FileTop, visit);
}

/// The identifiers `marker` accepts in a walk, each with its file; a module
/// the walk could not read is reported, never skipped.
fn markers<'m>(marker: &'m Marker, found: &'m mut Vec<String>) -> impl FnMut(&Path, Seen<'_>) + 'm {
    move |file, seen| match seen {
        Seen::Unreadable => found.push(format!("{}: unreadable module", file.display())),
        Seen::Attribute(_) => {}
        Seen::Token(tokens, at) => {
            let Some(token) = tokens.get(at) else {
                return;
            };
            // The path's last two segments, when `word` follows `Type::`.
            let qualified = match (
                at.checked_sub(3).and_then(|at| tokens.get(at)),
                at.checked_sub(2).and_then(|at| tokens.get(at)),
                at.checked_sub(1).and_then(|at| tokens.get(at)),
                token,
            ) {
                (
                    Some(TokenTree::Ident(owner)),
                    Some(TokenTree::Punct(first)),
                    Some(TokenTree::Punct(second)),
                    TokenTree::Ident(word),
                ) if first.as_char() == ':' && second.as_char() == ':' => {
                    Some(format!("{owner}::{word}"))
                }
                _ => None,
            };
            match token {
                TokenTree::Ident(word) if marker(&word.to_string()) => {
                    found.push(format!("{}: {word}", file.display()));
                }
                TokenTree::Ident(_) if qualified.as_deref().is_some_and(marker) => {
                    let qualified = qualified.unwrap_or_default();
                    found.push(format!("{}: {qualified}", file.display()));
                }
                _ => {}
            }
        }
    }
}

/// The identifiers `marker` accepts in the production module `file` and the
/// modules it reaches.
pub(crate) fn production_file_markers(
    fs: &dyn FileSystem,
    file: &Path,
    marker: &Marker,
    found: &mut Vec<String>,
) {
    walk_file(fs, file, &mut markers(marker, found));
}

/// The identifiers `marker` accepts from a crate root.
fn crate_root_markers(fs: &dyn FileSystem, file: &Path, marker: &Marker, found: &mut Vec<String>) {
    walk_crate_root(fs, file, &mut markers(marker, found));
}

pub(crate) fn waiting(word: &str) -> bool {
    WAITING.contains(&word)
}

/// Marker counts of the production files reachable from `crate_root`, by
/// path below `root`.
pub(crate) fn marker_counts(
    fs: &dyn FileSystem,
    root: &Path,
    crate_root: &Path,
    marker: &Marker,
) -> BTreeMap<String, usize> {
    let mut found = Vec::new();
    crate_root_markers(fs, crate_root, marker, &mut found);
    let unreadable = found
        .iter()
        .filter(|entry| entry.ends_with(": unreadable module"))
        .collect::<Vec<_>>();
    assert!(unreadable.is_empty(), "{unreadable:?}");
    let mut counts = BTreeMap::new();
    for entry in found {
        let file = entry
            .rsplit_once(": ")
            .map_or(entry.as_str(), |(file, _)| file);
        let file = Path::new(file)
            .strip_prefix(root)
            .map_or_else(|_| file.to_owned(), |file| file.display().to_string());
        *counts.entry(file).or_insert(0) += 1;
    }
    counts
}

/// Compares marker counts with a known list: a new file, a changed count and
/// an entry whose file has no markers all fail.
pub(crate) fn count_differences(
    found: &BTreeMap<String, usize>,
    known: &[(&str, usize)],
) -> Vec<String> {
    let known = known
        .iter()
        .map(|(file, count)| ((*file).to_owned(), *count))
        .collect::<BTreeMap<_, _>>();
    let mut differences = Vec::new();
    for (file, count) in found {
        match known.get(file) {
            None => differences.push(format!("new: {file} ({count})")),
            Some(known) if known < count => {
                differences.push(format!("grew: {file} ({known} -> {count})"));
            }
            Some(known) if known > count => {
                differences.push(format!("lower the entry: {file} ({known} -> {count})"));
            }
            Some(_) => {}
        }
    }
    for file in known.keys().filter(|file| !found.contains_key(*file)) {
        differences.push(format!("gone, drop the entry: {file}"));
    }
    differences
}

// ---- T8c: the rules without a check get a list that only shrinks ----------

/// A finder of one scan: what the token at `at` of `tokens` is, when the
/// scan takes it.
pub(crate) type Finder = dyn Fn(&[TokenTree], usize) -> Option<String>;
/// A finder of attributes.
pub(crate) type AttributeFinder = dyn Fn(&TokenStream) -> Option<String>;
/// A package selector.
pub(crate) type Select = dyn Fn(&str) -> bool;

/// Every hit of `find` and `attribute` in the production code of the
/// packages `select` takes, each with its file below the root.
pub(crate) fn scan_hits(
    select: &dyn Fn(&str) -> bool,
    find: &Finder,
    attribute: &AttributeFinder,
) -> Vec<(String, String)> {
    let root = root();
    let mut hits = Vec::new();
    let mut unreadable = Vec::new();
    for (path, manifest) in packages(&root) {
        if !select(&path) {
            continue;
        }
        for crate_root in crate_roots(&root.join(&path), &manifest) {
            walk_crate_root(&Host, &crate_root, &mut |file: &Path, seen: Seen<'_>| {
                let file = file.strip_prefix(&root).map_or_else(
                    |_| file.display().to_string(),
                    |file| file.display().to_string(),
                );
                match seen {
                    Seen::Unreadable => unreadable.push(file),
                    Seen::Attribute(tokens) => {
                        if let Some(what) = attribute(tokens) {
                            hits.push((file, what));
                        }
                    }
                    Seen::Token(tokens, at) => {
                        if let Some(what) = find(tokens, at) {
                            hits.push((file, what));
                        }
                    }
                }
            });
        }
    }
    assert!(unreadable.is_empty(), "{unreadable:?}");
    hits
}

pub(crate) fn ident_at(tokens: &[TokenTree], at: usize) -> Option<String> {
    match tokens.get(at) {
        Some(TokenTree::Ident(word)) => Some(word.to_string()),
        _ => None,
    }
}

pub(crate) fn punct_at(tokens: &[TokenTree], at: usize, character: char) -> bool {
    matches!(tokens.get(at), Some(TokenTree::Punct(punct)) if punct.as_char() == character)
}

pub(crate) fn group_at(
    tokens: &[TokenTree],
    at: usize,
    delimiter: Delimiter,
) -> Option<&proc_macro2::Group> {
    match tokens.get(at) {
        Some(TokenTree::Group(group)) if group.delimiter() == delimiter => Some(group),
        _ => None,
    }
}

/// `Owner::word` ending at `at`.
pub(crate) fn path_owner(tokens: &[TokenTree], at: usize) -> Option<String> {
    let owner = ident_at(tokens, at.checked_sub(3)?)?;
    (punct_at(tokens, at - 2, ':') && punct_at(tokens, at - 1, ':')).then_some(owner)
}

/// Hits by file.
pub(crate) fn by_file(hits: &[(String, String)]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for (file, _) in hits {
        *counts.entry(file.clone()).or_insert(0) += 1;
    }
    counts
}

/// `test`, or `all(test, …)`: a condition only tests meet.
pub(crate) fn is_test_condition(condition: &[TokenTree]) -> bool {
    match condition {
        [TokenTree::Ident(word)] => word == "test",
        [TokenTree::Ident(word), TokenTree::Group(inner)] if word == "all" => {
            split_commas(&inner.stream())
                .iter()
                .any(|part| is_test_condition(part))
        }
        _ => false,
    }
}

pub(crate) fn split_commas(stream: &TokenStream) -> Vec<Vec<TokenTree>> {
    let mut parts = vec![Vec::new()];
    for token in stream.clone() {
        match &token {
            TokenTree::Punct(comma) if comma.as_char() == ',' => parts.push(Vec::new()),
            _ => {
                if let Some(last) = parts.last_mut() {
                    last.push(token);
                }
            }
        }
    }
    parts.retain(|part| !part.is_empty());
    parts
}
