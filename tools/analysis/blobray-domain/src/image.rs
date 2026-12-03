//! The code and data regions of an image layout. No tool discovery or I/O.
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
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageLayout {
    pub code: ImageRegion,
    pub data: ImageRegion,
}
impl ImageLayout {
    pub fn validate(&self) -> Result<()> {
        for region in [self.code, self.data] {
            if region.length == 0 || region.start % 4096 != 0 || region.end().is_none() {
                return Err(Error::new(
                    ErrorCode::InvalidRequest,
                    "image regions must be nonempty, page-aligned and within RV32",
                ));
            }
        }
        if u64::from(self.code.start) < self.data.end().unwrap()
            && u64::from(self.data.start) < self.code.end().unwrap()
        {
            return Err(Error::new(
                ErrorCode::InvalidRequest,
                "image regions overlap",
            ));
        }
        Ok(())
    }
}
