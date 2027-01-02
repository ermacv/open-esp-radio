use super::*;

/// The top-level shapes of `source`, as the compiler's tokens give them.
fn shapes(source: &str) -> Vec<Shape> {
    let mut shapes = Vec::new();
    let mut characters = source.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            ' ' | '\n' => {}
            '(' | '[' | '{' => {
                let (open, close, delim) = match character {
                    '(' => ('(', ')', Delim::Parenthesis),
                    '[' => ('[', ']', Delim::Bracket),
                    _ => ('{', '}', Delim::Brace),
                };
                let mut depth = 1;
                for inner in characters.by_ref() {
                    if inner == open {
                        depth += 1;
                    } else if inner == close {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        // Any other character is inside the group.
                    }
                }
                shapes.push(Shape::Group(delim));
            }
            '"' => {
                let mut text = String::from('"');
                for inner in characters.by_ref() {
                    text.push(inner);
                    if inner == '"' {
                        break;
                    }
                }
                shapes.push(Shape::Literal(text));
            }
            '/' if characters.peek() == Some(&'/') => {
                // A doc comment reaches the attribute as `#[doc = "…"]`.
                for inner in characters.by_ref() {
                    if inner == '\n' {
                        break;
                    }
                }
                shapes.push(Shape::Punct('#'));
                shapes.push(Shape::Group(Delim::Bracket));
            }
            c if c.is_ascii_digit() => {
                let mut text = String::from(c);
                while let Some(&next) = characters
                    .peek()
                    .filter(|next| next.is_ascii_alphanumeric())
                {
                    text.push(next);
                    characters.next();
                }
                shapes.push(Shape::Literal(text));
            }
            c if c.is_alphabetic() || c == '_' => {
                let mut text = String::from(c);
                while let Some(&next) = characters
                    .peek()
                    .filter(|next| next.is_alphanumeric() || **next == '_' || **next == '#')
                {
                    text.push(next);
                    characters.next();
                }
                shapes.push(Shape::Ident(text));
            }
            c => shapes.push(Shape::Punct(c)),
        }
    }
    shapes
}

fn written(given: &str, item: &str) -> Result<String, Refusal> {
    plan(&shapes(given), &shapes(item)).map(|placement| source(&placement.attributes()))
}

#[test]
fn a_function_has_a_section_of_its_own() {
    for (item, name) in [
        (
            "/// One step.\n#[allow(dead_code)] pub(crate) fn step(x: u8) -> u8 { x }",
            "step",
        ),
        ("pub(crate) fn walk<const N: usize>() {}", "walk"),
    ] {
        assert_eq!(
            written("", item),
            Ok(format!(
                "# [cfg_attr (target_os = \"none\" , inline (never))] \
                 # [cfg_attr (target_os = \"none\" , unsafe (link_section = \
                 concat ! (\".uncached.text.\" , module_path ! () , \"::{name}\")))]"
            ))
        );
    }
}

#[test]
fn qualifiers_and_raw_names_are_read_past() {
    for item in [
        "pub const unsafe fn checksum() {}",
        "pub async fn checksum() {}",
        "pub(super) extern \"C\" fn checksum() {}",
        "unsafe extern fn checksum() {}",
        "fn r#checksum() {}",
    ] {
        assert_eq!(
            plan(&[], &shapes(item)),
            Ok(Placement {
                name: "checksum".into()
            }),
            "{item}"
        );
    }
}

#[test]
fn anything_but_a_function_is_refused() {
    for item in [
        "static TABLE: [u8; 4] = [0; 4];",
        "pub const LIMIT: u8 = 4;",
        "struct Ring;",
        "impl Ring { fn step() {} }",
        "mod ring { fn step() {} }",
    ] {
        assert_eq!(written("", item), Err(Refusal::NotAFunction), "{item}");
    }
    assert_eq!(written("1", "fn walk() {}"), Err(Refusal::Given));
}

#[test]
fn a_refusal_is_a_compile_error_naming_the_attribute() {
    assert_eq!(
        source(&Refusal::NotAFunction.tokens()),
        ": : core : : compile_error ! (\"#[uncached] takes a function only\") ;"
    );
}
