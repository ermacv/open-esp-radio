//! The generic functions of the runtime as the record holds them: of each
//! definition the octets of all its instances together and their number
//! ([`Generics::render`]). A report: it decides nothing.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The instances of one generic definition.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Instances {
    pub instances: u64,
    /// The octets of their code together.
    pub bytes: u64,
}

/// Each generic definition with code in the image, by its name without the
/// generic arguments.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Generics {
    pub functions: BTreeMap<String, Instances>,
}

/// The definition that the function `name` (demangled) is an instance of: the
/// name without its generic arguments, or none where it has none. A trait's
/// method keeps the type it is implemented for, that type's arguments left
/// out too.
pub fn definition(name: &str) -> Option<String> {
    let mut out = String::with_capacity(name.len());
    let mut generic = false;
    // The angle brackets open inside the arguments that are left out.
    let mut depth = 0_u32;
    let mut before = ' ';
    for c in name.chars() {
        // The arrow of a function's type closes nothing.
        let arrow = c == '>' && before == '-';
        before = c;
        if depth > 0 {
            match c {
                '<' => depth = depth.saturating_add(1),
                '>' if !arrow => depth = depth.saturating_sub(1),
                _ => {}
            }
            continue;
        }
        let arguments = c == '<'
            && (out.ends_with("::")
                || out
                    .chars()
                    .next_back()
                    .is_some_and(|last| last.is_alphanumeric() || last == '_'));
        if arguments {
            generic = true;
            depth = 1;
            if out.ends_with("::") {
                out.truncate(out.len().saturating_sub(2));
            }
        } else {
            out.push(c);
        }
    }
    generic.then_some(out)
}

impl Generics {
    /// Count the function `name` (demangled) of `bytes` octets, where it is an
    /// instance of a generic definition.
    pub fn count(&mut self, name: &str, bytes: u64) {
        if let Some(definition) = definition(name) {
            let found = self.functions.entry(definition).or_default();
            found.instances = found.instances.saturating_add(1);
            found.bytes = found.bytes.saturating_add(bytes);
        }
    }

    /// The text report, the largest first.
    pub fn render(&self) -> String {
        let mut rows: Vec<(&String, &Instances)> = self.functions.iter().collect();
        rows.sort_by(|a, b| b.1.bytes.cmp(&a.1.bytes).then(a.0.cmp(b.0)));
        let (instances, bytes) = rows.iter().fold((0_u64, 0_u64), |sum, (_, found)| {
            (
                sum.0.saturating_add(found.instances),
                sum.1.saturating_add(found.bytes),
            )
        });
        let mut out = String::from(
            "generic functions of the runtime, each with the code of all its instances: what \
             was inlined is in its caller's; decides nothing\n",
        );
        push_line!(
            out,
            "definitions\t{}\ninstances\t{instances}\nbytes\t{bytes}\n\nbytes\tinstances\tdefinition",
            rows.len()
        );
        for (name, found) in rows {
            push_line!(out, "{}\t{}\t{name}", found.bytes, found.instances);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_definition_is_the_name_without_its_generic_arguments() {
        for (name, of) in [
            (
                "core::option::Option<u8>::take",
                "core::option::Option::take",
            ),
            ("net::poll::<net::Port<radio::Engine<4>>, u8>", "net::poll"),
            (
                "<net::Socket<net::Port, 8>>::send::<[u8; 4]>",
                "<net::Socket>::send",
            ),
            (
                "<net::Socket<net::Port> as core::future::Into<fn(u8) -> u8>>::poll::{closure#0}",
                "<net::Socket as core::future::Into>::poll::{closure#0}",
            ),
            ("task::run::<<app::App as task::Host>::Entry>", "task::run"),
        ] {
            assert_eq!(definition(name).as_deref(), Some(of), "{name}");
        }
        for plain in [
            "memcpy",
            "net::poll",
            "<net::Socket as core::fmt::Debug>::fmt",
            "<[u8; 4] as net::Octets>::of",
        ] {
            assert_eq!(definition(plain), None, "{plain}");
        }
    }

    #[test]
    fn the_instances_of_one_definition_are_counted_together_the_largest_first() {
        let mut generics = Generics::default();
        generics.count("a::one::<u8>", 40);
        generics.count("b::two::<u8>", 30);
        generics.count("b::two::<u16>", 20);
        generics.count("c::plain", 900);
        assert_eq!(
            generics.functions.get("b::two"),
            Some(&Instances {
                instances: 2,
                bytes: 50
            })
        );
        let text = generics.render();
        assert!(
            text.contains("definitions\t2\ninstances\t3\nbytes\t90\n"),
            "{text}"
        );
        assert!(text.ends_with("50\t2\tb::two\n40\t1\ta::one\n"), "{text}");
    }
}
