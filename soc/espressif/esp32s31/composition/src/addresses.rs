//! The addresses of the chip's two Wi-Fi interfaces, made of the one its maker burnt.
//!
//! The eFuse holds one address. Which of them the station has and which the access point is the
//! vendor's custom, and no fact of the eFuse.

use oer_protocols_ieee802_wire::{Eui48, IndividualAddress, IndividualAddressError};
use oer_soc_espressif_esp32s31_hal::peripherals::efuse::AddressFuseRegisters;

/// The addresses of the two interfaces.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Addresses {
    /// The factory address itself.
    pub station: IndividualAddress,
    /// The [`local`] one made of it.
    pub access_point: IndividualAddress,
}

impl Addresses {
    /// The addresses by what the chip's eFuse holds. The words stand from the reset on, and
    /// nobody needs them again.
    ///
    /// # Errors
    /// The burnt octets are no interface's address: nobody burnt them, or they name a group.
    pub fn read(fuses: AddressFuseRegisters) -> Result<Self, IndividualAddressError> {
        Self::of(fuses.factory_address())
    }

    fn of(factory: [u8; Eui48::LEN]) -> Result<Self, IndividualAddressError> {
        Ok(Self {
            station: IndividualAddress::for_interface(Eui48::new(factory))?,
            access_point: IndividualAddress::for_interface(Eui48::new(local(factory)))?,
        })
    }
}

/// The locally administered address made of `universal`: the first
/// octet gains the U/L bit (0x02); when that bit is already set, bit 0x04 of
/// the first octet flips instead. The other five octets are unchanged.
///
/// SOURCE: ESP-IDF 4d80c1b2 `components/esp_hw_support/mac_addr.c:303-321`
/// (`esp_derive_local_mac`), which esp-hal 1f646c5
/// `esp-hal/src/efuse/mod.rs:468-480` reproduces for the access point.
const fn local(universal: [u8; Eui48::LEN]) -> [u8; Eui48::LEN] {
    const UNIVERSAL_LOCAL: u8 = 0x02;
    const FLIP_WHEN_LOCAL: u8 = 0x04;
    let [first, b, c, d, e, f] = universal;
    let first = if first & UNIVERSAL_LOCAL == 0 {
        first | UNIVERSAL_LOCAL
    } else {
        first ^ FLIP_WHEN_LOCAL
    };
    [first, b, c, d, e, f]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ESP-IDF's `esp_derive_local_mac` as its steps read: set the U/L bit, and
    /// flip bit 0x04 when that left the first octet unchanged.
    fn idf_derive_local_mac(universal: [u8; 6]) -> [u8; 6] {
        let mut local = universal;
        local[0] |= 0x2;
        if local[0] == universal[0] {
            local[0] ^= 0x4;
        }
        local
    }

    /// Whatever first octet is burnt: the station has the factory's address and the access point
    /// the vendor's local one, or neither has any where the burnt one names a group.
    #[test]
    fn the_station_has_the_factory_s_address_and_the_access_point_the_local_one() {
        for first in 0..=u8::MAX {
            let factory = [first, 0xa1, 0xb2, 0xc3, 0xd4, 0xe5];
            let made = Addresses::of(factory);
            if first & 1 != 0 {
                assert_eq!(made, Err(IndividualAddressError::Multicast), "{first:#04x}");
                continue;
            }
            let Addresses {
                station,
                access_point,
            } = made.expect("an individual address");
            assert_eq!(station.get().octets(), factory);
            assert_eq!(access_point.get().octets(), idf_derive_local_mac(factory));
            assert_ne!(access_point, station, "{first:#04x}");
        }
    }

    #[test]
    fn a_chip_whose_address_nobody_burnt_gives_none() {
        assert_eq!(
            Addresses::of([0; 6]),
            Err(IndividualAddressError::Unspecified)
        );
    }
}
