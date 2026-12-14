//! Exact captured data of one object; no execution, inferred layout or
//! hardware lookup.
use crate::captured::visit_members;
use crate::in_process::{Executable, find};
use crate::*;

fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::InvalidRequest, message)
}

/// The selected bytes of one object, in range order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DataExport {
    /// Content identity of the object the bytes were read from.
    pub payload: ArtifactId,
    pub spans: Vec<DataSpan>,
    /// Every selected range's bytes, concatenated; a span's `export_offset`
    /// locates its bytes.
    pub bytes: Vec<u8>,
}

/// Read the ranges `request` selects from its object, which one of
/// `executables` contains.
pub fn export(
    request: &DataRequest,
    executables: &[Executable],
    control: &mut Work,
) -> Result<DataExport> {
    if request.ranges.is_empty() || request.ranges.len() > 32 {
        return Err(invalid("data export requires 1..32 ranges"));
    }
    let executable = find(executables, &request.object.artifact)?;
    let mut export = None;
    visit_members(executable, control, &mut |member, c| {
        if member.id != request.object {
            return Ok(());
        }
        let bytes = member.bytes.map_err(|d| {
            Error::new(
                ErrorCode::Unavailable,
                format!("object bytes unavailable: {}", d.message),
            )
        })?;
        let payload = hash_source(&bytes, c)?;
        export = Some(read(request, &bytes, payload, c)?);
        Ok(())
    })?;
    export.ok_or_else(|| Error::new(ErrorCode::NotFound, "object absent from its executable"))
}

fn read(
    request: &DataRequest,
    source: &dyn ByteSource,
    payload: ArtifactId,
    control: &mut Work,
) -> Result<DataExport> {
    oer_tools_analysis_blobray_artifacts::with_prepared_object(
        source,
        &payload,
        oer_tools_analysis_riscv_model::ConstantMemory::default(),
        control,
        |object, c| {
            if let Some(symbol) = &request.symbol {
                object.validate_data_symbol(&request.object, symbol)?;
            }
            let mut spans = Vec::new();
            let mut bytes = Vec::new();
            let mut export_offset = 0u64;
            for selector in &request.ranges {
                object.with_data(&request.object, selector, c, |view, c| {
                    c.bytes(view.bytes.len())?;
                    bytes.extend_from_slice(view.bytes);
                    let mut span = view.span;
                    span.export_offset = export_offset;
                    export_offset = export_offset
                        .checked_add(span.file_range.length)
                        .ok_or_else(|| invalid("export size overflow"))?;
                    spans.push(span);
                    Ok(())
                })?;
            }
            Ok(DataExport {
                payload: payload.clone(),
                spans,
                bytes,
            })
        },
    )?
    // An object outside the profile refuses the request for its data.
    .map_err(|outside| Error::new(ErrorCode::Incompatible, outside.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::write::Object;
    use object::{Architecture, BinaryFormat, Endianness, SectionKind};

    /// An RV32 object of `e_type` whose `.data` holds four bytes, and that
    /// section's index.
    fn object(e_type: u16) -> (Vec<u8>, u32) {
        let mut object = Object::new(BinaryFormat::Elf, Architecture::Riscv32, Endianness::Little);
        let data = object.add_section(Vec::new(), b".data".to_vec(), SectionKind::Data);
        object.append_section_data(data, &[1, 2, 3, 4], 4);
        let mut bytes = object.write().unwrap();
        let index = oer_tools_analysis_elf::Object::read(&bytes)
            .unwrap()
            .contents()
            .section_by_name(".data")
            .unwrap()
            .index;
        bytes[16..18].copy_from_slice(&e_type.to_le_bytes());
        (bytes, u32::try_from(index.get()).unwrap())
    }

    fn exported(e_type: u16) -> Result<DataExport> {
        let (bytes, section) = object(e_type);
        let executable = Executable::new(bytes);
        let request = DataRequest {
            object: ObjectId {
                artifact: executable.id().clone(),
                location: ObjectLocation::Standalone,
            },
            symbol: None,
            ranges: vec![DataSelector::Section {
                section,
                offset: 0,
                length: 4,
            }],
        };
        export(&request, &[executable], &mut Work::new(u64::MAX))
    }

    #[test]
    fn a_shared_objects_data_is_refused_as_outside_the_profile() {
        assert_eq!(exported(1).expect("an object's data").bytes, [1, 2, 3, 4]);
        // `e_type` 3: the reading's `OtherKind`, outside the profile.
        let error = exported(3).expect_err("refused");
        assert_eq!(error.code, ErrorCode::Incompatible);
        assert_eq!(error.message, OutsideProfile::NotRv32Object.to_string());
    }
}
