//! Rust names of a model's entities: the prefix rule, snake and camel
//! case, keywords.

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
    "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe",
    "use", "where", "while",
];

/// The vendor prefix of a set of names: the longest run of whole
/// `_`-separated segments every name (but those ending `_OPAQUE`) starts
/// with, followed by `_`. Fewer than two such names, or names that share
/// no segment, have none. The prefix never holds `%s` and is shorter than
/// every name it is cut from.
pub fn prefix<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let names = names
        .into_iter()
        .filter(|name| !name.ends_with("_OPAQUE"))
        .map(|name| name.split('_').collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let [first, rest @ ..] = names.as_slice() else {
        return String::new();
    };
    if rest.is_empty() {
        return String::new();
    }
    let shortest = names.iter().map(Vec::len).min().unwrap_or(0);
    let mut common = 0;
    while common < shortest.saturating_sub(1) {
        let Some(segment) = first.get(common) else {
            break;
        };
        if segment.is_empty()
            || segment.contains('%')
            || rest.iter().any(|name| name.get(common) != Some(segment))
        {
            break;
        }
        common = common.saturating_add(1);
    }
    if common == 0 {
        return String::new();
    }
    let mut prefix = first.get(..common).unwrap_or_default().join("_");
    prefix.push('_');
    prefix
}

/// `name` without the block prefix, unless what is left would be empty or
/// start with a digit: then the name keeps its prefix.
pub fn strip<'a>(name: &'a str, prefix: &str) -> &'a str {
    match name.strip_prefix(prefix) {
        Some(rest)
            if !prefix.is_empty()
                && !rest.is_empty()
                && !rest.starts_with(|character: char| character.is_ascii_digit()) =>
        {
            rest
        }
        _ => name,
    }
}

/// The lower snake case of a model name, `%s` removed, without keyword
/// escaping: the stem of method and module names.
pub fn snake(name: &str) -> String {
    let mut output = String::new();
    for character in name.replace("%s", "").chars() {
        let character = match character {
            '.' | '-' => '_',
            other => other.to_ascii_lowercase(),
        };
        if character == '_' && (output.is_empty() || output.ends_with('_')) {
            continue;
        }
        output.push(character);
    }
    while output.ends_with('_') {
        output.pop();
    }
    output
}

/// A snake-case identifier: `r#` before a keyword.
pub fn ident(snake: &str) -> String {
    if KEYWORDS.contains(&snake) {
        format!("r#{snake}")
    } else {
        snake.to_owned()
    }
}

/// The upper camel case of a model name, `%s` removed: each `_`- or
/// `-`-separated part capitalized, a `_` kept between two parts where the
/// first ends and the second starts with a digit.
pub fn camel(name: &str) -> String {
    let name = name.replace("%s", "").replace('.', "_");
    let mut output = String::new();
    let mut previous_ended_with_digit = false;
    for part in name.split(['_', '-']).filter(|part| !part.is_empty()) {
        if previous_ended_with_digit
            && part.starts_with(|character: char| character.is_ascii_digit())
        {
            output.push('_');
        }
        for (index, character) in part.chars().enumerate() {
            if index == 0 {
                output.push(character.to_ascii_uppercase());
            } else {
                output.push(character.to_ascii_lowercase());
            }
        }
        previous_ended_with_digit = part.ends_with(|character: char| character.is_ascii_digit());
    }
    output
}

/// `description` as doc lines, each prefixed by `indent`.
pub fn push_doc(output: &mut String, description: &str, indent: &str) {
    for line in description.lines() {
        output.push_str(indent);
        output.push_str("///");
        if !line.is_empty() {
            output.push(' ');
            output.push_str(line);
        }
        output.push('\n');
    }
}

/// Whether `name` is a usable Rust identifier stem.
pub fn valid(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|character: char| character.is_ascii_digit())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// Whether `name` names a method as it stands: lower case, digits and underscores, a
/// letter first, and no keyword.
pub fn method(name: &str) -> bool {
    name.bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte == b'_' || byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && !matches!(
            name,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "fn"
                | "for"
                | "gen"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "true"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
        )
}

/// The snake case of an upper-camel-case name: `SecondEvents` →
/// `second_events`.
pub fn camel_snake(name: &str) -> String {
    let mut snake = String::new();
    for (index, character) in name.chars().enumerate() {
        if character.is_ascii_uppercase() && index > 0 {
            snake.push('_');
        }
        snake.push(character.to_ascii_lowercase());
    }
    snake
}

/// The type name of a memory layout or of one of its units.
pub fn layout(name: &str) -> String {
    name.split('_')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    first.to_ascii_uppercase().to_string() + &chars.as_str().to_ascii_lowercase()
                }
                None => String::new(),
            }
        })
        .collect()
}
