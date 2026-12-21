//! Resolve the symbols that name the chip's facts (its harts, the CLIC's
//! lines and control bits) before validation.
use super::{Error, ErrorKind, RootFile, TypeFile};
use std::path::Path;

/// What the register model takes from the chip's facts
/// (`oer-tools-chip-facts`, `[interrupts]`), by name: a `dim` count of
/// `harts`, `secondary-harts` or `lines`, a `first` of
/// `first-secondary-hart`, and a reset's field of `lines` or
/// `control-bits` (`reset = { value, mask, fields = { NUM_INT = "lines" } }`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Geometry {
    /// The number of harts, labelled 0 to `harts - 1`.
    pub harts: u32,
    /// The hart that boots.
    pub boot_hart: u32,
    /// The CLIC's interrupt lines, core-local ones included.
    pub lines: u32,
    /// The implemented high bits of a line's control byte.
    pub control_bits: u32,
}

impl Geometry {
    /// The geometry of `harts` harts booting on `boot_hart`, whose CLIC has
    /// `lines` lines and `control_bits` control bits: at least one hart and
    /// at most a byte's worth, the boot hart among them.
    pub fn new(harts: u32, boot_hart: u32, lines: u32, control_bits: u32) -> Result<Self, String> {
        if harts == 0 || harts > u32::from(u8::MAX) {
            return Err(format!("{harts} harts: at least one, fitting a byte"));
        }
        if boot_hart >= harts {
            return Err(format!("boot hart {boot_hart} lies outside {harts} harts"));
        }
        Ok(Self {
            harts,
            boot_hart,
            lines,
            control_bits,
        })
    }

    /// The value a symbol names.
    fn symbol(self, symbol: &str) -> Result<u32, String> {
        match symbol {
            "harts" => Ok(self.harts),
            "secondary-harts" => Ok(self.harts - 1),
            "lines" => Ok(self.lines),
            "control-bits" => Ok(self.control_bits),
            _ => Err(format!("unknown symbol `{symbol}`")),
        }
    }
}

/// What the register model takes from the chip's facts: the geometry
/// its symbols name, the places of the memory map a RAM region names
/// (`[[ram-regions]] memory = "internal-sram"`) and the devices of the
/// part a command port reaches. The default is a chip without facts.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// The harts and the CLIC's lines and control bits, none for a chip
    /// without `[interrupts]`.
    pub geometry: Option<Geometry>,
    /// The places of the facts' memory map, with their bounds and kinds.
    pub memory: Vec<FactsMemory>,
    /// The die the part holds as its PSRAM, its type read by the shape
    /// from the directory `[part] psram.device` names; none for a part
    /// without PSRAM or a chip without facts.
    pub psram_device: Option<oer_tools_registers_shape::device::Device>,
}

/// A place of the facts' memory map (`[memory]`, `[memory.attributes]`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FactsMemory {
    pub place: oer_tools_chip_facts::MemoryPlace,
    pub base: u64,
    pub size: u64,
    pub kind: oer_tools_chip_facts::RegionKind,
}

impl Facts {
    /// The device the part's facts name for `device`.
    pub fn device(
        &self,
        device: super::PartDevice,
    ) -> Option<&oer_tools_registers_shape::device::Device> {
        match device {
            super::PartDevice::Psram => self.psram_device.as_ref(),
        }
    }

    /// The place `place` of the memory map, none where the facts do not
    /// state it.
    pub fn memory(&self, place: oer_tools_chip_facts::MemoryPlace) -> Option<FactsMemory> {
        self.memory
            .iter()
            .copied()
            .find(|memory| memory.place == place)
    }
}

pub(super) fn resolve(
    text: &str,
    geometry: Option<Geometry>,
    path: &Path,
) -> Result<String, Error> {
    let mut doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| Error::new(path, "", ErrorKind::Parse(e.to_string())))?;
    fn value(v: &mut toml_edit::Value, geometry: Option<Geometry>) -> Result<(), String> {
        let facts = |geometry: Option<Geometry>| {
            geometry.ok_or_else(|| "a symbol of the chip's facts needs the chip's facts".to_owned())
        };
        match v {
            toml_edit::Value::InlineTable(t) => {
                for (key, v) in t.iter_mut() {
                    if key == "count"
                        && let Some(symbol) = v.as_str()
                    {
                        let geometry = facts(geometry)?;
                        if symbol == "control-bits" {
                            return Err("a count of `control-bits` counts nothing".into());
                        }
                        *v = toml_edit::Value::from(i64::from(geometry.symbol(symbol)?));
                    } else if key == "first"
                        && let Some(symbol) = v.as_str()
                    {
                        let geometry = facts(geometry)?;
                        if symbol != "first-secondary-hart" {
                            return Err("unknown first label symbol".into());
                        }
                        let mut secondaries =
                            (0..geometry.harts).filter(|h| *h != geometry.boot_hart);
                        let first = secondaries
                            .next()
                            .ok_or("the geometry has no secondary hart")?;
                        if !secondaries.eq(first + 1..first + geometry.harts - 1) {
                            return Err(
                                "a secondary register family needs contiguous hart labels".into()
                            );
                        }
                        *v = toml_edit::Value::from(i64::from(first));
                    } else {
                        value(v, geometry)?;
                    }
                }
            }
            toml_edit::Value::Array(a) => {
                for v in a.iter_mut() {
                    value(v, geometry)?;
                }
            }
            _ => (),
        }
        Ok(())
    }
    /// A register table's `reset.fields`: each named field's value, from
    /// the symbol it names, placed at the field's bits into `reset.value`,
    /// whose bits there must be zero.
    fn reset_fields(t: &mut toml_edit::Table, geometry: Option<Geometry>) -> Result<(), String> {
        let Some(reset) = t.get("reset").and_then(toml_edit::Item::as_inline_table) else {
            return Ok(());
        };
        let Some(fields) = reset
            .get("fields")
            .and_then(toml_edit::Value::as_inline_table)
        else {
            return Ok(());
        };
        let geometry = geometry
            .ok_or_else(|| "a reset's field named by a fact needs the chip's facts".to_owned())?;
        let mut word = reset
            .get("value")
            .and_then(toml_edit::Value::as_integer)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or("a reset with fields needs its value")?;
        for (name, symbol) in fields.iter() {
            let symbol = symbol
                .as_str()
                .ok_or_else(|| format!("reset field {name} names no fact"))?;
            if !matches!(symbol, "lines" | "control-bits") {
                return Err(format!("reset field {name}: `{symbol}` is no reset fact"));
            }
            let bits = t
                .get("fields")
                .and_then(toml_edit::Item::as_array_of_tables)
                .and_then(|fields| {
                    fields.iter().find(|field| {
                        field.get("name").and_then(toml_edit::Item::as_str) == Some(name)
                    })
                })
                .and_then(|field| field.get("bits").and_then(toml_edit::Item::as_str))
                .ok_or_else(|| format!("reset field {name} is no field of the register"))?;
            let (low, width) =
                super::block_type::parse_bits(bits).map_err(|error| error.to_string())?;
            let low = u32::from(low.to_u8());
            let mask = 1_u32
                .checked_shl(super::block_type::bits(width))
                .map_or(u32::MAX, |bit| bit - 1);
            let fact = geometry.symbol(symbol)?;
            if fact & !mask != 0 {
                return Err(format!(
                    "reset field {name}: {symbol} = {fact} exceeds its {bits}"
                ));
            }
            if word & (mask << low) != 0 {
                return Err(format!(
                    "reset field {name}: the value states its bits too; a fact states them once"
                ));
            }
            word |= fact << low;
        }
        let reset = t
            .get_mut("reset")
            .and_then(toml_edit::Item::as_inline_table_mut)
            .ok_or("the reset is an inline table")?;
        reset.remove("fields");
        reset.insert("value", toml_edit::Value::from(i64::from(word)));
        Ok(())
    }
    fn table(t: &mut toml_edit::Table, geometry: Option<Geometry>) -> Result<(), String> {
        reset_fields(t, geometry)?;
        for (_, i) in t.iter_mut() {
            item(i, geometry)?;
        }
        Ok(())
    }
    fn item(i: &mut toml_edit::Item, geometry: Option<Geometry>) -> Result<(), String> {
        match i {
            toml_edit::Item::Value(v) => value(v, geometry)?,
            toml_edit::Item::Table(t) => table(t, geometry)?,
            toml_edit::Item::ArrayOfTables(a) => {
                for t in a.iter_mut() {
                    table(t, geometry)?;
                }
            }
            _ => (),
        }
        Ok(())
    }
    item(doc.as_item_mut(), geometry).map_err(|e| Error::new(path, "", ErrorKind::Dim(e)))?;
    Ok(doc.to_string())
}

pub(super) fn instances(root: &mut RootFile, path: &Path) -> Result<(), Error> {
    let mut expanded = Vec::new();
    for instance in std::mem::take(&mut root.instances) {
        let Some(dim) = instance.dim else {
            expanded.push(instance);
            continue;
        };
        if instance.hart_local.is_some() {
            return Err(Error::new(
                path,
                &instance.name,
                ErrorKind::HartLocal(
                    "an instance family has one address per element, not one per hart".into(),
                ),
            ));
        }
        super::block_type::check_name(&instance.name, true)
            .map_err(|e| Error::new(path, &instance.name, e))?;
        if dim.count == 0
            || dim.count > u32::from(u8::MAX)
            || dim.first.checked_add(dim.count - 1).is_none()
            || dim.stride == 0
        {
            return Err(Error::new(
                path,
                &instance.name,
                ErrorKind::Dim("an instance family has a positive count and stride".into()),
            ));
        }
        for index in 0..dim.count {
            let mut element = instance.clone();
            element.name = instance
                .name
                .replace("%s", &dim.first.wrapping_add(index).to_string());
            element.base = instance
                .base
                .checked_add(u64::from(index) * u64::from(dim.stride))
                .ok_or_else(|| {
                    Error::new(
                        path,
                        &instance.name,
                        ErrorKind::Dim("instance address overflow".into()),
                    )
                })?;
            element.dim = None;
            expanded.push(element);
        }
    }
    root.instances = expanded;
    Ok(())
}

pub(super) fn fields(file: &mut TypeFile, path: &Path) -> Result<(), Error> {
    if file
        .groups
        .iter()
        .any(|g| g.registers.iter().any(|r| !r.element_resets.is_empty()))
    {
        return Err(Error::new(
            path,
            "element-resets",
            ErrorKind::Dim("per-element resets belong to top-level register families".into()),
        ));
    }
    for register in file
        .registers
        .iter_mut()
        .chain(file.groups.iter_mut().flat_map(|g| g.registers.iter_mut()))
    {
        let mut expanded = Vec::new();
        for field in std::mem::take(&mut register.fields) {
            let Some(dim) = field.dim else {
                expanded.push(field);
                continue;
            };
            super::block_type::check_name(&field.name, true)
                .map_err(|e| Error::new(path, &field.name, e))?;
            if !matches!(
                field.class,
                super::source::FieldClass::Plain | super::source::FieldClass::ReadOnly
            ) || !field.values.is_empty()
                || field.pointer.is_some()
                || field.write_range.is_some()
                || field.value_range.is_some()
            {
                return Err(Error::new(
                    path,
                    &field.name,
                    ErrorKind::Dim("field families admit plain or read-only native lanes".into()),
                ));
            }
            let (low, width) = super::block_type::parse_bits(&field.bits)
                .map_err(|e| Error::new(path, &field.name, e))?;
            if dim.count == 0 || dim.count > 32 || dim.stride == 0 {
                return Err(Error::new(
                    path,
                    &field.name,
                    ErrorKind::Dim("a field family has 1..=32 nonoverlapping elements".into()),
                ));
            }
            for index in 0..dim.count {
                let low = i64::from(low.to_u32()) + i64::from(index) * i64::from(dim.stride);
                if low < 0 || low + i64::from(super::block_type::bits(width)) > 32 {
                    return Err(Error::new(
                        path,
                        &field.name,
                        ErrorKind::Dim("field family lies outside its word".into()),
                    ));
                }
                let mut element = field.clone();
                element.name = field.name.replace("%s", &index.to_string());
                element.bits = format!(
                    "{}:{low}",
                    low + i64::from(super::block_type::bits(width)) - 1
                );
                element.dim = None;
                element.family = Some(super::source::FieldFamily {
                    name: field.name.clone(),
                    index,
                    count: dim.count,
                    stride: dim.stride,
                });
                expanded.push(element);
            }
        }
        register.fields = expanded;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(harts: u32, boot_hart: u32) -> Geometry {
        Geometry::new(harts, boot_hart, 48, 3).unwrap()
    }

    #[test]
    fn secondary_labels_follow_the_explicit_boot_role() {
        for (boot_hart, first) in [(0, 1), (2, 0)] {
            let text = resolve(
                "dim = { count = 'secondary-harts', first = 'first-secondary-hart', stride = 4 }",
                Some(geometry(3, boot_hart)),
                Path::new("synthetic.toml"),
            )
            .unwrap();
            let value: toml_edit::DocumentMut = text.parse().unwrap();
            assert_eq!(value["dim"]["first"].as_integer(), Some(first));
            assert_eq!(value["dim"]["count"].as_integer(), Some(2));
        }
        for geometry in [geometry(1, 0), geometry(3, 1)] {
            assert!(resolve(
                "dim = { count = 'secondary-harts', first = 'first-secondary-hart', stride = 4 }",
                Some(geometry),
                Path::new("synthetic.toml"),
            ).is_err(), "an empty or noncontiguous secondary label range is refused");
        }
    }

    #[test]
    fn a_count_of_lines_is_the_facts_lines() {
        let text = resolve(
            "dim = { count = 'lines', stride = 4 }",
            Some(geometry(2, 0)),
            Path::new("synthetic.toml"),
        )
        .unwrap();
        let value: toml_edit::DocumentMut = text.parse().unwrap();
        assert_eq!(value["dim"]["count"].as_integer(), Some(48));
    }

    /// A register with the CLIC's `INT_INFO` fields and `reset`.
    fn info(reset: &str) -> String {
        format!(
            "[[registers]]\nname = 'INT_INFO'\nreset = {reset}\n\n\
             [[registers.fields]]\nname = 'NUM_INT'\nbits = '12:0'\n\n\
             [[registers.fields]]\nname = 'VERSION'\nbits = '20:13'\n\n\
             [[registers.fields]]\nname = 'CTLBITS'\nbits = '24:21'\n"
        )
    }

    /// The reset's resolved value, or the refusal's text.
    fn resolved_reset(reset: &str) -> Result<i64, String> {
        let text = resolve(
            &info(reset),
            Some(geometry(2, 0)),
            Path::new("synthetic.toml"),
        )
        .map_err(|error| error.to_string())?;
        let value: toml_edit::DocumentMut = text.parse().map_err(|error| format!("{error}"))?;
        let reset = value["registers"][0]["reset"]
            .as_inline_table()
            .ok_or("an inline reset")?;
        if reset.get("fields").is_some() {
            return Err("the fields stay".into());
        }
        reset
            .get("value")
            .and_then(toml_edit::Value::as_integer)
            .ok_or_else(|| "no value".into())
    }

    #[test]
    fn a_reset_s_fields_take_the_facts_at_their_bits() {
        let reset = resolved_reset(
            "{ value = 0, mask = 0x01ffffff, fields = { NUM_INT = 'lines', CTLBITS = 'control-bits' } }",
        )
        .unwrap();
        // 48 at bits 12:0, 3 at bits 24:21: the word the S31's header states.
        assert_eq!(reset, 0x0060_0030);
    }

    #[test]
    fn a_reset_field_is_refused_when_stated_twice_unknown_or_too_wide() {
        for (reset, reason) in [
            (
                "{ value = 0x30, fields = { NUM_INT = 'lines' } }",
                "states its bits too",
            ),
            (
                "{ value = 0, fields = { NONE = 'lines' } }",
                "no field of the register",
            ),
            (
                "{ value = 0, fields = { NUM_INT = 'harts' } }",
                "no reset fact",
            ),
            ("{ value = 0, fields = { CTLBITS = 'lines' } }", "exceeds"),
        ] {
            let error = resolved_reset(reset).unwrap_err();
            assert!(error.contains(reason), "{reset}: {error}");
        }
        let error = resolve(
            &info("{ value = 0, fields = { NUM_INT = 'lines' } }"),
            None,
            Path::new("synthetic.toml"),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("needs the chip's facts"), "{error}");
    }
}
