//! A bounded RV32 address region. No tool discovery or I/O.
use crate::*;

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
    pub fn contains(&self, start: u64, length: u64) -> bool {
        start >= u64::from(self.start)
            && start
                .checked_add(length)
                .zip(self.end())
                .is_some_and(|(end, limit)| end <= limit)
    }
}
