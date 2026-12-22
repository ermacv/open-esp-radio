//! A bounded RV32 address region. No tool discovery or I/O.
use crate::*;
use oer_portable_values_address_space::Offset;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageRegion {
    pub start: u32,
    pub length: u64,
}
impl ImageRegion {
    pub fn end(&self) -> Option<u64> {
        u64::from(self.start)
            .checked_add(self.length)
            .filter(|end| *end <= 1u64 << 32)
    }
    pub fn contains(&self, start: u64, length: Offset) -> bool {
        start >= u64::from(self.start)
            && start
                .checked_add(u64::from(length.get()))
                .zip(self.end())
                .is_some_and(|(end, limit)| end <= limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_contains_an_extent_that_ends_within_it() {
        let region = ImageRegion {
            start: 0x100,
            length: 0x100,
        };
        assert!(region.contains(0x100, Offset::new(0x100)));
        assert!(region.contains(0x180, Offset::new(0)));
        assert!(!region.contains(0x101, Offset::new(0x100)));
        assert!(!region.contains(0xff, Offset::new(1)));
        // The last region of the space ends at 2^32 and holds its last byte.
        let last = ImageRegion {
            start: 0xffff_ff00,
            length: 0x100,
        };
        assert!(last.contains(0xffff_ff00, Offset::new(0x100)));
        assert!(!last.contains(0xffff_ff01, Offset::new(0x100)));
    }
}
