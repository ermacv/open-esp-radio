//! Which instruction made the access that the bus refused
//! ([`Platform::failed_access`](oer_soc_espressif_family_contracts_platform::Platform)).
//!
//! The hart goes on behind a load or a store, so it is told of a refusal some instructions later,
//! and `mepc` is of one of those. The core keeps the instructions of the refused accesses in
//! registers of its own. An access that the memory attributes or the protection refuse is told at
//! once: `mepc` is its own, and those registers are zero. SOURCE: HW_S31_REFUSED_ACCESS_20261227;
//! ESP-IDF b30ad8ba, `components/riscv/include/riscv/rv_utils.h`,
//! `rv_utils_asynchronous_bus_get_error_pc`.
//!
//! The registers are read in the fatal path, without a wait, a memory access or a panic.

/// The core's registers, by their numbers. SOURCE: HW_S31_CORE_REGISTERS_20261227; their names are
/// ESP-IDF b30ad8ba's, `components/riscv/include/riscv/csr.h`.
#[cfg(target_arch = "riscv32")]
mod number {
    pub(super) const MEXSTATUS: u16 = 0x7e1;
    pub(super) const LDPC0: u16 = 0xbe0;
    pub(super) const LDPC1: u16 = 0xbe1;
    pub(super) const STPC0: u16 = 0xbf0;
    pub(super) const STPC1: u16 = 0xbf1;
    pub(super) const STPC2: u16 = 0xbf2;
}

/// `mexstatus`: the bus refused the access.
const BUS_ERROR: u32 = 1 << 8;
/// `ldpc`, `stpc`: the register holds an instruction's address, whose own lowest bit is zero.
const HOLDS: u32 = 1;
/// The exception's code in `mcause`: under a CLIC its upper bits are the interrupted state's.
const CODE: u32 = 0xfff;
const LOAD_ACCESS_FAULT: u32 = 5;
const STORE_ACCESS_FAULT: u32 = 7;

/// What the core says of the accesses that the bus refused: the instructions of each kind, the
/// first refused first.
#[derive(Clone, Copy, Debug)]
pub(super) struct Refused {
    pub(super) mexstatus: u32,
    pub(super) loads: [u32; 2],
    pub(super) stores: [u32; 3],
}

impl Refused {
    #[cfg(target_arch = "riscv32")]
    #[inline(always)]
    pub(super) fn read() -> Self {
        use oer_portable_machine_riscv::read_custom;
        Self {
            mexstatus: super::word(read_custom::<{ number::MEXSTATUS }>()),
            loads: [
                super::word(read_custom::<{ number::LDPC1 }>()),
                super::word(read_custom::<{ number::LDPC0 }>()),
            ],
            stores: [
                super::word(read_custom::<{ number::STPC2 }>()),
                super::word(read_custom::<{ number::STPC1 }>()),
                super::word(read_custom::<{ number::STPC0 }>()),
            ],
        }
    }

    /// A host has no such registers.
    #[cfg(not(target_arch = "riscv32"))]
    pub(super) const fn read() -> Self {
        Self {
            mexstatus: 0,
            loads: [0; 2],
            stores: [0; 3],
        }
    }

    /// The instruction of the exception of cause `mcause`, whose access's address `mtval` holds:
    /// the first refused of its kind. None where `mepc` is that instruction.
    #[inline(always)]
    pub(super) fn first(&self, mcause: u32) -> Option<u32> {
        if self.mexstatus & BUS_ERROR == 0 {
            return None;
        }
        let of_the_kind: &[u32] = match mcause & CODE {
            LOAD_ACCESS_FAULT => &self.loads,
            STORE_ACCESS_FAULT => &self.stores,
            _ => return None,
        };
        of_the_kind
            .iter()
            .find(|held| **held & HOLDS != 0)
            .map(|held| held & !HOLDS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOAD: u32 = 0x3800_0005;
    const STORE: u32 = 0x3800_0007;

    /// The rows of the run on the board, HW_S31_REFUSED_ACCESS_20261227.
    #[test]
    fn the_first_refused_access_of_the_cause_s_kind_is_told() {
        let bus = |loads, stores| Refused {
            mexstatus: 0x0010_2930,
            loads,
            stores,
        };
        let stores = bus([0; 2], [0x5001_79a1, 0x5001_79ab, 0x5001_79ad]);
        assert_eq!(stores.first(STORE), Some(0x5001_79a0));
        assert_eq!(
            bus([0; 2], [0, 0, 0x5001_79a1]).first(STORE),
            Some(0x5001_79a0)
        );
        let loads = bus([0x5001_79b1, 0x5001_79bf], [0; 3]);
        assert_eq!(loads.first(LOAD), Some(0x5001_79b0));
        assert_eq!(bus([0, 0x5001_79b1], [0; 3]).first(LOAD), Some(0x5001_79b0));
        // Another kind's registers say nothing of this exception, nor of one of neither kind.
        assert_eq!(stores.first(LOAD), None);
        assert_eq!(stores.first(0x3800_0002), None);
    }

    /// The attributes refused it, so `mepc` is its own; a register that an earlier refusal left is
    /// none of this one.
    #[test]
    fn a_refusal_that_is_no_bus_s_leaves_mepc() {
        let refused = Refused {
            mexstatus: 0x0010_2a30,
            loads: [0x5001_79b1, 0],
            stores: [0; 3],
        };
        assert_eq!(refused.first(LOAD), None);
    }
}
