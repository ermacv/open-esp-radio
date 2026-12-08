//! Small arithmetic state shared by the whole-image and stepped publishers.

#[derive(Clone, Copy, Debug)]
pub(crate) struct Generator {
    pub target: i16,
    pub interpolation: i8,
    pub table_index: GainPosition,
}

impl Default for Generator {
    fn default() -> Self {
        Self {
            target: 0,
            interpolation: 0,
            table_index: GainPosition::FIRST,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Value {
    pub gain_72: u16,
    pub gain_64: u16,
    pub gain_32: u8,
}

/// A position in a transmit gain table.
pub(crate) type GainPosition = oer_portable_bounded::Index<18>;

/// Walk `table` from `index` to the entry bracketing `target`.
pub(crate) fn select_gain_position(
    table: &[u16; 18],
    mut index: GainPosition,
    target: i16,
) -> GainPosition {
    let mut iteration = 0;
    while iteration != table.len() {
        if target < index.read(table) as i16 {
            let Some(next) = index.next() else {
                break;
            };
            index = next;
            if target >= next.read(table) as i16 {
                break;
            }
        } else {
            let Some(previous) = index.previous() else {
                break;
            };
            if target < previous.read(table) as i16 {
                break;
            }
            index = previous;
        }
        // At most the table's length: no wrap.
        iteration = iteration.wrapping_add(1);
    }
    index
}
