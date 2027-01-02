//! What the start of an image on the ESP32-S31 names: the one module of the image that
//! knows its chip (`start.rs`) takes everything from here.

/// The generator's words.
pub use oer_soc_espressif_esp32s31_composition::platform::Entropy;
/// How the last start ended and how many ended so in a row, and the program's own word
/// of this one: that it is well, that it ends by a fault, that the chip restarts.
pub use oer_soc_espressif_esp32s31_composition::start::{
    End, Last, Well, program_fault, restart_chip,
};
/// Where a hart stood when it was reset, which [`Last`] tells, and what locked it.
pub use oer_soc_espressif_esp32s31_composition::stood::{Exception, Lockup, Stood};
/// What `main` is given, and the steps of a start.
pub use oer_soc_espressif_esp32s31_composition::{
    entry,
    start::{Chip, First, Hart0, StartFault, Time, Timer},
};
/// The interrupt table and its tokens.
pub use oer_soc_espressif_esp32s31_interrupt_table::{InterruptTable, Interrupts, Runner};
/// Both harts of the chip, which its restart and a fault of the program's own take.
pub use oer_soc_espressif_esp32s31_platform::cores::Cores;
/// How long a hart waited for an interrupt, in an image of the `cpu-load` class.
pub use oer_soc_espressif_family_platform_executor::{IdleReading, idle_of};
/// What hart 0 did by who ran it, and the counters of the cache, in an image of the `cpu-load` class.
#[cfg(oer_cpu_load)]
pub mod account {
    pub use oer_soc_espressif_esp32s31_composition::account::{
        DataBus, HartSpent, HartWindow, InstructionBus, Spent, Work,
    };
}
/// One of the futures the executor runs, and the place of its tasks' deadlines.
pub use oer_soc_espressif_family_platform_executor::{Root, Waits};
/// The name of an end that a program or its start comes to, known where it compiles.
pub use oer_soc_espressif_family_platform_runtime::{Name, name};

/// The stops that the radio asked for itself, as [`Counted`](crate::radio::Counted) has them: what each that watches the
/// hardware saw.
#[cfg(any(feature = "station", feature = "access-point"))]
pub use oer_soc_espressif_esp32s31_ieee80211::own_stops;

/// The USB Serial/JTAG console.
#[cfg(feature = "console")]
pub mod console {
    pub use oer_soc_espressif_esp32s31_composition::console::{Console, ConsoleClock, Device, On};
    pub use oer_soc_espressif_esp32s31_interrupt_table::console::{ConsoleDevice, device};
}

/// The host link over that console ([`crate::host_link`] has what a program says and serves).
#[cfg(feature = "host-link")]
pub mod host_link {
    /// The lane of a program's lines before its console's device exists.
    pub use oer_soc_espressif_esp32s31_composition::early::{EarlyLane, early};
    pub use oer_soc_espressif_esp32s31_composition::host_link::{
        Image, Mount, SaysWell, boot_identity, serve,
    };
}

/// Hart 1, which the image's start brings up ([`Chip::adopt_both`]) and the program lends
/// its runs.
#[cfg(feature = "second-hart")]
pub mod secondary {
    pub use oer_soc_espressif_esp32s31_composition::{
        second,
        secondary::{Hart1, Hart1Running, OnHart1, Timer},
    };
    /// The alarm of the hart's executor, which the start lends a run ([`Hart1::alarm`]).
    pub use oer_soc_espressif_esp32s31_interrupt_table::HartAlarm1;
    /// A place in the SRAM: where the words by which two harts hand something over lie.
    pub use oer_soc_espressif_family_platform_runtime::placed_static;
}

/// The AES accelerator as one synchronous AES-128 engine.
pub mod aes {
    pub use oer_soc_espressif_esp32s31_composition::crypto::{AesEngine, AesStop, aes_engine};
    pub use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::CryptoSource;
    pub use oer_soc_espressif_esp32s31_root::aes::AesInterrupt;
}

/// The sampler of the program counter, in an image of the `profile` class.
#[cfg(oer_profile)]
pub mod sampler {
    pub use oer_soc_espressif_esp32s31_interrupt_table::{
        SampleToken,
        sampler::{Harts, Memory, Opened, SAMPLES, sampler},
    };
    /// Where its memory lies: a static in the SRAM.
    pub use oer_soc_espressif_family_platform_runtime::placed_static;
}

/// The brownout detector, on from the program's start (`Hardware::brownout`): its switch off, for a
/// program that sinks its own supply, and on again. Let go, it watches on.
pub mod brownout {
    pub use oer_soc_espressif_esp32s31_composition::brownout::{
        BrownoutDetector, BrownoutOn, off, on,
    };
}

/// The clock of what a network counts.
#[cfg(feature = "network")]
pub use oer_soc_espressif_esp32s31_interrupt_table::Cycles;

/// A Wi-Fi station: its start, and the parts of it, each for a task of the program's.
#[cfg(feature = "station")]
pub mod station {
    pub use oer_soc_espressif_esp32s31_composition::addresses::Addresses;
    pub use oer_soc_espressif_esp32s31_composition::crypto::sha_engine;
    /// The engines that the controller's task is lent.
    pub use oer_soc_espressif_esp32s31_composition::crypto::{Engines, ShaStop, engines};
    pub use oer_soc_espressif_esp32s31_composition::slow_clock_period;
    /// How far the temperature has gone, by which [`Thresholds`] and [`OnBusy`] are said.
    pub use oer_soc_espressif_esp32s31_ieee80211::TemperatureShift;
    pub use oer_soc_espressif_esp32s31_ieee80211::station::{
        ControllerEnds, Handles, Numbers, On, Scan, ScanRefused, Scanning, Settings, scanned, wide,
    };
    pub use oer_soc_espressif_esp32s31_ieee80211::{
        COPIES, Caps, FORMATS, Identity, OnBusy, Random, RfPolicy, Thresholds,
    };
    pub use oer_soc_espressif_esp32s31_interrupt_table::radio::{
        BLOCK, Curve, Devices, Heard, NetworkBrand, OfProgram, Parts, Rows, Table, start,
    };
    /// The radio's session and its controller, each for its task.
    pub type Session = oer_soc_espressif_esp32s31_ieee80211::Session<Table>;
    pub type Controller = oer_soc_espressif_esp32s31_ieee80211::station::Controller<Table>;
    /// How its question tells the data's level.
    pub type TellsLevel = <Table as oer_soc_espressif_esp32s31_ieee80211::Table>::Notify;
    /// The end that asks what the data's level counted.
    pub type CountedAsks = oer_soc_espressif_esp32s31_ieee80211::CountedAsks<Table>;
    /// The port that the network behind the station has.
    pub type NetPort = oer_soc_espressif_esp32s31_ieee80211::station::NetPort<Table>;
}

/// An access point of Wi-Fi: its start, and the parts of it, each for a task of the program's.
#[cfg(feature = "access-point")]
pub mod access_point {
    pub use oer_soc_espressif_esp32s31_composition::addresses::Addresses;
    pub use oer_soc_espressif_esp32s31_composition::crypto::sha_engine;
    /// The engines that the controller's task is lent.
    pub use oer_soc_espressif_esp32s31_composition::crypto::{Engines, ShaStop, engines};
    pub use oer_soc_espressif_esp32s31_composition::slow_clock_period;
    /// How far the temperature has gone, by which [`Thresholds`] and [`OnBusy`] are said.
    pub use oer_soc_espressif_esp32s31_ieee80211::TemperatureShift;
    pub use oer_soc_espressif_esp32s31_ieee80211::access_point::{
        CLIENTS, Clients, ControllerEnds, Handles, Numbers, On, Profile, Serving, Settings, serving,
    };
    pub use oer_soc_espressif_esp32s31_ieee80211::{
        COPIES, Caps, FORMATS, Identity, OnBusy, Random, RfPolicy, Thresholds,
    };
    pub use oer_soc_espressif_esp32s31_interrupt_table::radio::{
        BLOCK, Curve, Devices, Heard, NetworkBrand, OfProgram, Parts, Rows, Table, start,
    };
    /// The radio's session and its controller, each for its task.
    pub type Session = oer_soc_espressif_esp32s31_ieee80211::Session<Table>;
    pub type Controller = oer_soc_espressif_esp32s31_ieee80211::access_point::Controller<Table>;
    /// How its question tells the data's level.
    pub type TellsLevel = <Table as oer_soc_espressif_esp32s31_ieee80211::Table>::Notify;
    /// The end that asks what the data's level counted.
    pub type CountedAsks = oer_soc_espressif_esp32s31_ieee80211::CountedAsks<Table>;
    /// The port that the network behind the access point has.
    pub type NetPort = oer_soc_espressif_esp32s31_ieee80211::access_point::NetPort<Table>;
}

/// A station and an access point of Wi-Fi on one radio: its start, and the parts of it, each for a task of the program's. What
/// is a role's own stands in [`station`] and [`access_point`].
#[cfg(feature = "station-and-access-point")]
pub mod station_and_access_point {
    pub use oer_soc_espressif_esp32s31_ieee80211::station_and_access_point::{
        ControllerEnds, Each, Handles, Settings, scanned,
    };
    pub use oer_soc_espressif_esp32s31_interrupt_table::radio::{
        BLOCK, Curve, Devices, Heard, NetworkBrand, OfProgram, OursNetworkBrand, Parts, Rows,
        Table, start,
    };
    /// The radio's session and its controllers, each for its task.
    pub type Session = oer_soc_espressif_esp32s31_ieee80211::Session<Table>;
    pub type Controller =
        oer_soc_espressif_esp32s31_ieee80211::station_and_access_point::Controller<Table>;
    /// How its question tells the data's level.
    pub type TellsLevel = <Table as oer_soc_espressif_esp32s31_ieee80211::Table>::Notify;
    /// The end that asks what the data's level counted.
    pub type CountedAsks = oer_soc_espressif_esp32s31_ieee80211::CountedAsks<Table>;
    /// The port that the network behind the station has.
    pub type NetPort =
        oer_soc_espressif_esp32s31_ieee80211::station_and_access_point::NetPort<Table>;
    /// The port that the network behind our access point has.
    pub type OursNetPort =
        oer_soc_espressif_esp32s31_ieee80211::station_and_access_point::OursNetPort<Table>;
}
