//! The image's one `RawWakerVTable`, the executor's: the census of vtables.
//! Its functions are what a waker call reaches, and an executor's waker
//! needs its task poll boundaries ([`crate::task_poll_resolutions`]).
//! Every `Waker` carries a `&'static RawWakerVTable`:
//! `Waker::from_raw` and `Waker::new` (both unsafe) take one, `Waker::noop`
//! carries `core`'s own and `Clone` copies the one a clone function returns.
//! A `RawWakerVTable` is four function pointers; the first, the clone
//! function, returns `core::task::wake::RawWaker`. The census finds the
//! image's vtables twice over:
//!
//! - By type. A function the DWARF says returns `RawWaker` (through
//!   `DW_AT_abstract_origin` and `DW_AT_specification` too) is a clone
//!   function. Every use of its address the link kept (`--emit-relocs`), in
//!   code or in data of any section, writable or not, must be the first word
//!   of four relocated function pointers in data whose other three the DWARF
//!   gives no return type: a vtable, wherever in data it lies.
//! - By layout. Four relocated function pointers in a row in data (an
//!   allocated section neither executable nor empty) whose first function's
//!   return the DWARF does not state ([`Returned::Unknown`]: a library built
//!   with line tables only, such as the precompiled `core`, or code without
//!   DWARF) are a vtable when that
//!   function's code takes the table's address, as a clone function of a
//!   static vtable does. Any other such row fails the census.
//!
//! Every static the DWARF types as or containing a `RawWakerVTable`, in
//! `.bss` too, must hold a vtable found so; a static the link discarded lies
//! in no allocated section and holds none. A clone function's address taken
//! anywhere else (code that could build a vtable at run time, a lone
//! pointer, an unrelocatable use), a row the census cannot classify, or a
//! typed vtable the layout does not show fails the analysis with
//! `Integrity`, and so does a second vtable: every waker carries the
//! executor's.
//!
//! The census rests on what it reads being whole:
//! - the DWARF: a function the DWARF gives no return type is found only
//!   where its address heads four function pointers in data, so a vtable
//!   built at run time from such a function (its address taken by code), or
//!   one inside an executable section (where trap vector tables lie), is not
//!   found;
//! - the relocations: `--emit-relocs` keeps every one the link resolved, each
//!   `HI20`/`LO12` pair the linker's relaxation rewrote included;
//! - memory safety: unsafe code, the image's and its dependencies', does not
//!   forge a `RawWakerVTable` or write the vtable pointer inside a waker by
//!   other means than the constructors above.
use crate::Analysis;
use crate::cha::TypeFacts;
use crate::dwarf::{Dwarf, Returned};
use oer_tools_analysis_riscv_decode::{Address, Image, Offset};
use oer_tools_analysis_riscv_model::{Error, ErrorCode, Result, Work};
use oer_tools_analysis_riscv_program::facts::ImageFacts;
use oer_tools_analysis_riscv_program::facts::addresses::TargetValue;
use oer_tools_analysis_riscv_program::rv32::Role;
use std::collections::{BTreeMap, BTreeSet};

const RAW_WAKER: &str = "core::task::wake::RawWaker";
const RAW_WAKER_VTABLE: &str = "RawWakerVTable";

fn unclassified(message: String) -> Error {
    Error::new(
        ErrorCode::Integrity,
        format!("{message}: the waker vtable census cannot classify it"),
    )
}

/// The vtables the census has counted: at most one.
#[derive(Default)]
struct Census {
    found: Option<(Address<Image>, [Address<Image>; 4])>,
}

impl Census {
    fn count(&mut self, address: Address<Image>, slots: [Address<Image>; 4]) -> Result<()> {
        match self.found {
            Some((first, _)) if first != address => Err(Error::new(
                ErrorCode::Integrity,
                format!(
                    "the image has two waker vtables, at {first:#010x} and at {address:#010x} \
                     (clone {:#010x}): every waker must carry the executor's vtable",
                    slots[0]
                ),
            )),
            _ => {
                self.found = Some((address, slots));
                Ok(())
            }
        }
    }
}

/// The one `RawWakerVTable` of `image` by the complete census, its four
/// functions by slot, or `None` when the image has none. Anything the census
/// cannot classify and a second vtable are [`ErrorCode::Integrity`] errors.
pub fn waker_vtable(
    image: &ImageFacts<'_>,
    dwarf: &Dwarf,
    types: &TypeFacts,
    analysis: &Analysis,
    control: &mut Work,
) -> Result<Option<[Address<Image>; 4]>> {
    // Every relocated word of allocated data that names a function's entry:
    // its address and the function.
    let mut rows = BTreeMap::new();
    for (site, target) in image.words() {
        control.checkpoint(1)?;
        // The word's low bit cleared: the function it names.
        let function = Address::new(target.get() & !1);
        if analysis.functions.contains_key(&function) {
            rows.insert(site, function);
        }
    }
    // The four functions of the row of relocated words at `address`.
    let row = |address: Address<Image>| -> Option<[Address<Image>; 4]> {
        if !address.get().is_multiple_of(4) {
            return None;
        }
        let mut slots = [address; 4];
        let mut at = Some(address);
        for slot in &mut slots {
            let here = at?;
            *slot = rows.get(&here).copied()?;
            at = here.checked_add(Offset::WORD);
        }
        Some(slots)
    };
    let mut census = Census::default();
    for address_use in image.address_uses() {
        control.checkpoint(1)?;
        // A PC-relative low names its `auipc`'s label, which a clone
        // function may begin with; its high names the target.
        if address_use.role == Role::PcRelativeLow {
            continue;
        }
        let site = address_use.relocation.at;
        let target = match address_use.value {
            TargetValue::Unsupported => {
                return Err(unclassified(format!(
                    "the relocation at {site:#010x} names no address, perhaps a waker clone \
                     function's"
                )));
            }
            value => value.canonical().map(Address::new),
        };
        let Some(target) = target.filter(|&target| {
            analysis.functions.contains_key(&target)
                && dwarf.returned(target) == Returned::Type(RAW_WAKER)
        }) else {
            continue;
        };
        let vtable = (address_use.role == Role::Word)
            .then(|| Address::of_field("relocation offset", site).ok())
            .flatten()
            .and_then(|address| Some((address, row(address)?)))
            // The other three return nothing.
            .filter(|(_, slots)| {
                slots[1..]
                    .iter()
                    .all(|&slot| !matches!(dwarf.returned(slot), Returned::Type(_)))
            });
        let Some((address, slots)) = vtable else {
            return Err(unclassified(format!(
                "the address of the waker clone function {target:#010x} is taken at \
                 {site:#010x} outside a waker vtable"
            )));
        };
        census.count(address, slots)?;
    }
    // Rows whose first function the DWARF does not type, by the address of
    // the row and its first function.
    let mut untyped = BTreeMap::new();
    for &address in rows.keys() {
        control.checkpoint(1)?;
        if let Some(slots) = row(address)
            && dwarf.returned(slots[0]) == Returned::Unknown
        {
            untyped.insert(address, slots);
        }
    }
    // Those whose first function takes the row's address.
    let mut referenced = BTreeSet::new();
    if !untyped.is_empty() {
        for address_use in image.address_uses() {
            control.checkpoint(1)?;
            if address_use.role == Role::PcRelativeLow {
                continue;
            }
            let Some(target) = address_use.value.canonical().map(Address::new) else {
                continue;
            };
            let Some(slots) = untyped.get(&target) else {
                continue;
            };
            // Every row holds functions of the analysis.
            let Some(facts) = analysis.functions.get(&slots[0]) else {
                continue;
            };
            let function = &facts.function;
            let start = u64::from(function.address.get());
            if (start..start + u64::from(function.size.get())).contains(&address_use.relocation.at)
            {
                referenced.insert(target);
            }
        }
    }
    for (&address, &slots) in &untyped {
        control.checkpoint(1)?;
        if !referenced.contains(&address) {
            return Err(unclassified(format!(
                "four function pointers at {address:#010x} begin with {:#010x}, whose return \
                 the DWARF does not state and whose code does not take their address",
                slots[0]
            )));
        }
        census.count(address, slots)?;
    }
    for address in types.static_objects(RAW_WAKER_VTABLE, control)? {
        control.checkpoint(1)?;
        // The link discarded a static outside every allocated section (its
        // DWARF location is a tombstone): it has no storage a waker reaches.
        let stored = image
            .file()
            .sections()
            .any(|section| section.allocated && section.contains(u64::from(address.get())));
        if stored && census.found.is_none_or(|(vtable, _)| vtable != address) {
            return Err(unclassified(format!(
                "a static `RawWakerVTable` at {address:#010x} holds no waker vtable the \
                 relocations show"
            )));
        }
    }
    Ok(census.found.map(|(_, vtable)| vtable))
}
