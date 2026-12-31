//! The command memory over the journal of register accesses, and the chip's routes.

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{Answers, JournalLog, Unmarked, compare_runs};
use oer_soc_espressif_esp32s31_pac::analog_i2c::{self, Host, Route};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;

use super::*;

/// The normal profile's way to a block on each host, written out, and an address that no host serves.
/// SOURCE: ROM_REV0_PHY_I2C (the normal profile's block table).
#[test]
fn a_byte_is_routed_by_the_normal_profile_and_one_of_no_host_is_none() {
    let route = |code, host, read_select| Route {
        request_code: code,
        command_code: code,
        host,
        read_select,
        read_mask_bits: 24,
    };
    for (address, way) in [
        (
            analog_i2c::bbtop::rf_close_control::ADDRESS,
            route(0x67, Host::Host1, 4),
        ),
        (
            analog_i2c::txrf::byte_0a_opaque::PHY_SET_RATE_CLASS.address(),
            route(0x6b, Host::Host1, 8),
        ),
        (
            analog_i2c::saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR
                .address(),
            route(0x69, Host::Host0, 0x800),
        ),
    ] {
        let byte = routed(address).expect("a host serves it");
        assert_eq!((byte.route(), byte.address()), (way, address));
    }
    assert_eq!(routed(Address::new(0xff, 0)), None);
    let field = analog_i2c::txrf::byte_0a_opaque::PHY_SET_RATE_CLASS;
    let on_its_byte = routed_field(field).expect("a host serves it");
    assert!(field.same_lanes(on_its_byte));
}

#[test]
fn the_command_memory_holds_each_slot_s_entry_in_slot_order() {
    let entry = |slot: Index<45>| {
        let slot = u8::try_from(slot.get()).expect("45 slots");
        (Address::new(0x60 | (slot & 0xf), slot), !slot)
    };
    let difference = compare_runs(
        || FromFacts,
        |log| load_command_memory(&mut command_memory(log), entry),
        |log| {
            let mut ram = command_memory(log);
            for slot in 0..45u8 {
                let index = Index::new(usize::from(slot)).expect("45 slots");
                ram.write_command_memory(index, |w| {
                    w.set_block(0x60 | (slot & 0xf))
                        .set_register(slot)
                        .set_data(!slot);
                });
            }
        },
    );
    assert_eq!(difference, None);
}

/// The command memory over `log`.
fn command_memory<A: Answers>(
    log: &mut JournalLog<A, Unmarked>,
) -> PhyI2cCommandRam<Hooked<'_, JournalLog<A, Unmarked>, instances::I2cAnaMstMem>> {
    PhyI2cCommandRam::new(Block::hooked_at(log, instances::I2cAnaMstMem))
}
