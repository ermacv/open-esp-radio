//! The taken-address collection: every function whose address the code a
//! crate generates takes, with the form it was taken by and its class, and
//! every indirect call it makes, with its class; and the casts that would
//! make a function pointer of another class, each a refusal.
//!
//! A class is what an indirect call may reach by the language's types:
//! - a function pointer's signature with its ABI, regions erased and
//!   `unsafe` dropped (so `PointerCoercion::UnsafeFnPointer` and a change of
//!   lifetimes stay in the class);
//! - a trait method, for a virtual call and a vtable's method entry;
//! - a trait object type, for a vtable's drop.
use std::collections::BTreeSet;

use rustc_public::{
    CrateDef, CrateItem, ItemKind,
    mir::{
        CastKind, Operand, PointerCoercion, Rvalue, StatementKind, TerminatorKind,
        alloc::{AllocId, GlobalAlloc},
        mono::{Instance, InstanceKind, StaticDef},
    },
    ty::{AdtKind, Allocation, ClosureKind, ConstantKind, MirConst, RigidTy, Span, Ty, TyKind},
};
use serde::Serialize;

use crate::bridge::{Classes, FnPointer, Generated, Shape};

/// What an indirect call of the class may reach.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Class {
    Pointer {
        signature: String,
    },
    Method {
        method: String,
    },
    Drop {
        object: String,
    },
    /// A function's address in a place whose type is no function pointer
    /// (an erased pointer): its class is not the place's.
    Erased {
        place: String,
    },
}

/// How a target's address is taken.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Form {
    /// A function item coerced to a function pointer.
    Reify,
    /// A non-capturing closure coerced to a function pointer.
    Closure,
    /// An entry of a vtable an unsizing or a constant makes.
    Vtable,
    /// A function's address inside a constant.
    Constant,
    /// A function's address inside a static's initializer.
    Static,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Target {
    pub symbol: String,
    pub form: Form,
    pub class: Class,
    /// The instance or the static that takes it.
    pub by: String,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Call {
    pub instance: String,
    pub class: Class,
}

/// A function pointer of one class given another class: whatever the first
/// class may reach, a call of the second may reach. The value is in general
/// a parameter, not a named function, so the record is an edge between the
/// two classes, which the consumer closes over.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Retyping {
    pub instance: String,
    pub from: Class,
    pub to: Class,
}

/// A form that would make a function pointer from what holds none.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Forging {
    /// A cast to a pointer to a type holding a function pointer, from a
    /// pointer to a type that holds no function pointer at that place (the
    /// erasing direction is free), or from an integer.
    PointerCast,
    /// A transmute into a type holding a function pointer, from a type that
    /// holds no function pointer at that place.
    Transmute,
    /// A union whose fields hold function pointers of different classes.
    Union,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Refusal {
    pub instance: String,
    pub form: Forging,
    pub detail: String,
    pub span: String,
}

/// An instance whose body the collection read: one the crate generates,
/// or a callee with a body that it does not (rule 4: a body is read whether
/// it is generated or not).
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Read {
    pub symbol: String,
    pub generated: Generation,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Generation {
    Generated,
    NotGenerated,
}

/// A direct call, or a drop's glue, from an instance read to its callee.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Edge {
    pub caller: String,
    pub callee: String,
}

/// A callee the compiler has no body for, by what it is.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Bodiless {
    pub symbol: String,
    pub kind: BodilessKind,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BodilessKind {
    /// A compiler-made body (drop glue, a shim).
    Shim,
    /// A foreign function: the linker's, the assembly's or the ROM's.
    Foreign,
    /// A variant's or a struct's constructor.
    Constructor,
    /// A function of another crate whose MIR its metadata does not carry.
    Item,
}

impl BodilessKind {
    fn of(instance: &Instance) -> Self {
        if matches!(instance.kind, InstanceKind::Shim) {
            Self::Shim
        } else if instance.is_foreign_item() {
            Self::Foreign
        } else if matches!(CrateItem(instance.def.def_id()).kind(), ItemKind::Ctor(_)) {
            Self::Constructor
        } else {
            Self::Item
        }
    }
}

/// A crate the session loads from the toolchain's sysroot, by its archive.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct SysrootCrate {
    pub name: String,
    pub rlib: std::path::PathBuf,
}

#[derive(Default, Serialize)]
pub struct Taken {
    pub crate_name: String,
    /// The prebuilt crates whose archives hold the bodiless functions.
    pub sysroot_crates: BTreeSet<SysrootCrate>,
    /// Every instance read, generated or not.
    pub instances: BTreeSet<Read>,
    pub edges: BTreeSet<Edge>,
    pub bodiless: BTreeSet<Bodiless>,
    pub targets: BTreeSet<Target>,
    pub calls: BTreeSet<Call>,
    pub retypings: BTreeSet<Retyping>,
    pub refusals: BTreeSet<Refusal>,
    pub errors: BTreeSet<String>,
}

/// What a source holds at the places its target holds function pointers.
enum Places {
    /// A function pointer at each, and the pairs of classes that differ.
    Held(Vec<(Class, Class)>),
    /// No function pointer at one of them.
    Unheld,
}

/// How deep a type is walked for the function pointers it holds.
const DEPTH: usize = 16;

/// `ty`'s kind, an async closure's as the tuple of its captures.
fn kind(classes: &dyn Classes, ty: Ty) -> TyKind {
    match classes.shape(ty) {
        Shape::Public => ty.kind(),
        Shape::CoroutineClosure { upvars } => upvars.kind(),
    }
}

/// The function pointers `ty` holds by value, at their byte offsets.
fn pointers(
    classes: &dyn Classes,
    ty: Ty,
    base: u64,
    depth: usize,
    found: &mut Vec<(u64, FnPointer)>,
) {
    if depth == 0 {
        return;
    }
    if let Some(pointer) = FnPointer::of(&kind(classes, ty), ty) {
        found.push((base, pointer));
        return;
    }
    for (offset, field) in fields(classes, ty) {
        pointers(classes, field, base + offset, depth - 1, found);
    }
}

/// The fields of `ty` by value, at their byte offsets (every variant's, for
/// an enum; every field at zero, for a union).
fn fields(classes: &dyn Classes, ty: Ty) -> Vec<(u64, Ty)> {
    let Ok(layout) = ty.layout() else {
        return Vec::new();
    };
    let shape = layout.shape();
    let offsets = |shape: &rustc_public::abi::FieldsShape| match shape {
        rustc_public::abi::FieldsShape::Arbitrary { offsets } => {
            offsets.iter().map(|offset| offset.bytes() as u64).collect()
        }
        rustc_public::abi::FieldsShape::Union(count) => vec![0; count.get()],
        _ => Vec::new(),
    };
    match kind(classes, ty) {
        TyKind::RigidTy(RigidTy::Adt(def, args)) => {
            let mut found = Vec::new();
            match &shape.variants {
                rustc_public::abi::VariantsShape::Multiple { variants, .. } => {
                    for (index, variant) in def.variants_iter().enumerate() {
                        if let Some(layout) = variants.get(index) {
                            for (offset, field) in layout.offsets.iter().zip(variant.fields()) {
                                found.push((offset.bytes() as u64, field.ty_with_args(&args)));
                            }
                        }
                    }
                }
                _ => {
                    if let Some(variant) = def.variants_iter().next() {
                        for (offset, field) in
                            offsets(&shape.fields).into_iter().zip(variant.fields())
                        {
                            found.push((offset, field.ty_with_args(&args)));
                        }
                    }
                }
            }
            found
        }
        TyKind::RigidTy(RigidTy::Tuple(types)) => {
            offsets(&shape.fields).into_iter().zip(types).collect()
        }
        TyKind::RigidTy(RigidTy::Array(element, _)) => match &shape.fields {
            rustc_public::abi::FieldsShape::Array { stride, count } => (0..*count)
                .map(|index| (index * stride.bytes() as u64, element))
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The type of the value at `offset` in `ty` that a pointer-sized word may
/// be: the innermost field starting there.
fn word_at(classes: &dyn Classes, ty: Ty, offset: u64, depth: usize) -> Option<Ty> {
    if depth == 0 {
        return None;
    }
    // A slice is reached behind its pointer, and its length is the
    // allocation's: the word is in the element its offset falls in.
    if let TyKind::RigidTy(RigidTy::Slice(element)) = kind(classes, ty) {
        let stride = element.layout().ok()?.shape().size.bytes() as u64;
        return word_at(classes, element, offset.checked_rem(stride)?, depth - 1);
    }
    let fields = fields(classes, ty);
    if fields.is_empty() {
        return (offset == 0).then_some(ty);
    }
    let mut found = None;
    for (start, field) in fields {
        let size = field
            .layout()
            .map(|layout| layout.shape().size.bytes() as u64)
            .unwrap_or(0);
        if offset >= start && offset < start + size.max(1) {
            found = word_at(classes, field, offset - start, depth - 1);
            if found.is_some() {
                break;
            }
        }
    }
    found
}

/// What a pointer to `ty` points at first: a slice's element, or `ty`.
fn element(classes: &dyn Classes, ty: Ty) -> Ty {
    match kind(classes, ty) {
        TyKind::RigidTy(RigidTy::Slice(element)) => element,
        _ => ty,
    }
}

/// The pointee of a reference, a raw pointer or a box.
fn pointee(classes: &dyn Classes, ty: Ty) -> Option<Ty> {
    kind(classes, ty)
        .builtin_deref(true)
        .map(|pointee| pointee.ty)
}

impl Taken {
    pub fn collect(generated: &Generated<'_>) -> Self {
        let mut taken = Self {
            crate_name: rustc_public::local_crate().name,
            sysroot_crates: generated
                .sysroot_crates
                .iter()
                .map(|(name, rlib)| SysrootCrate {
                    name: name.clone(),
                    rlib: rlib.clone(),
                })
                .collect(),
            ..Self::default()
        };
        // The crate's instances, and every callee with a body they reach
        // that the crate does not generate (rule 4), each read once.
        let mut known: BTreeSet<String> = generated
            .instances
            .iter()
            .map(Instance::mangled_name)
            .collect();
        let mut work: Vec<(Instance, Generation)> = generated
            .instances
            .iter()
            .map(|instance| (*instance, Generation::Generated))
            .collect();
        while let Some((instance, generation)) = work.pop() {
            for callee in taken.instance(generated, &instance, generation) {
                if known.insert(callee.mangled_name()) {
                    work.push((callee, Generation::NotGenerated));
                }
            }
        }
        for def in generated.statics {
            taken.static_def(generated.classes, *def);
        }
        taken
    }

    /// The function pointers' classes a type holds, at their offsets.
    fn classes_of(classes: &dyn Classes, ty: Ty) -> Vec<(u64, Class)> {
        let mut found = Vec::new();
        pointers(classes, ty, 0, DEPTH, &mut found);
        found
            .into_iter()
            .map(|(offset, pointer)| (offset, classes.pointer(pointer)))
            .collect()
    }

    /// What `from` holds at each place `to` holds a function pointer
    /// (`None` for a `from` that is no value of a type: an integer's
    /// address).
    fn places(classes: &dyn Classes, to: Ty, from: Option<Ty>) -> Places {
        let held = from.map_or_else(Vec::new, |from| Self::classes_of(classes, from));
        let mut retyped = Vec::new();
        for (offset, wanted) in Self::classes_of(classes, to) {
            match held.iter().find(|(at, _)| *at == offset) {
                Some((_, class)) if *class == wanted => {}
                Some((_, class)) => retyped.push((class.clone(), wanted)),
                None => return Places::Unheld,
            }
        }
        Places::Held(retyped)
    }

    /// A transmute's or a pointer cast's outcome by place.
    fn retype(
        &mut self,
        generated: &Generated<'_>,
        by: &str,
        form: Forging,
        places: Places,
        detail: String,
        span: Span,
    ) {
        match places {
            Places::Held(retyped) => {
                for (from, to) in retyped {
                    self.retypings.insert(Retyping {
                        instance: by.into(),
                        from,
                        to,
                    });
                }
            }
            Places::Unheld => self.refuse(generated, by, form, detail, span),
        }
    }

    /// The function addresses an allocation of type `ty` holds.
    fn allocation(
        &mut self,
        classes: &dyn Classes,
        form: Form,
        by: &str,
        allocation: &Allocation,
        ty: Option<Ty>,
        seen: &mut Vec<AllocId>,
    ) {
        for (offset, provenance) in &allocation.provenance.ptrs {
            let offset = *offset as u64;
            let place = ty.and_then(|ty| word_at(classes, ty, offset, DEPTH));
            self.alloc_id(classes, form, by, provenance.0, place, seen);
        }
    }

    fn alloc_id(
        &mut self,
        classes: &dyn Classes,
        form: Form,
        by: &str,
        id: AllocId,
        place: Option<Ty>,
        seen: &mut Vec<AllocId>,
    ) {
        match GlobalAlloc::from(id) {
            GlobalAlloc::Function(instance) => {
                let class = place
                    .and_then(|place| FnPointer::of(&kind(classes, place), place))
                    .map(|pointer| classes.pointer(pointer))
                    .unwrap_or_else(|| Class::Erased {
                        place: place.map_or_else(|| "unknown".into(), |place| place.to_string()),
                    });
                self.targets.insert(Target {
                    symbol: instance.mangled_name(),
                    form,
                    class,
                    by: by.into(),
                });
            }
            GlobalAlloc::VTable(..) => match classes.vtable_allocation(id) {
                Some(entries) => self.entries(Form::Vtable, by, entries),
                None => {
                    self.errors
                        .insert(format!("{by}: a vtable allocation without entries"));
                }
            },
            GlobalAlloc::Memory(allocation) => {
                // AllocId is not ordered: an instance's few allocations are
                // told apart by a list.
                if !seen.contains(&id) {
                    seen.push(id);
                    let pointee = place.and_then(|place| pointee(classes, place));
                    self.allocation(classes, form, by, &allocation, pointee, seen);
                }
            }
            // A static is collected where it is codegenerated; a type's id
            // holds no address.
            GlobalAlloc::Static(_) | GlobalAlloc::TypeId { .. } => {}
        }
    }

    fn entries(&mut self, form: Form, by: &str, entries: Vec<(Class, String)>) {
        for (class, symbol) in entries {
            self.targets.insert(Target {
                symbol,
                form,
                class,
                by: by.into(),
            });
        }
    }

    fn static_def(&mut self, classes: &dyn Classes, def: StaticDef) {
        // A foreign static (a linker's or an assembly's symbol) has no
        // initializer.
        if rustc_public::CrateItem::from(def).is_foreign_item() {
            return;
        }
        let by = format!("static {}", def.name());
        match def.eval_initializer() {
            Ok(allocation) => {
                let mut seen = Vec::new();
                self.allocation(
                    classes,
                    Form::Static,
                    &by,
                    &allocation,
                    Some(def.ty()),
                    &mut seen,
                );
            }
            Err(error) => {
                self.errors.insert(format!("{by}: {error:?}"));
            }
        }
    }

    fn constant(
        &mut self,
        classes: &dyn Classes,
        by: &str,
        constant: &MirConst,
        seen: &mut Vec<AllocId>,
    ) {
        match constant.kind() {
            ConstantKind::Allocated(allocation) => self.allocation(
                classes,
                Form::Constant,
                by,
                allocation,
                Some(constant.ty()),
                seen,
            ),
            ConstantKind::ZeroSized => {}
            other => {
                if !matches!(
                    kind(classes, constant.ty()),
                    TyKind::RigidTy(RigidTy::FnDef(..))
                ) {
                    self.errors
                        .insert(format!("{by}: an unevaluated constant {other:?}"));
                }
            }
        }
    }

    fn refuse(
        &mut self,
        generated: &Generated<'_>,
        by: &str,
        form: Forging,
        detail: String,
        span: Span,
    ) {
        self.refusals.insert(Refusal {
            instance: by.into(),
            form,
            detail,
            span: (generated.source_span)(span),
        });
    }

    /// Unions a type holds by value whose fields hold function pointers of
    /// different classes.
    fn unions(
        &mut self,
        generated: &Generated<'_>,
        by: &str,
        ty: Ty,
        span: Span,
        seen: &mut Vec<Ty>,
        depth: usize,
    ) {
        if depth == 0 || seen.contains(&ty) {
            return;
        }
        seen.push(ty);
        if let TyKind::RigidTy(RigidTy::Adt(def, args)) = kind(generated.classes, ty)
            && def.kind() == AdtKind::Union
        {
            let mut held: BTreeSet<Class> = BTreeSet::new();
            for variant in def.variants_iter() {
                for field in variant.fields() {
                    for (_, class) in Self::classes_of(generated.classes, field.ty_with_args(&args))
                    {
                        held.insert(class);
                    }
                }
            }
            if held.len() > 1 {
                self.refuse(generated, by, Forging::Union, ty.to_string(), span);
            }
        }
        for (_, field) in fields(generated.classes, ty) {
            self.unions(generated, by, field, span, seen, depth - 1);
        }
    }

    /// Read `instance`'s body, and answer its callees.
    fn instance(
        &mut self,
        generated: &Generated<'_>,
        instance: &Instance,
        generation: Generation,
    ) -> Vec<Instance> {
        let classes = generated.classes;
        let by = instance.mangled_name();
        let Some(body) = instance.body() else {
            self.bodiless.insert(Bodiless {
                symbol: by,
                kind: BodilessKind::of(instance),
            });
            return Vec::new();
        };
        self.instances.insert(Read {
            symbol: by.clone(),
            generated: generation,
        });
        let mut callees = Vec::new();
        let mut seen = Vec::new();
        let mut operands: Vec<Operand> = Vec::new();
        // Ty is not ordered: an instance's types are told apart by a list.
        let mut unions = Vec::new();
        for local in body.locals() {
            self.unions(generated, &by, local.ty, local.span, &mut unions, DEPTH);
        }
        for block in &body.blocks {
            for statement in &block.statements {
                let StatementKind::Assign(_, rvalue) = &statement.kind else {
                    continue;
                };
                match rvalue {
                    Rvalue::Cast(kind, operand, target) => {
                        operands.push(operand.clone());
                        let Ok(source) = operand.ty(body.locals()) else {
                            self.errors.insert(format!("{by}: a cast's operand type"));
                            continue;
                        };
                        self.cast(generated, &by, *kind, source, *target, statement.span);
                    }
                    Rvalue::Use(operand, ..)
                    | Rvalue::Repeat(operand, _)
                    | Rvalue::UnaryOp(_, operand) => operands.push(operand.clone()),
                    Rvalue::BinaryOp(_, left, right) | Rvalue::CheckedBinaryOp(_, left, right) => {
                        operands.push(left.clone());
                        operands.push(right.clone());
                    }
                    Rvalue::Aggregate(_, items) => operands.extend(items.iter().cloned()),
                    _ => {}
                }
            }
            match &block.terminator.kind {
                TerminatorKind::Call { func, args, .. } => {
                    operands.extend(args.iter().cloned());
                    match func.ty(body.locals()).map(|ty| (ty, kind(classes, ty))) {
                        Ok((ty, kind @ TyKind::RigidTy(RigidTy::FnPtr(..)))) => {
                            if let Some(pointer) = FnPointer::of(&kind, ty) {
                                self.calls.insert(Call {
                                    instance: by.clone(),
                                    class: classes.pointer(pointer),
                                });
                            }
                        }
                        Ok((_, TyKind::RigidTy(RigidTy::FnDef(def, args)))) => {
                            match Instance::resolve(def, &args) {
                                Ok(callee)
                                    if matches!(callee.kind, InstanceKind::Virtual { .. }) =>
                                {
                                    self.calls.insert(Call {
                                        instance: by.clone(),
                                        class: classes.method(def),
                                    });
                                }
                                // `drop_in_place` of a trait object is its
                                // vtable's drop.
                                Ok(callee) => {
                                    if let Some(object) =
                                        args.0.first().and_then(|arg| arg.ty().copied())
                                        && matches!(
                                            kind(classes, object),
                                            TyKind::RigidTy(RigidTy::Dynamic(..))
                                        )
                                        && callee == Instance::resolve_drop_in_place(object)
                                    {
                                        self.calls.insert(Call {
                                            instance: by.clone(),
                                            class: classes.drop(object),
                                        });
                                    } else if !matches!(callee.kind, InstanceKind::Intrinsic)
                                        && !callee.is_empty_shim()
                                    {
                                        self.edge(&by, callee, &mut callees);
                                    } else {
                                        // An intrinsic or an empty shim
                                        // generates no call.
                                    }
                                }
                                Err(error) => {
                                    self.errors.insert(format!("{by}: a callee {error:?}"));
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(error) => {
                            self.errors.insert(format!("{by}: a call's type {error:?}"));
                        }
                    }
                }
                TerminatorKind::Drop { place, .. } => match place.ty(body.locals()) {
                    Ok(ty)
                        if matches!(kind(classes, ty), TyKind::RigidTy(RigidTy::Dynamic(..))) =>
                    {
                        self.calls.insert(Call {
                            instance: by.clone(),
                            class: classes.drop(ty),
                        });
                    }
                    // A drop's glue is a direct call of it.
                    Ok(ty) => {
                        let glue = Instance::resolve_drop_in_place(ty);
                        if !glue.is_empty_shim() {
                            self.edge(&by, glue, &mut callees);
                        }
                    }
                    Err(error) => {
                        self.errors
                            .insert(format!("{by}: a dropped place's type {error:?}"));
                    }
                },
                _ => {}
            }
        }
        for operand in operands {
            if let Operand::Constant(constant) = operand {
                self.constant(classes, &by, &constant.const_, &mut seen);
            }
        }
        callees
    }

    /// The direct call from `caller` to `callee`.
    fn edge(&mut self, caller: &str, callee: Instance, callees: &mut Vec<Instance>) {
        self.edges.insert(Edge {
            caller: caller.into(),
            callee: callee.mangled_name(),
        });
        callees.push(callee);
    }

    fn cast(
        &mut self,
        generated: &Generated<'_>,
        by: &str,
        kind: CastKind,
        source: Ty,
        target: Ty,
        span: Span,
    ) {
        let classes = generated.classes;
        match kind {
            CastKind::PointerCoercion(PointerCoercion::ReifyFnPointer(..)) => {
                let TyKind::RigidTy(RigidTy::FnDef(def, args)) = source.kind() else {
                    self.errors
                        .insert(format!("{by}: a reification of {source}"));
                    return;
                };
                match (
                    Instance::resolve_for_fn_ptr(def, &args),
                    FnPointer::of(&self::kind(classes, target), target)
                        .map(|pointer| classes.pointer(pointer)),
                ) {
                    (Ok(instance), Some(class)) => {
                        self.targets.insert(Target {
                            symbol: instance.mangled_name(),
                            form: Form::Reify,
                            class,
                            by: by.into(),
                        });
                    }
                    (instance, class) => {
                        self.errors
                            .insert(format!("{by}: a reification {instance:?} {class:?}"));
                    }
                }
            }
            CastKind::PointerCoercion(PointerCoercion::ClosureFnPointer(..)) => {
                let TyKind::RigidTy(RigidTy::Closure(def, args)) = source.kind() else {
                    self.errors
                        .insert(format!("{by}: a closure coercion of {source}"));
                    return;
                };
                // As codegen resolves a reified closure.
                match (
                    Instance::resolve_closure(def, &args, ClosureKind::FnOnce),
                    FnPointer::of(&self::kind(classes, target), target)
                        .map(|pointer| classes.pointer(pointer)),
                ) {
                    (Ok(instance), Some(class)) => {
                        self.targets.insert(Target {
                            symbol: instance.mangled_name(),
                            form: Form::Closure,
                            class,
                            by: by.into(),
                        });
                    }
                    (instance, class) => {
                        self.errors
                            .insert(format!("{by}: a closure coercion {instance:?} {class:?}"));
                    }
                }
            }
            CastKind::PointerCoercion(PointerCoercion::Unsize) => {
                if let (Some(from), Some(to)) = (pointee(classes, source), pointee(classes, target))
                    && let Some(entries) = classes.vtable(from, to)
                {
                    self.entries(Form::Vtable, by, entries);
                }
            }
            CastKind::Transmute => {
                let places = Self::places(classes, target, Some(source));
                let detail = format!("{source} -> {target}");
                self.retype(generated, by, Forging::Transmute, places, detail, span);
            }
            CastKind::PtrToPtr | CastKind::PointerWithExposedProvenance => {
                if let Some(to) = pointee(classes, target).map(|to| element(classes, to)) {
                    let from = pointee(classes, source).map(|from| element(classes, from));
                    let places = Self::places(classes, to, from);
                    let detail = format!("{source} -> {target}");
                    self.retype(generated, by, Forging::PointerCast, places, detail, span);
                }
            }
            _ => {}
        }
    }
}

/// The sidecar beside a crate's outputs.
#[derive(Serialize)]
struct Sidecar<'a> {
    schema: u32,
    /// The crate's hash (SVH): the list of a link that holds the crate
    /// names the same, or the sidecar is not this archive's. `None` for a
    /// binary, whose list is written in its own session.
    crate_hash: Option<&'a str>,
    metadata_hash: &'a str,
    driver_id: &'a str,
    #[serde(flatten)]
    taken: &'a Taken,
}

pub fn write(
    taken: &Taken,
    crate_hash: Option<&str>,
    configuration: &crate::report::Configuration,
) -> Result<(), Box<dyn std::error::Error>> {
    let sidecar = Sidecar {
        schema: 3,
        metadata_hash: &configuration.metadata_hash,
        driver_id: &configuration.driver_id,
        crate_hash,
        taken,
    };
    std::fs::write(&configuration.taken, serde_json::to_vec(&sidecar)?)?;
    Ok(())
}

/// One crate of a link: its sidecar, or the toolchain's archive.
#[derive(Serialize)]
struct LinkedCrate<'a> {
    name: &'a str,
    /// The hash the crate's sidecar must name: `None` for the link's own
    /// crate, whose sidecar this session wrote before the list.
    hash: Option<&'a str>,
    /// The crate's taken sidecar, beside its archive: `None` for the
    /// toolchain's own crates.
    sidecar: Option<std::path::PathBuf>,
    /// The toolchain's archive: `None` for a crate with a sidecar.
    archive: Option<&'a std::path::Path>,
}

#[derive(Serialize)]
struct LinkList<'a> {
    schema: u32,
    driver_id: &'a str,
    crates: Vec<LinkedCrate<'a>>,
}

/// The list of the crates a link of this crate holds, each with its
/// sidecar (its own among them) or the toolchain's archive, written beside
/// the link's `output` (`<output>.taken-link.json`).
pub fn write_link(
    generated: &crate::bridge::Generated<'_>,
    output: &std::path::Path,
    configuration: &crate::report::Configuration,
) -> Result<(), Box<dyn std::error::Error>> {
    let local = rustc_public::local_crate().name;
    let mut crates = vec![LinkedCrate {
        name: &local,
        hash: None,
        sidecar: Some(configuration.taken.clone()),
        archive: None,
    }];
    for linked in generated.linked {
        let (sidecar, archive) = if linked.sysroot {
            (None, Some(linked.rlib.as_path()))
        } else {
            // `lib<crate><extra>.rlib` has `<crate><extra>.taken.json`.
            let stem = linked
                .rlib
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.strip_prefix("lib"))
                .ok_or_else(|| format!("{}: no Rust library's name", linked.rlib.display()))?;
            (
                Some(linked.rlib.with_file_name(format!("{stem}.taken.json"))),
                None,
            )
        };
        crates.push(LinkedCrate {
            name: &linked.name,
            hash: Some(&linked.hash),
            sidecar,
            archive,
        });
    }
    let list = LinkList {
        schema: 1,
        driver_id: &configuration.driver_id,
        crates,
    };
    std::fs::write(link_path(output), serde_json::to_vec(&list)?)?;
    Ok(())
}

/// The list of the link whose output is `output`.
fn link_path(output: &std::path::Path) -> std::path::PathBuf {
    let mut path = output.as_os_str().to_owned();
    path.push(".taken-link.json");
    path.into()
}

/// Remove the list an earlier session wrote beside `output`, if any.
pub fn remove_link(output: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_file(link_path(output)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
