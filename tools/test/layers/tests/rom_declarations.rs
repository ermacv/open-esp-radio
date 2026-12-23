#![cfg_attr(
    test,
    allow(
        clippy::else_if_without_else,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]
#![allow(
    clippy::disallowed_macros,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a test may panic"
)]
//! Our code declares no foreign function our own assembly does not define:
//! the link provides no ROM symbol, and no image calls into the ROM.
//! Generated PACs and vendor
//! research facts are not ABI consumers, and a declaration of a symbol our
//! own `global_asm!` defines (a probe's thunk) names no ROM function.

use std::{collections::BTreeSet, path::Path};

use syn::visit::Visit;

#[derive(Default)]
struct Declarations {
    /// The C foreign functions our code declares.
    foreign: BTreeSet<String>,
    /// The symbols our `global_asm!` blocks make global.
    assembled: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for Declarations {
    fn visit_item_foreign_mod(&mut self, block: &'ast syn::ItemForeignMod) {
        if block
            .abi
            .name
            .as_ref()
            .is_some_and(|abi| abi.value() != "C")
        {
            return;
        }
        for item in &block.items {
            if let syn::ForeignItem::Fn(function) = item {
                let link_name = function
                    .attrs
                    .iter()
                    .find(|attr| attr.path().is_ident("link_name"));
                let name = match link_name.map(|attr| &attr.meta) {
                    Some(syn::Meta::NameValue(value)) => match &value.value {
                        syn::Expr::Lit(syn::ExprLit {
                            lit: syn::Lit::Str(name),
                            ..
                        }) => name.value(),
                        _ => panic!("link_name is a string"),
                    },
                    Some(_) => panic!("link_name has a value"),
                    None => function.sig.ident.to_string(),
                };
                self.foreign.insert(name);
            }
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if mac
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "global_asm")
        {
            for token in mac.tokens.clone() {
                let proc_macro2::TokenTree::Literal(literal) = token else {
                    continue;
                };
                let syn::Lit::Str(text) = syn::Lit::new(literal) else {
                    continue;
                };
                for line in text.value().lines() {
                    let mut words = line.split_whitespace();
                    if let (Some(".global" | ".globl"), Some(symbol)) = (words.next(), words.next())
                    {
                        self.assembled.insert(symbol.to_owned());
                    }
                }
            }
        }
        syn::visit::visit_macro(self, mac);
    }
}

impl Declarations {
    /// The declared functions our own assembly does not define: the ROM's.
    fn rom(&self) -> BTreeSet<String> {
        self.foreign.difference(&self.assembled).cloned().collect()
    }
}

fn scan(directory: &Path, declarations: &mut Declarations) {
    for entry in std::fs::read_dir(directory).expect("source directory") {
        let path = entry.expect("source entry").path();
        let name = path
            .file_name()
            .expect("file name")
            .to_str()
            .expect("UTF-8 path");
        if ["pac-raw", "vendor", "registers", "target"].contains(&name) {
            continue;
        }
        if path.is_dir() {
            scan(&path, declarations);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = std::fs::read_to_string(&path).expect("Rust source");
            let file = syn::parse_file(&source).expect("Rust source parses");
            declarations.visit_file(&file);
        }
    }
}

#[test]
fn our_code_declares_no_rom_function() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut declarations = Declarations::default();
    for directory in [
        "portable",
        "ip",
        "protocols",
        "soc",
        "oer",
        "examples",
        "hil",
    ] {
        scan(&root.join(directory), &mut declarations);
    }
    assert_eq!(
        declarations.rom(),
        BTreeSet::new(),
        "a foreign function no assembly of ours defines: the link provides no ROM symbol"
    );
}

#[test]
fn declarations_use_link_names_and_ignore_definitions_and_linker_data() {
    let source = syn::parse_file(
        r#"
        unsafe extern "C" {
            #[link_name = "rom_entry"] fn wrapper();
            static linker_start: u8;
        }
        mod nested { unsafe extern "C" { fn delay(); } }
        pub extern "C" fn probe_stub() {}
        unsafe extern "Rust" { fn rust_entry(); }
    "#,
    )
    .expect("fixture");
    let mut declarations = Declarations::default();
    declarations.visit_file(&source);
    assert_eq!(
        declarations.rom(),
        BTreeSet::from(["rom_entry".to_string(), "delay".to_string()])
    );
}

#[test]
fn a_declaration_of_a_symbol_our_assembly_defines_is_no_rom_function() {
    let source = syn::parse_file(
        r##"
        core::arch::global_asm!(r#"
        .global probe_thunk
        probe_thunk:
        ret
        "#);
        global_asm!(".globl other_thunk\nother_thunk:\nret");
        unsafe extern "C" {
            fn probe_thunk();
            fn other_thunk();
            fn rom_entry();
        }
    "##,
    )
    .expect("fixture");
    let mut declarations = Declarations::default();
    declarations.visit_file(&source);
    assert_eq!(
        declarations.rom(),
        BTreeSet::from(["rom_entry".to_string()])
    );
}
