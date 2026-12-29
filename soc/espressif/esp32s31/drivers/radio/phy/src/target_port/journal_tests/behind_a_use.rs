//! A registration behind a use of the PHY: channels, a tracking pass, a close and a wake.
//!
//! As behind a failure ([`super::behind_a_failure`]), two registrations stand over one chip. Between them the PHY is
//! used, well or up to a wait that runs out; or every bit that it ever changed is turned over. The next one calibrates
//! as the usual one does and leaves the chip as it does.

use std::collections::BTreeMap;
use std::vec::Vec;

use oer_ip_espressif_fe_block::registers as fe;
use oer_ip_espressif_tsens_driver::TemperatureSensor;
use oer_portable_machine_model::{Direction, JournalLog, RunInstant};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_hal::analog_i2c::{Address, saradc, txrf};
use oer_soc_espressif_esp32s31_hal::radio::phy::PhyChannelWidth;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::{
    hold_wifi, release_wifi, with_phy_module,
    words::{BASEBAND_AT_40_MHZ, BASEBAND_SWITCHES, MAC_CHANNEL, PRIMARY_PLACE},
};
use oer_soc_espressif_esp32s31_testing_models::{
    analog_bus::{AnalogSpace, ReadWrite, command_of},
    facts::FromFacts,
    regions,
};

use super::behind_a_failure::{
    Chip, Late, Place, Registration, Turned, Walk, begins_from_one_state, behind, front_end,
    settings, state, word_at,
};
use super::run;
use crate::channel::{CHANNEL_14, ChannelRequest, REGISTRATION_CHANNEL};
use crate::target_port::{NoopPhyObserver, PhyFault, PhyPlace, Rf, register};
use crate::tracking::decision::{Branch, TrackingDecision};

/// What the PHY does between its registration and its end.
#[derive(Clone, Copy, Debug)]
enum Use {
    /// A channel tuned: each one that leaves words of its own.
    Channel(ChannelRequest),
    /// A tracking pass of every branch.
    Pass,
    CloseAndWake,
}

const FOURTEEN: Use = Use::Channel(ChannelRequest {
    frequency: CHANNEL_14,
    width: PhyChannelWidth::Mhz20,
});
const FORTY_ABOVE: Use = Use::Channel(ChannelRequest {
    width: PhyChannelWidth::Mhz40SecondaryAbove,
    ..REGISTRATION_CHANNEL
});
const FORTY_BELOW: Use = Use::Channel(ChannelRequest {
    width: PhyChannelWidth::Mhz40SecondaryBelow,
    ..REGISTRATION_CHANNEL
});

const USES: [Use; 5] = [
    FOURTEEN,
    FORTY_ABOVE,
    FORTY_BELOW,
    Use::Pass,
    Use::CloseAndWake,
];

/// Whether the chip's bits are turned over behind the use.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Bits {
    AsLeft,
    TurnedOver,
}

/// A registration behind a use: the bus's commands and PBUS's force tests given as the use began and as it ended, and
/// how the use ended.
struct Behind {
    next: Registration,
    began: [usize; 2],
    ended: [usize; 2],
    used: Result<(), PhyFault>,
}

fn behind_uses(uses: &[Use], late: Late, bits: Bits) -> Behind {
    let log = JournalLog::<Chip>::new(Chip::new(late));
    let log = &log;
    with_phy_module(log, |module, (mut sensor, mut supply)| {
        let mut sensor = TemperatureSensor::take(&mut sensor, &mut supply);
        let mut slot = core::mem::MaybeUninit::uninit();
        let place = PhyPlace::over(&mut slot, module, log);
        let (began, used) = {
            let mut powered = sensor.power_on_for_registration(|| (), log);
            let mut phy = run(register(place, run(powered.settled(log)), NoopPhyObserver))
                .expect("the use's registration is good");
            // What tunes RF writes a word of the MAC, so the use stands under Wi-Fi.
            hold_wifi(&mut phy.0.module);
            let began = log.answers().given();
            let mut every = uses.iter();
            let used = every.try_for_each(|&does| {
                let Rf::Open(mut open) = phy.rf() else {
                    return Err(PhyFault);
                };
                let settled = run(powered.settled(log));
                match does {
                    Use::Channel(request) => {
                        open.select_channel(settled, request, &mut NoopPhyObserver)?;
                    }
                    Use::Pass => {
                        let measured = open.measure_temperature(settled, &mut NoopPhyObserver)?;
                        let settled = run(powered.settled(log));
                        open.track(settled, NoopPhyObserver, measured.decide(EVERY))?;
                    }
                    Use::CloseAndWake => {
                        run(open.close(settled)?.wake())?;
                    }
                }
                Ok(())
            });
            release_wifi(&mut phy.0.module);
            (began, used)
        };
        let ended = log.answers().given();
        let turned = match bits {
            Bits::AsLeft => Turned::new(),
            Bits::TurnedOver => {
                turn_over_the_analog(log);
                changed(log)
            }
        };
        let mut before = state(log);
        for (place, bits) in &turned {
            *before.entry(Place::Word(*place)).or_default() ^= bits;
        }
        log.answers().begins_the_next(turned);
        let made = log.accesses().len();
        let mut powered = sensor.power_on_for_registration(|| (), log);
        run(register(place, run(powered.settled(log)), NoopPhyObserver))
            .map(drop)
            .expect("the next registration is good");
        let accesses = log.accesses().split_off(made);
        Behind {
            next: Registration { before, accesses },
            began,
            ended,
            used,
        }
    })
}

const EVERY: TrackingDecision = TrackingDecision {
    rfpll: Branch::Run,
    tx_power: Branch::Run,
    common: Branch::Run,
    transmit: Branch::Run,
};

/// The bits of the radio's three blocks that a write changed so far.
fn changed(log: &JournalLog<Chip>) -> Turned {
    let blocks = [
        regions::fe::REGION,
        regions::wifi_bb::REGION,
        regions::wifi_mac::REGION,
    ];
    // The stores made once more, whose memory says what each changed.
    let again = JournalLog::<FromFacts>::new(FromFacts);
    again.fill(0);
    let mut changed = Turned::new();
    for access in log.accesses() {
        if !blocks.contains(&access.region) || access.direction == Direction::Read {
            continue;
        }
        let place = access.place();
        let before = again.stands_at(place).unwrap_or(0);
        again.repeat(&access);
        *changed.entry(place).or_default() |= again.stands_at(place).unwrap_or(0) ^ before;
    }
    changed
}

/// Every bit of the analog registers that a command changed so far is turned over, but for the sensor's range:
/// the reset at the sensor's power-on sets it, and no model makes that one.
/// SOURCE: HW_S31_TSENS_RANGE_BEHIND_POWER_ON_20261225.
fn turn_over_the_analog(log: &JournalLog<Chip>) {
    let mut held: BTreeMap<Address, (u8, u8)> = BTreeMap::new();
    let accesses = log.accesses();
    let writes = accesses
        .iter()
        .filter(|access| access.direction == Direction::Write)
        .filter_map(command_of)
        .filter(|command| command.direction == ReadWrite::Write);
    for command in writes {
        let (byte, bits) = held.entry(command.address).or_default();
        *bits |= *byte ^ command.byte;
        *byte = command.byte;
    }
    let sensor = saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC.address();
    let answers = log.answers();
    for (address, (byte, bits)) in held {
        if address != sensor {
            let at = RunInstant::from_micros(0);
            answers.analog().written(address, byte ^ bits, at);
        }
    }
}

/// The places that a use leaves other than usual to the end of the next registration, with the bits.
fn left_for_good() -> BTreeMap<Place, u32> {
    use fe::word_0440_opaque as pulse;
    use oer_ip_espressif_coex_block::registers::{configuration, disable_control};
    // The PHY's timer of the arbiter is the fifth.
    let timer = |first: usize, stride: usize| {
        word_at(
            regions::coex::REGION,
            Offset::of_usize(first + 5 * stride).expect("an offset in a block"),
        )
    };
    BTreeMap::from([
        // The pulse of the front end's reset in a wake: cleared and set, so whole from either value.
        (
            front_end(pulse::OFFSET),
            pulse::TX_RX_RESET_BIT_25_MASK | pulse::TX_RX_RESET_BIT_26_MASK,
        ),
        // The arbiter's timer behind a request that was withdrawn: off, and each request writes its words.
        (
            timer(configuration::OFFSET, configuration::STRIDE),
            configuration::PARAMETER_2_MASK,
        ),
        (
            timer(disable_control::OFFSET, disable_control::STRIDE),
            disable_control::DISABLE_MASK,
        ),
    ])
}

/// The settings of a use that a result can be read under other than usual, those of a failure beside them.
fn settings_of_a_use() -> BTreeMap<Place, u32> {
    use fe::fbw_bt_filter_control as filters;
    let mut settings: BTreeMap<_, _> = settings().into_iter().collect();
    settings.extend(left_for_good());
    settings.extend([
        // The width of the last channel, up to the tuning at the registration's end: no result depends on it.
        // SOURCE: HW_S31_CALIBRATION_BEHIND_40_MHZ_20261229.
        (
            front_end(filters::OFFSET),
            filters::BITS_17_18_OPAQUE_MASK | filters::BITS_20_21_OPAQUE_MASK,
        ),
        (
            word_at(BASEBAND_SWITCHES.region, BASEBAND_SWITCHES.offset),
            BASEBAND_AT_40_MHZ,
        ),
        // The primary's place, in a MAC that is at rest.
        (
            word_at(MAC_CHANNEL.region, MAC_CHANNEL.offset),
            PRIMARY_PLACE,
        ),
        // What a tracking pass wrote for the temperature: written before the transmitter has a use.
        (
            Place::Analog(txrf::wifi_tx_temperature_tracking_1::ADDRESS),
            0xff,
        ),
    ]);
    settings
}

fn references() -> [Walk; 2] {
    let (cold, usual, _) = behind(Late::None);
    [cold, usual].map(Walk::of)
}

#[test]
fn a_use_leaves_nothing_for_the_next_calibration() {
    let references = references();
    let [_, usual] = references.clone().map(Walk::ended);
    let made = behind_uses(&USES, Late::None, Bits::AsLeft);
    assert!(made.used.is_ok());
    let end = begins_from_one_state(made.next, &references, &settings_of_a_use(), "every use");
    assert_eq!(end.parts_from(&usual), left_for_good());
}

/// The first, the middle and the last command of the bus in each use and in the take-down behind it, and a force test
/// where it makes any.
#[test]
fn a_use_that_fails_leaves_nothing_for_the_next_calibration() {
    let references = references();
    let settings = settings_of_a_use();
    let mut failed = 0;
    for does in USES {
        let whole = behind_uses(&[does], Late::None, Bits::AsLeft);
        let [commands, forces] = core::array::from_fn(|kind| whole.began[kind]..whole.ended[kind]);
        let picked = |given: core::ops::Range<usize>| -> Vec<usize> {
            let mut of = [given.start, given.start.midpoint(given.end), given.end - 1].to_vec();
            of.dedup();
            of
        };
        let mut late: Vec<Late> = picked(commands).into_iter().map(Late::Command).collect();
        if !forces.is_empty() {
            late.extend(picked(forces).into_iter().map(Late::Force));
        }
        for late in late {
            let made = behind_uses(&[does], late, Bits::AsLeft);
            failed += usize::from(made.used.is_err());
            let behind = std::format!("{does:?} with {late:?}");
            let _end = begins_from_one_state(made.next, &references, &settings, &behind);
        }
    }
    assert!(failed >= USES.len(), "{failed} uses failed");
}

/// Nothing that the PHY ever changed has to stand at a value for a registration to end as usual: it writes every bit.
/// This is of the end alone: a bit written late stands other while a result is read, and the tests above and those
/// behind a failure look at that.
#[test]
fn a_registration_ends_as_usual_whatever_bits_the_phy_left() {
    let [_, usual] = references().map(Walk::ended);
    let made = behind_uses(&USES, Late::None, Bits::TurnedOver);
    let left = left_for_good();
    let mut parts = Walk::of(made.next).ended().parts_from(&usual);
    parts.retain(|place, bits| *bits & !left.get(place).copied().unwrap_or(0) != 0);
    assert_eq!(parts, BTreeMap::new());
}
