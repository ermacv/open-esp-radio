//! MEASURE (770/18), not for main: a text copied into a block, its whole lines claimed first.

use core::cell::{Cell, RefCell};

use oer_hil_services_station::Text;
use oer_soc_espressif_esp32s31_ip_cache_block::L1Cache;

/// A line of the data cache.
const LINE: usize = 64;
/// Fewer cost more than they save (the probe).
const LEAST: usize = 4;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// What a program has to send, in the SRAM. A block's octets begin two off a word, and so does this.
    static FROM: From = From([0x5a; 1504]), in critical_data "measure_from";
}
#[repr(C, align(4))]
struct From([u8; 1504]);

/// The writer of texts, with the cache's one command.
pub struct Claims {
    cache: RefCell<L1Cache>,
    claimed: Cell<u32>,
}

/// The whole lines of a text of `length` octets at `address`, by their first address and their number.
fn whole_lines(address: usize, length: usize) -> Option<(usize, usize)> {
    let first = address.next_multiple_of(LINE);
    let end = address.wrapping_add(length) / LINE * LINE;
    let lines = end.saturating_sub(first) / LINE;
    (lines >= LEAST).then_some((first, lines))
}

impl Claims {
    pub const fn over(cache: L1Cache) -> Self {
        Self {
            cache: RefCell::new(cache),
            claimed: Cell::new(0),
        }
    }

    pub fn claimed(&self) -> u32 {
        self.claimed.get()
    }

    /// Write `to`. Nobody but this function has a line between its claim and its copy.
    pub fn writes(&self, to: &mut [u8], how: Text, with: u8) {
        if how == Text::Filled {
            to.fill(with);
            return;
        }
        if how == Text::Claimed
            && let Some((first, lines)) = whole_lines(to.as_ptr().addr(), to.len())
        {
            let ended = self
                .cache
                .borrow_mut()
                .claim_unread(first as u32, (lines * LINE) as u32);
            if ended.0.is_none() {
                // It may claim a line behind the text: nothing is written nor sent, and the image ends with this in its
                // record.
                panic!("a claim did not end");
            }
            self.claimed
                .set(self.claimed.get().wrapping_add(lines as u32));
        }
        if let Some(from) = FROM.0.get(2..2 + to.len()) {
            to.copy_from_slice(from);
        }
    }
}
