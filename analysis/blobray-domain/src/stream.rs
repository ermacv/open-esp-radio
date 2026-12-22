//! Narrow streaming ports. Computing code receives bytes, never origin paths.
use crate::*;

pub fn read_scratch(source: &dyn ByteSource, control: &mut Work) -> Result<Vec<u8>> {
    let length = usize::try_from(source.len()).map_err(|_| {
        Error::new(
            ErrorCode::ResourceLimited,
            "payload length exceeds host address space",
        )
    })?;
    let mut bytes = vec![0; length];
    source.read_at(0, &mut bytes, control)?;
    Ok(bytes)
}

/// A synchronous consumer must finish using each borrowed record before return.
/// Retaining a clone requires the consumer's own admitted memory capacity.
pub trait ElfSink {
    fn section(&mut self, record: &SectionRecord, control: &mut Work) -> Result<()>;
    fn symbol(&mut self, record: &SymbolRecord, control: &mut Work) -> Result<()>;
    fn diagnostic(&mut self, record: &Diagnostic, control: &mut Work) -> Result<()>;
}

impl ElfSink for () {
    fn section(&mut self, _: &SectionRecord, _: &mut Work) -> Result<()> {
        Ok(())
    }
    fn symbol(&mut self, _: &SymbolRecord, _: &mut Work) -> Result<()> {
        Ok(())
    }
    fn diagnostic(&mut self, _: &Diagnostic, _: &mut Work) -> Result<()> {
        Ok(())
    }
}
