//! Section-scoped normalization. ISA owns pairing; consumers use bounded indexes.
use oer_analysis_riscv_model::*;
use oer_portable_values_address_space::Offset;
use std::ops::Deref;

/// A reference's place in one function's prepared references: made only by
/// the table it indexes, so every read of it lies inside that table.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ReferenceIndex(usize);

#[cfg(test)]
impl ReferenceIndex {
    /// The place `place`, for a test's values.
    pub(crate) const fn at(place: usize) -> Self {
        Self(place)
    }
}

pub struct PreparedReferences {
    raw: Vec<FunctionRelocation>,
    normalized: Vec<NormalizedReference>,
    symbols: Vec<Option<ReferenceIndex>>,
    pairs: Vec<Option<ReferenceIndex>>,
}
fn vector<T>(count: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(count).map_err(|_| {
        Error::new(
            ErrorCode::ResourceLimited,
            "reference index allocation refused",
        )
    })?;
    Ok(v)
}
impl PreparedReferences {
    pub fn empty() -> Self {
        Self {
            raw: Vec::new(),
            normalized: Vec::new(),
            symbols: Vec::new(),
            pairs: Vec::new(),
        }
    }
    pub fn new(
        raw: &[FunctionRelocation],
        section: u32,
        decoder: &dyn FunctionDecoder,
        c: &mut Work,
    ) -> Result<Self> {
        // INVARIANT: the object preparation sorts each section's relocations
        // by offset (`blobray-artifacts` `function.rs`). Removed by a sorted
        // relocation slice type that sort issues.
        if raw.windows(2).any(|w| w[0].offset > w[1].offset) {
            return Err(Error::new(
                ErrorCode::Invariant,
                "relocation table is not sorted by offset",
            ));
        }
        let n = raw.len();
        let mut symbols = vector(n)?;
        let mut physical = vector(n)?;
        symbols.extend(0..n);
        physical.extend(0..n);
        c.checkpoint(
            (n as u64)
                .saturating_mul(u64::from(usize::BITS - n.leading_zeros()))
                .saturating_mul(2),
        )?;
        symbols.sort_unstable_by(|&a, &b| {
            raw[a]
                .target
                .symbol
                .cmp(&raw[b].target.symbol)
                .then(a.cmp(&b))
        });
        physical.sort_unstable_by_key(|&i| (raw[i].section, raw[i].index));
        let mut result = Self {
            raw: vector(n)?,
            normalized: vector(n)?,
            symbols: vector(n)?,
            pairs: vector(n)?,
        };
        result.raw.extend_from_slice(raw);
        for r in raw {
            c.checkpoint(1)?;
            let normalized = decoder.reference(r, raw, section, c)?;
            let at = symbols.partition_point(|&i| raw[i].target.symbol < normalized.target.symbol);
            result.symbols.push(
                symbols
                    .get(at)
                    .copied()
                    .filter(|&i| raw[i].target.symbol == normalized.target.symbol)
                    .map(ReferenceIndex),
            );
            result.pairs.push(normalized.paired.and_then(|key| {
                physical
                    .binary_search_by_key(&key, |&i| (raw[i].section, raw[i].index))
                    .ok()
                    .map(|at| ReferenceIndex(physical[at]))
            }));
            result.normalized.push(normalized);
        }
        Ok(result)
    }
    /// The first reference at or after `offset`, by its place.
    fn first_at(&self, offset: Offset) -> usize {
        self.raw
            .partition_point(|r| r.offset < u64::from(offset.get()))
    }
    /// The references from `from` up to, not including, `to`.
    pub fn between(&self, from: Offset, to: Offset) -> impl Iterator<Item = ReferenceIndex> {
        (self.first_at(from)..self.first_at(to)).map(ReferenceIndex)
    }
    /// Every relocation with its place, in order.
    pub fn places(&self) -> impl Iterator<Item = (ReferenceIndex, &FunctionRelocation)> {
        self.raw
            .iter()
            .enumerate()
            .map(|(index, raw)| (ReferenceIndex(index), raw))
    }
    /// The relocation at `index`.
    pub fn relocation(&self, index: ReferenceIndex) -> &FunctionRelocation {
        &self.raw[index.0]
    }
    pub fn normalized(&self, index: ReferenceIndex) -> &NormalizedReference {
        &self.normalized[index.0]
    }
    pub fn symbol(&self, index: ReferenceIndex) -> Option<ReferenceIndex> {
        self.symbols[index.0]
    }
    pub fn pair(&self, index: ReferenceIndex) -> Option<ReferenceIndex> {
        self.pairs[index.0]
    }
}
impl Deref for PreparedReferences {
    type Target = [FunctionRelocation];
    fn deref(&self) -> &Self::Target {
        &self.raw
    }
}
