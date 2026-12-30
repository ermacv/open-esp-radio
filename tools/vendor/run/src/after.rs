//! The second entries: a family's vendor function run in the machine the
//! registration left (`run_after`), against our procedure run after our
//! registration on the same journal and the same `PhyState`. Each side's
//! view holds what it made after its registration.

use oer_analysis_journal_run::{
    image::Image,
    planes::{self, Mark},
    run,
};
use oer_analysis_riscv_execute::{Memory, Reg};
use oer_portable_machine_model::JournalLog;
use oer_portable_machine_model::JournalPlaces;
use oer_portable_values_address_space::{Address, Image as Space};
use oer_soc_espressif_esp32s31_drivers_radio_phy::registers::SensedHardware;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{
    Channel14Mic, ChannelRequest, ForceTxRxDepth, NoopPhyObserver, PhyConfig, PhyGrantProtectPort,
    PhyState, PhyTxDcMode, TxDc, calibration, channel, dcode, execute_rf_close_with_hal,
    execute_rf_wake_with_hal, measure, observe_temperature_with_hal, pass,
    record::{PhyRecord, WaitSite},
    rfpll,
    tracking::{
        Branch, Busy, CalibrationBranches, Common, Measured, TrackingDecision, TrackingInputs, i2c,
    },
    tx_dc, tx_power,
};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::TemperatureShift;

use crate::{
    ours::{Counting, to_end},
    procedures,
    registration::{self, Compared, Devices, POLLS, State},
    within::{self, Within},
};

/// An argument of a second entry, as the vendor's own call gives it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Argument {
    /// A constant.
    Value(u32),
    /// The address of a data object of the image, plus an offset.
    Address {
        object: &'static str,
        offset: Within,
    },
    /// The byte at a data object's offset, as the registration left it.
    Byte {
        object: &'static str,
        offset: Within,
    },
}

/// `arguments` resolved over the image's data objects (`object`, an
/// object's address by its name) and the `memory` the registration left;
/// one that does not resolve is left unset, and the run stops at its first
/// read.
pub fn resolve(
    object: impl Fn(&str) -> Option<Address<Space>>,
    memory: &Memory,
    arguments: &[(Reg, Argument)],
) -> Vec<(Reg, u32)> {
    arguments
        .iter()
        .filter_map(|&(register, argument)| {
            let value = match argument {
                Argument::Value(value) => Some(value),
                Argument::Address {
                    object: name,
                    offset,
                    // The object's address and the offset into it: the
                    // register's word.
                } => object(name).and_then(|at| offset.at(at)).map(Address::get),
                Argument::Byte {
                    object: name,
                    offset,
                } => object(name)
                    .and_then(|at| offset.at(at))
                    .and_then(|at| within::read(memory, at, 1))
                    .and_then(|bytes| bytes.first().copied())
                    .map(u32::from),
            };
            value.map(|value| (register, value))
        })
        .collect()
}

/// What a channel comparison tunes: the centre frequency and the width's code, as the vendor's Wi-Fi layer
/// tunes it (`chm_set_current_channel`), and whether channel 14's option is on ([`Channel14Mic`]). With it on both
/// sides have a branch of their own, one way on channel 14 and another on any other.
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
pub enum Tuning {
    /// Channel 11 at 20 MHz, the vendor's own call of `phy_chip_set_chan`
    /// in `phy_bb_init`, the registration's channel
    /// ([`oer_soc_espressif_esp32s31_drivers_radio_phy::REGISTRATION_CHANNEL`] cites it).
    Eleven,
    /// Primary 6 with the secondary above: the centre 2 447 MHz, code 2.
    Above,
    /// Primary 11 with the secondary below: the centre 2 452 MHz, code 3.
    Below,
    /// Channel 14 at 20 MHz, the option off: as any channel.
    Fourteen,
    /// Channel 11 at 20 MHz with the option on.
    ElevenOption,
    /// Channel 14 at 20 MHz with the option on.
    FourteenOption,
}

impl Tuning {
    /// Our request.
    const fn request(self) -> ChannelRequest {
        match self {
            Self::Eleven | Self::ElevenOption => {
                oer_soc_espressif_esp32s31_drivers_radio_phy::REGISTRATION_CHANNEL
            }
            Self::Above => ABOVE,
            Self::Below => BELOW,
            Self::Fourteen | Self::FourteenOption => FOURTEEN,
        }
    }

    /// Channel 14's option, on for the registration too.
    const fn option(self) -> Channel14Mic {
        match self {
            Self::ElevenOption | Self::FourteenOption => Channel14Mic::On,
            Self::Eleven | Self::Above | Self::Below | Self::Fourteen => Channel14Mic::Off,
        }
    }

    /// What its row's name adds to the comparison's.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Eleven => "",
            Self::Above => "-above",
            Self::Below => "-below",
            Self::Fourteen => "-14",
            Self::ElevenOption => "-option",
            Self::FourteenOption => "-14-option",
        }
    }
}

const FOURTEEN: ChannelRequest = ChannelRequest {
    frequency: match oer_soc_espressif_esp32s31_drivers_radio_phy::TableFrequency::new(2_484) {
        Some(frequency) => frequency,
        None => panic!("2 484 MHz is a frequency of the table"),
    },
    width: oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth::Mhz20,
};

const ABOVE: ChannelRequest = ChannelRequest {
    frequency: match oer_soc_espressif_esp32s31_drivers_radio_phy::TableFrequency::new(2_447) {
        Some(frequency) => frequency,
        None => panic!("2 447 MHz is a frequency of the table"),
    },
    width: oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth::Mhz40SecondaryAbove,
};

const BELOW: ChannelRequest = ChannelRequest {
    frequency: match oer_soc_espressif_esp32s31_drivers_radio_phy::TableFrequency::new(2_452) {
        Some(frequency) => frequency,
        None => panic!("2 452 MHz is a frequency of the table"),
    },
    width: oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth::Mhz40SecondaryBelow,
};

/// Each request as the vendor's `phy_chip_set_chan` takes it: raw
/// words of its calling convention (a register boundary).
const ELEVEN_VENDOR: [u32; 2] = vendor_arguments(Tuning::Eleven.request());
const FOURTEEN_VENDOR: [u32; 2] = vendor_arguments(FOURTEEN);
const ABOVE_VENDOR: [u32; 2] = vendor_arguments(ABOVE);
const BELOW_VENDOR: [u32; 2] = vendor_arguments(BELOW);

/// `phy_set_chanfreq` passes `phy_chip_set_chan` the number `phy_mhz2ieee`
/// gives the centre and the width's code.
const fn vendor_arguments(request: ChannelRequest) -> [u32; 2] {
    [
        oer_soc_espressif_esp32s31_drivers_radio_phy::ChannelNumber::of(request.frequency).number()
            as u32,
        request.width.vendor_code() as u32,
    ]
}

/// The third and fourth argument registers.
const A2: Reg = Reg::constant::<12>();
const A3: Reg = Reg::constant::<13>();

/// The library's state, which its entries' callers point into.
const PHY_PARAM: &str = "phy_param";

/// `phy_param + 0xa8`, the address `phy_txdc_cal_init` takes.
const PHY_PARAM_A8: Argument = Argument::Address {
    object: PHY_PARAM,
    offset: Within::octets(0xa8),
};

/// `phy_param`'s byte 9, which `phy_param_track_tot` passes its children.
const PHY_PARAM_9: Argument = Argument::Byte {
    object: PHY_PARAM,
    offset: Within::octets(9),
};

/// The vendor's debug policy's two bytes of the forced pass and the forced
/// calibration track: the calibration's own threshold (bit 1 of the
/// first), zero. Ours is told the calibration's two branches run.
const FORCED_DEBUG: [u8; 2] = [2, 0];

/// The vendor's thresholds, as the policy our side is decided by: the RFPLL
/// at 15 (`phy_rfpll_cap_track_new`'s default), the TX power at 10
/// (`phy_txpwr_cal_track_new`'s relaxed threshold, `phy_param[0x1ab]` = 1;
/// BLOB_LIBPHY_PHY_PARAM_READERS_20261213), the calibration at 30
/// (`phy_cal_param_track`'s default), each a shift of at least that.
const VENDOR_RFPLL: TemperatureShift = TemperatureShift::from_degrees(15);
const VENDOR_TX_POWER: TemperatureShift = TemperatureShift::from_degrees(10);
const VENDOR_CALIBRATION: TemperatureShift = TemperatureShift::from_degrees(30);
/// The threshold of a forced track.
const FORCED: TemperatureShift = TemperatureShift::from_degrees(0);

/// Whether a branch runs at `shift` for `threshold`, as the vendor decides.
fn at(shift: TemperatureShift, threshold: TemperatureShift) -> Branch {
    if shift >= threshold {
        Branch::Run
    } else {
        Branch::Keep
    }
}

/// The vendor's decision over `inputs`, the calibration's two branches run
/// where `forced` (its debug threshold of zero).
fn vendor_decision(inputs: &TrackingInputs, forced: bool) -> TrackingDecision {
    let calibration = if forced { FORCED } else { VENDOR_CALIBRATION };
    TrackingDecision {
        rfpll: at(inputs.rfpll, VENDOR_RFPLL),
        tx_power: at(inputs.tx_power, VENDOR_TX_POWER),
        common: match at(inputs.common, calibration) {
            Branch::Run => Common::Run(Busy::GoOn),
            Branch::Keep => Common::Keep,
        },
        transmit: at(inputs.transmit, calibration),
    }
}

/// The inputs at the state's temperature now, for a child run alone.
fn inputs_now(state: &PhyState) -> TrackingInputs {
    state.tracking_inputs_at(
        state.temperature(),
        oer_portable_time_values::Instant::from_micros(0),
    )
}

/// The debug policy's two bytes of the forced RFPLL track: the RFPLL's own
/// threshold (bit 0 of the first), zero.
const FORCED_RFPLL_DEBUG: [u8; 2] = [1, 0];

/// A family whose entry runs after the registration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Family {
    /// `phy_close_rf` against `observe_temperature_with_hal` then
    /// `execute_rf_close_with_hal`, as our owner's `close` runs them.
    Close,
    /// `phy_wakeup_init` after `phy_close_rf`, against
    /// `execute_rf_wake_with_hal` after our close: the wake from the state a
    /// registration and a close leave.
    Wake,
    /// `phy_chip_set_chan` against `channel`, at a tuning.
    Channel(Tuning),
    /// `phy_param_track_tot` against `pass`.
    Pass,
    /// `phy_param_track_tot` after `phy_track_temp_debug` set the
    /// calibration's threshold to zero, against `pass` with the same debug
    /// policy: both calibration branches are due.
    PassForced,
    /// `phy_txdc_cal_init` against `tx_dc`, Wi-Fi's graph.
    TxDc,
    /// The ROM's `phy_dcode_cal_init` against `dcode`.
    Dcode,
    /// The tracking's children, as `phy_param_track_tot` calls them:
    /// `phy_rfpll_cap_track_new` after `phy_track_temp_debug(1, 0)` set
    /// its threshold to zero, against `rfpll` with the same debug policy:
    /// the correction is due.
    TrackRfpllForced,
    /// `phy_tx_i2c_track` against `tracking::i2c::track`.
    TrackWifiI2c,
    /// `phy_wifi_track_tx_power_new` against `tx_power`.
    TrackTxPower,
    /// `phy_cal_param_track` after `phy_track_temp_debug(2, 0)` set its
    /// threshold to zero, against `calibration` with the same debug
    /// policy: both its branches are due.
    TrackCalibrationForced,
}

impl Family {
    /// Channel 14's option as our side has it, from the registration on.
    const fn option(self) -> Channel14Mic {
        match self {
            Self::Channel(tuning) => tuning.option(),
            _ => Channel14Mic::Off,
        }
    }

    /// `image` with the vendor's data as this family's run has them from the registration on: channel 14's option, a
    /// byte of his state that no function of the library writes and that is zero in its initial data, so a firmware
    /// that wants it on writes it itself.
    ///
    /// SOURCE: BLOB_LIBPHY_CHANNEL_14_BRANCH_20261212 (`phy_param[38]`).
    ///
    /// # Errors
    ///
    /// The image has no `phy_param`.
    pub fn given(self, image: Image) -> Result<Image, String> {
        match self.option() {
            Channel14Mic::Off => Ok(image),
            Channel14Mic::On => crate::pairs::with_octet(image, PHY_PARAM, Within::octets(38), 1),
        }
    }

    /// The vendor's function.
    pub const fn function(self) -> &'static str {
        match self {
            Self::Close => "phy_close_rf",
            Self::Wake => "phy_wakeup_init",
            Self::Channel(_) => "phy_chip_set_chan",
            Self::Pass | Self::PassForced => "phy_param_track_tot",
            Self::TxDc => "phy_txdc_cal_init",
            Self::Dcode => "phy_dcode_cal_init",
            Self::TrackRfpllForced => "phy_rfpll_cap_track_new",
            Self::TrackWifiI2c => "phy_tx_i2c_track",
            Self::TrackTxPower => "phy_wifi_track_tx_power_new",
            Self::TrackCalibrationForced => "phy_cal_param_track",
        }
    }

    /// Ours, by its path.
    pub const fn procedure(self) -> &'static str {
        match self {
            Self::Close => {
                "oer_soc_espressif_esp32s31_drivers_radio_phy::observe_temperature_with_hal, execute_rf_close_with_hal"
            }
            Self::Wake => {
                "oer_soc_espressif_esp32s31_drivers_radio_phy::execute_rf_wake_with_hal, after our close"
            }
            Self::Channel(_) => "oer_soc_espressif_esp32s31_drivers_radio_phy::channel",
            Self::Pass => "oer_soc_espressif_esp32s31_drivers_radio_phy::{measure, pass}",
            Self::PassForced => {
                "oer_soc_espressif_esp32s31_drivers_radio_phy::{measure, pass}, the calibration's branches run"
            }
            Self::TxDc => "oer_soc_espressif_esp32s31_drivers_radio_phy::tx_dc",
            Self::Dcode => "oer_soc_espressif_esp32s31_drivers_radio_phy::dcode",
            Self::TrackRfpllForced => {
                "oer_soc_espressif_esp32s31_drivers_radio_phy::rfpll, told to run"
            }
            Self::TrackWifiI2c => {
                "oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::i2c::track"
            }
            Self::TrackTxPower => "oer_soc_espressif_esp32s31_drivers_radio_phy::tx_power",
            Self::TrackCalibrationForced => {
                "oer_soc_espressif_esp32s31_drivers_radio_phy::calibration, both branches told to run"
            }
        }
    }

    /// The vendor's arguments, as its own callers give them.
    ///
    /// - `phy_close_rf`: none. SOURCE: ESP-IDF
    ///   `components/esp_phy/src/phy_init.c`, `phy_close_rf();`.
    /// - `phy_wakeup_init`: none. SOURCE: ESP-IDF
    ///   `components/esp_phy/src/phy_init.c`, `esp_phy_enable`:
    ///   `phy_wakeup_init();` once the PHY was calibrated.
    /// - `phy_chip_set_chan`: the tuning's [`vendor_arguments`].
    /// - `phy_param_track_tot`: Wi-Fi's tracking on, Bluetooth LE's and
    ///   IEEE 802.15.4's off. SOURCE: ESP-IDF
    ///   `components/esp_phy/src/phy_common.c`,
    ///   `phy_param_track_tot(wifi_track_pll, ble_154_track_pll)`, the
    ///   Wi-Fi-only build's values.
    /// - `phy_txdc_cal_init`: `phy_param + 0xa8`, `0xf`, `0`, `0`. SOURCE:
    ///   the pinned `libphy.a`, `phy_bb_init`: `addi a0, s0, 0xa8` with `s0`
    ///   `phy_param`, `li a1, 0xf; li a2, 0x0; li a3, 0x0` before its call
    ///   of `phy_txdc_cal_init`.
    /// - The tracking's children, as `phy_param_track_tot(1, 0)` calls
    ///   them, `s0` `phy_param`. SOURCE: the pinned `libphy.a`,
    ///   `phy_param_track_tot`: `lbu a0, 0x9(s0)` before
    ///   `phy_rfpll_cap_track_new`; no argument to `phy_tx_i2c_track`;
    ///   `li a0, 0x1; lbu a1, 0x9(s0)` before
    ///   `phy_wifi_track_tx_power_new`; `lbu a0, 0x9(s0)`, `a1` and `a2` its
    ///   own two arguments before `phy_cal_param_track`.
    pub const fn arguments(self) -> &'static [(Reg, Argument)] {
        match self {
            Self::Close | Self::Wake => &[],
            Self::Channel(Tuning::Eleven | Tuning::ElevenOption) => &[
                (Reg::A0, Argument::Value(ELEVEN_VENDOR[0])),
                (Reg::A1, Argument::Value(ELEVEN_VENDOR[1])),
            ],
            Self::Channel(Tuning::Fourteen | Tuning::FourteenOption) => &[
                (Reg::A0, Argument::Value(FOURTEEN_VENDOR[0])),
                (Reg::A1, Argument::Value(FOURTEEN_VENDOR[1])),
            ],
            Self::Channel(Tuning::Above) => &[
                (Reg::A0, Argument::Value(ABOVE_VENDOR[0])),
                (Reg::A1, Argument::Value(ABOVE_VENDOR[1])),
            ],
            Self::Channel(Tuning::Below) => &[
                (Reg::A0, Argument::Value(BELOW_VENDOR[0])),
                (Reg::A1, Argument::Value(BELOW_VENDOR[1])),
            ],
            Self::Pass | Self::PassForced => {
                &[(Reg::A0, Argument::Value(1)), (Reg::A1, Argument::Value(0))]
            }
            Self::TxDc => &[
                (Reg::A0, PHY_PARAM_A8),
                (Reg::A1, Argument::Value(0xf)),
                (A2, Argument::Value(0)),
                (A3, Argument::Value(0)),
            ],
            Self::TrackRfpllForced => &[(Reg::A0, PHY_PARAM_9)],
            Self::TrackWifiI2c | Self::Dcode => &[],
            Self::TrackTxPower => &[(Reg::A0, Argument::Value(1)), (Reg::A1, PHY_PARAM_9)],
            Self::TrackCalibrationForced => &[
                (Reg::A0, PHY_PARAM_9),
                (Reg::A1, Argument::Value(1)),
                (A2, Argument::Value(0)),
            ],
        }
    }

    /// The vendor's functions run between the registration and the entry,
    /// each with its arguments.
    ///
    /// - `phy_track_temp_debug(2, 0)`: it stores its first argument at
    ///   `phy_param + 0x1b0` and its second at `phy_param + 0x1b1`; bit 1
    ///   of the first makes the second the calibration's threshold.
    ///   SOURCE: the pinned `libphy.a`, `phy_track_temp_debug`: `sb a0,
    ///   432(a5); sb a1, 433(a5)` with `a5` `phy_param` (Blobray
    ///   `function-records`); `phy_cal_param_track` reads the threshold so
    ///   (`lab/peers/esp32s31-wifi-udp-rx/main/udp_rx.c`,
    ///   `TRACK_DEBUG`).
    /// - `phy_close_rf()` before `phy_wakeup_init`: the PHY is closed
    ///   before it wakes (ESP-IDF `esp_phy_disable`, then `esp_phy_enable`).
    pub const fn between(self) -> &'static [(&'static str, &'static [(Reg, u32)])] {
        match self {
            Self::Wake => &[("phy_close_rf", &[])],
            Self::PassForced => &[(
                "phy_track_temp_debug",
                &[
                    (Reg::A0, FORCED_DEBUG[0] as u32),
                    (Reg::A1, FORCED_DEBUG[1] as u32),
                ],
            )],
            Self::TrackRfpllForced => &[(
                "phy_track_temp_debug",
                &[
                    (Reg::A0, FORCED_RFPLL_DEBUG[0] as u32),
                    (Reg::A1, FORCED_RFPLL_DEBUG[1] as u32),
                ],
            )],
            Self::TrackCalibrationForced => &[(
                "phy_track_temp_debug",
                &[
                    (Reg::A0, FORCED_DEBUG[0] as u32),
                    (Reg::A1, FORCED_DEBUG[1] as u32),
                ],
            )],
            _ => &[],
        }
    }

    /// The vendor's function whose own calls begin the procedures the
    /// report splits the entry into; none for an entry not split.
    pub const fn parent(self) -> Option<&'static str> {
        match self {
            Self::PassForced => Some("phy_cal_param_track"),
            Self::Wake => Some("phy_wakeup_init"),
            Self::TrackCalibrationForced => Some("phy_cal_param_track"),
            _ => None,
        }
    }

    /// Our procedure over `hardware`, the `state` our registration left
    /// and the `tuned` channel it answered, its waits on `counter`.
    /// What our side does before its compared part: for the pass, the
    /// measurement, an operation of its own that the pass's owner makes
    /// before the pass, so that only `pass` is compared with
    /// `phy_param_track_tot`. The vendor reads the temperature at that
    /// function's end: the pair of `phy_tsens_temp_read` says that ours stands
    /// here, and is held here.
    fn before(
        self,
        counter: &Counting<'_, Devices>,
        hardware: &mut SensedHardware<
            '_,
            JournalPlaces<'_, Devices, Mark>,
            oer_soc_espressif_esp32s31_drivers_radio_clocks::WithCalibration,
        >,
        state: &mut PhyState,
    ) -> Result<Option<Measured>, String> {
        match self {
            Self::Pass | Self::PassForced => {
                measure(counter, hardware, state, &mut NoopPhyObserver)
                    .map(Some)
                    .map_err(|error| format!("our measurement before the pass: {error:?}"))
            }
            // The close the vendor's side runs between (`between`), as our
            // owner's `close` runs it: the temperature's read, then the close.
            Self::Wake => close(counter, hardware, state)
                .map(|_| None)
                .map_err(|error| format!("our close before the wake: {error}")),
            _ => Ok(None),
        }
    }

    fn ours(
        self,
        counter: &Counting<'_, Devices>,
        hardware: &mut SensedHardware<
            '_,
            JournalPlaces<'_, Devices, Mark>,
            oer_soc_espressif_esp32s31_drivers_radio_clocks::WithCalibration,
        >,
        state: &mut PhyState,
        tuned: oer_soc_espressif_esp32s31_drivers_radio_phy::ChannelRequest,
        measured: Option<Measured>,
    ) -> Option<Result<String, String>> {
        let mut grant = Grant::default();
        match self {
            // As our owner's `close` and the vendor's `phy_close_rf`: the
            // temperature's read, then the close.
            Self::Close => Some(close(counter, hardware, state)),
            Self::Wake => Some(
                execute_rf_wake_with_hal(counter, hardware, state, tuned)
                    .map(|()| "()".to_owned())
                    .map_err(|error| format!("{error:?}")),
            ),
            // The vendor's force count after the registration: no caller
            // holds a force level.
            Self::Channel(tuning) => Some(
                channel::<_, _, _>(
                    counter,
                    hardware,
                    &mut NoopPhyObserver,
                    state,
                    ForceTxRxDepth::Outermost,
                    tuning.request(),
                )
                .map(|()| format!("{:?}", tuning.request()))
                .map_err(|error| format!("{error:?}")),
            ),
            // A place before its calibration, as the registration's own.
            Self::TxDc => {
                let mut place = TxDc::UNMEASURED;
                let mut record = PhyRecord::CLEAN;
                Some(
                    tx_dc::<_>(
                        counter,
                        hardware,
                        PhyTxDcMode::Wifi,
                        &mut place,
                        &mut record,
                        WaitSite::TxDcOffset,
                    )
                    .map(|written| format!("{written:?}"))
                    .map_err(|fault| format!("{fault:?}, record {record:?}")),
                )
            }
            Self::TrackRfpllForced => Some(
                rfpll::<_, _, _>(counter, hardware, &mut grant, state, tuned, Branch::Run)
                    .map(|corrected| {
                        format!("corrected {corrected:?}, grant edges {:?}", grant.edges)
                    })
                    .map_err(|error| format!("{error:?}, grant edges {:?}", grant.edges)),
            ),
            Self::Dcode => {
                let mut record = PhyRecord::CLEAN;
                Some(
                    dcode::<_>(counter, hardware, &mut record, WaitSite::BasebandDcode)
                        .map(|outcome| format!("{outcome:?}"))
                        .map_err(|fault| format!("{fault:?}, record {record:?}")),
                )
            }
            Self::TrackWifiI2c => Some(
                i2c::track(counter, hardware, state)
                    .map(|changed| format!("changed {changed:?}"))
                    .map_err(|fault| format!("{fault:?}")),
            ),
            Self::TrackTxPower => {
                let tracked = tx_power::<_, _, _>(
                    counter,
                    hardware,
                    &mut grant,
                    state,
                    tuned,
                    at(inputs_now(state).tx_power, VENDOR_TX_POWER),
                );
                Some(Ok(format!(
                    "tracked {tracked:?}, grant edges {:?}",
                    grant.edges
                )))
            }
            Self::TrackCalibrationForced => {
                let inputs = inputs_now(state);
                let decision = vendor_decision(&inputs, true);
                Some(
                    calibration::<_, _, _, _>(
                        counter,
                        hardware,
                        &mut grant,
                        &mut NoopPhyObserver,
                        state,
                        tuned,
                        CalibrationBranches {
                            common: decision.common,
                            transmit: decision.transmit,
                            decided_at: inputs.temperature,
                        },
                    )
                    .map(|progress| format!("{progress:?}, grant edges {:?}", grant.edges))
                    .map_err(|failure| format!("{failure:?}, grant edges {:?}", grant.edges)),
                )
            }
            // Ours measures first, then decides by the vendor's numbers,
            // then runs the pass: the vendor's last child, the
            // temperature, is ours's first step.
            // Ours decides by the vendor's numbers on the measurement made
            // before the compared part, then runs the pass.
            Self::Pass | Self::PassForced => Some(
                measured
                    .ok_or_else(|| "no measurement before the pass".to_owned())
                    .and_then(|measured| {
                        let inputs = state.tracking_inputs(
                            &measured,
                            oer_portable_time_values::Instant::from_micros(0),
                        );
                        let decided =
                            measured.decide(vendor_decision(&inputs, self == Self::PassForced));
                        pass::<_, _, _, _>(
                            counter,
                            hardware,
                            &mut grant,
                            &mut NoopPhyObserver,
                            state,
                            tuned,
                            decided,
                        )
                        .map(|outcome| format!("{outcome:?}, grant edges {:?}", grant.edges))
                        .map_err(|error| format!("{error:?}, grant edges {:?}", grant.edges))
                    }),
            ),
        }
    }
}

/// Our owner's `close`, as the vendor's `phy_close_rf`: the temperature's
/// read, then the close.
fn close(
    counter: &Counting<'_, Devices>,
    hardware: &mut SensedHardware<
        '_,
        JournalPlaces<'_, Devices, Mark>,
        oer_soc_espressif_esp32s31_drivers_radio_clocks::WithCalibration,
    >,
    state: &mut PhyState,
) -> Result<String, String> {
    observe_temperature_with_hal(counter, hardware, state)
        .map_err(|fault| format!("the temperature: {fault:?}"))
        .and_then(|()| {
            let mut record = PhyRecord::CLEAN;
            execute_rf_close_with_hal::<_>(counter, hardware, &mut record)
                .map(|()| "()".to_owned())
                .map_err(|error| format!("{error:?}, record {record:?}"))
        })
}

/// Our side's grant protect: it keeps each edge, the request at its
/// guard's making and the release at its end, as the HAL's guard writes
/// them. The
/// vendor's `phy_acquire_grant_protect` and `phy_release_grant_protect`
/// in the pinned `libphy.a` are weak stubs (`phy_track.o`, 4 bytes each);
/// the global ones that write the coexistence block are `libcoexist.a`'s
/// (`coexist_api.o`). The run links only `libphy.a` over the ROM, so the
/// stubs run and the vendor's side has no coexistence write that a whole
/// image has.
#[derive(Debug, Default)]
pub(crate) struct Grant {
    edges: Vec<bool>,
}

/// The request held: its end keeps the release.
pub(crate) struct Held<'g> {
    grant: &'g mut Grant,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.grant.edges.push(false);
    }
}

impl PhyGrantProtectPort for Grant {
    type Protected<'a> = Held<'a>;

    fn protect(&mut self) -> Held<'_> {
        self.edges.push(true);
        Held { grant: self }
    }
}

/// The compared part of our record: its entries, and the words before and after it.
#[derive(Debug, Default)]
struct Part {
    begins: usize,
    ends: usize,
    start: State,
    end: State,
}

impl Part {
    /// `run` is the part, on `log`.
    fn of<R>(&mut self, log: &JournalLog<Devices, Mark>, run: impl FnOnce() -> R) -> R {
        self.begins = log.entries().len();
        self.start = registration::state(log);
        let ended = run();
        self.ends = log.entries().len();
        self.end = registration::state(log);
        ended
    }
}

/// What our side came to with the sensor powered for the registration.
enum First {
    /// To its end, or to a failure before its compared part.
    Ended(Option<Result<String, String>>),
    /// To the closed RF, whose channel was tuned.
    Closed(ChannelRequest),
}

/// Both sides of `family`: ours, our registration then our procedure;
/// the vendor's, `register_chipv7_phy` at `registration` of `image`, then
/// the family's function at `entry`, each call to `hold` taken as
/// `ets_delay_us`.
pub fn compare(
    image: &Image,
    registration: Address<Space>,
    between: &[run::Call<'_>],
    entry: Address<Space>,
    family: Family,
    hold: Option<Address<Space>>,
    (world, start): (registration::World, registration::Start),
) -> Compared {
    let ours_log = registration::journal(world, start);
    let mut part = Part::default();
    // Where ours begins what it makes before its compared part.
    let mut ahead = 0;
    let ours = {
        let counter = Counting::new(&ours_log);
        let mut state = PhyState::new(PhyConfig::production().with_channel_14_mic(family.option()));
        // The sensor's owner powers it before the registration and switches
        // it off after the compared part, as the image's composition does.
        let first = registration::with_powered_sensor(
            &ours_log,
            || registration::settle_the_sensor(&counter),
            |_power_on, hardware| {
                let tuned = match to_end(registration::ours(&counter, hardware, &mut state), POLLS)
                {
                    Some(Ok(tuned)) => tuned,
                    Some(Err(failed)) => {
                        return First::Ended(Some(Err(format!(
                            "our registration failed: {failed:?}"
                        ))));
                    }
                    None => {
                        return First::Ended(Some(Err(format!(
                            "our registration did not end within {POLLS} polls"
                        ))));
                    }
                };
                ahead = ours_log.entries().len();
                match family.before(&counter, hardware, &mut state) {
                    Err(failed) => First::Ended(Some(Err(failed))),
                    Ok(_) if family == Family::Wake => First::Closed(tuned),
                    Ok(measured) => First::Ended(part.of(&ours_log, || {
                        family.ours(&counter, hardware, &mut state, tuned, measured)
                    })),
                }
            },
        );
        match first {
            // Behind the close the sensor's owner switched it off, and it is on again before the
            // wake.
            First::Closed(tuned) => registration::with_sensor_on_again(
                &ours_log,
                || registration::settle_the_sensor(&counter),
                |power_on, hardware| {
                    ahead = power_on;
                    part.of(&ours_log, || {
                        family.ours(&counter, hardware, &mut state, tuned, None)
                    })
                },
            ),
            First::Ended(ended) => ended,
        }
    };
    let vendor_log = registration::journal(world, start);
    let parents = registration::extents(image, family.parent().as_slice());
    let standing = crate::pairs::standing(image, start.fill());
    let paired: Vec<_> = standing.iter().map(|(at, _)| *at).collect();
    let mut vendor_start = State::default();
    let (first, second) = run::run_after(
        image,
        (registration, &registration::ARGUMENTS),
        between,
        (entry, |memory: &Memory| {
            // Called between the two entries: the state the second starts
            // from.
            vendor_start = registration::state(&vendor_log);
            resolve(|name| image.object(name), memory, family.arguments())
        }),
        run::Calls {
            marked: &parents,
            ..registration::calls(image, hold, &paired)
        },
        &vendor_log,
    );
    let (vendor, vendor_begins) = match second {
        Some(second) => (second.run, second.begins),
        // The registration's own end stands for the vendor's side.
        None => (first, 0),
    };
    let ours_all = ours_log.entries();
    let (ours_before, ours_entries) = ours_all
        .get(..part.ends)
        .unwrap_or_default()
        .split_at_checked(part.begins)
        .unwrap_or((&[], &[]));
    let vendor_all = vendor_log.entries();
    let vendor_entries = vendor_all.get(vendor_begins..).unwrap_or_default();
    let (ours_view, vendor_view) = (planes::view(ours_entries), planes::view(vendor_entries));
    let vendor_paired = crate::pairs::extents(vendor_entries, &standing, family.function());
    let vendor_end = crate::standing::reordered(
        registration::state(&vendor_log),
        &vendor_start,
        &crate::pairs::numbered_steps(vendor_entries),
        &vendor_paired,
    );
    Compared {
        ours,
        ours_before: crate::pairs::steps(ours_before.get(ahead..).unwrap_or_default()),
        ours_state: (part.start, part.end),
        vendor,
        vendor_state: (vendor_start, vendor_end),
        split: family.parent().map(|_| procedures::Sides {
            ours: ours_entries.to_vec(),
            vendor: vendor_entries.to_vec(),
        }),
        vendor_calls: crate::blocks::calls(vendor_entries),
        ours_bus: crate::pairs::Bus::of(ours_entries),
        vendor_bus: crate::pairs::Bus::of(vendor_entries),
        vendor_paired,
        ours_view,
        vendor_view,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_analysis_riscv_execute::{Contents, Segment};

    #[test]
    fn an_argument_is_a_value_an_object_s_address_or_its_byte_as_the_memory_holds_it() {
        let memory = Memory::new(vec![Segment::new(
            Address::new(0x100),
            Contents::Data(vec![0, 0, 7, 0]),
        )])
        .unwrap();
        let object = |name: &str| (name == "state").then_some(Address::new(0x100));
        let arguments = [
            (Reg::A0, Argument::Value(5)),
            (
                Reg::A1,
                Argument::Address {
                    object: "state",
                    offset: Within::octets(0xa8),
                },
            ),
            (
                A2,
                Argument::Byte {
                    object: "state",
                    offset: Within::octets(2),
                },
            ),
            // An object the image does not have, and a byte no segment
            // holds: both left unset.
            (
                A3,
                Argument::Address {
                    object: "other",
                    offset: Within::octets(0),
                },
            ),
            (
                Reg::constant::<14>(),
                Argument::Byte {
                    object: "state",
                    offset: Within::octets(4),
                },
            ),
        ];
        assert_eq!(
            resolve(object, &memory, &arguments),
            [(Reg::A0, 5), (Reg::A1, 0x1a8), (A2, 7)]
        );
    }

    #[test]
    fn the_grant_keeps_the_request_at_its_making_and_the_release_at_its_end() {
        let mut grant = Grant::default();
        let held = grant.protect();
        drop(held);
        assert_eq!(grant.edges, [true, false]);
    }
}
