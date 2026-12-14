//! Blobray's canonical-record contract over the shared structural index.
use oer_tools_analysis_riscv_model::*;
use std::ops::Deref;

/// Construction guarantees the earlier-expression DAG that Blobray's
/// expression evaluators require. Index storage and lookup belong to model.
pub struct Facts<'a, S>(FunctionIndex<'a, S>);

impl<'a, S> Facts<'a, S> {
    pub fn new(records: &'a [FunctionRecord], c: &mut Work) -> Result<Self> {
        FunctionIndex::new(records, RecordPolicy::Canonical, c).map(Self)
    }
}
impl<'a, S> Deref for Facts<'a, S> {
    type Target = FunctionIndex<'a, S>;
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
            matches!(Facts::<oer_tools_analysis_riscv_decode::Section>::new(&records, &mut Work::new(u64::MAX)), Err(e) if e.code == ErrorCode::Invariant)
        );
        assert!(
            matches!(Facts::<oer_tools_analysis_riscv_decode::Section>::new(&[], &mut crate::exhausted()), Err(e) if e.code == ErrorCode::ResourceLimited)
        );
    }
}
