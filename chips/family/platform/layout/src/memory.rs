//! The address map of a staged boot.
//!
//! Each chip's layout crate (`chips/<chip>/platform/layout`) generates its [`Layout`]
//! from the chip facts (`oer-tools-chip-facts`); sizes describe the module's
//! fitted memories and the staged-boot contract, not universal chip
//! capabilities.

/// A contiguous address range whose exclusive end fits in a `u32`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Region {
    origin: u32,
    length: u32,
}

impl Region {
    /// Admit a range without address wraparound. Empty ranges are valid.
    /// Fixed maps check admission in a const initializer.
    ///
    /// ```compile_fail,E0080
    /// use oer_chips_family_platform_layout::Region;
    /// const INVALID: Region = Region::new(u32::MAX, 1).expect("region fits");
    /// ```
    pub const fn new(origin: u32, length: u32) -> Option<Self> {
        match origin.checked_add(length) {
            Some(_) => Some(Self { origin, length }),
            None => None,
        }
    }

    pub const fn origin(self) -> u32 {
        self.origin
    }

    pub const fn length(self) -> u32 {
        self.length
    }

    /// First address past the region.
    pub const fn end(self) -> u32 {
        self.origin + self.length
    }

    /// The remainder of this region after its first `offset` bytes.
    /// Returns `None` when `offset` lies beyond the region.
    ///
    /// ```compile_fail,E0080
    /// use oer_chips_family_platform_layout::Region;
    /// const REGION: Region = Region::new(0x100, 0x100).expect("region fits");
    /// const INVALID: Region = REGION.after(0x101).expect("subregion fits");
    /// ```
    pub const fn after(self, offset: u32) -> Option<Self> {
        if offset > self.length {
            return None;
        }
        Some(Self {
            origin: self.origin + offset,
            length: self.length - offset,
        })
    }

    /// The first `length` bytes of this region.
    /// Returns `None` when `length` exceeds this region's length.
    ///
    /// ```compile_fail,E0080
    /// use oer_chips_family_platform_layout::Region;
    /// const REGION: Region = Region::new(0x100, 0x100).expect("region fits");
    /// const INVALID: Region = REGION.first(0x101).expect("subregion fits");
    /// ```
    pub const fn first(self, length: u32) -> Option<Self> {
        if length > self.length {
            return None;
        }
        Some(Self {
            origin: self.origin,
            length,
        })
    }

    /// Whether `start..end` is a (possibly empty) range inside this region.
    pub const fn contains_range(self, start: u64, end: u64) -> bool {
        start >= self.origin as u64 && end >= start && end <= self.end() as u64
    }

    /// Whether `inner` lies inside this region.
    pub const fn contains(self, inner: Region) -> bool {
        self.contains_range(inner.origin as u64, inner.end() as u64)
    }
}

/// What the shared linker scripts align to, each value its owner's fact
/// (`[staged]` and `[interrupts]` of the family's facts, with their
/// `SOURCE:`). Only the links read it: no image holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkAlignments {
    /// The entries' copy and zero loops' step: a span they copy or zero,
    /// and its load image, start and end on it.
    pub entry_loop_step_bytes: u32,
    /// The start of a segment the second-stage loader loads.
    pub image_segment_bytes: u32,
    /// The stack pointer's alignment at a call: a stack's top lies on it,
    /// and an image's stack size is a multiple of it.
    pub stack_bytes: u32,
    /// The vector table's base (`mtvt`).
    pub vector_table_bytes: u32,
    /// The page of the flash timing sweep, on which the bootstrap's tuning
    /// span starts.
    pub flash_tuning_page_bytes: u32,
}

/// One chip's staged-boot address map and stack sizes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Layout {
    /// The internal SRAM stage two owns: all of it, the ROM's reserves
    /// included, as stage two calls no ROM function.
    pub sram: Region,
    /// The internal SRAM the bootstrap links in (ESP-IDF's
    /// `SRAM_START..SRAM_SEG_END`), below what the ROM and the boot chain keep
    /// until stage two starts; the bootstrap's stack ends at its top.
    pub bootstrap_sram: Region,
    /// Start of the second-stage loader's `iram_loader_seg`. The loader runs
    /// from here while it loads the bootstrap image, so every segment of that
    /// image it loads must end below this address; memory it does not load
    /// (BSS, the stack and everything stage two copies) may overlap it.
    pub second_stage_loader_start: u32,
    /// The Flash XIP window the bootstrap's text and read-only data are
    /// mapped in.
    pub flash_xip: Region,
    /// The cached external RAM aperture of the fitted PSRAM, where the
    /// bootstrap maps it.
    pub psram: Region,
    /// PSRAM page the bootstrap probes before it copies stage two; stage two
    /// starts after it.
    pub bootstrap_psram_bytes: u32,
    /// The MMU page that maps flash and PSRAM: stage two's payload fills at
    /// least one, and the bootstrap's flash text starts on one.
    pub mmu_page_bytes: u32,
    /// Bytes of the ESP image's headers preceding the bootstrap's
    /// flash-mapped text in its first MMU page.
    pub image_segment_header_bytes: u32,
    /// Memory that no reset entry initializes, which keeps the panic record
    /// across a reset (`.retained.records`).
    pub retained: Region,
    /// Bytes at the end of [`Self::retained`] that ESP-IDF's bootloader and
    /// RTC timer keep.
    pub retained_reserved_tail: u32,
    /// The boot's stage word ([`crate::boot_stage`]): the last word of
    /// [`Self::retained`] below its reserved tail, from the chip's facts.
    /// The bootstrap and the runtime place their one cell of it here, and
    /// the runtime's other retained records end below it.
    pub boot_stage_word: u32,
    /// What the first, analysis-only link places for every used task stack:
    /// a placeholder of the stack policy, no limit. The image linker sizes
    /// each stack in the second link from its bound or the image's declared
    /// size.
    pub analysis_stack_bytes: u32,
    /// The region the task stacks lie in (the chip's `[memory] stacks`),
    /// which limits a task stack's allocation.
    pub stacks: Region,
    /// What the first, analysis-only link places for every used interrupt
    /// stack: a placeholder of the stack policy, no limit. The image linker
    /// sizes each stack in the second link from its bound or the image's
    /// declared size.
    pub analysis_isr_stack_bytes: u32,
    /// The complete hart geometry, derived from the chip's facts.
    pub harts: u32,
    /// The hart that performs primary initialization.
    pub boot_hart: u32,
    /// The Flash span the bootstrap keeps cold for its Flash timing tuning;
    /// zero on a chip whose bootstrap does not tune Flash.
    pub flash_tuning_reference_bytes: u32,
    /// The ROM symbol script of the chip's `linker` directory the images link
    /// with, such as `rom/esp32s31-eco0.x` (`[rom] linker-script`).
    pub rom_script: &'static str,
    /// The bootstrap's Flash-mapped text: [`Self::flash_xip`] after the ESP
    /// image segment header, computed by the facts' tool
    /// (`oer-tools-chip-render`'s `StagedLayout`).
    pub bootstrap_flash_text: Region,
    /// Stage two's PSRAM: [`Self::psram`] after the bootstrap's probe page,
    /// computed by the facts' tool.
    pub runtime_psram: Region,
}

/// `derived` is `rendered`.
const fn same(derived: Option<Region>, rendered: Region) -> bool {
    match derived {
        Some(region) => region.origin == rendered.origin && region.length == rendered.length,
        None => false,
    }
}

impl Layout {
    /// The first part of the layout's contract it breaks, or none: each
    /// rendered derived region is the one its memory gives, the loader lies in SRAM, the
    /// interrupt stacks lie below every task stack (the trap entries tell the
    /// interrupt stack from a task stack by address) and the pages are pages.
    /// A chip's generated layout refuses to build on a fault, in a `const`
    /// item.
    pub const fn fault(&self) -> Option<LayoutFault> {
        let fault = if !same(
            self.flash_xip.after(self.image_segment_header_bytes),
            self.bootstrap_flash_text,
        ) {
            LayoutFault::BootstrapFlashText
        } else if !same(
            self.psram.after(self.bootstrap_psram_bytes),
            self.runtime_psram,
        ) {
            LayoutFault::RuntimePsram
        } else if !self.mmu_page_bytes.is_power_of_two() {
            LayoutFault::PageSize
        } else if !self
            .bootstrap_psram_bytes
            .is_multiple_of(self.mmu_page_bytes)
        {
            LayoutFault::BootstrapPsramPages
        } else if self.image_segment_header_bytes >= self.mmu_page_bytes {
            LayoutFault::SegmentHeader
        } else if !self.sram.contains(self.bootstrap_sram) {
            LayoutFault::BootstrapSram
        } else if !self.bootstrap_sram.contains_range(
            self.second_stage_loader_start as u64,
            self.bootstrap_sram.end() as u64,
        ) {
            LayoutFault::Loader
        } else if self.sram.end() > self.psram.origin {
            LayoutFault::SramAbovePsram
        } else if self.harts == 0 || self.boot_hart >= self.harts {
            LayoutFault::Harts
        } else if self.retained_reserved_tail > self.retained.length {
            LayoutFault::RetainedTail
        } else if !self.boot_stage_word.is_multiple_of(4)
            || !self
                .retained
                .contains_range(self.boot_stage_word as u64, self.boot_stage_word as u64 + 4)
            || self.boot_stage_word as u64 + 4
                > self.retained.end() as u64 - self.retained_reserved_tail as u64
        {
            LayoutFault::BootStageWord
        // Per-hart guards belong to chip.toml and are checked by the image
        // linker; this chip-neutral layout only constrains the placeholder.
        } else if self.analysis_isr_stack_bytes < 16
            || !self.analysis_isr_stack_bytes.is_multiple_of(16)
        {
            LayoutFault::AnalysisIsrStack
        } else if self.analysis_stack_bytes < 16 || !self.analysis_stack_bytes.is_multiple_of(16) {
            LayoutFault::AnalysisMainStack
        } else {
            return None;
        };
        Some(fault)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_containment_rejects_inverted_and_overhanging_ranges() {
        const REGION: Region = Region::new(0x100, 0x100).expect("region fits");
        let region = REGION;
        assert!(region.contains_range(0x100, 0x100));
        assert!(region.contains_range(0x100, 0x200));
        assert!(!region.contains_range(0x180, 0x170));
        assert!(!region.contains_range(0x180, 0x201));
        assert!(!region.contains_range(0xff, 0x100));
    }

    #[test]
    fn checked_geometry_preserves_bounds_and_admits_empty_edges() {
        const REGION: Region = Region::new(u32::MAX - 16, 16).expect("region fits");
        const FIRST: Region = REGION.first(8).expect("prefix fits");
        const AFTER: Region = REGION.after(8).expect("suffix fits");
        assert_eq!(
            (REGION.origin(), REGION.length(), REGION.end()),
            (u32::MAX - 16, 16, u32::MAX)
        );
        assert_eq!(FIRST.end(), AFTER.origin());
        assert!(REGION.contains(FIRST) && REGION.contains(AFTER));
        assert_eq!(REGION.first(17), None);
        assert_eq!(REGION.after(17), None);
        assert_eq!(Region::new(u32::MAX, 1), None);
        assert_eq!(Region::new(1, u32::MAX), None);
        assert_eq!(
            REGION.first(0).expect("empty prefix").end(),
            REGION.origin()
        );
        assert_eq!(REGION.after(16), Region::new(u32::MAX, 0));
    }
}

/// A part of the layout's contract a [`Layout`] breaks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutFault {
    /// The bootstrap's flash text is not its flash after the segment header.
    BootstrapFlashText,
    /// Stage two's PSRAM is not the PSRAM after the bootstrap's probe page.
    RuntimePsram,
    /// The MMU page is not a power of two.
    PageSize,
    /// The bootstrap's PSRAM is not a whole number of pages.
    BootstrapPsramPages,
    /// An image segment's header does not fit a page.
    SegmentHeader,
    /// The bootstrap's SRAM is outside the SRAM.
    BootstrapSram,
    /// The second-stage loader is outside the bootstrap's SRAM.
    Loader,
    /// The SRAM ends above the PSRAM's start.
    SramAbovePsram,
    /// No harts, or the boot hart is not one of them.
    Harts,
    /// The retained memory's reserved tail is longer than the memory.
    RetainedTail,
    /// The boot's stage word is not an aligned word of the retained memory
    /// below its reserved tail.
    BootStageWord,
    /// The analysis placeholder of an interrupt stack is not 16-byte sized.
    AnalysisIsrStack,
    /// The analysis placeholder of a task stack is not 16-byte sized.
    AnalysisMainStack,
}

impl LayoutFault {
    /// What the fault breaks, for the generated layout's refusal.
    pub const fn message(self) -> &'static str {
        match self {
            Self::BootstrapFlashText => {
                "the bootstrap's flash text is not its flash after the segment header"
            }
            Self::RuntimePsram => "stage two's PSRAM is not the PSRAM after the bootstrap's page",
            Self::PageSize => "the MMU page is not a power of two",
            Self::BootstrapPsramPages => "the bootstrap's PSRAM is not whole pages",
            Self::SegmentHeader => "an image segment's header does not fit a page",
            Self::BootstrapSram => "the bootstrap's SRAM is outside the SRAM",
            Self::Loader => "the second-stage loader is outside the bootstrap's SRAM",
            Self::SramAbovePsram => "the SRAM ends above the PSRAM",
            Self::Harts => "the boot hart is not one of the harts",
            Self::RetainedTail => "the retained memory's reserved tail is too long",
            Self::BootStageWord => {
                "the boot's stage word is not an aligned word of the retained memory below its tail"
            }
            Self::AnalysisIsrStack => "the interrupt-stack placeholder is not 16-byte sized",
            Self::AnalysisMainStack => "the stack placeholder is not 16-byte sized",
        }
    }
}
