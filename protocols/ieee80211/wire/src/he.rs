//! Allocation-free parsing of the HE Capabilities and HE Operation
//! elements' fixed prefixes, and the HE-SIG-B of a 20 MHz HE MU PPDU.
//!
//! The elements' parsers read what serves every channel width up to 80 MHz:
//! the HE MAC and PHY Capabilities Information, the ≤ 80 MHz HE-MCS maps
//! and the Operation's fixed fields. The 160 MHz and 80+80 MHz maps are not
//! read. The one width-dependent value is the packet padding
//! ([`HePeerState::packet_padding`]), taken for the RU of a 20 MHz
//! PPDU, the width HE is offered at today.
//!
//! This module does not enable HE transmission. It owns the stateless peer
//! representation recovered from reviewed vendor behavior. Register
//! programming belongs to the chip MAC/PAC boundary.
//!
//! Received bytes reach the HE Capabilities and HE Operation element parsers
//! (stored scan elements, parsed at association); nothing in them panics on
//! those bytes, and they deny the panic lints item by item.
use crate::element::ElementId;
use crate::element::ElementIdExtension;

pub const HE_CAPABILITIES_IE_MIN_LEN: usize = 24;
pub const HE_OPERATION_IE_MIN_LEN: usize = 9;

/// Resource-unit widths representable in the HE20 bandwidth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HeResourceUnit {
    Ru26,
    Ru52,
    Ru106,
    #[default]
    Ru242,
}

/// One decoded 21-bit non-MU-MIMO HE-SIG-B user field.
///
/// SOURCE(esp32s31)\[BLOB_LIBPP_DBG_DUMP_MUSIGB_NON_MIMO]: complete
/// `libpp[hal_debug.o]::dbg_dump_musigb_non_mimo`, size `0x6e`.
/// The blob loads one caller-owned word and names bits 10:0 STA-ID, 13:11
/// NSTS, 14 beamformed, 18:15 MCS, 19 DCM and 20 coding. STA-ID `0x7fe`
/// takes a terminal special branch and none of the remaining bits are read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeMuSigBNonMimoUser {
    NonMuMimo,
    /// A scheduled user: the field's station ID, NSTS, TXBF, MCS, DCM and
    /// Coding, read from it.
    Scheduled(SigBNonMimoUserFields),
}

impl HeMuSigBNonMimoUser {
    /// The STA-ID that marks a user field not scheduled in this RU.
    const NON_MU_MIMO_STATION_ID: u16 = 0x07fe;

    pub const fn decode(fields: SigBNonMimoUserFields) -> Self {
        if fields.station_id() == Self::NON_MU_MIMO_STATION_ID {
            Self::NonMuMimo
        } else {
            Self::Scheduled(fields)
        }
    }
}

/// One decoded 21-bit MU-MIMO HE-SIG-B user field.
///
/// SOURCE(esp32s31)\[BLOB_LIBPP_DBG_DUMP_MUSIGB_MIMO]: complete
/// `libpp[hal_debug.o]::dbg_dump_musigb_mimo`, size `0x4a`.
/// The blob names bits 10:0 STA-ID, 14:11 spatial configuration, 18:15 MCS,
/// bit 19 reserved and bit 20 coding. The reserved bit is deliberately not
/// exposed as a writable semantic field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeMuSigBMimoUser {
    pub station_id: u16,
    pub spatial_configuration: u8,
    pub mcs: u8,
    pub coding: SigBCoding,
}

impl HeMuSigBMimoUser {
    pub const fn decode(fields: SigBMimoUserFields) -> Self {
        Self {
            station_id: fields.station_id(),
            spatial_configuration: fields.spatial_configuration(),
            mcs: fields.mcs(),
            coding: fields.coding(),
        }
    }
}

// SOURCE(esp32s31)[ROM_REV0_MU_MIMO_SPECIAL_CFG]: qualified ESP32-S31 rev0 ROM image,
// symbols `mu_mimo_special_cfg_user_num_2` through `_8` at
// 0x2f84fee8, 0x2f84fe80, 0x2f84fe28, 0x2f84fdf0, 0x2f84fdd0,
// 0x2f84fdc0 and 0x2f84fdb8. Each configuration occupies the exact
// eight-byte ROM stride; zero tail bytes are retained below.
const HE_MU_MIMO_NSTS_2: [[u8; 8]; 10] = [
    [1, 1, 0, 0, 0, 0, 0, 0],
    [2, 1, 0, 0, 0, 0, 0, 0],
    [3, 1, 0, 0, 0, 0, 0, 0],
    [4, 1, 0, 0, 0, 0, 0, 0],
    [2, 2, 0, 0, 0, 0, 0, 0],
    [3, 2, 0, 0, 0, 0, 0, 0],
    [4, 2, 0, 0, 0, 0, 0, 0],
    [3, 3, 0, 0, 0, 0, 0, 0],
    [4, 3, 0, 0, 0, 0, 0, 0],
    [4, 4, 0, 0, 0, 0, 0, 0],
];
const HE_MU_MIMO_NSTS_3: [[u8; 8]; 13] = [
    [1, 1, 1, 0, 0, 0, 0, 0],
    [2, 1, 1, 0, 0, 0, 0, 0],
    [3, 1, 1, 0, 0, 0, 0, 0],
    [4, 1, 1, 0, 0, 0, 0, 0],
    [2, 2, 1, 0, 0, 0, 0, 0],
    [3, 2, 1, 0, 0, 0, 0, 0],
    [4, 2, 1, 0, 0, 0, 0, 0],
    [3, 3, 1, 0, 0, 0, 0, 0],
    [4, 3, 1, 0, 0, 0, 0, 0],
    [2, 2, 2, 0, 0, 0, 0, 0],
    [3, 2, 2, 0, 0, 0, 0, 0],
    [4, 2, 2, 0, 0, 0, 0, 0],
    [3, 3, 2, 0, 0, 0, 0, 0],
];
const HE_MU_MIMO_NSTS_4: [[u8; 8]; 11] = [
    [1, 1, 1, 1, 0, 0, 0, 0],
    [2, 1, 1, 1, 0, 0, 0, 0],
    [3, 1, 1, 1, 0, 0, 0, 0],
    [4, 1, 1, 1, 0, 0, 0, 0],
    [2, 2, 1, 1, 0, 0, 0, 0],
    [3, 2, 1, 1, 0, 0, 0, 0],
    [4, 2, 1, 1, 0, 0, 0, 0],
    [3, 3, 1, 1, 0, 0, 0, 0],
    [2, 2, 2, 1, 0, 0, 0, 0],
    [3, 2, 2, 1, 0, 0, 0, 0],
    [2, 2, 2, 2, 0, 0, 0, 0],
];
const HE_MU_MIMO_NSTS_5: [[u8; 8]; 7] = [
    [1, 1, 1, 1, 1, 0, 0, 0],
    [2, 1, 1, 1, 1, 0, 0, 0],
    [3, 1, 1, 1, 1, 0, 0, 0],
    [4, 1, 1, 1, 1, 0, 0, 0],
    [2, 2, 1, 1, 1, 0, 0, 0],
    [3, 2, 1, 1, 1, 0, 0, 0],
    [2, 2, 2, 1, 1, 0, 0, 0],
];
const HE_MU_MIMO_NSTS_6: [[u8; 8]; 4] = [
    [1, 1, 1, 1, 1, 1, 0, 0],
    [2, 1, 1, 1, 1, 1, 0, 0],
    [3, 1, 1, 1, 1, 1, 0, 0],
    [2, 2, 1, 1, 1, 1, 0, 0],
];
const HE_MU_MIMO_NSTS_7: [[u8; 8]; 2] = [[1, 1, 1, 1, 1, 1, 1, 0], [2, 1, 1, 1, 1, 1, 1, 0]];
const HE_MU_MIMO_NSTS_8: [[u8; 8]; 1] = [[1, 1, 1, 1, 1, 1, 1, 1]];

/// A validated HE MU-MIMO spatial-configuration encoding.
///
/// SOURCE(esp32s31)\[BLOB_LIBPP_MUMIMO_SPATIAL_CFG_GET_NSTS]: complete
/// `libpp[test_hal_rx_mu.o]::mumimo_spatial_cfg_get_nsts,
/// libpp[test_hal_rx_mu.o]::mumimo_spatial_cfg_get_nsts_tot`, sizes `0x10e` and `0x44`. The first
/// function selects one of the seven ROM tables above with an eight-byte
/// stride; the second sums exactly `user_count` entries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeMuMimoSpatialConfiguration {
    user_count: u8,
    encoding: u8,
    nsts: &'static [u8; 8],
    total_nsts: u8,
}

impl HeMuMimoSpatialConfiguration {
    pub fn try_new(user_count: u8, encoding: u8) -> Option<Self> {
        let nsts = configuration_record(user_count, encoding)?;
        let total_nsts = nsts
            .iter()
            .take(usize::from(user_count))
            .try_fold(0_u8, |total, value| total.checked_add(*value))?;
        Some(Self {
            user_count,
            encoding,
            nsts,
            total_nsts,
        })
    }

    pub const fn user_count(self) -> u8 {
        self.user_count
    }

    pub const fn encoding(self) -> u8 {
        self.encoding
    }

    pub fn nsts_for_user(self, user_index: u8) -> Option<u8> {
        if user_index >= self.user_count {
            return None;
        }
        self.nsts.get(usize::from(user_index)).copied()
    }

    pub fn total_nsts(self) -> u8 {
        self.total_nsts
    }
}

fn configuration_record(user_count: u8, encoding: u8) -> Option<&'static [u8; 8]> {
    let encoding = usize::from(encoding);
    match user_count {
        2 => HE_MU_MIMO_NSTS_2.get(encoding),
        3 => HE_MU_MIMO_NSTS_3.get(encoding),
        4 => HE_MU_MIMO_NSTS_4.get(encoding),
        5 => HE_MU_MIMO_NSTS_5.get(encoding),
        6 => HE_MU_MIMO_NSTS_6.get(encoding),
        7 => HE_MU_MIMO_NSTS_7.get(encoding),
        8 => HE_MU_MIMO_NSTS_8.get(encoding),
        _ => None,
    }
}

/// The SIG-B Compression field of an HE MU PPDU's HE-SIG-A: a full-band
/// MU-MIMO PPDU whose HE-SIG-B has no Common field, or not (IEEE Std
/// 802.11-2024, 27.3.11.7, Table 27-21).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SigBCompression {
    Compressed,
    Uncompressed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeMuSigBUser {
    NonMimo(HeMuSigBNonMimoUser),
    Mimo(HeMuSigBMimoUser),
}

impl HeMuSigBUser {
    /// The user field in `octets`, as `compression` lays it out.
    pub const fn decode(octets: [u8; 4], compression: SigBCompression) -> Self {
        if matches!(compression, SigBCompression::Compressed) {
            Self::Mimo(HeMuSigBMimoUser::decode(SigBMimoUserFields::from_bytes(
                octets,
            )))
        } else {
            Self::NonMimo(HeMuSigBNonMimoUser::decode(
                SigBNonMimoUserFields::from_bytes(octets),
            ))
        }
    }
}

// SOURCE(esp32s31)[ROM_REV0_SIGB_COMMON_RU_ALLOCATION]:
// qualified ESP32-S31 rev0 ROM image,
// symbols `sigb_common_ru_allocation` at 0x2f84ff38 (144 bytes) and
// `sigb_ru_allocation_user_num` at 0x2f84ffc8 (16 bytes). Each row is the
// exact nine-byte ROM stride; zero tail entries are retained.
const HE_MU_SIG_B_COMMON_RU_TONES: [[u8; 9]; 16] = [
    [26, 26, 26, 26, 26, 26, 26, 26, 26],
    [26, 26, 26, 26, 26, 26, 26, 52, 0],
    [26, 26, 26, 26, 26, 52, 26, 26, 0],
    [26, 26, 26, 26, 26, 52, 52, 0, 0],
    [26, 26, 52, 26, 26, 26, 26, 26, 0],
    [26, 26, 52, 26, 26, 26, 52, 0, 0],
    [26, 26, 52, 26, 52, 26, 26, 0, 0],
    [26, 26, 52, 26, 52, 52, 0, 0, 0],
    [52, 26, 26, 26, 26, 26, 26, 26, 26],
    [52, 26, 26, 26, 26, 26, 52, 0, 0],
    [52, 26, 26, 26, 52, 26, 26, 0, 0],
    [52, 26, 26, 26, 52, 52, 0, 0, 0],
    [52, 52, 26, 26, 26, 26, 26, 0, 0],
    [52, 52, 26, 26, 26, 52, 0, 0, 0],
    [52, 52, 26, 52, 26, 26, 0, 0, 0],
    [52, 52, 26, 52, 52, 0, 0, 0, 0],
];
const HE_MU_SIG_B_COMMON_RU_USER_COUNTS: [u8; 16] =
    [9, 8, 8, 7, 8, 7, 7, 6, 8, 7, 7, 6, 7, 6, 6, 5];

/// A failure to decode the complete blob's HE-SIG-B RU Allocation domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum He20MuSigBRuAllocationError {
    ReservedEncoding,
    UnsupportedRuType,
}

/// One user's RU view selected by an HE-SIG-B RU Allocation encoding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct He20MuSigBRuUser {
    pub zero_based_position: u8,
    pub resource_unit: HeResourceUnit,
    /// The exact numeric `multiplexed` output produced by the blob helper.
    ///
    /// It is deliberately not collapsed to `bool`: several allocation
    /// classes return values through seven.
    pub multiplexed: u8,
}

/// A validated HE20 HE-SIG-B RU Allocation encoding.
///
/// SOURCE(esp32s31)\[BLOB_LIBPP_GET_USER_NUM]: complete `libpp.a
/// [test_hal_rx_mu.o]::get_user_num`, size `0x2e2`.
/// Complete caller `libpp[test_hal_rx_mu.o]::test_nonmimo_update_user_info` passes the RU Allocation
/// byte and zero-based user position, then logs the two output bytes as
/// `ru_size` and `multiplexed`. The helper indexes the two exact ROM objects
/// above only for encodings 0 through 15 and computes every other class with
/// bounded branches. Wider RUs cannot be represented by this HE20-specific
/// type; this does not impose a bandwidth limit on the backend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct He20MuSigBRuAllocation {
    encoding: u8,
    user_count: u8,
}

impl He20MuSigBRuAllocation {
    pub const fn try_new(encoding: u8) -> Result<Self, He20MuSigBRuAllocationError> {
        macro_rules! count {
            ($value:expr) => {
                match $value {
                    Some(value) => value,
                    None => return Err(He20MuSigBRuAllocationError::ReservedEncoding),
                }
            };
        }
        let user_count = match encoding {
            0..=15 => *count!(const_get(
                &HE_MU_SIG_B_COMMON_RU_USER_COUNTS,
                encoding as usize
            )),
            16..=39 => count!(
                SingleGroupRuAllocationCode::from_bytes([encoding])
                    .low3()
                    .checked_add(3)
            ),
            40..=47 | 64..=79 => count!(
                SingleGroupRuAllocationCode::from_bytes([encoding])
                    .low3()
                    .checked_add(6)
            ),
            48..=63 | 80..=95 => count!(
                SingleGroupRuAllocationCode::from_bytes([encoding])
                    .low3()
                    .checked_add(5)
            ),
            96..=111 => count!(
                SingleGroupRuAllocationCode::from_bytes([encoding])
                    .low3()
                    .checked_add(4)
            ),
            112 => 4,
            128..=191 => {
                count!(
                    count!(
                        TwoGroupRuAllocationCode::from_bytes([encoding])
                            .first_group()
                            .checked_add(
                                TwoGroupRuAllocationCode::from_bytes([encoding]).second_group()
                            )
                    )
                    .checked_add(2)
                )
            }
            192..=199 => count!(
                SingleGroupRuAllocationCode::from_bytes([encoding])
                    .low3()
                    .checked_add(1)
            ),
            200..=216 => return Err(He20MuSigBRuAllocationError::UnsupportedRuType),
            _ => return Err(He20MuSigBRuAllocationError::ReservedEncoding),
        };
        Ok(Self {
            encoding,
            user_count,
        })
    }

    pub const fn encoding(self) -> u8 {
        self.encoding
    }

    pub const fn user_count(self) -> u8 {
        self.user_count
    }

    pub const fn user(self, zero_based_position: u8) -> Option<He20MuSigBRuUser> {
        if zero_based_position >= self.user_count {
            return None;
        }

        let resource_unit = match self.encoding {
            0..=15 => {
                let Some(row) = const_get(&HE_MU_SIG_B_COMMON_RU_TONES, self.encoding as usize)
                else {
                    return None;
                };
                let Some(tones) = const_get(row, zero_based_position as usize) else {
                    return None;
                };
                match *tones {
                    26 => HeResourceUnit::Ru26,
                    52 => HeResourceUnit::Ru52,
                    _ => return None,
                }
            }
            16..=23 => {
                if zero_based_position > 1 {
                    HeResourceUnit::Ru106
                } else {
                    HeResourceUnit::Ru52
                }
            }
            24..=39 => {
                if zero_based_position == 0 {
                    HeResourceUnit::Ru106
                } else {
                    HeResourceUnit::Ru52
                }
            }
            40..=47 => {
                if zero_based_position == 5 {
                    HeResourceUnit::Ru106
                } else {
                    HeResourceUnit::Ru26
                }
            }
            48..=55 => match zero_based_position {
                2 => HeResourceUnit::Ru52,
                4 => HeResourceUnit::Ru106,
                _ => HeResourceUnit::Ru26,
            },
            56..=63 => match zero_based_position {
                0 => HeResourceUnit::Ru52,
                4 => HeResourceUnit::Ru106,
                _ => HeResourceUnit::Ru26,
            },
            64..=79 => {
                if zero_based_position == 0 {
                    HeResourceUnit::Ru106
                } else {
                    HeResourceUnit::Ru26
                }
            }
            80..=87 => {
                if zero_based_position == 0 || zero_based_position == 4 {
                    HeResourceUnit::Ru106
                } else {
                    HeResourceUnit::Ru26
                }
            }
            88..=95 => {
                if zero_based_position == 0 || zero_based_position == 2 {
                    HeResourceUnit::Ru106
                } else {
                    HeResourceUnit::Ru26
                }
            }
            96..=103 => match zero_based_position {
                0 | 1 => HeResourceUnit::Ru52,
                3 => HeResourceUnit::Ru106,
                _ => HeResourceUnit::Ru26,
            },
            104..=111 => match zero_based_position {
                0 => HeResourceUnit::Ru106,
                1 => HeResourceUnit::Ru26,
                _ => HeResourceUnit::Ru52,
            },
            112 => HeResourceUnit::Ru52,
            128..=191 => HeResourceUnit::Ru106,
            192..=199 => HeResourceUnit::Ru242,
            _ => return None,
        };

        let multiplexed = match self.encoding {
            0..=15 | 112 => 0,
            16..=111 | 192..=199 => SingleGroupRuAllocationCode::from_bytes([self.encoding]).low3(),
            128..=191 => {
                let Some(first_group_users) = TwoGroupRuAllocationCode::from_bytes([self.encoding])
                    .first_group()
                    .checked_add(1)
                else {
                    return None;
                };
                let users_in_group = if zero_based_position < first_group_users {
                    first_group_users
                } else {
                    let Some(users) = TwoGroupRuAllocationCode::from_bytes([self.encoding])
                        .second_group()
                        .checked_add(1)
                    else {
                        return None;
                    };
                    users
                };
                if users_in_group >= 2 { 1 } else { 0 }
            }
            _ => return None,
        };

        Some(He20MuSigBRuUser {
            zero_based_position,
            resource_unit,
            multiplexed,
        })
    }
}

/// Number of common-information bits before the first user in an HE20
/// non-MU-MIMO complete HE-SIG-B stream.
pub const HE20_MU_SIG_B_COMMON_BITS: u16 = 18;
/// Number of bits in one HE-SIG-B user field.
///
/// SOURCE: IEEE Std 802.11-2024, 27.3.11.8.4, Table 27-29 and Table 27-30
/// (User field format: B0 to B20).
pub const HE_MU_SIG_B_USER_BITS: u16 = 21;
/// Number of bits occupied by a complete pair of user fields and its
/// intervening CRC/tail.
pub const HE20_MU_SIG_B_USER_PAIR_BITS: u16 = 52;
/// The 21-bit HE-SIG-B user field starting `bit_offset` bits into a
/// complete HE-SIG-B bit stream, least significant bit first; `None` when
/// the stream ends before the field does.
pub fn read_sig_b_user_field(complete_bytes: &[u8], bit_offset: u16) -> Option<u32> {
    oer_portable_values_wire::Reader::new(complete_bytes)
        .bits::<21>(usize::from(bit_offset))
        .ok()
        .and_then(|bits| oer_portable_values_bounded::bits::U64::<21>::new(bits).ok())
        .map(oer_portable_values_bounded::bits::U64::to_u32)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeMcsNssSupport {
    Mcs0To7,
    Mcs0To9,
    Mcs0To11,
    NotSupported,
}

impl HeMcsNssSupport {
    /// The support the MCS/NSS `map` advertises for one spatial stream.
    const fn one_stream_from_map(map: HeMcsMap) -> Self {
        Self::of_code(map.nss1())
    }

    /// The support that a two-bit Max HE-MCS For n SS code says.
    const fn of_code(code: oer_portable_values_bounded::bits::U8<2>) -> Self {
        match code.get() {
            0 => Self::Mcs0To7,
            1 => Self::Mcs0To9,
            2 => Self::Mcs0To11,
            _ => Self::NotSupported,
        }
    }

    /// The support of one stream up to `highest`; none where there is no such MCS, or one below 7, for
    /// which the map has no code.
    pub const fn up_to(highest: Option<crate::phy::HeMcs>) -> Self {
        match highest {
            Some(mcs) if mcs.index() >= 11 => Self::Mcs0To11,
            Some(mcs) if mcs.index() >= 9 => Self::Mcs0To9,
            Some(mcs) if mcs.index() >= 7 => Self::Mcs0To7,
            Some(_) | None => Self::NotSupported,
        }
    }

    /// Whether a device of this support has each HE-MCS of `other`, on one stream.
    pub const fn has(self, other: Self) -> bool {
        match other {
            Self::NotSupported => true,
            Self::Mcs0To7 => !matches!(self, Self::NotSupported),
            Self::Mcs0To9 => matches!(self, Self::Mcs0To9 | Self::Mcs0To11),
            Self::Mcs0To11 => matches!(self, Self::Mcs0To11),
        }
    }

    /// The two-bit Max HE-MCS For n SS code of this support.
    const fn encoding(self) -> oer_portable_values_bounded::bits::U8<2> {
        match self {
            Self::Mcs0To7 => oer_portable_values_bounded::bits::U8::constant::<0>(),
            Self::Mcs0To9 => oer_portable_values_bounded::bits::U8::constant::<1>(),
            Self::Mcs0To11 => oer_portable_values_bounded::bits::U8::constant::<2>(),
            Self::NotSupported => HeMcsMap::NOT_SUPPORTED,
        }
    }

    /// The HE-MCS map of a one-stream device: `self` for one spatial stream,
    /// every further stream not supported.
    const fn one_stream_map(self) -> [u8; 2] {
        let none = HeMcsMap::NOT_SUPPORTED;
        HeMcsMap::from_bytes([0; 2])
            .with_nss1(self.encoding())
            .with_nss2(none)
            .with_nss3(none)
            .with_nss4(none)
            .with_nss5(none)
            .with_nss6(none)
            .with_nss7(none)
            .with_nss8(none)
            .to_bytes()
    }
}

/// Maximum modulation constellation advertised for HE DCM.
///
/// The values are the two-bit HE PHY capability encoding, not an S31-private
/// enum. Keeping `NotSupported` distinct is important: a HE peer is not
/// necessarily able to receive DCM merely because it supports ordinary HE SU.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
#[repr(u8)]
pub enum HeDcmConstellation {
    #[default]
    NotSupported = 0,
    Bpsk = 1,
    Qpsk = 2,
    Qam16 = 3,
}

impl HeDcmConstellation {
    const fn from_encoding(encoding: u8) -> Self {
        match HeMcsMap::from_bytes([encoding, 0]).nss1().get() {
            0 => Self::NotSupported,
            1 => Self::Bpsk,
            2 => Self::Qpsk,
            _ => Self::Qam16,
        }
    }

    pub const fn supports_bpsk(self) -> bool {
        !matches!(self, Self::NotSupported)
    }

    pub const fn supports_qpsk(self) -> bool {
        matches!(self, Self::Qpsk | Self::Qam16)
    }

    pub const fn supports_16qam(self) -> bool {
        matches!(self, Self::Qam16)
    }
}

/// A parsed HE Capabilities element's fixed prefix: its HE PHY
/// Capabilities Information field and its two one-stream HE-MCS maps, and
/// what is derived from them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeCapabilities {
    pub phy: HePhyCapabilities,
    pub receive_mcs_map: HeMcsMap,
    pub transmit_mcs_map: HeMcsMap,
}

impl HeCapabilities {
    /// Of an element's fixed octets: its header and the HE MAC Capabilities go before.
    const fn of(element: &[u8; HE_CAPABILITIES_IE_MIN_LEN]) -> Self {
        let [
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            p0,
            p1,
            p2,
            p3,
            p4,
            p5,
            p6,
            p7,
            p8,
            p9,
            p10,
            r0,
            r1,
            t0,
            t1,
        ] = *element;
        Self {
            phy: HePhyCapabilities::from_bytes([p0, p1, p2, p3, p4, p5, p6, p7, p8, p9, p10]),
            receive_mcs_map: HeMcsMap::from_bytes([r0, r1]),
            transmit_mcs_map: HeMcsMap::from_bytes([t0, t1]),
        }
    }

    /// The HE-MCS the peer receives on one stream.
    pub const fn receive_nss1(self) -> HeMcsNssSupport {
        HeMcsNssSupport::one_stream_from_map(self.receive_mcs_map)
    }

    /// The HE-MCS the peer transmits on one stream.
    pub const fn transmit_nss1(self) -> HeMcsNssSupport {
        HeMcsNssSupport::one_stream_from_map(self.transmit_mcs_map)
    }

    /// Whether it has HE-MCS 0 to 7 of one stream both ways, which each HE station has
    /// (IEEE Std 802.11-2024, 27.1.1).
    pub const fn has_one_stream(self) -> bool {
        self.receive_nss1().has(HeMcsNssSupport::Mcs0To7)
            && self.transmit_nss1().has(HeMcsNssSupport::Mcs0To7)
    }

    pub const fn supports_one_ltf_800ns_gi(self) -> bool {
        self.phy.one_ltf_800ns_gi()
    }

    pub const fn supports_ldpc_coding_in_payload(self) -> bool {
        self.phy.ldpc_coding_in_payload()
    }

    /// Maximum DCM constellation the peer can transmit.
    ///
    /// HE PHY capability byte 3 bits 1:0. This is useful for the open RX
    /// policy, but is deliberately separate from [`Self::dcm_receive`].
    pub const fn dcm_transmit(self) -> HeDcmConstellation {
        HeDcmConstellation::from_encoding(self.phy.dcm_transmit())
    }

    /// Maximum DCM constellation the peer can receive.
    ///
    /// SOURCE(esp32s31)\[LINUX_IEEE80211_HE_PHY_CAP3_DCM_2026_07_29]: Linux
    /// `include/linux/ieee80211-he.h` names HE PHY capability byte 3 bits
    /// 4:3 `DCM_MAX_CONST_RX`. `libpp[trc.o]::rcGetDCMMaxRate`
    /// independently maps the same four capability levels to disabled,
    /// BPSK/MCS0, QPSK/MCS1 and 16-QAM/MCS3 for the vendor BCC path.
    pub const fn dcm_receive(self) -> HeDcmConstellation {
        HeDcmConstellation::from_encoding(self.phy.dcm_receive())
    }
}

/// The color of an HE BSS: the six-bit BSS Color subfield of the HE
/// Operation element (IEEE Std 802.11-2024, 9.4.2.248).
///
/// ```compile_fail,E0423
/// # use oer_protocols_ieee80211_wire::he::BssColor;
/// let _ = BssColor(64);
/// ```
///
/// ```
/// # use oer_protocols_ieee80211_wire::he::BssColor;
/// assert!(BssColor::new(64).is_none());
/// assert!(BssColor::new(63).is_some());
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BssColor(oer_portable_values_bounded::bits::U8<6>);

impl BssColor {
    /// Color zero: no BSS color.
    pub const ZERO: Self = Self(oer_portable_values_bounded::bits::U8::constant::<0>());

    /// `color`, when it is a BSS color, 0 to 63.
    pub const fn new(color: u8) -> Option<Self> {
        match oer_portable_values_bounded::bits::U8::new(color) {
            Ok(color) => Some(Self(color)),
            Err(_) => None,
        }
    }

    /// The color of a network that begins, of the random `octet`: 1 to 63 (IEEE Std 802.11-2024, 26.17.3.2).
    pub const fn drawn(octet: u8) -> Self {
        Self(oer_portable_values_bounded::bits::U8::field::<0>(
            (octet % 63).saturating_add(1),
        ))
    }

    /// The color its field holds.
    pub const fn from_field(field: oer_portable_values_bounded::bits::U8<6>) -> Self {
        Self(field)
    }

    /// The color.
    pub const fn get(self) -> u8 {
        self.0.get()
    }
}

/// The Max Co-Hosted BSSID Indicator of a co-hosted BSS: the BSS shares
/// its medium with up to 2^n BSSIDs (IEEE Std 802.11-2024, 9.4.2.248).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaxCoHostedBssidIndicator(u8);

impl MaxCoHostedBssidIndicator {
    /// The indicator `value`, as its octet holds it.
    pub const fn new(value: u8) -> Self {
        Self(value)
    }

    /// The indicator.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// A parsed HE Operation element: its HE Operation Parameters and BSS
/// Color Information and its Basic HE-MCS And NSS Set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeOperation {
    pub fields: HeOperationFields,
}

impl HeOperationFields {
    /// The BSS Color Information field.
    pub const fn color_information(self) -> BssColorInformation {
        let [_, _, _, color, ..] = self.to_bytes();
        BssColorInformation::from_bytes([color])
    }
}

impl HeOperation {
    pub const fn bss_color(self) -> BssColor {
        BssColor::from_field(self.fields.bss_color())
    }

    pub const fn bss_color_enabled(self) -> bool {
        !self.fields.bss_color_disabled()
    }

    pub const fn partial_bss_color(self) -> bool {
        self.fields.partial_bss_color()
    }

    /// The Basic HE-MCS And NSS Set: what each HE station of the BSS sends and receives.
    pub const fn basic_mcs_nss(self) -> HeMcsMap {
        // The last two octets.
        let [_, _, _, _, first, second] = self.fields.to_bytes();
        HeMcsMap::from_bytes([first, second])
    }
}

/// Bounded HE peer state consumed by a chip-specific register backend:
/// the HE Capabilities element's fixed prefix, the padding it implies, the
/// HE Operation element's fixed fields and its optional indicator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HePeerState {
    pub capability_prefix: [u8; HE_CAPABILITIES_IE_MIN_LEN],
    /// The packet padding the peer asks for of each constellation: its Nominal Packet Padding, or
    /// with PPE Thresholds present those of the 242-tone RU, the RU of a
    /// 20 MHz PPDU (IEEE Std 802.11-2024, 9.4.2.247.5).
    pub packet_padding: HePacketPaddings,
    pub operation: HeOperationFields,
    /// The HE Operation's Max Co-Hosted BSSID Indicator, present exactly
    /// when its Co-Hosted BSS bit is set.
    ///
    /// SOURCE(esp32s31): complete pinned
    /// `libnet80211[ieee80211_he.o]::ieee80211_parse_heopr` +0x106..0x12e passes
    /// complete-IE byte four bit seven (Co-Hosted BSS) and, when it is set,
    /// the byte at element offset 12 with the VHT Operation Information
    /// (byte four bit six) or 9 without it to `hal_he_set_co_hosted_bss`.
    pub max_co_hosted_bssid_indicator: Option<MaxCoHostedBssidIndicator>,
}

impl HePeerState {
    pub const fn default_packet_extension_duration(self) -> DefaultPeDuration {
        self.operation.default_pe()
    }

    pub const fn bss_color(self) -> BssColor {
        BssColor::from_field(self.operation.bss_color())
    }

    pub const fn bss_color_enabled(self) -> bool {
        !self.operation.bss_color_disabled()
    }

    pub const fn partial_bss_color(self) -> bool {
        self.operation.partial_bss_color()
    }

    /// What the HE Operation says of the TXOP Duration RTS Threshold.
    pub const fn rts_threshold(self) -> TxopRtsSaid {
        TxopRtsSaid::from_field(self.operation.rts_threshold())
    }

    /// Raw HE Operation `ER-SU-Disable` bit.
    ///
    /// SOURCE(esp32s31): complete
    /// `libnet80211[ieee80211_he.o]::ieee80211_parse_heopr`
    /// logs complete-IE byte five bit zero as `ER-SU-Disable`, stores it at
    /// peer-state bit 10 and passes it unchanged to `libpp[hal_mac_ctl.o]::hal_he_set_ersu`.
    pub const fn extended_range_single_user_disabled(self) -> bool {
        self.operation.er_su_disabled()
    }

    pub const fn extended_range_single_user_permitted(self) -> bool {
        !self.extended_range_single_user_disabled()
    }
}

/// What a 2.4 GHz, 20 MHz, one-stream HE station advertises in its HE
/// Capabilities element: its HE MAC and HE PHY Capabilities Information and
/// the highest HE-MCS it receives and transmits on one spatial stream.
///
/// The caller owns which capabilities it can honour; this type has no
/// default profile and takes nothing from a peer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeLocalCapabilities {
    pub mac: HeMacCapabilities,
    pub phy: HePhyCapabilities,
    /// Rx HE-MCS Map ≤ 80 MHz, one spatial stream.
    pub receive: HeMcsNssSupport,
    /// Tx HE-MCS Map ≤ 80 MHz, one spatial stream.
    pub transmit: HeMcsNssSupport,
}

/// The Supported Channel Width Set of an HE PHY Capabilities Information
/// field, as far as a 24-octet element carries it: the widths up to 80 MHz,
/// whose HE-MCS maps are the element's only ones.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.247.3 (HE PHY Capabilities
/// Information field, Supported Channel Width Set: B0 40 MHz in the
/// 2.4 GHz band, B1 40 and 80 MHz in the 5 and 6 GHz bands; B2 and B3 name
/// 160 MHz and 80+80 MHz, whose maps this element does not hold); clause
/// numbers as Linux `include/linux/ieee80211-he.h` cites them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeChannelWidthSet(ChannelWidthSetField);

/// What an HE Operation element says of the TXOP Duration RTS Threshold (IEEE Std 802.11-2024,
/// 26.2.1).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TxopRtsSaid {
    /// 0, or no element: what the station goes by stays.
    #[default]
    Unchanged,
    /// 1023: the rule is off.
    Off,
    /// The rule holds with this.
    At(HeTxopDurationRtsThreshold),
}

impl TxopRtsSaid {
    /// Of the field.
    pub const fn from_field(field: oer_portable_values_bounded::bits::U16<10>) -> Self {
        match (field.get(), HeTxopDurationRtsThreshold::new(field.get())) {
            (_, Some(threshold)) => Self::At(threshold),
            (0, None) => Self::Unchanged,
            (_, None) => Self::Off,
        }
    }
}

/// Finite HE TXOP Duration RTS Threshold in the element's native 32-µs
/// units (IEEE Std 802.11-2024, 9.4.2.248, HE Operation Parameters).
///
/// Two codes are no time and do not construct this type: 0, which changes nothing, and 1023, which
/// switches the rule off ([`TxopRtsSaid`]).
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct HeTxopDurationRtsThreshold(core::num::NonZeroU16);

impl HeTxopDurationRtsThreshold {
    /// Admit an enabled threshold in the range 1 through 1022.
    pub const fn new(units_32_us: u16) -> Option<Self> {
        if units_32_us >= 0x03ff {
            return None;
        }
        match core::num::NonZeroU16::new(units_32_us) {
            Some(units) => Some(Self(units)),
            None => None,
        }
    }

    /// The span of the domain `D` the threshold lasts: at most 1022 * 32 µs.
    pub const fn span<D>(self) -> oer_portable_time_values::DomainDuration<D> {
        oer_portable_time_values::DomainDuration::from_micros(
            (self.0.get() as u64).wrapping_mul(32),
        )
    }
}

oer_portable_values_wire::bitfield! {
    /// The Supported Channel Width Set subfield's bits this element names,
    /// and the seven-bit subfield they lie in.
    struct ChannelWidthSetField[1] (little) {
        ghz2_4_mhz40, with_ghz2_4_mhz40: bool = 0..1;
        ghz5_mhz40_80, with_ghz5_mhz40_80: bool = 1..2;
        set, with_set: (u8) = 0..7, view;
    }
}

impl HeChannelWidthSet {
    /// 20 MHz only, in any band.
    pub const MHZ20: Self = Self(ChannelWidthSetField::from_bytes([0]));
    /// B0: 40 MHz in the 2.4 GHz band.
    pub const GHZ2_4_MHZ40: Self = Self(Self::MHZ20.0.with_ghz2_4_mhz40(true));
    /// B1: 40 and 80 MHz in the 5 and 6 GHz bands.
    pub const GHZ5_MHZ40_80: Self = Self(Self::MHZ20.0.with_ghz5_mhz40_80(true));

    /// The widths of either set.
    pub const fn union(self, other: Self) -> Self {
        Self(
            self.0
                .with_ghz2_4_mhz40(self.0.ghz2_4_mhz40() || other.0.ghz2_4_mhz40())
                .with_ghz5_mhz40_80(self.0.ghz5_mhz40_80() || other.0.ghz5_mhz40_80()),
        )
    }

    /// The field's value.
    pub const fn field(self) -> oer_portable_values_bounded::bits::U8<7> {
        self.0.set()
    }
}

/// The complete HE Capabilities element advertising `local`.
///
/// The element's 24 octets fix three fields, which the encoder owns whatever
/// `local` holds: the Supported Channel Width Set (`widths`, at most 80 MHz),
/// PPE Thresholds Present (clear: the element
/// carries no PPE Thresholds field) and, in both HE-MCS maps, every spatial
/// stream after the first as not supported. Without a 160 MHz or 80+80 MHz
/// width the Supported HE-MCS And NSS Set holds only the ≤ 80 MHz maps.
///
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.247.1 (HE Capabilities element
/// format) and 9.4.2.247.4 (Supported HE-MCS And NSS Set field); clause
/// numbers as Linux `include/linux/ieee80211-he.h` cites them, the standard's
/// text not consulted.
pub const fn he_capability_ie(
    local: HeLocalCapabilities,
    widths: HeChannelWidthSet,
) -> [u8; HE_CAPABILITIES_IE_MIN_LEN] {
    let [m0, m1, m2, m3, m4, m5] = local.mac.to_bytes();
    let [p0, p1, p2, p3, p4, p5, p6, p7, p8, p9, p10] = local
        .phy
        .with_channel_width_set(widths.field())
        .with_ppe_present(false)
        .to_bytes();
    let [r0, r1] = local.receive.one_stream_map();
    let [t0, t1] = local.transmit.one_stream_map();
    [
        ElementId::EXTENSION.value(),
        const { crate::encoding::octet::<{ HE_CAPABILITIES_IE_MIN_LEN - 2 }>() },
        ElementIdExtension::HE_CAPABILITIES.value(),
        m0,
        m1,
        m2,
        m3,
        m4,
        m5,
        p0,
        p1,
        p2,
        p3,
        p4,
        p5,
        p6,
        p7,
        p8,
        p9,
        p10,
        r0,
        r1,
        t0,
        t1,
    ]
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeElementError {
    WrongElement,
    LengthMismatch,
    TooShort,
    WrongExtension,
}

/// The packet padding a peer asks for (IEEE Std 802.11-2024, 9.4.2.247.3
/// and .5): none, 8 µs or 16 µs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum HePacketPadding {
    #[default]
    /// No additional packet padding or protection exchange.
    None,
    /// Eight microseconds of nominal packet padding.
    Us8,
    /// Sixteen microseconds of nominal packet padding.
    Us16,
}

impl HePacketPadding {
    /// The padding a Nominal Packet Padding code names. Code 3 is reserved (IEEE Std 802.11-2024,
    /// 9.4.2.247.3), and what a receiver of it does is undefined (9.2.2): the longest is given, so the
    /// peer has no less time than it wanted, whatever it meant. The vendor's gives none.
    pub const fn from_nominal_code(code: oer_portable_values_bounded::bits::U8<2>) -> Self {
        match code.get() {
            0 => Self::None,
            1 => Self::Us8,
            _ => Self::Us16,
        }
    }

    /// How long it is.
    pub const fn span<D>(self) -> oer_portable_time_values::DomainDuration<D> {
        oer_portable_time_values::DomainDuration::from_micros(match self {
            Self::None => 0,
            Self::Us8 => 8,
            Self::Us16 => 16,
        })
    }
}

/// The packet padding that a peer asks for of each constellation, in a PPDU of one stream over the
/// 242-tone RU, that of a 20 MHz channel.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HePacketPaddings {
    pub bpsk: HePacketPadding,
    pub qpsk: HePacketPadding,
    pub qam16: HePacketPadding,
    pub qam64: HePacketPadding,
    pub qam256: HePacketPadding,
}

impl HePacketPaddings {
    /// `padding` of every constellation.
    pub const fn all(padding: HePacketPadding) -> Self {
        Self {
            bpsk: padding,
            qpsk: padding,
            qam16: padding,
            qam64: padding,
            qam256: padding,
        }
    }

    /// By the thresholds of a RU that `thresholds` begins with, if it names the 242-tone RU; with none
    /// for that RU no constellation asks for any (IEEE Std 802.11-2024, 26.12 and Table 26-13).
    ///
    /// A PPDU with DCM goes by the next RU's. None of ours has it.
    const fn of(thresholds: PpeFields) -> Self {
        if !thresholds.ru0() {
            return Self::all(HePacketPadding::None);
        }
        // The constellation's index (Table 9-379) against the two thresholds, of which 7 is none and
        // no index reaches it.
        const fn asked(index: u8, thresholds: PpeFields) -> HePacketPadding {
            const NONE: u8 = 7;
            let (ppet8, ppet16) = (thresholds.ppet8(), thresholds.ppet16());
            if index >= ppet16 && (index > ppet8 || ppet8 == NONE) {
                HePacketPadding::Us16
            } else if index >= ppet8 && index < ppet16 {
                HePacketPadding::Us8
            } else {
                HePacketPadding::None
            }
        }
        Self {
            bpsk: asked(0, thresholds),
            qpsk: asked(1, thresholds),
            qam16: asked(2, thresholds),
            qam64: asked(3, thresholds),
            qam256: asked(4, thresholds),
        }
    }
}

oer_portable_values_wire::bitfield! {
    /// The Default PE Duration subfield of the HE Operation Parameters, in
    /// units of 4 µs; codes 5 to 7 are reserved (IEEE Std 802.11-2024,
    /// 9.4.2.248).
    pub enum DefaultPeDuration: u8 [3] {
        Us0 = 0,
        Us4 = 1,
        Us8 = 2,
        Us12 = 3,
        Us16 = 4,
        Reserved5 = 5,
        Reserved6 = 6,
        Reserved7 = 7,
    }
}

/// The extension element `element`, split into its fixed `MINIMUM_LEN`-byte
/// prefix (header included) and the optional bytes after it.
fn validate_extension<const MINIMUM_LEN: usize>(
    element: &[u8],
    extension: ElementIdExtension,
) -> Result<(&[u8; MINIMUM_LEN], &[u8]), HeElementError> {
    if element.first().copied().map(ElementId::new) != Some(ElementId::EXTENSION) {
        return Err(HeElementError::WrongElement);
    }
    let Some(declared_len) = element.get(1).copied() else {
        return Err(HeElementError::TooShort);
    };
    if usize::from(declared_len).checked_add(2) != Some(element.len()) {
        return Err(HeElementError::LengthMismatch);
    }
    let mut reader = oer_portable_values_wire::Reader::new(element);
    let prefix = reader
        .array::<MINIMUM_LEN>()
        .map_err(|_| HeElementError::TooShort)?;
    let tail = reader.remaining();
    if prefix.get(2).copied().map(ElementIdExtension::new) != Some(extension) {
        return Err(HeElementError::WrongExtension);
    }
    Ok((prefix, tail))
}

/// The octets of an HE network's two elements.
pub const HE_NETWORK_ELEMENTS_LEN: usize = HE_CAPABILITIES_IE_MIN_LEN + HE_OPERATION_IE_MIN_LEN;

/// What an access point says of its HE, the color of its network apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeAdvertisement {
    capability: [u8; HE_CAPABILITIES_IE_MIN_LEN],
    operation: HeOperationFields,
}

impl HeAdvertisement {
    /// An access point of 20 MHz in 2.4 GHz that has what `local` says and runs its network by `operation`, whose
    /// color is each network's own; each HE station of it has `basic` of one stream both ways.
    pub const fn new(
        local: HeLocalCapabilities,
        operation: HeOperationFields,
        basic: HeMcsNssSupport,
    ) -> Self {
        let [o0, o1, o2, color, _, _] = operation.to_bytes();
        let [b0, b1] = basic.one_stream_map();
        Self {
            capability: he_capability_ie(local, HeChannelWidthSet::MHZ20),
            operation: HeOperationFields::from_bytes([o0, o1, o2, color, b0, b1]),
        }
    }

    /// The network that has `color` from its start to its end.
    pub fn network(&self, color: BssColor) -> HeNetwork {
        let mut elements = [0; HE_NETWORK_ELEMENTS_LEN];
        let operation = self.operation.with_bss_color(color.0).to_bytes();
        let head = [
            ElementId::EXTENSION.value(),
            const { crate::encoding::octet::<{ HE_OPERATION_IE_MIN_LEN - 2 }>() },
            ElementIdExtension::HE_OPERATION.value(),
        ];
        crate::encoding::write_array::<0, _, _>(&mut elements, &self.capability);
        crate::encoding::write_array::<HE_CAPABILITIES_IE_MIN_LEN, _, _>(&mut elements, &head);
        crate::encoding::write_array::<{ HE_CAPABILITIES_IE_MIN_LEN + 3 }, _, _>(
            &mut elements,
            &operation,
        );
        HeNetwork { elements, color }
    }
}

/// An HE network of an access point: what its frames say of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeNetwork {
    elements: [u8; HE_NETWORK_ELEMENTS_LEN],
    color: BssColor,
}

impl HeNetwork {
    /// Its HE Capabilities and HE Operation elements, which go one behind the other in the Beacon, the Probe Response and
    /// the (Re)Association Response (IEEE Std 802.11-2024, 9.3.3.2, 9.3.3.6, 9.3.3.8 and 9.3.3.10).
    pub const fn elements(&self) -> &[u8; HE_NETWORK_ELEMENTS_LEN] {
        &self.elements
    }

    /// The color that each HE PPDU of it carries.
    pub const fn color(&self) -> BssColor {
        self.color
    }
}

/// The HE Capabilities among the elements `bytes`: none where there is no such element, or the first does not hold one.
pub fn he_capabilities_among(bytes: &[u8]) -> Option<HeCapabilities> {
    let mut remaining = oer_portable_values_wire::Reader::new(bytes);
    while let [id, length, ..] = *remaining.remaining() {
        let Ok(record) = remaining.take(usize::from(length).checked_add(2)?) else {
            return None;
        };
        if ElementId::new(id) == ElementId::EXTENSION
            && record.get(2).copied().map(ElementIdExtension::new)
                == Some(ElementIdExtension::HE_CAPABILITIES)
        {
            return record.first_chunk().map(HeCapabilities::of);
        }
    }
    None
}

pub fn parse_he_capabilities(element: &[u8]) -> Result<HeCapabilities, HeElementError> {
    let (element, _) = validate_extension::<HE_CAPABILITIES_IE_MIN_LEN>(
        element,
        ElementIdExtension::HE_CAPABILITIES,
    )?;
    Ok(HeCapabilities::of(element))
}

pub fn parse_he_operation(element: &[u8]) -> Result<HeOperation, HeElementError> {
    let (element, _) =
        validate_extension::<HE_OPERATION_IE_MIN_LEN>(element, ElementIdExtension::HE_OPERATION)?;
    let mut reader = oer_portable_values_wire::Reader::new(element);
    reader.take(3).map_err(|_| HeElementError::TooShort)?;
    let fields =
        HeOperationFields::from_bytes(reader.read().map_err(|_| HeElementError::TooShort)?);
    Ok(HeOperation { fields })
}

/// Recover the peer fields installed by the pinned HE capability and
/// operation parsers.
///
/// Primary evidence: complete pinned
/// `libnet80211[ieee80211_he.o]::ieee80211_parse_hecap,
/// libnet80211[ieee80211_he.o]::ieee80211_parse_heopr` bodies and their format strings. This function is
/// deliberately pure; corresponding MMIO transforms are tracked separately
/// by the hardware backend.
pub fn parse_he_peer_state(
    capability: &[u8],
    operation: &[u8],
) -> Result<HePeerState, HeElementError> {
    let (capability, thresholds) = validate_extension::<HE_CAPABILITIES_IE_MIN_LEN>(
        capability,
        ElementIdExtension::HE_CAPABILITIES,
    )?;
    let (operation, optional) =
        validate_extension::<HE_OPERATION_IE_MIN_LEN>(operation, ElementIdExtension::HE_OPERATION)?;

    let mut reader = oer_portable_values_wire::Reader::new(capability);
    reader.take(9).map_err(|_| HeElementError::TooShort)?;
    let phy = HePhyCapabilities::from_bytes(reader.read().map_err(|_| HeElementError::TooShort)?);
    let mut reader = oer_portable_values_wire::Reader::new(operation);
    reader.take(3).map_err(|_| HeElementError::TooShort)?;
    let fields =
        HeOperationFields::from_bytes(reader.read().map_err(|_| HeElementError::TooShort)?);
    let capability_prefix = *capability;
    let packet_padding = if !phy.ppe_present() {
        HePacketPaddings::all(HePacketPadding::from_nominal_code(phy.nominal_padding()))
    } else {
        // The PPE Thresholds field stands behind the HE-MCS maps, the first pair of which
        // ends the fixed prefix.
        let widths = MapsBeyond80::from_bytes([phy.channel_width_set().get()]);
        let mut behind = oer_portable_values_wire::Reader::new(thresholds);
        for present in [widths.mhz160(), widths.mhz80_80()] {
            if present {
                behind
                    .take(HE_MCS_MAPS_LEN)
                    .map_err(|_| HeElementError::TooShort)?;
            }
        }
        HePacketPaddings::of(PpeFields::from_bytes(
            behind.read().map_err(|_| HeElementError::TooShort)?,
        ))
    };

    // The optional fields after the fixed nine octets: VHT Operation
    // Information (three octets) when present, then the Max Co-Hosted
    // BSSID Indicator (one octet) of a co-hosted BSS (IEEE Std
    // 802.11-2024, 9.4.2.248).
    let max_co_hosted_bssid_indicator = if fields.co_hosted_bss() {
        let mut optional = oer_portable_values_wire::Reader::new(optional);
        if fields.vht_operation_present() {
            optional.take(3).map_err(|_| HeElementError::TooShort)?;
        }
        Some(MaxCoHostedBssidIndicator::new(
            optional.u8().map_err(|_| HeElementError::TooShort)?,
        ))
    } else {
        None
    };

    Ok(HePeerState {
        capability_prefix,
        packet_padding,
        operation: fields,
        max_co_hosted_bssid_indicator,
    })
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.247.2 (HE MAC Capabilities
    /// Information field), bit positions as Linux
    /// `include/linux/ieee80211-he.h` `IEEE80211_HE_MAC_CAP0`..`CAP5` names
    /// them; B24 is reserved.
    pub struct HeMacCapabilities[6] (little) {
        pub htc_he, with_htc_he: bool = 0..1;
        pub twt_requester, with_twt_requester: bool = 1..2;
        pub twt_responder, with_twt_responder: bool = 2..3;
        pub dynamic_fragmentation, with_dynamic_fragmentation: (u8) = 3..5;
        pub maximum_fragmented_msdus_exponent, with_maximum_fragmented_msdus_exponent: (u8) = 5..8;
        pub minimum_fragment_size, with_minimum_fragment_size: (u8) = 8..10;
        pub trigger_frame_mac_padding, with_trigger_frame_mac_padding: (u8) = 10..12;
        pub multi_tid_aggregation_rx, with_multi_tid_aggregation_rx: (u8) = 12..15;
        pub link_adaptation, with_link_adaptation: (u8) = 15..17;
        pub all_ack, with_all_ack: bool = 17..18;
        pub trs, with_trs: bool = 18..19;
        pub bsr, with_bsr: bool = 19..20;
        pub broadcast_twt, with_broadcast_twt: bool = 20..21;
        pub ba_bitmap_32_bit, with_ba_bitmap_32_bit: bool = 21..22;
        pub mu_cascading, with_mu_cascading: bool = 22..23;
        pub ack_enabled_aggregation, with_ack_enabled_aggregation: bool = 23..24;
        pub om_control, with_om_control: bool = 25..26;
        pub ofdma_random_access, with_ofdma_random_access: bool = 26..27;
        pub maximum_ampdu_length_exponent_extension, with_maximum_ampdu_length_exponent_extension: (u8) = 27..29;
        pub amsdu_fragmentation, with_amsdu_fragmentation: bool = 29..30;
        pub flexible_twt_schedule, with_flexible_twt_schedule: bool = 30..31;
        pub rx_control_frame_to_multi_bss, with_rx_control_frame_to_multi_bss: bool = 31..32;
        pub bsrp_bqrp_ampdu_aggregation, with_bsrp_bqrp_ampdu_aggregation: bool = 32..33;
        pub qtp, with_qtp: bool = 33..34;
        pub bqr, with_bqr: bool = 34..35;
        pub psr_responder, with_psr_responder: bool = 35..36;
        pub ndp_feedback_report, with_ndp_feedback_report: bool = 36..37;
        pub ops, with_ops: bool = 37..38;
        pub amsdu_not_under_ba_in_ack_enabled_ampdu, with_amsdu_not_under_ba_in_ack_enabled_ampdu: bool = 38..39;
        pub multi_tid_aggregation_tx, with_multi_tid_aggregation_tx: (u8) = 39..42;
        pub subchannel_selective_transmission, with_subchannel_selective_transmission: bool = 42..43;
        pub ul_2x996_tone_ru, with_ul_2x996_tone_ru: bool = 43..44;
        pub om_control_ul_mu_data_disable_rx, with_om_control_ul_mu_data_disable_rx: bool = 44..45;
        pub dynamic_sm_power_save, with_dynamic_sm_power_save: bool = 45..46;
        pub punctured_sounding, with_punctured_sounding: bool = 46..47;
        pub ht_and_vht_trigger_frame_rx, with_ht_and_vht_trigger_frame_rx: bool = 47..48;
    }
}

oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.247.3 (HE PHY Capabilities
    /// Information field), bit positions as Linux
    /// `include/linux/ieee80211-he.h` `IEEE80211_HE_PHY_CAP0`..`CAP10` names
    /// them. B0 is reserved; B80 is named after Linux
    /// `IEEE80211_HE_PHY_CAP10_HE_MU_M1RU_MAX_LTF`, the standard's text not
    /// consulted.
    pub struct HePhyCapabilities[11] (little) {
        pub channel_width_set, with_channel_width_set: (u8) = 1..8;
        pub device_class_a, with_device_class_a: bool = 12..13;
        /// The peer can decode LDPC coding in an HE payload.
        ///
        /// SOURCE(esp32s31)\[BLOB_LIBNET80211_HE_CAP_LDPC]: complete
        /// `libnet80211[ieee80211_he.o]::ieee80211_parse_hecap`
        /// (size `0x362`) reads HE PHY capability byte one at element offset ten,
        /// shifts it by five and masks one before publishing the decoded field in
        /// its complete capability diagnostic. The same function subsequently
        /// copies the complete 24-byte bounded prefix into peer state. This is
        /// independent of the peer's DCM receive constellation.
        pub ldpc_coding_in_payload, with_ldpc_coding_in_payload: bool = 13..14;
        /// The peer can receive the optional HE SU 1x HE-LTF / 0.8-us GI form.
        ///
        /// SOURCE(esp32s31)\[LINUX_IEEE80211_HE_PHY_CAP1_GI_2026_07_29]: Linux v6.12
        /// `include/linux/ieee80211.h` names HE PHY capability byte 1 bit `0x40`
        /// `HE_LTF_AND_GI_FOR_HE_PPDUS_0_8US`. The S31 oracle's ordinary
        /// `libpp[pp_he.o]::ppSelectTxFormat` never emits GI/LTF selector zero,
        /// while hardware tests against a peer with this bit clear rejected
        /// selector zero for MCS0 through MCS9 and accepted selectors one through
        /// three.
        pub one_ltf_800ns_gi, with_one_ltf_800ns_gi: bool = 14..15;
        pub ndp_4x_ltf_3200ns_gi, with_ndp_4x_ltf_3200ns_gi: bool = 17..18;
        /// The peer can transmit HE STBC below 80 MHz.
        ///
        /// HE PHY capability byte 2 bit 2; local receive support is a separate
        /// backend capability.
        pub stbc_transmit_under_80_mhz, with_stbc_transmit_under_80_mhz: bool = 18..19;
        /// The peer can receive HE STBC below 80 MHz.
        ///
        /// SOURCE(esp32s31)\[BLOB_LIBNET80211_HE_CAP_STBC]: complete
        /// `libnet80211[ieee80211_he.o]::ieee80211_add_hecap` copies
        /// `g_phy_cap_rx_stbc` into HE PHY capability byte 2 bit 3. Complete
        /// `esp_wifi_enable_rx_stbc` owns that one-byte capability flag and the
        /// corresponding interface-state bits.
        pub stbc_receive_under_80_mhz, with_stbc_receive_under_80_mhz: bool = 19..20;
        pub ul_mu_partial_bandwidth_mu_mimo, with_ul_mu_partial_bandwidth_mu_mimo: bool = 23..24;
        pub dcm_transmit, with_dcm_transmit: u8 = 24..26;
        pub dcm_receive, with_dcm_receive: u8 = 27..29;
        pub su_beamformee, with_su_beamformee: bool = 32..33;
        pub beamformee_sts_under_80_mhz, with_beamformee_sts_under_80_mhz: (u8) = 34..37;
        pub ng16_su_feedback, with_ng16_su_feedback: bool = 46..47;
        pub ng16_mu_feedback, with_ng16_mu_feedback: bool = 47..48;
        pub codebook_size_42_su, with_codebook_size_42_su: bool = 48..49;
        pub codebook_size_75_mu, with_codebook_size_75_mu: bool = 49..50;
        /// The peer can send SU beamforming feedback in a Trigger frame response.
        pub triggered_su_beamforming_feedback, with_triggered_su_beamforming_feedback: bool = 50..51;
        /// The peer can send partial-bandwidth MU feedback in a Trigger response.
        pub triggered_mu_beamforming_partial_bandwidth_feedback, with_triggered_mu_beamforming_partial_bandwidth_feedback: bool = 51..52;
        /// The peer can send CQI feedback in a Trigger frame response.
        ///
        /// HE PHY capability byte 6 bit 4. This is distinct from
        /// [`Self::non_triggered_cqi_feedback`].
        pub triggered_cqi_feedback, with_triggered_cqi_feedback: bool = 52..53;
        pub ppe_present, with_ppe_present: bool = 55..56;
        pub he_ppdu_20_mhz_in_40_mhz_2g, with_he_ppdu_20_mhz_in_40_mhz_2g: bool = 65..66;
        /// The peer can send CQI feedback without a Trigger frame.
        ///
        /// HE PHY capability byte 9 bit 1.
        pub non_triggered_cqi_feedback, with_non_triggered_cqi_feedback: bool = 73..74;
        pub nominal_padding, with_nominal_padding: (u8) = 78..80;
        pub mu_ppdu_more_than_one_ru_maximum_ltf, with_mu_ppdu_more_than_one_ru_maximum_ltf: bool = 80..81;
    }
}
oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.248 (HE Operation element).
    pub struct HeOperationFields[6] (little) {
        pub default_pe, with_default_pe: (DefaultPeDuration) = 0..3;
        pub rts_threshold, with_rts_threshold: (u16) = 4..14;
        pub vht_operation_present, with_vht_operation_present: bool = 14..15;
        pub co_hosted_bss, with_co_hosted_bss: bool = 15..16;
        pub er_su_disabled, with_er_su_disabled: bool = 16..17;
        pub bss_color, with_bss_color: (u8) = 24..30;
        pub partial_bss_color, with_partial_bss_color: bool = 30..31;
        pub bss_color_disabled, with_bss_color_disabled: bool = 31..32;
        pub basic_mcs_nss, with_basic_mcs_nss: {u16} = 32..48;
    }
}
oer_portable_values_wire::bitfield! {
    /// The BSS Color Information field of an HE Operation element alone, its fourth octet.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.248 (HE Operation element).
    pub struct BssColorInformation[1] (little) {
        pub color, with_color: (u8) = 0..6;
        pub partial, with_partial: bool = 6..7;
        pub disabled, with_disabled: bool = 7..8;
    }
}
oer_portable_values_wire::bitfield! {
    /// Non-MU-MIMO HE-SIG-B User field.
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11.8 (HE-SIG-B field).
    pub struct SigBNonMimoUserFields[4] (little) {
        pub station_id, with_station_id: u16 = 0..11;
        pub nsts, with_nsts: u8 = 11..14;
        pub beamformed, with_beamformed: bool = 14..15;
        pub mcs, with_mcs: u8 = 15..19;
        pub dcm, with_dcm: bool = 19..20;
        pub coding, with_coding: (SigBCoding) = 20..21;
    }
}
oer_portable_values_wire::bitfield! {
    /// MU-MIMO HE-SIG-B User field; bit 19 is reserved.
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11.8 (HE-SIG-B field).
    pub struct SigBMimoUserFields[4] (little) {
        pub station_id, with_station_id: u16 = 0..11;
        pub spatial_configuration, with_spatial_configuration: u8 = 11..15;
        pub mcs, with_mcs: u8 = 15..19;
        pub coding, with_coding: (SigBCoding) = 20..21;
    }
}
oer_portable_values_wire::bitfield! {
    /// The Coding subfield of an HE-SIG-B user field: BCC or LDPC.
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11.8 (HE-SIG-B field, Table
    /// 27-29 and Table 27-30).
    pub enum SigBCoding: u8 [1] { Bcc = 0, Ldpc = 1 }
}
oer_portable_values_wire::bitfield! {
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.247.4 (Supported HE-MCS And NSS Set field).
    pub struct HeMcsMap[2] (little) {
        pub nss1, with_nss1: (u8) = 0..2;
        pub nss2, with_nss2: (u8) = 2..4;
        pub nss3, with_nss3: (u8) = 4..6;
        pub nss4, with_nss4: (u8) = 6..8;
        pub nss5, with_nss5: (u8) = 8..10;
        pub nss6, with_nss6: (u8) = 10..12;
        pub nss7, with_nss7: (u8) = 12..14;
        pub nss8, with_nss8: (u8) = 14..16;
    }
}

impl HeMcsMap {
    /// Whether a device of `map` has everything of this set: each HE-MCS of each number of streams.
    pub fn is_met_by(self, map: Self) -> bool {
        let of = HeMcsNssSupport::of_code;
        self.codes()
            .into_iter()
            .zip(map.codes())
            .all(|(asked, has)| of(has).has(of(asked)))
    }

    /// Its codes, from one stream to eight.
    const fn codes(self) -> [oer_portable_values_bounded::bits::U8<2>; 8] {
        [
            self.nss1(),
            self.nss2(),
            self.nss3(),
            self.nss4(),
            self.nss5(),
            self.nss6(),
            self.nss7(),
            self.nss8(),
        ]
    }

    /// Whether a device of one spatial stream that has `one_stream` of it has everything of this set.
    pub fn is_within(self, one_stream: HeMcsNssSupport) -> bool {
        let [one, further @ ..] = self.codes();
        one_stream.has(HeMcsNssSupport::of_code(one))
            && further
                .iter()
                .all(|streams| *streams == Self::NOT_SUPPORTED)
    }

    /// The Max HE-MCS For n SS code of a stream that is not supported.
    pub const NOT_SUPPORTED: oer_portable_values_bounded::bits::U8<2> =
        oer_portable_values_bounded::bits::U8::constant::<3>();
}
oer_portable_values_wire::bitfield! {
    /// Which HE-MCS maps an HE Capabilities element has beyond those of 80 MHz: a receive and
    /// a transmit map for each of these bits of its Supported Channel Width Set.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.247.4, Table 9-377.
    struct MapsBeyond80[1] (little) {
        mhz160, with_mhz160: bool = 2..3;
        mhz80_80, with_mhz80_80: bool = 3..4;
    }
}

/// Octets of a receive and a transmit HE-MCS map together.
/// SOURCE: IEEE Std 802.11-2024, 9.4.2.247.4, Figure 9-901.
const HE_MCS_MAPS_LEN: usize = 4;

oer_portable_values_wire::bitfield! {
    /// The first thresholds of a PPE Thresholds field: those of one stream in the smallest RU.
    /// SOURCE: IEEE Std 802.11-2024, 9.4.2.247.5 (PPE Thresholds field).
    pub struct PpeFields[2] (little) {
        pub ru0, with_ru0: bool = 3..4;
        pub ppet16, with_ppet16: u8 = 7..10;
        pub ppet8, with_ppet8: u8 = 10..13;
    }
}

oer_portable_values_wire::bitfield! {
    /// RU Allocation encoding with one MU-MIMO group count.
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11.8 (HE-SIG-B RU Allocation subfield).
    pub struct SingleGroupRuAllocationCode[1] (little) {
        pub low3, with_low3: u8 = 0..3;
    }
}
oer_portable_values_wire::bitfield! {
    /// RU Allocation encoding with two MU-MIMO group counts.
    /// SOURCE: IEEE Std 802.11-2024, 27.3.11.8 (HE-SIG-B RU Allocation subfield).
    pub struct TwoGroupRuAllocationCode[1] (little) {
        pub first_group, with_first_group: u8 = 2..4;
        pub second_group, with_second_group: u8 = 0..2;
    }
}

#[cfg(test)]
pub(crate) mod tests;

// `slice::get` is not const-stable in the pinned toolchain. Checked splitting
// retains the same refused-index semantics without indexing or a panic.
const fn const_get<T>(values: &[T], index: usize) -> Option<&T> {
    match values.split_at_checked(index) {
        Some((_, tail)) => match tail.split_first() {
            Some((value, _)) => Some(value),
            None => None,
        },
        None => None,
    }
}
