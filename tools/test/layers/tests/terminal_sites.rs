//! Source inventory, not a claim about machine-code reachability or hardware proofs.
#![cfg(test)]

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

use oer_host_os_files::{FileSystem, Host, Kind, Memory};
use oer_tools_test_layers::is_a_request;
use proc_macro2::{Span, TokenStream, TokenTree};
use syn::{Attribute, ReturnType, Type, spanned::Spanned, visit::Visit};

/// The marker of a hardware-level proof, in `[proofs]` and at its site.
const PROOF_MARKER: &str = "HW_PANIC_SOURCE:";

const CLASSES: &[&str] = &[
    "hardware-impossible",
    "unexpected-hardware",
    "software-invariant",
    "configuration-boot",
    "cpu-exception",
    "requested-reset",
    "rust-panic",
];

// These enums supply retained diagnostics. Ordinary driver errors are not a
// terminal decision; the registry names the image/platform owner of each reason.
const REASON_ENUMS: &[(&str, &str)] = &[
    (
        "soc/espressif/family/platform/runtime/src/panic/fault.rs",
        "FaultReason",
    ),
    (
        "soc/espressif/esp32s31/root/src/radio/domain/transaction.rs",
        "FaultReason",
    ),
];

// Numeric codecs without a reason enum: every numeric arm in their next-boot
// name decoder is inventoried, including payload/operation subcodes.
const REASON_DECODERS: &[(&str, &str)] = &[(
    "soc/espressif/esp32s31/root/src/radio/domain/transaction/record.rs",
    "report_fault",
)];

/// The classes our own software causes: a site that admits one leaves by a request
/// (`leaves`, its name). Of the others a site says why it stays
/// (`stays`, a name of `[stays]`). A panic's handler alone stays with one of them ([`LANGUAGE`]).
const SOFTWARE: &[&str] = &["software-invariant", "configuration-boot", "rust-panic"];

/// The name in `[stays]` of a site that only passes an end on, whoever decided it: it has no class,
/// and lies in a package that owns a reset.
const MECHANISM: &str = "mechanism";
/// The name in `[stays]` of the panic's handler and of what binds it: the compiler asks for one.
const LANGUAGE: &str = "language";

type Sites = BTreeSet<String>;
type ScannedSites = BTreeMap<String, Location>;

#[derive(Debug, PartialEq, Eq)]
struct Location {
    line: usize,
    column: usize,
    /// The site's function names a cause of an end, so it decides one.
    decides: bool,
}

fn test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("test")
            || (attr.path().is_ident("cfg")
                && attr.parse_args::<syn::Meta>().is_ok_and(|meta| match meta {
                    syn::Meta::Path(path) => path.is_ident("test"),
                    syn::Meta::List(list) if list.path.is_ident("all") => list
                        .parse_args_with(
                            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
                        )
                        .is_ok_and(|items| items.iter().any(|item| matches!(item, syn::Meta::Path(path) if path.is_ident("test")))),
                    _ => false,
                }))
    })
}

fn never(output: &ReturnType) -> bool {
    matches!(output, ReturnType::Type(_, ty) if matches!(**ty, Type::Never(_)))
}

/// What `path` names, through a symbolic link; `None` where nothing answers.
fn kind(fs: &dyn FileSystem, path: &Path) -> Option<Kind> {
    fs.metadata(path).ok().map(|metadata| metadata.kind)
}

fn read_to_string(fs: &dyn FileSystem, path: &Path) -> io::Result<String> {
    String::from_utf8(fs.read(path)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn sources(fs: &dyn FileSystem, directory: &Path, files: &mut Vec<PathBuf>) {
    if kind(fs, directory).is_none() {
        return;
    }
    for name in fs.read_dir(directory).expect("read source directory") {
        let path = directory.join(&name);
        if kind(fs, &path) == Some(Kind::Directory) {
            if !["target", ".git", "tests"].contains(&name.to_string_lossy().as_ref()) {
                sources(fs, &path, files);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs")
            && path
                .components()
                .any(|component| component.as_os_str() == "src")
            && path.file_name().is_none_or(|name| name != "tests.rs")
        {
            files.push(path);
        } else {
            // Not a production source.
        }
    }
}

struct Scanner<'a> {
    file: &'a str,
    source: &'a str,
    item: Vec<String>,
    ordinals: BTreeMap<String, usize>,
    sites: ScannedSites,
    decoder: bool,
    /// The function under the scan names a cause ([`names_a_cause`]).
    decides: bool,
    aliases: BTreeMap<String, String>,
}

/// The outermost items written inside an expression.
#[derive(Default)]
struct ItemsWithin<'ast>(Vec<&'ast syn::Item>);

impl<'ast> Visit<'ast> for ItemsWithin<'ast> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        self.0.push(item);
    }
}

impl Scanner<'_> {
    /// Scan the items of `expr`, an expression the build evaluates: what it
    /// computes ends no program, a function written in it may.
    fn items_of(&mut self, expr: &syn::Expr) {
        let mut items = ItemsWithin::default();
        syn::visit::visit_expr(&mut items, expr);
        for item in items.0 {
            self.visit_item(item);
        }
    }

    fn add(&mut self, span: Span, kind: &str, name: impl std::fmt::Display) {
        let start = span.start();
        let prefix = format!("{}:{}:{kind}:{name}", self.file, self.item.join("::"));
        let ordinal = self.ordinals.entry(prefix.clone()).or_default();
        *ordinal += 1;
        self.sites.insert(
            format!("{prefix}:{ordinal}"),
            Location {
                line: start.line,
                column: start.column + 1,
                decides: self.decides,
            },
        );
    }

    fn tokens(&self, span: Span) -> String {
        self.source
            .get(span.byte_range())
            .expect("AST span is inside its source")
            .parse::<TokenStream>()
            .expect("AST item tokens")
            .to_string()
    }

    fn image_panic_scope(&self) -> bool {
        image_file(self.file)
            || self
                .file
                .starts_with("soc/espressif/family/platform/runtime/")
            || self
                .file
                .starts_with("soc/espressif/family/platform/bootstrap/")
    }

    // Macro bodies are token trees: inspect definitions as well as invocations,
    // so entry!/panic_handler! implementations and emitted panic paths count.
    fn macro_tokens(&mut self, tokens: TokenStream) {
        let tokens: Vec<_> = tokens.into_iter().collect();
        for (index, token) in tokens.iter().enumerate() {
            if let TokenTree::Ident(name) = token {
                let name_text = name.to_string();
                let resolved = self
                    .aliases
                    .get(&name_text)
                    .map_or(name_text.as_str(), String::as_str);
                let parent = index
                    .checked_sub(3)
                    .and_then(|index| tokens.get(index))
                    .and_then(|token| {
                        if let TokenTree::Ident(name) = token {
                            let name = name.to_string();
                            Some(self.aliases.get(&name).cloned().unwrap_or(name))
                        } else {
                            None
                        }
                    });
                if name_text == "__exception_handler" {
                    self.add(name.span(), "terminal-binding", name);
                } else if name_text == "panic_handler" {
                    self.add(name.span(), "panic-handler", name);
                } else if let Some(TokenTree::Punct(bang)) = tokens.get(index + 1)
                    && bang.as_char() == '!'
                    && self.image_panic_scope()
                    && panic_macro(resolved)
                {
                    self.add(name.span(), "panic-macro", name);
                } else if terminal_api(resolved)
                    || (name_text == "reset" && parent.as_deref().is_some_and(reset_module))
                    || (name_text == "handle"
                        && parent
                            .as_deref()
                            .is_some_and(|name| ["panic", "trap"].contains(&name)))
                {
                    self.add(name.span(), "terminal-reference", name);
                } else {
                    // A name of no terminal class.
                }
            } else if let TokenTree::Group(group) = token
                && !matches!(index.checked_sub(1).and_then(|previous| tokens.get(previous)), Some(TokenTree::Ident(name)) if name == "const")
            {
                self.macro_tokens(group.stream());
            } else {
                // Neither a name nor a group.
            }
        }
    }
}

/// Whether a function's body names the cause of an end: a class of the retained record or a reason
/// of a named fault. One that is handed the cause names none.
fn names_a_cause(block: &syn::Block) -> bool {
    struct Causes(bool);
    impl<'ast> Visit<'ast> for Causes {
        fn visit_path(&mut self, path: &'ast syn::Path) {
            let mut names = path.segments.iter().rev().skip(1);
            self.0 |= names
                .next()
                .is_some_and(|name| name.ident == "Class" || name.ident == "FaultReason");
            syn::visit::visit_path(self, path);
        }
    }
    let mut causes = Causes(false);
    causes.visit_block(block);
    causes.0
}

fn panic_macro(name: &str) -> bool {
    [
        "panic",
        "unreachable",
        "todo",
        "unimplemented",
        "assert",
        "assert_eq",
        "assert_ne",
        "debug_assert",
        "debug_assert_eq",
        "debug_assert_ne",
    ]
    .contains(&name)
}

fn terminal_api(name: &str) -> bool {
    [
        "reset_recording",
        "reset_claimed",
        "reset_claimed_with",
        "reset_unclaimed",
        "reset_platform_once",
        "boot_failure",
        "program_fault",
        "restart_chip",
        "reset_recording_with",
        "reset_fault",
        "software_reset",
        "reset_all",
        "abort",
        "__oer_phy_transaction_fault",
    ]
    .contains(&name)
}

/// Whether a function of `!` runs for good and ends nothing: it stops in a loop
/// nothing breaks, or in the `run` of such a one, and names no reset, no panic and
/// no mask of the hart's interrupts. A loop that does nothing but wait is a halt,
/// which is an end and a site.
fn runs_for_good(block: &syn::Block) -> bool {
    /// What a loop does: whether something breaks it, and whether it does more
    /// than wait for an interrupt.
    #[derive(Default)]
    struct Body {
        broken: bool,
        works: bool,
    }
    impl<'ast> syn::visit::Visit<'ast> for Body {
        fn visit_expr_break(&mut self, _: &'ast syn::ExprBreak) {
            self.broken = true;
        }
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            self.works = true;
            syn::visit::visit_expr_method_call(self, call);
        }
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            self.works |= !matches!(&*call.func, syn::Expr::Path(path)
            if path.path.segments.last().is_some_and(|name| {
                name.ident == "wait_for_interrupt" || name.ident == "spin_loop"
            }));
            syn::visit::visit_expr_call(self, call);
        }
    }
    let mut last = match block.stmts.last() {
        Some(syn::Stmt::Expr(last, _)) => last,
        _ => return false,
    };
    while let syn::Expr::Block(inner) = last {
        last = match inner.block.stmts.last() {
            Some(syn::Stmt::Expr(inner, _)) => inner,
            _ => return false,
        };
    }
    let goes_on = match last {
        syn::Expr::Loop(body) => {
            let mut found = Body::default();
            syn::visit::Visit::visit_block(&mut found, &body.body);
            !found.broken && found.works
        }
        syn::Expr::MethodCall(call) => call.method == "run",
        _ => false,
    };
    let mut ends = Ends(false);
    syn::visit::Visit::visit_block(&mut ends, block);
    goes_on && !ends.0
}

/// Whether the body names a reset, a panic or the mask of the hart's interrupts. What
/// an inline constant names is the build's.
struct Ends(bool);

impl<'ast> syn::visit::Visit<'ast> for Ends {
    fn visit_ident(&mut self, ident: &'ast proc_macro2::Ident) {
        let name = ident.to_string();
        self.0 |= terminal_api(&name)
            || panic_macro(&name)
            || ["reset", "unwrap", "expect", "disable_interrupts"].contains(&name.as_str());
    }
    fn visit_expr_const(&mut self, _: &'ast syn::ExprConst) {}
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}
}

fn terminal_path(path: &syn::Path, aliases: &BTreeMap<String, String>) -> bool {
    let names: Vec<_> = path
        .segments
        .iter()
        .map(|segment| {
            let name = segment.ident.to_string();
            aliases.get(&name).cloned().unwrap_or(name)
        })
        .collect();
    names.last().is_some_and(|name| {
        (terminal_api(name) && (name != "abort" || names.len() > 1))
            || (name == "reset" && names.iter().any(|part| reset_module(part)))
            || (name == "handle"
                && names
                    .iter()
                    .any(|part| ["panic", "trap"].contains(&part.as_str())))
    })
}

fn reset_module(name: &str) -> bool {
    [
        "fatal",
        "runtime",
        "staged",
        "oer_soc_espressif_family_platform_runtime",
    ]
    .contains(&name)
        || name.ends_with("_fault")
}

fn aliases(tree: &syn::UseTree, prefix: Vec<String>, found: &mut BTreeMap<String, String>) {
    match tree {
        syn::UseTree::Path(path) => {
            let mut prefix = prefix;
            prefix.push(path.ident.to_string());
            aliases(&path.tree, prefix, found);
        }
        syn::UseTree::Group(group) => {
            for tree in &group.items {
                aliases(tree, prefix.clone(), found);
            }
        }
        syn::UseTree::Name(name) => {
            let name = name.ident.to_string();
            if terminal_api(&name)
                || panic_macro(&name)
                || (name == "reset" && prefix.iter().any(|part| reset_module(part)))
            {
                found.insert(
                    name.clone(),
                    if name == "reset" {
                        "reset_recording".into()
                    } else {
                        name
                    },
                );
            }
        }
        syn::UseTree::Rename(rename) => {
            let name = rename.ident.to_string();
            let module = if name == "self" {
                prefix.last().map(String::as_str).unwrap_or("self")
            } else {
                &name
            };
            if ["fatal", "oer_soc_espressif_family_platform_runtime"].contains(&module) {
                found.insert(rename.rename.to_string(), module.into());
            }
            if terminal_api(&name)
                || panic_macro(&name)
                || (name == "reset" && prefix.iter().any(|part| reset_module(part)))
            {
                found.insert(
                    rename.rename.to_string(),
                    if name == "reset" {
                        "reset_recording".into()
                    } else {
                        name
                    },
                );
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

#[derive(Default)]
struct Imports(BTreeMap<String, String>);

impl<'ast> Visit<'ast> for Imports {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !test_only(&item.attrs) {
            syn::visit::visit_item_mod(self, item);
        }
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !test_only(&item.attrs) {
            syn::visit::visit_item_fn(self, item);
        }
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if !test_only(&item.attrs) {
            syn::visit::visit_impl_item_fn(self, item);
        }
    }
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        if !test_only(&item.attrs) {
            aliases(&item.tree, Vec::new(), &mut self.0);
        }
    }
}

impl<'ast> Visit<'ast> for Scanner<'_> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        let (attrs, name) = match item {
            syn::Item::Fn(item) => (&item.attrs, Some(item.sig.ident.to_string())),
            syn::Item::Mod(item) => (&item.attrs, Some(item.ident.to_string())),
            syn::Item::Impl(item) => {
                let ty = self.tokens(item.self_ty.span());
                let name = if let Some((_, path, _)) = &item.trait_ {
                    format!("impl {} for {ty}", self.tokens(path.span()))
                } else {
                    format!("impl {ty}")
                };
                (&item.attrs, Some(name))
            }
            syn::Item::Macro(item) => (&item.attrs, item.ident.as_ref().map(ToString::to_string)),
            syn::Item::Enum(item) => (&item.attrs, Some(item.ident.to_string())),
            // `const _` is no path's segment.
            syn::Item::Const(item) => (
                &item.attrs,
                (item.ident != "_").then(|| item.ident.to_string()),
            ),
            syn::Item::Static(item) => (&item.attrs, Some(item.ident.to_string())),
            syn::Item::Trait(item) => (&item.attrs, Some(item.ident.to_string())),
            syn::Item::Struct(item) => (&item.attrs, Some(item.ident.to_string())),
            syn::Item::Union(item) => (&item.attrs, Some(item.ident.to_string())),
            syn::Item::Type(item) => (&item.attrs, Some(item.ident.to_string())),
            _ => return syn::visit::visit_item(self, item),
        };
        if test_only(attrs) {
            return;
        }
        let named = name.is_some();
        if let Some(name) = name {
            self.item.push(name);
        }
        match item {
            syn::Item::Const(item) => {
                if (self.file == "soc/espressif/family/platform/runtime/src/panic.rs"
                    && item.ident == "INVALID_HART")
                    || (self.file == "soc/espressif/family/platform/runtime/src/trap.rs"
                        && item.ident == "CPU_EXCEPTION")
                    || (self.file == "soc/espressif/family/platform/runtime/src/fatal.rs"
                        && item.ident == "BOOT_FAILURE")
                {
                    self.add(item.ident.span(), "retained-reason", &item.ident);
                }
                self.items_of(&item.expr);
            }
            syn::Item::Static(item) => {
                if item.attrs.iter().any(|attr| matches!(&attr.meta, syn::Meta::List(list) if list.path.is_ident("unsafe") && list.tokens.to_string().contains("noinit"))) {
                    self.add(item.ident.span(), "retained-slot", &item.ident);
                }
                self.items_of(&item.expr);
            }
            _ => syn::visit::visit_item(self, item),
        }
        if named {
            self.item.pop();
        }
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        let decides = std::mem::replace(&mut self.decides, names_a_cause(&item.block));
        if item
            .attrs
            .iter()
            .any(|attr| attr.path().is_ident("panic_handler"))
        {
            self.add(item.sig.ident.span(), "panic-handler", &item.sig.ident);
        }
        if never(&item.sig.output)
            && item.sig.asyncness.is_none()
            && !self.file.starts_with("portable/")
            && !runs_for_good(&item.block)
        {
            self.add(item.sig.ident.span(), "terminal-entry", &item.sig.ident);
        }
        let decoder = self.decoder;
        self.decoder = REASON_DECODERS
            .iter()
            .any(|&(file, name)| self.file == file && item.sig.ident == name);
        syn::visit::visit_item_fn(self, item);
        self.decoder = decoder;
        self.decides = decides;
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if test_only(&item.attrs) {
            return;
        }
        let decides = std::mem::replace(&mut self.decides, names_a_cause(&item.block));
        self.item.push(item.sig.ident.to_string());
        if never(&item.sig.output)
            && item.sig.asyncness.is_none()
            && !self.file.starts_with("portable/")
            && !runs_for_good(&item.block)
        {
            self.add(item.sig.ident.span(), "terminal-entry", &item.sig.ident);
        }
        let decoder = self.decoder;
        self.decoder = REASON_DECODERS
            .iter()
            .any(|&(file, name)| self.file == file && item.sig.ident == name);
        syn::visit::visit_impl_item_fn(self, item);
        self.decoder = decoder;
        self.decides = decides;
        self.item.pop();
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if !test_only(&item.attrs) {
            self.item.push(item.sig.ident.to_string());
            syn::visit::visit_trait_item_fn(self, item);
            self.item.pop();
        }
    }

    fn visit_impl_item_const(&mut self, item: &'ast syn::ImplItemConst) {
        if !test_only(&item.attrs) {
            self.item.push(item.ident.to_string());
            syn::visit::visit_impl_item_const(self, item);
            self.item.pop();
        }
    }

    fn visit_trait_item_const(&mut self, item: &'ast syn::TraitItemConst) {
        if !test_only(&item.attrs) {
            self.item.push(item.ident.to_string());
            syn::visit::visit_trait_item_const(self, item);
            self.item.pop();
        }
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        if REASON_ENUMS
            .iter()
            .any(|&(file, name)| self.file == file && item.ident == name)
        {
            for variant in &item.variants {
                self.add(
                    variant.ident.span(),
                    "retained-reason",
                    format!("{}::{}", item.ident, variant.ident),
                );
            }
        }
        syn::visit::visit_item_enum(self, item);
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if self.decoder && numeric_pattern(&arm.pat) {
            self.add(arm.pat.span(), "retained-code", pattern_name(&arm.pat));
        }
        syn::visit::visit_arm(self, arm);
    }

    fn visit_expr(&mut self, expr: &'ast syn::Expr) {
        if let syn::Expr::Const(_) = expr {
            self.items_of(expr);
            return;
        }
        syn::visit::visit_expr(self, expr);
    }

    fn visit_expr_path(&mut self, expr: &'ast syn::ExprPath) {
        if let Some(segment) = expr.path.segments.last()
            && (terminal_path(&expr.path, &self.aliases)
                || self
                    .aliases
                    .get(&segment.ident.to_string())
                    .is_some_and(|name| terminal_api(name)))
        {
            self.add(segment.ident.span(), "terminal-reference", &segment.ident);
        }
        syn::visit::visit_expr_path(self, expr);
    }

    fn visit_expr_call(&mut self, expr: &'ast syn::ExprCall) {
        if self.file == "hil/probes/esp32s31-rx-chain/src/diagnostic.rs"
            && matches!(&*expr.func, syn::Expr::Path(path) if path.path.is_ident("record"))
            && let Some(syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Int(code),
                ..
            })) = expr.args.first()
        {
            self.add(code.span(), "retained-code", code);
        }
        syn::visit::visit_expr_call(self, expr);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        aliases(&item.tree, Vec::new(), &mut self.aliases);
    }

    fn visit_expr_method_call(&mut self, expr: &'ast syn::ExprMethodCall) {
        if expr.method == "reset" && (image_file(self.file) || platform_file(self.file)) {
            self.add(expr.method.span(), "reset-method", &expr.method);
        }
        if ["request_system_reset", "trigger_sys_ctrl_sys_sw_rst"]
            .contains(&expr.method.to_string().as_str())
        {
            self.add(expr.method.span(), "reset-trigger", &expr.method);
        }
        if image_file(self.file) && ["unwrap", "expect"].contains(&expr.method.to_string().as_str())
        {
            self.add(expr.method.span(), "panic-method", &expr.method);
        }
        syn::visit::visit_expr_method_call(self, expr);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Some(name) = mac.path.segments.last() {
            let text = name.ident.to_string();
            let text = self.aliases.get(&text).cloned().unwrap_or(text);
            if self.image_panic_scope() && panic_macro(&text) {
                self.add(name.ident.span(), "panic-macro", &name.ident);
            } else if text == "retained_static" {
                self.add(name.ident.span(), "retained-slot", &name.ident);
            } else if ["entry", "panic_handler", "__exception_handler"].contains(&text.as_str()) {
                self.add(name.ident.span(), "terminal-binding", &name.ident);
            } else {
                // A macro of no terminal class.
            }
        }
        self.macro_tokens(mac.tokens.clone());
    }
}

fn numeric_pattern(pat: &syn::Pat) -> bool {
    match pat {
        syn::Pat::Lit(syn::ExprLit {
            lit: syn::Lit::Int(_),
            ..
        })
        | syn::Pat::Range(_) => true,
        syn::Pat::Tuple(tuple) => tuple.elems.iter().all(numeric_pattern),
        _ => false,
    }
}

fn pattern_name(pat: &syn::Pat) -> String {
    match pat {
        syn::Pat::Lit(syn::ExprLit {
            lit: syn::Lit::Int(value),
            ..
        }) => value.to_string(),
        syn::Pat::Tuple(tuple) => tuple
            .elems
            .iter()
            .map(pattern_name)
            .collect::<Vec<_>>()
            .join(","),
        syn::Pat::Range(_) => "range".into(),
        _ => unreachable!("only numeric patterns are recorded"),
    }
}

fn modules(
    fs: &dyn FileSystem,
    items: &[syn::Item],
    module_dir: &Path,
    path_dir: &Path,
    scope: &[String],
    found: &mut Vec<(PathBuf, Option<PathBuf>, Vec<String>)>,
) {
    for item in items {
        if let syn::Item::Macro(item) = item
            && !test_only(&item.attrs)
            && item.mac.path.is_ident("include")
            && let Ok(path) = syn::parse2::<syn::LitStr>(item.mac.tokens.clone())
        {
            found.push((
                path_dir.join(path.value()),
                Some(module_dir.to_path_buf()),
                scope.to_vec(),
            ));
        }
        if let syn::Item::Mod(item) = item {
            if test_only(&item.attrs) {
                continue;
            }
            let mut scope = scope.to_vec();
            scope.push(item.ident.to_string());
            if let Some((_, items)) = &item.content {
                let directory = module_dir.join(item.ident.to_string());
                modules(fs, items, &directory, &directory, &scope, found);
            } else {
                let explicit = item.attrs.iter().find_map(|attr| {
                    if let syn::Meta::NameValue(meta) = &attr.meta
                        && meta.path.is_ident("path")
                        && let syn::Expr::Lit(syn::ExprLit {
                            lit: syn::Lit::Str(path),
                            ..
                        }) = &meta.value
                    {
                        Some(path_dir.join(path.value()))
                    } else {
                        None
                    }
                });
                let path = explicit.unwrap_or_else(|| {
                    let file = module_dir.join(format!("{}.rs", item.ident));
                    if kind(fs, &file).is_some() {
                        file
                    } else {
                        module_dir.join(item.ident.to_string()).join("mod.rs")
                    }
                });
                if kind(fs, &path) == Some(Kind::File) {
                    found.push((path, None, scope));
                }
            }
        }
    }
}

/// Whether `path` is in an image: its decisions are the image owner's.
fn image_file(path: &str) -> bool {
    ["examples/", "hil/images/", "hil/probes/"]
        .iter()
        .any(|root| path.starts_with(root))
        || (path.starts_with("soc/")
            && !path.starts_with("soc/espressif/family/")
            && path.ends_with("/bootstrap"))
        || path.starts_with("soc/espressif/esp32s31/bootstrap/")
}

/// The packages below the images that end the chip on their behalf.
const PLATFORM: [&str; 5] = [
    "soc/espressif/esp32s31/platform",
    "soc/espressif/esp32s31/composition",
    "soc/espressif/family/platform/runtime",
    "soc/espressif/family/platform/bootstrap",
    "soc/espressif/family/platform/executor",
];

/// Whether `path` is of the platform ([`PLATFORM`]).
fn platform_file(path: &str) -> bool {
    path.split_once("/src/")
        .is_some_and(|(home, _)| PLATFORM.contains(&home))
}

/// Whether `home` owns a reset: the platform's packages and a chip's bootstrap. An image decides
/// its ends and has them made there.
fn owns_a_reset(home: &str) -> bool {
    PLATFORM.contains(&home) || (home.starts_with("soc/") && home.ends_with("/bootstrap"))
}

/// The terminal sites of the tree `fs` holds below `root`.
fn scan(fs: &dyn FileSystem, root: &Path) -> ScannedSites {
    let root = fs.canonicalize(root).expect("source root");
    let mut files = Vec::new();
    for directory in [
        "portable",
        "ip",
        "protocols",
        "soc",
        "oer",
        "examples",
        "hil",
    ] {
        sources(fs, &root.join(directory), &mut files);
    }
    let packages: BTreeSet<_> = files
        .iter()
        .filter_map(|path| {
            path.ancestors()
                .skip(1)
                .find(|directory| kind(fs, &directory.join("Cargo.toml")) == Some(Kind::File))
                .map(Path::to_path_buf)
        })
        .collect();
    let mut pending = Vec::new();
    for package in packages {
        let manifest: toml::Table = toml::from_str(
            &read_to_string(fs, &package.join("Cargo.toml")).expect("package manifest"),
        )
        .expect("manifest parses");
        for name in ["src/lib.rs", "src/main.rs"] {
            let file = package.join(name);
            if kind(fs, &file) == Some(Kind::File) {
                let directory = file.parent().expect("crate root directory").to_path_buf();
                pending.push((file, Some(directory), vec!["crate".into()]));
            }
        }
        if let Some(path) = manifest
            .get("lib")
            .and_then(|lib| lib.get("path"))
            .and_then(toml::Value::as_str)
        {
            let file = package.join(path);
            let directory = file.parent().expect("crate root directory").to_path_buf();
            pending.push((file, Some(directory), vec!["crate".into()]));
        }
        if let Some(bins) = manifest.get("bin").and_then(toml::Value::as_array) {
            for bin in bins {
                if let Some(path) = bin.get("path").and_then(toml::Value::as_str) {
                    let file = package.join(path);
                    let directory = file.parent().expect("crate root directory").to_path_buf();
                    pending.push((file, Some(directory), vec!["crate".into()]));
                }
            }
        }
    }
    let mut sites = ScannedSites::new();
    let mut visited = BTreeSet::new();
    while let Some((path, included_module_dir, scope)) = pending.pop() {
        let path = fs.canonicalize(&path).expect("module path");
        if !visited.insert((path.clone(), scope.clone())) {
            continue;
        }
        let file = path
            .strip_prefix(&root)
            .expect("source below root")
            .to_string_lossy();
        let source = read_to_string(fs, &path).expect("read Rust source");
        let parsed = syn::parse_file(&source).unwrap_or_else(|error| panic!("{file}: {error}"));
        if test_only(&parsed.attrs) {
            continue;
        }
        let parent = path.parent().expect("source parent");
        let module_dir = if let Some(directory) = included_module_dir {
            directory
        } else if ["lib.rs", "main.rs", "mod.rs"]
            .iter()
            .any(|name| path.ends_with(name))
        {
            parent.to_path_buf()
        } else {
            parent.join(path.file_stem().expect("source stem"))
        };
        modules(fs, &parsed.items, &module_dir, parent, &scope, &mut pending);
        let mut imports = Imports::default();
        imports.visit_file(&parsed);
        let mut scanner = Scanner {
            file: &file,
            source: &source,
            item: scope,
            ordinals: BTreeMap::new(),
            sites: ScannedSites::new(),
            decoder: false,
            decides: false,
            aliases: imports.0,
        };
        scanner.visit_file(&parsed);
        sites.extend(scanner.sites);
    }
    sites
}

fn registry(text: &str) -> Result<Sites, String> {
    let document: toml::Table = toml::from_str(text).map_err(|error| error.to_string())?;
    if document.get("version").and_then(toml::Value::as_integer) != Some(1) {
        return Err("terminal registry version must be 1".into());
    }
    let entries = document
        .get("sites")
        .and_then(toml::Value::as_table)
        .ok_or("missing sites table")?;
    let mut sites = Sites::new();
    let mut used = BTreeSet::new();
    for (id, value) in entries {
        let entry = value.as_table().ok_or("site must be a table")?;
        let owner = entry
            .get("owner")
            .and_then(toml::Value::as_str)
            .ok_or("site needs an owner")?;
        if admitted_owner(id) != Some(owner) {
            return Err(format!("{id}: unadmitted reset owner {owner}"));
        }
        if entry.get("stays").and_then(toml::Value::as_str) == Some(MECHANISM) {
            if let Some(name) = ["classes", "leaves", "proof"]
                .into_iter()
                .find(|name| entry.contains_key(*name))
            {
                return Err(format!(
                    "{id}: a mechanism decides nothing, and has `{name}`"
                ));
            }
            if !owns_a_reset(owner) {
                return Err(format!(
                    "{id}: {owner} owns no reset, so no mechanism of one"
                ));
            }
            if !names_a_stay(&document, MECHANISM) {
                return Err(format!("{id}: `stays` names no row of [stays]"));
            }
            used.insert(MECHANISM.to_owned());
            sites.insert(id.clone());
            continue;
        }
        let classes = entry
            .get("classes")
            .and_then(toml::Value::as_array)
            .ok_or_else(|| format!("{id}: a site that decides an end names its classes"))?;
        if classes.is_empty()
            || classes
                .iter()
                .any(|class| !class.as_str().is_some_and(|class| CLASSES.contains(&class)))
        {
            return Err(format!("{id}: unknown or empty fault classes"));
        }
        if classes
            .iter()
            .any(|class| class.as_str() == Some("hardware-impossible"))
            && entry
                .get("proof")
                .and_then(toml::Value::as_str)
                .is_none_or(|proof| {
                    document
                        .get("proofs")
                        .and_then(|proofs| proofs.get(proof))
                        .and_then(toml::Value::as_str)
                        .is_none_or(|text| !text.starts_with(PROOF_MARKER))
                })
        {
            return Err(format!(
                "{id}: hardware impossibility needs a bounded {PROOF_MARKER} proof"
            ));
        }
        let software = |class: &&toml::Value| {
            class
                .as_str()
                .is_some_and(|class| SOFTWARE.contains(&class))
        };
        let request = entry
            .get("leaves")
            .map(|value| value.as_str().is_some_and(is_a_request));
        let named = entry
            .get("stays")
            .map(|value| value.as_str().filter(|name| names_a_stay(&document, name)));
        if named == Some(Some(LANGUAGE)) {
            let panics = classes.len() == 1
                && classes
                    .iter()
                    .all(|class| class.as_str() == Some("rust-panic"));
            if !panics || request.is_some() || !of_the_panic_s_handler(id) {
                return Err(format!(
                    "{id}: `{LANGUAGE}` is of the panic's handler alone"
                ));
            }
            used.insert(LANGUAGE.to_owned());
            sites.insert(id.clone());
            continue;
        }
        match (classes.iter().any(|class| software(&class)), request) {
            (true, Some(true)) | (false, None) => {}
            (true, _) => return Err(format!("{id}: `leaves` names no request")),
            (false, Some(_)) => {
                return Err(format!("{id}: `leaves` answers for no class of the site"));
            }
        }
        match (!classes.iter().all(|class| software(&class)), named) {
            (true, Some(Some(name))) => {
                used.insert(name.to_owned());
            }
            (false, None) => {}
            (true, _) => return Err(format!("{id}: `stays` names no row of [stays]")),
            (false, Some(_)) => {
                return Err(format!("{id}: `stays` answers for no class of the site"));
            }
        }
        sites.insert(id.clone());
    }
    let names = document.get("stays").and_then(toml::Value::as_table);
    for name in names.into_iter().flat_map(toml::Table::keys) {
        if !used.contains(name) {
            return Err(format!("[stays] {name}: no site names it"));
        }
    }
    if let Some(nonterminal) = document.get("nonterminal").and_then(toml::Value::as_table) {
        for (id, reason) in nonterminal {
            if !id.rsplit_once(':').is_some_and(|(site, ordinal)| {
                site.ends_with(":reset-method:reset")
                    && ordinal.parse::<usize>().is_ok_and(|ordinal| ordinal > 0)
            }) || reason
                .as_str()
                .is_none_or(|reason| reason.trim().is_empty())
                || !sites.insert(id.clone())
            {
                return Err(format!("{id}: invalid nonterminal reset-method review"));
            }
        }
    }
    Ok(sites)
}

/// Whether `name` is a row of the document's `[stays]` that says why.
fn names_a_stay(document: &toml::Table, name: &str) -> bool {
    document
        .get("stays")
        .and_then(|names| names.get(name))
        .and_then(toml::Value::as_str)
        .is_some_and(|text| !text.trim().is_empty())
}

/// Whether the site `id` is the panic's handler, a call of it or what binds it to the image: a
/// panic itself, by a macro or a method, is none.
fn of_the_panic_s_handler(id: &str) -> bool {
    ["panic-handler", "terminal-binding"]
        .iter()
        .any(|kind| id.contains(&format!(":{kind}:")))
        || id.contains(":terminal-reference:handle:")
        || id.contains(":crate::panic::handle:")
}

/// The sites that the registry has for mechanisms.
fn mechanisms(text: &str) -> Sites {
    let document: toml::Table = toml::from_str(text).expect("the registry parses");
    document
        .get("sites")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .filter(|(_, entry)| entry.get("stays").and_then(toml::Value::as_str) == Some(MECHANISM))
        .map(|(id, _)| id.clone())
        .collect()
}

/// The sites that call themselves a mechanism and name the cause of an end in their function.
fn deciding_mechanisms(actual: &ScannedSites, mechanisms: &Sites) -> Vec<String> {
    actual
        .iter()
        .filter(|(id, location)| location.decides && mechanisms.contains(*id))
        .map(|(id, _)| format!("{id}: a mechanism names no cause, and its function does"))
        .collect()
}

fn admitted_owner(id: &str) -> Option<&str> {
    let (file, _) = id.split_once(':')?;
    let (home, _) = file.split_once("/src/")?;
    (PLATFORM.contains(&home) || image_file(home)).then_some(home)
}

fn differences(actual: &ScannedSites, recorded: &Sites) -> Vec<String> {
    actual
        .iter()
        .filter(|(id, _)| !recorded.contains(*id))
        .map(|(id, location)| {
            let (file, _) = id.split_once(':').expect("site path and item");
            format!(
                "unregistered: {id} ({file}:{}:{})",
                location.line, location.column
            )
        })
        .chain(
            recorded
                .iter()
                .filter(|id| !actual.contains_key(*id))
                .map(|id| format!("stale: {id}")),
        )
        .collect()
}

#[test]
fn terminal_registry_matches_source() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let actual = scan(&Host, &root);
    let text = include_str!("../terminal-sites.toml");
    let recorded = registry(text).expect("valid terminal registry");
    assert_eq!(
        differences(&actual, &recorded),
        Vec::<String>::new(),
        "terminal-site registry drift"
    );
    assert_eq!(
        deciding_mechanisms(&actual, &mechanisms(text)),
        Vec::<String>::new()
    );
}

/// The proof names a source cites after the marker.
fn cited_proofs(source: &str) -> BTreeSet<String> {
    source
        .match_indices(PROOF_MARKER)
        .map(|(at, marker)| {
            source[at + marker.len()..]
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
                .collect()
        })
        .collect()
}

/// A proof no source cites, and a citation of no proof.
fn proof_differences(cited: &BTreeSet<String>, proofs: &BTreeSet<String>) -> Vec<String> {
    proofs
        .difference(cited)
        .map(|name| format!("uncited proof: {name}"))
        .chain(
            cited
                .difference(proofs)
                .map(|name| format!("unknown proof: {name}")),
        )
        .collect()
}

#[test]
fn every_hardware_proof_is_cited_at_its_site_and_every_citation_has_a_proof() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut files = Vec::new();
    for directory in [
        "portable",
        "ip",
        "protocols",
        "soc",
        "oer",
        "examples",
        "hil",
    ] {
        sources(&Host, &root.join(directory), &mut files);
    }
    let cited = files
        .iter()
        .flat_map(|file| cited_proofs(&read_to_string(&Host, file).expect("readable source")))
        .collect();
    let document: toml::Value =
        toml::from_str(include_str!("../terminal-sites.toml")).expect("valid terminal registry");
    let proofs = document
        .get("proofs")
        .and_then(toml::Value::as_table)
        .expect("proofs table")
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        proof_differences(&cited, &proofs),
        Vec::<String>::new(),
        "hardware proof drift"
    );
}

#[test]
fn a_proof_without_a_site_and_a_site_without_a_proof_are_both_rejected() {
    let cited = cited_proofs("// HW_PANIC_SOURCE: stray-proof\n// HW_PANIC_SOURCE:  held-2\n");
    let proofs = BTreeSet::from(["held-2".to_owned(), "lonely".to_owned()]);
    assert_eq!(
        proof_differences(&cited, &proofs),
        ["uncited proof: lonely", "unknown proof: stray-proof"]
    );
}

#[test]
fn missing_and_extra_sites_are_both_rejected() {
    let one = "examples/fixture/src/main.rs:crate::one:panic-macro:panic:1";
    let two = "examples/fixture/src/main.rs:crate::two:panic-macro:panic:1";
    let actual = ScannedSites::from([
        (
            one.into(),
            Location {
                line: 1,
                column: 12,
                decides: false,
            },
        ),
        (
            two.into(),
            Location {
                line: 3,
                column: 12,
                decides: false,
            },
        ),
    ]);
    assert_eq!(
        differences(&actual, &Sites::from([one.into()])),
        [format!(
            "unregistered: {two} (examples/fixture/src/main.rs:3:12)"
        )]
    );
    assert_eq!(
        differences(
            &actual,
            &Sites::from([one.into(), two.into(), "gone".into()])
        ),
        ["stale: gone"]
    );
}

#[test]
fn scanner_finds_macros_callbacks_and_reasons_but_skips_tests_and_const_blocks() {
    let source = r#"
        // panic!("comment");
        const C: () = panic!("const");
        #[cfg(test)] mod tests { fn test() { panic!("test"); } }
        fn run() -> ! {
            const { panic!("compile time"); }
            let callback = runtime::reset_fault::<Port>;
            runtime::reset_recording::<Port>(|_| ());
            panic!("runtime");
        }
        macro_rules! entry { () => { #[panic_handler] fn panic() -> ! { runtime::reset_recording::<Port>(|_| ()); } }; }
    "#;
    let parsed = syn::parse_file(source).expect("fixture parses");
    let mut scanner = Scanner {
        file: "examples/fixture/src/lib.rs",
        source,
        item: vec!["crate".into()],
        ordinals: BTreeMap::new(),
        sites: ScannedSites::new(),
        decoder: false,
        decides: false,
        aliases: BTreeMap::new(),
    };
    scanner.visit_file(&parsed);
    assert_eq!(scanner.sites.len(), 6, "{:#?}", scanner.sites);
}

/// The bootstrap's reset of the whole chip ends a start as the fatal path's does, wherever it is
/// called: by the runner, through a chip's binding or straight from the driver.
#[test]
fn a_call_of_the_whole_chip_s_reset_is_a_site() {
    let source = r#"
        fn run() { B::reset_all(watchdogs, asked); }
        fn driver() { let _ = watchdog::reset_all(rtc); }
        fn else_where() { watchdog::feed(rtc); }
    "#;
    let parsed = syn::parse_file(source).expect("fixture parses");
    let mut scanner = Scanner {
        file: "examples/fixture/src/lib.rs",
        source,
        item: vec!["crate".into()],
        ordinals: BTreeMap::new(),
        sites: ScannedSites::new(),
        decoder: false,
        decides: false,
        aliases: BTreeMap::new(),
    };
    scanner.visit_file(&parsed);
    assert_eq!(scanner.sites.len(), 2, "{:#?}", scanner.sites);
}

/// The build evaluates a constant, not the functions written in it: a root
/// function there has no name in the code and ends the program all the same.
#[test]
fn a_function_written_inside_a_constant_is_scanned_under_its_place() {
    let source = r#"
        const _: () = {
            if BAD { panic!("the build's"); }
            #[unsafe(no_mangle)]
            extern "C" fn root() -> ! { panic!("runtime"); }
        };
        const NAMED: () = { mod inner { fn ends() -> ! { panic!("runtime"); } } };
        fn run() { const { fn lost() -> ! { loop {} } }; }
    "#;
    let parsed = syn::parse_file(source).expect("fixture parses");
    let mut scanner = Scanner {
        file: "examples/fixture/src/lib.rs",
        source,
        item: vec!["crate".into()],
        ordinals: BTreeMap::new(),
        sites: ScannedSites::new(),
        decoder: false,
        decides: false,
        aliases: BTreeMap::new(),
    };
    scanner.visit_file(&parsed);
    assert_eq!(
        scanner.sites.keys().collect::<Vec<_>>(),
        [
            "examples/fixture/src/lib.rs:crate::NAMED::inner::ends:panic-macro:panic:1",
            "examples/fixture/src/lib.rs:crate::NAMED::inner::ends:terminal-entry:ends:1",
            "examples/fixture/src/lib.rs:crate::root:panic-macro:panic:1",
            "examples/fixture/src/lib.rs:crate::root:terminal-entry:root:1",
            "examples/fixture/src/lib.rs:crate::run::lost:terminal-entry:lost:1",
        ]
    );
}

/// `!` alone says no end: what runs for good is told from what ends the program by
/// what is in it.
#[test]
fn a_function_that_runs_for_good_is_no_site_and_one_that_ends_is() {
    let source = r#"
        fn forever() -> ! { const { if BAD { panic!("the build's"); } }; loop { poll(); } }
        fn main() -> ! { let hart = begin(); hart.run(roots) }
        fn halts() -> ! { loop { wait_for_interrupt(); } }
        fn masks() -> ! { disable_interrupts(); loop { poll(); } }
        fn leaves() -> ! { loop { if done() { break; } } }
        fn resets() -> ! { loop { fatal::reset::<Port>() } }
        fn refuses() -> ! { let hart = begin().unwrap(); hart.run(roots) }
        fn elsewhere() -> ! { let hart = begin(); hart.stop() }
    "#;
    let parsed = syn::parse_file(source).expect("fixture parses");
    let mut scanner = Scanner {
        file: "examples/fixture/src/lib.rs",
        source,
        item: vec!["crate".into()],
        ordinals: BTreeMap::new(),
        sites: ScannedSites::new(),
        decoder: false,
        decides: false,
        aliases: BTreeMap::new(),
    };
    scanner.visit_file(&parsed);
    let entries: Vec<_> = scanner
        .sites
        .keys()
        .filter_map(|site| site.split(":terminal-entry:").nth(1))
        .collect();
    assert_eq!(
        entries,
        [
            "elsewhere:1",
            "halts:1",
            "leaves:1",
            "masks:1",
            "refuses:1",
            "resets:1"
        ]
    );
}

#[test]
fn metadata_requires_an_admitted_owner_and_fault_class() {
    for metadata in [
        "{ owner = 'protocols/wire', classes = ['rust-panic'] }",
        "{ owner = 'hil/probes/esp32s31-hart-1', classes = [] }",
        "{ owner = 'hil/probes/esp32s31-hart-1', classes = ['impossible-because-named-fault'] }",
        "{ owner = 'hil/probes/esp32s31-hart-1', classes = ['hardware-impossible'] }",
        "{ owner = 'hil/probes/esp32s31-flash-reset', classes = ['rust-panic'] }",
    ] {
        assert!(registry(&format!("version = 1\n[sites]\n'hil/probes/esp32s31-hart-1/src/main.rs:crate::run:panic-macro:panic:1' = {metadata}\n")).is_err());
    }
}

/// A site says of its software's causes by which request it leaves, and of
/// the hardware's why it stays.
#[test]
fn a_site_says_its_request_and_why_it_stays() {
    let read = |tables: &str, classes: &str, says: &str| {
        registry(&format!(
            "version = 1\n{tables}\n[sites]\n'hil/probes/esp32s31-hart-1/src/main.rs:crate::run:panic-macro:panic:1' = {{ owner = 'hil/probes/esp32s31-hart-1', classes = [{classes}]{says} }}\n"
        ))
        .map(|_| ())
    };
    let stay = "[stays]\nhardware = 'its cause'";
    let software = "'rust-panic'";
    let hardware = "'cpu-exception'";
    let mixed = "'rust-panic', 'cpu-exception'";
    assert_eq!(read("", software, ", leaves = '760/2'"), Ok(()));
    assert_eq!(read(stay, hardware, ", stays = 'hardware'"), Ok(()));
    let says = ", leaves = '760/2', stays = 'hardware'";
    assert_eq!(read(stay, mixed, says), Ok(()));
    for (tables, classes, says, why) in [
        ("", software, "", "`leaves` names no request"),
        (
            "",
            software,
            ", leaves = 'step 18'",
            "`leaves` names no request",
        ),
        (
            stay,
            hardware,
            says,
            "`leaves` answers for no class of the site",
        ),
        (
            "",
            mixed,
            ", leaves = '760/2'",
            "`stays` names no row of [stays]",
        ),
        (
            stay,
            software,
            says,
            "`stays` answers for no class of the site",
        ),
        (
            stay,
            software,
            ", leaves = '760/2'",
            "[stays] hardware: no site names it",
        ),
    ] {
        let error = read(tables, classes, says).expect_err(says);
        assert!(error.contains(why), "{error}");
    }
}

/// One site of `file` as the registry has it, with `says` of it.
fn one_site(file: &str, site: &str, says: &str) -> Result<(), String> {
    let owner = file.split_once("/src/").expect("a source").0;
    registry(&format!(
        "version = 1\n[stays]\nmechanism = 'the way'\n[sites]\n'{file}:{site}' = {{ owner = '{owner}', {says} }}\n"
    ))
    .map(|_| ())
}

/// A mechanism stands alone, and only where a reset is owned.
#[test]
fn a_mechanism_has_no_class_and_an_owner_of_a_reset() {
    let runtime = "soc/espressif/family/platform/runtime/src/fatal.rs";
    let site = "crate::fatal::reset:terminal-entry:reset:1";
    assert_eq!(one_site(runtime, site, "stays = 'mechanism'"), Ok(()));
    let bootstrap = "soc/espressif/esp32s31/bootstrap/src/startup.rs";
    assert_eq!(one_site(bootstrap, site, "stays = 'mechanism'"), Ok(()));
    for says in [
        "classes = ['requested-reset'], stays = 'mechanism'",
        "classes = ['rust-panic'], leaves = '760/2', stays = 'mechanism'",
        "leaves = '760/2', stays = 'mechanism'",
    ] {
        let error = one_site(runtime, site, says).expect_err(says);
        assert!(error.contains("a mechanism decides nothing"), "{error}");
    }
    for image in [
        "examples/log/src/start.rs",
        "hil/probes/esp32s31-hart-1/src/ends.rs",
    ] {
        let error = one_site(image, site, "stays = 'mechanism'").expect_err(image);
        assert!(error.contains("owns no reset"), "{error}");
    }
}

/// Of the panic's handler the reason is the language's; of a panic it is not.
#[test]
fn the_language_keeps_the_panic_s_handler_and_no_panic() {
    let read = |site: &str, says: &str| {
        registry(&format!(
            "version = 1\n[stays]\nlanguage = 'asked for'\n[sites]\n'soc/espressif/family/platform/runtime/src/lib.rs:{site}' = {{ owner = 'soc/espressif/family/platform/runtime', {says} }}\n"
        ))
        .map(|_| ())
    };
    let handler = "crate::entry:panic-handler:panic_handler:1";
    let says = "classes = ['rust-panic'], stays = 'language'";
    assert_eq!(read(handler, says), Ok(()));
    for (site, says) in [
        ("crate::run:panic-macro:panic:1", says),
        ("crate::run:panic-method:unwrap:1", says),
        (
            handler,
            "classes = ['rust-panic', 'cpu-exception'], stays = 'language'",
        ),
        (
            handler,
            "classes = ['rust-panic'], leaves = '760/2', stays = 'language'",
        ),
    ] {
        let error = read(site, says).expect_err(site);
        assert!(error.contains("of the panic's handler alone"), "{error}");
    }
}

/// A function that names a class or a fault's reason decides an end, whatever its row says; one
/// that is handed the reason passes it on.
#[test]
fn a_site_that_names_a_cause_is_no_mechanism() {
    let source = "
        fn decides() -> ! { reset_fault::<P>(FaultReason::Stuck, [0; 4]) }
        fn classes() -> ! { reset_recording::<P>(Head { class: fault_record::Class::RustPanic }) }
        fn passes(reason: FaultReason) -> ! { reset_fault::<P>(reason, [0; 4]) }
        impl Fault { fn reset(self) -> ! { reset_fault::<P>(FaultReason::Stuck, [0; 4]) } }
    ";
    let parsed = syn::parse_file(source).expect("fixture parses");
    let mut scanner = Scanner {
        file: "soc/espressif/family/platform/runtime/src/lib.rs",
        source,
        item: vec!["crate".into()],
        ordinals: BTreeMap::new(),
        sites: ScannedSites::new(),
        decoder: false,
        decides: false,
        aliases: BTreeMap::new(),
    };
    scanner.visit_file(&parsed);
    let every: Sites = scanner.sites.keys().cloned().collect();
    let found = deciding_mechanisms(&scanner.sites, &every);
    assert_eq!(every.len(), 8, "an entry and a reference each: {every:?}");
    assert_eq!(found.len(), 6, "{found:?}");
    assert!(!found.iter().any(|site| site.contains("::passes:")));
}

#[test]
fn source_addition_deletion_and_file_removal_require_registry_changes() {
    let fs = Memory::new();
    let root = Path::new("/tree");
    let package = root.join("examples/fixture");
    fs.put(
        &package.join("Cargo.toml"),
        b"[package]\nname = 'fixture'\n",
    )
    .expect("fixture manifest");
    fs.put(
        &package.join("src/main.rs"),
        b"include!(\"entry.rs\");\n#[cfg(test)] mod tests;\n",
    )
    .expect("root");
    fs.put(
        &package.join("src/tests.rs"),
        b"fn excluded() { panic!(\"test\"); }",
    )
    .expect("test module");
    let source = package.join("src/entry.rs");
    fs.put(
        &source,
        b"fn end() -> ! { runtime::reset_recording::<Port>(|_| ()) }\n",
    )
    .expect("terminal source");
    let original_scan = scan(&fs, root);
    let original: Sites = original_scan.keys().cloned().collect();
    assert_eq!(
        original.len(),
        2,
        "literal include is scanned, test module is excluded"
    );
    assert!(differences(&original_scan, &original).is_empty());
    fs.put(
        &source,
        b"\n    fn end() -> ! { runtime::reset_recording::<Port>(|_| ()) }\n",
    )
    .expect("shift line and column above the sites");
    let shifted = scan(&fs, root);
    assert!(differences(&shifted, &original).is_empty());
    assert_ne!(
        shifted, original_scan,
        "navigation coordinates stay current"
    );
    fs.put(&source, b"fn end() -> ! { runtime::reset_recording::<Port>(|_| ()) }\nfn extra() { runtime::reset_recording::<Port>(|_| ()); }\n").expect("new site");
    let added = differences(&scan(&fs, root), &original);
    assert_eq!(added.len(), 1);
    assert!(added[0].starts_with("unregistered:"));
    fs.put(&source, b"fn end() -> ! { loop {} }\n")
        .expect("remove call");
    let removed = differences(&scan(&fs, root), &original);
    assert_eq!(removed.len(), 1);
    assert!(removed[0].starts_with("stale:"));
    fs.put(&package.join("src/main.rs"), b"fn main() {}\n")
        .expect("remove inclusion");
    fs.remove_file(&source).expect("remove terminal source");
    assert_eq!(differences(&scan(&fs, root), &original).len(), 2);
}

#[test]
fn aliases_macro_expansions_and_new_retained_variants_are_inventoried() {
    let source = r#"
        use runtime::fatal::{reset_recording as reboot, reset as restart};
        use core::panic as fail;
        use oer_soc_espressif_family_platform_runtime::{self as rt};
        use oer_soc_espressif_family_platform_runtime as platform;
        fn run() { reboot::<Port>(|_| ()); restart::<Port>(); fail!("image"); rt::reset::<Port>(); platform::reset::<Port>(); }
        macro_rules! emitted { () => { runtime::fatal::reset::<Port>(); rt::reset::<Port>(); } }
        enum FaultReason { One = 1, Two = 2 }
    "#;
    let parsed = syn::parse_file(source).expect("fixture parses");
    let mut scanner = Scanner {
        file: "soc/espressif/family/platform/runtime/src/panic/fault.rs",
        source,
        item: vec!["crate".into()],
        ordinals: BTreeMap::new(),
        sites: ScannedSites::new(),
        decoder: false,
        decides: false,
        aliases: BTreeMap::new(),
    };
    scanner.visit_file(&parsed);
    for name in [
        "terminal-reference:reboot",
        "terminal-reference:restart",
        "panic-macro:fail",
        "terminal-reference:reset",
        "retained-reason:FaultReason::One",
        "retained-reason:FaultReason::Two",
    ] {
        assert!(
            scanner
                .sites
                .keys()
                .any(|site| site.contains(&format!(":{name}:"))),
            "missing {name}"
        );
    }
    assert_eq!(scanner.sites.len(), 9);
}

#[test]
fn nonterminal_reviews_cannot_hide_panic_sites_or_survive_removed_calls() {
    let id = "hil/probes/esp32s31-hart-1/src/main.rs:crate::run:reset-method:reset:1";
    let recorded = registry(&format!(
        "version = 1\n[sites]\n[nonterminal]\n'{id}' = 'parser clears its frame and returns'\n"
    ))
    .expect("reviewed method");
    assert_eq!(
        differences(&ScannedSites::new(), &recorded),
        [format!("stale: {id}")]
    );
    assert!(registry("version = 1\n[sites]\n[nonterminal]\n'hil/probes/esp32s31-hart-1/src/main.rs:crate::run:panic-macro:panic:1' = 'hide panic'\n").is_err());
}

#[test]
fn duplicate_registry_keys_and_overlapping_nonterminal_reviews_are_rejected() {
    let id = "hil/probes/esp32s31-hart-1/src/main.rs:crate::run:reset-method:reset:1";
    let entry = format!(
        "'{id}' = {{ owner = 'hil/probes/esp32s31-hart-1', classes = ['requested-reset'] }}\n"
    );
    assert!(registry(&format!("version = 1\n[sites]\n{entry}{entry}")).is_err());
    assert!(
        registry(&format!(
            "version = 1\n[sites]\n{entry}[nonterminal]\n'{id}' = 'reviewed reset'\n"
        ))
        .is_err()
    );
}

#[test]
fn enclosing_items_distinguish_methods_and_number_only_identical_sites() {
    let source = r#"
        mod nested {
            impl<T> Device<T> {
                fn run() {
                    panic!("first");
                    runtime::reset_recording::<Port>(|_| ());
                    panic!("second");
                    fn inner() { panic!("nested function"); }
                }
            }
            impl Service for Device<u8> {
                fn run() { panic!("trait implementation"); }
            }
            impl Device<u16> {
                fn run() { panic!("different type"); }
            }
            macro_rules! emitted { () => { panic!("template"); } }
        }
    "#;
    let mut scanner = Scanner {
        file: "examples/fixture/src/lib.rs",
        source,
        item: vec!["crate".into()],
        ordinals: BTreeMap::new(),
        sites: ScannedSites::new(),
        decoder: false,
        decides: false,
        aliases: BTreeMap::new(),
    };
    scanner.visit_file(&syn::parse_file(source).expect("fixture parses"));
    let names: Sites = scanner.sites.into_keys().collect();
    let file = "examples/fixture/src/lib.rs";
    assert_eq!(
        names,
        Sites::from([
            format!("{file}:crate::nested::impl Device < T >::run:panic-macro:panic:1"),
            format!("{file}:crate::nested::impl Device < T >::run:panic-macro:panic:2"),
            format!(
                "{file}:crate::nested::impl Device < T >::run:terminal-reference:reset_recording:1"
            ),
            format!("{file}:crate::nested::impl Device < T >::run::inner:panic-macro:panic:1"),
            format!(
                "{file}:crate::nested::impl Service for Device < u8 >::run:panic-macro:panic:1"
            ),
            format!("{file}:crate::nested::impl Device < u16 >::run:panic-macro:panic:1"),
            format!("{file}:crate::nested::emitted:panic-macro:panic:1"),
        ])
    );
}

#[test]
fn module_paths_follow_inline_modules_path_attributes_and_includes() {
    let fs = Memory::new();
    let root = Path::new("/tree");
    let package = root.join("examples/fixture");
    let src = package.join("src");
    fs.put(
        &package.join("Cargo.toml"),
        b"[package]\nname = 'fixture'\n",
    )
    .expect("fixture manifest");
    fs.put(
        &src.join("main.rs"),
        b"mod outer; mod inline { fn run() { panic!(); } }",
    )
    .expect("crate root");
    fs.put(
        &src.join("outer.rs"),
        b"#[path = \"different.rs\"] mod named;",
    )
    .expect("out-of-line module");
    fs.put(&src.join("different.rs"), b"include!(\"included.rs\");")
        .expect("explicit module path");
    fs.put(&src.join("included.rs"), b"fn run() { panic!(); }")
        .expect("included source");
    fs.create_dir(&src.join("outer")).expect("module directory");
    let actual = scan(&fs, root);
    assert_eq!(
        actual.into_keys().collect::<Sites>(),
        Sites::from([
            "examples/fixture/src/main.rs:crate::inline::run:panic-macro:panic:1".into(),
            "examples/fixture/src/included.rs:crate::outer::named::run:panic-macro:panic:1".into(),
        ])
    );
}

#[test]
fn common_retained_classes_match_the_registry_vocabulary() {
    let source = syn::parse_file(include_str!(
        "../../../../soc/espressif/family/platform/runtime/src/fault_record.rs"
    ))
    .expect("common fault codec parses");
    let classes = source
        .items
        .into_iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "Class" => Some(item),
            _ => None,
        })
        .expect("the common codec declares its classes");
    let actual: BTreeSet<_> = classes
        .variants
        .into_iter()
        .map(|variant| {
            let mut spelling = String::new();
            for (index, ch) in variant.ident.to_string().chars().enumerate() {
                if index != 0 && ch.is_ascii_uppercase() {
                    spelling.push('-');
                }
                spelling.push(ch.to_ascii_lowercase());
            }
            spelling
        })
        .collect();
    assert_eq!(
        actual,
        CLASSES
            .iter()
            .map(|class| (*class).to_owned())
            .collect::<BTreeSet<_>>()
    );
}

#[test]
fn free_function_codecs_keep_their_numeric_reason_inventory() {
    let file = "soc/espressif/esp32s31/root/src/radio/domain/transaction/record.rs";
    let source = "fn report_fault() { match 2 { 1 => (), 2 => (), _ => () } }";
    let mut scanner = Scanner {
        file,
        source,
        item: vec!["crate".into()],
        ordinals: BTreeMap::new(),
        sites: ScannedSites::new(),
        decoder: false,
        decides: false,
        aliases: BTreeMap::new(),
    };
    scanner.visit_file(&syn::parse_file(source).expect("free codec parses"));
    assert_eq!(
        scanner.sites.into_keys().collect::<Sites>(),
        Sites::from([
            format!("{file}:crate::report_fault:retained-code:1:1"),
            format!("{file}:crate::report_fault:retained-code:2:1"),
        ])
    );
}

#[test]
fn common_exception_binding_and_boot_callbacks_are_inventoried() {
    let source = r#"
        use platform::fatal::boot_failure as end_boot;
        fn check() { let callback = end_boot::<Port>; consume(callback); }
        macro_rules! binding { () => {
            __exception_handler!(Port, supplemental);
            trap::handle::<Port>(frame, supplemental)
        } }
    "#;
    let mut scanner = Scanner {
        file: "examples/fixture/src/lib.rs",
        source,
        item: vec!["crate".into()],
        ordinals: BTreeMap::new(),
        sites: ScannedSites::new(),
        decoder: false,
        decides: false,
        aliases: BTreeMap::new(),
    };
    scanner.visit_file(&syn::parse_file(source).expect("fixture parses"));
    let keys: Sites = scanner.sites.into_keys().collect();
    assert!(
        keys.iter()
            .any(|key| key.contains("terminal-reference:end_boot"))
    );
    assert!(
        keys.iter()
            .any(|key| key.contains("terminal-binding:__exception_handler"))
    );
    assert!(
        keys.iter()
            .any(|key| key.contains("terminal-reference:handle"))
    );
}
