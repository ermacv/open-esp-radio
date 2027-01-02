//! What the toolchain test of the strict placement (`tests/strict_link.rs`)
//! needs of the crate and the crate does not publish: the selection of the
//! input sections that move a strict function into SRAM, the inspection
//! of the link's inputs it selects from, the placement the interrupt
//! check gives two handlers of one level, and the sizes read back from the
//! second link. Behind the `test-support` feature, which only this
//! package's own dev-dependency on itself enables; no production crate
//! enables it.

use std::ffi::OsString;

use oer_build_image_stack::Function;

use crate::interrupts::CodePlacement;
use crate::linker::strict::Placement;

/// A function to move into SRAM: its name, the symbols that define it and
/// its size.
pub struct Requested {
    pub name: String,
    pub symbols: Vec<String>,
    pub size: oer_portable_values_address_space::Offset,
}

/// One input section of the link's inputs, as the selection reads it.
pub struct InputSection(crate::linker::strict::InputSection);

/// The input sections of the link `arguments` name, read in `fs`, each
/// object held against the harts' ISA `isa`.
pub fn inspect_inputs(
    fs: &dyn oer_host_os_files::FileSystem,
    arguments: &[OsString],
    isa: &str,
) -> Result<Vec<InputSection>, String> {
    let harts = crate::linker::Harts::read(isa)?;
    Ok(crate::linker::inspect_inputs(fs, arguments, &[], harts)?
        .sections
        .into_iter()
        .map(InputSection)
        .collect())
}

/// The data input sections of the link `arguments` name, read in `fs`,
/// each object held against the harts' ISA `isa`.
pub fn inspect_data(
    fs: &dyn oer_host_os_files::FileSystem,
    arguments: &[OsString],
    isa: &str,
) -> Result<Vec<InputSection>, String> {
    let harts = crate::linker::Harts::read(isa)?;
    Ok(crate::linker::inspect_inputs(fs, arguments, &[], harts)?
        .data
        .into_iter()
        .map(InputSection)
        .collect())
}

/// The placement of the data `sections` hold at each address of `reached`
/// (with the function that reaches it) in the linked `elf`.
pub fn select_data(
    reached: &[(u64, &str)],
    elf: &[u8],
    sections: &[InputSection],
) -> crate::Result<Placement> {
    use crate::linker::strict::data;
    let reached = reached
        .iter()
        .map(|&(address, function)| {
            Ok(data::Reached {
                address: oer_portable_values_address_space::Address::of_field(
                    "reached address",
                    address,
                )?,
                functions: [function.to_owned()].into(),
            })
        })
        .collect::<crate::Result<Vec<_>>>()?;
    let sections: Vec<_> = sections.iter().map(|section| section.0.clone()).collect();
    let selection = data::select(&reached, &data::linked_symbols(elf)?, &sections)?;
    Ok(Placement {
        objects: selection.objects,
        unplaced: selection.unplaced,
        ..Placement::default()
    })
}

/// The placement of `requested` from `sections` within `free` bytes of
/// SRAM.
pub fn select(
    requested: &[Requested],
    sections: &[InputSection],
    free: u64,
) -> crate::Result<Placement> {
    let requested: Vec<_> = requested
        .iter()
        .map(|function| crate::linker::strict::Requested {
            name: function.name.clone(),
            path: None,
            symbols: function.symbols.clone(),
            size: function.size,
        })
        .collect();
    let sections: Vec<_> = sections.iter().map(|section| section.0.clone()).collect();
    Placement::select(&requested, &sections, free)
}

/// `placement`'s functions with their sizes in the linked `elf`.
pub fn final_sizes(placement: &mut Placement, elf: &[u8]) -> crate::Result<()> {
    placement.final_sizes(elf)
}

/// The interrupt check's code placement for two handlers at one level, the
/// first with the worst stack bound.
pub fn same_level_handler_placement(handlers: [Function; 2]) -> CodePlacement {
    crate::interrupts::fixture::same_level_handler_placement(handlers)
}

/// A linked fixture, whose marked functions must run without the cache, as the image linker
/// reads it, beside the chip's memory.
pub struct UncachedFixture {
    image: crate::stack::Image,
    memory: oer_build_chip_facts::Memory,
}

impl UncachedFixture {
    /// Of the linked `elf`, by the memory of the tracked chip `chip`.
    pub fn of(elf: Vec<u8>, chip: &str) -> crate::Result<Self> {
        let (facts, _) = oer_build_chip_facts::tracked::facts(chip)?;
        Ok(Self {
            image: crate::stack::Image::new(
                elf,
                &[],
                None,
                &oer_build_image_stack::taken::Fact::default(),
                &[],
            )?,
            memory: facts.memory.ok_or("the chip has a memory map")?,
        })
    }

    /// What the second link places of the input sections `code` and `data`.
    pub fn place(
        &self,
        code: &[InputSection],
        data: &[InputSection],
        free: u64,
    ) -> crate::Result<Placement> {
        use crate::linker::strict;
        let inner = |sections: &[InputSection]| -> Vec<_> {
            sections.iter().map(|section| section.0.clone()).collect()
        };
        let uncached = crate::uncached::Uncached::of(&self.image)?;
        let marked = uncached.cached_code(&self.image, &self.memory);
        let requested = strict::uncached_code(
            &self.image,
            &uncached,
            &marked,
            &std::collections::BTreeMap::new(),
        )?;
        let mut placement = Placement::select(&requested, &inner(code), free)?;
        placement.add_objects(strict::uncached_tables(
            &self.image,
            &uncached,
            &self.memory,
            &inner(data),
        )?);
        Ok(placement)
    }

    /// Whether what the marked functions reach has left the cached memory.
    pub fn check(&self) -> crate::Result<()> {
        crate::linker::strict::left_cached(&self.image, &self.memory)
    }

    /// The report's part, `placement` linked.
    pub fn report(
        &self,
        placement: &Placement,
    ) -> crate::Result<Vec<oer_build_image_report::sram_reach::UncachedRoot>> {
        crate::uncached::part(&self.image, &placement.linked())
    }
}
