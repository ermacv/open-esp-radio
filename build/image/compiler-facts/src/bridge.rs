//! The pin-specific bridge: session, codegen inventory, macro call sites,
//! and the classes of indirect calls, which the pinned public API cannot
//! supply (region erasure, a trait method of an impl's, a vtable's entries).
extern crate rustc_abi;
extern crate rustc_driver;
extern crate rustc_hir;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_span;

use std::{collections::BTreeSet, process::ExitCode};

use rustc_driver::{Callbacks, Compilation};
use rustc_middle::{
    mono::MonoItem,
    ty::{self, TyCtxt},
};
use rustc_public::{
    mir::{alloc::AllocId, mono::Instance, mono::StaticDef},
    ty::{FnDef, RigidTy, Span, Ty, TyKind},
};

use oer_build_image_taken::Class;

/// A function pointer type, which [`Classes::pointer`] classes.
#[derive(Clone, Copy, Debug)]
pub struct FnPointer(Ty);

impl FnPointer {
    /// `ty`, where `kind` (its kind) is a function pointer's.
    pub fn of(kind: &TyKind, ty: Ty) -> Option<Self> {
        matches!(kind, TyKind::RigidTy(RigidTy::FnPtr(..))).then_some(Self(ty))
    }
}

/// What the compiler generates for the crate, and the questions about it
/// only its private crates answer.
pub struct Generated<'a> {
    /// Every codegenerated function instance, once.
    pub instances: &'a [Instance],
    /// Every codegenerated static.
    pub statics: &'a [StaticDef],
    /// The macro call site of a span.
    pub source_span: &'a dyn Fn(Span) -> String,
    /// The crates the session loads from the toolchain's sysroot (the
    /// prebuilt `core` and `compiler_builtins`), each with its rlib.
    pub sysroot_crates: &'a [(String, std::path::PathBuf)],
    /// The crate's own hash (its SVH), which every crate that loads it
    /// records; `None` for a crate without metadata (a binary), which no
    /// crate loads and the compiler does not hash.
    pub crate_hash: Option<String>,
    /// Every crate the session loads with an archive (a proc macro, a host
    /// library, has none), with its hash and its archive: what a link of
    /// this crate holds.
    pub linked: &'a [Linked],
    pub classes: &'a dyn Classes,
}

/// A crate a link holds, as the compiler loaded it.
pub struct Linked {
    pub name: String,
    pub hash: String,
    pub rlib: std::path::PathBuf,
    /// The archive is the toolchain's (the prebuilt `core`,
    /// `compiler_builtins`): it has no sidecar.
    pub sysroot: bool,
}

/// The class of an indirect call or of a target, by the compiler's types.
pub trait Classes {
    /// A function pointer type's class: its signature with its ABI, regions
    /// erased and `unsafe` dropped.
    fn pointer(&self, pointer: FnPointer) -> Class;
    /// The trait method `def` names, or that an impl's method implements.
    fn method(&self, def: FnDef) -> Class;
    /// The drop of a trait object type (regions erased).
    fn drop(&self, object: Ty) -> Class;
    /// The vtable of `source` as the trait object `object`: each entry's
    /// class and the symbol it holds. `None` when `object` is no trait object.
    fn vtable(&self, source: Ty, object: Ty) -> Option<Vec<(Class, String)>>;
    /// The entries of a constant's vtable allocation `id`, if it is one.
    fn vtable_allocation(&self, id: AllocId) -> Option<Vec<(Class, String)>>;
    /// Whether the pinned public API can lower `ty`'s kind.
    fn shape(&self, ty: Ty) -> Shape;
}

/// How a type's kind is read.
pub enum Shape {
    /// By the public API.
    Public,
    /// An async closure, whose kind the pinned public API does not lower
    /// (it panics): its layout is its captures', in this tuple.
    CoroutineClosure { upvars: Ty },
}

/// Run the compiler on `arguments`, giving `collect` what it generates
/// after the analysis; a `Break` from `collect` stops the compile there.
pub fn run(
    arguments: &[String],
    collect: impl FnMut(&Generated<'_>) -> std::ops::ControlFlow<()> + Send,
) -> ExitCode {
    rustc_driver::catch_with_exit_code(|| {
        rustc_driver::compiler_entrypoint(arguments, &mut Reporter(collect));
    })
}

struct Reporter<F>(F);

impl<F: FnMut(&Generated<'_>) -> std::ops::ControlFlow<()>> Callbacks for Reporter<F> {
    /// The crate's hash is computed of its source tree, as every crate of an
    /// image is compiled by this driver: the default computes it of the
    /// encoded metadata, which come after the analysis, where the sidecar
    /// that names the hash is written.
    fn config(&mut self, config: &mut rustc_interface::interface::Config) {
        config.opts.unstable_opts.metadata_crate_hash = false;
    }

    fn after_analysis<'tcx>(
        &mut self,
        _: &rustc_interface::interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> Compilation {
        let flow = rustc_public::rustc_internal::run(tcx, || {
            // An instance shared between codegen units is visited once, told
            // by its symbol, which names it alone in its crate.
            let mut seen = BTreeSet::new();
            // The pinned public API cannot enumerate codegen items.
            let items: Vec<MonoItem<'tcx>> = tcx
                .collect_and_partition_mono_items(())
                .codegen_units
                .iter()
                .flat_map(|unit| unit.items().keys().copied())
                .collect();
            let instances: Vec<Instance> = items
                .iter()
                .filter_map(|item| match *item {
                    MonoItem::Fn(instance) if seen.insert(tcx.symbol_name(instance)) => {
                        Some(rustc_public::rustc_internal::stable(instance))
                    }
                    _ => None,
                })
                .collect();
            let mut statics: Vec<StaticDef> = Vec::new();
            for item in &items {
                if let MonoItem::Static(def) = *item {
                    let item = rustc_public::CrateItem(rustc_public::rustc_internal::stable(def));
                    if let Ok(def) = StaticDef::try_from(item)
                        && !statics.contains(&def)
                    {
                        statics.push(def);
                    }
                }
            }
            let source_span = |span: Span| {
                // The pinned public Span has no macro expansion/callsite API.
                let span: rustc_span::Span = rustc_public::rustc_internal::internal(tcx, span);
                let span: Span = rustc_public::rustc_internal::stable(span.source_callsite());
                span.diagnostic()
            };
            // The prebuilt crates the link takes, by their archives.
            let sysroot = tcx.sess.opts.sysroot.path();
            let mut sysroot_crates = Vec::new();
            let mut linked = Vec::new();
            for &crate_number in tcx.crates(()) {
                let source = tcx.used_crate_source(crate_number);
                // A library's session loads the metadata alone; the archive
                // the link takes lies beside it.
                let rlib = source.rlib.clone().or_else(|| {
                    source
                        .rmeta
                        .as_ref()
                        .map(|rmeta| rmeta.with_extension("rlib"))
                        .filter(|rlib| rlib.is_file())
                });
                let Some(rlib) = rlib else {
                    continue;
                };
                let name = tcx.crate_name(crate_number).to_string();
                let in_sysroot = rlib.starts_with(sysroot);
                if in_sysroot {
                    sysroot_crates.push((name.clone(), rlib.clone()));
                }
                linked.push(Linked {
                    name,
                    hash: tcx.crate_hash(crate_number).to_string(),
                    rlib,
                    sysroot: in_sysroot,
                });
            }
            (self.0)(&Generated {
                instances: &instances,
                sysroot_crates: &sysroot_crates,
                crate_hash: tcx
                    .needs_hir_hash()
                    .then(|| tcx.crate_hash(rustc_span::def_id::LOCAL_CRATE).to_string()),
                linked: &linked,
                statics: &statics,
                source_span: &source_span,
                classes: &Compiler(tcx),
            })
        })
        .expect("the compiler callback owns the public MIR context");
        match flow {
            std::ops::ControlFlow::Continue(()) => Compilation::Continue,
            std::ops::ControlFlow::Break(()) => Compilation::Stop,
        }
    }
}

/// A path in full: never trimmed, and a local item's with its crate's name,
/// so that a class reads the same in every crate.
macro_rules! path {
    ($e:expr) => {
        ty::print::with_resolve_crate_name!(ty::print::with_no_trimmed_paths!($e))
    };
}

struct Compiler<'tcx>(TyCtxt<'tcx>);

impl<'tcx> Compiler<'tcx> {
    /// A signature with its ABI, its regions erased and `unsafe` dropped,
    /// in full paths.
    fn signature(&self, sig: ty::PolyFnSig<'tcx>) -> Class {
        let tcx = self.0;
        let sig = tcx.erase_and_anonymize_regions(tcx.instantiate_bound_regions_with_erased(sig));
        let sig = ty::FnSig {
            fn_sig_kind: sig.fn_sig_kind.set_safety(rustc_hir::Safety::Safe),
            ..sig
        };
        let ty = ty::Ty::new_fn_ptr(tcx, ty::Binder::dummy(sig));
        Class::Pointer {
            signature: path!(ty.to_string()),
        }
    }

    fn entries(
        &self,
        source: ty::Ty<'tcx>,
        predicates: &'tcx ty::List<ty::PolyExistentialPredicate<'tcx>>,
    ) -> Vec<(Class, String)> {
        let tcx = self.0;
        let object = ty::Ty::new_dynamic(tcx, predicates, tcx.lifetimes.re_erased);
        let mut found = Vec::new();
        // The header's drop: none for a type that needs none.
        if source.needs_drop(tcx, ty::TypingEnv::fully_monomorphized()) {
            let drop = ty::Instance::resolve_drop_glue(tcx, source);
            found.push((
                Class::Drop {
                    object: path!(tcx.erase_and_anonymize_regions(object).to_string()),
                },
                tcx.symbol_name(drop).name.to_string(),
            ));
        }
        let Some(principal) = predicates.principal() else {
            return found;
        };
        let trait_ref = tcx.erase_and_anonymize_regions(
            tcx.instantiate_bound_regions_with_erased(principal.with_self_ty(tcx, source)),
        );
        for entry in tcx.vtable_entries(trait_ref) {
            if let ty::VtblEntry::Method(instance) = entry {
                let def = instance.def_id();
                let method = tcx.trait_item_of(def).unwrap_or(def);
                found.push((
                    Class::Method {
                        method: path!(tcx.def_path_str(method)),
                    },
                    tcx.symbol_name(*instance).name.to_string(),
                ));
            }
        }
        found
    }
}

impl Classes for Compiler<'_> {
    fn shape(&self, ty: Ty) -> Shape {
        let ty: ty::Ty<'_> = rustc_public::rustc_internal::internal(self.0, ty);
        match ty.kind() {
            ty::CoroutineClosure(_, args) => Shape::CoroutineClosure {
                upvars: rustc_public::rustc_internal::stable(
                    args.as_coroutine_closure().tupled_upvars_ty(),
                ),
            },
            _ => Shape::Public,
        }
    }

    fn pointer(&self, pointer: FnPointer) -> Class {
        let ty: ty::Ty<'_> = rustc_public::rustc_internal::internal(self.0, pointer.0);
        self.signature(ty.fn_sig(self.0))
    }

    fn method(&self, def: FnDef) -> Class {
        let def: rustc_span::def_id::DefId = rustc_public::rustc_internal::internal(self.0, def.0);
        let method = self.0.trait_item_of(def).unwrap_or(def);
        Class::Method {
            method: path!(self.0.def_path_str(method)),
        }
    }

    fn drop(&self, object: Ty) -> Class {
        let object: ty::Ty<'_> = rustc_public::rustc_internal::internal(self.0, object);
        Class::Drop {
            object: path!(self.0.erase_and_anonymize_regions(object).to_string()),
        }
    }

    fn vtable(&self, source: Ty, object: Ty) -> Option<Vec<(Class, String)>> {
        let source: ty::Ty<'_> = rustc_public::rustc_internal::internal(self.0, source);
        let object: ty::Ty<'_> = rustc_public::rustc_internal::internal(self.0, object);
        match object.kind() {
            ty::Dynamic(predicates, ..) => Some(self.entries(source, predicates)),
            _ => None,
        }
    }

    fn vtable_allocation(&self, id: AllocId) -> Option<Vec<(Class, String)>> {
        let id: rustc_middle::mir::interpret::AllocId =
            rustc_public::rustc_internal::internal(self.0, id);
        match self.0.global_alloc(id) {
            rustc_middle::mir::interpret::GlobalAlloc::VTable(source, predicates) => {
                Some(self.entries(source, predicates))
            }
            _ => None,
        }
    }
}
