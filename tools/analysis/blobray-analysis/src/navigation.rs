//! Blobray's canonical-record contract over the shared structural index.
use oer_tools_analysis_riscv_model::*;
use std::ops::Deref;

/// Construction guarantees the earlier-expression DAG that Blobray's
/// expression evaluators require. Index storage and lookup belong to model.
pub struct Facts<'a>(FunctionIndex<'a>);

impl<'a> Facts<'a> {
    pub fn new(records: &'a [FunctionRecord], c: &mut dyn RunControl) -> Result<Self> {
        FunctionIndex::new(records, RecordPolicy::Canonical, c).map(Self)
    }
}
impl<'a> Deref for Facts<'a> {
    type Target = FunctionIndex<'a>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blobray_requires_canonical_records_before_interpretation() {
        let records = [FunctionRecord::Expression {
            id: 5,
            offset: 0,
            expression: Expression::EntryRegister { register: 10 },
        }];
        assert!(
            matches!(Facts::new(&records, &mut || Ok(())), Err(e) if e.code == ErrorCode::Invariant)
        );
        assert!(
            matches!(Facts::new(&[], &mut || Err(Error::new(ErrorCode::ResourceLimited, "stop"))), Err(e) if e.code == ErrorCode::ResourceLimited)
        );
    }
}
