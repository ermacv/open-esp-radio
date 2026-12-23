//! Stand doubles for the harness's tests: devices behind real links and a
//! board whose first reset restarts its device. Each link runs on virtual
//! time, which a device moves to a wait's deadline when it answers nothing
//! (`Device::unanswered`): the harness's own waits, at their production
//! values, end there.

use std::{cell::Cell, thread};

use oer_hil_host_link::{Link, test_support::Device};
use oer_lab_model::rom::{RecoveryStep, Rung};
use oer_protocols_hil_protocol::base::{
    GetHello, GetLinkHealth, Hello, LinkHealth, RejectReason, Rejected,
};

use crate::finish::Board;

pub(crate) const IMAGE: u32 = 0x5eed_0002;
pub(crate) const ROM_LINE: &str = "rst:0x17 (CHIP_USB_UART_RESET),boot:0x5f (SPI_FAST_FLASH_BOOT)";

/// The link counters a fake device answers `base::GetLinkHealth` with.
pub(crate) const LINK_HEALTH: LinkHealth = LinkHealth {
    rx_frames: 4,
    rx_cobs_errors: 0,
    rx_checksum_errors: 0,
    rx_decode_errors: 0,
    rx_overflows: 0,
    tx_frames: 9,
    tx_dropped: 2,
    notes_dropped: 17,
};

pub(crate) fn hello() -> Hello {
    Hello {
        image_crc32: IMAGE,
        ..oer_hil_host_link::test_support::HELLO
    }
}

/// How a device on a fresh link behaves.
#[derive(Clone, Copy)]
pub(crate) enum Behavior {
    /// It says Hello and answers `GetHello`.
    Answers,
    /// It said Hello once and answers nothing more: a lost response.
    Mute,
    /// Nothing at all.
    Silent,
}

/// A device on its own thread behind the returned link.
pub(crate) fn device(boot_id: u64, behavior: Behavior) -> Link {
    let (mut device, link) = Device::new(boot_id);
    if matches!(behavior, Behavior::Silent) {
        // The link waits for a Hello that never comes.
        device.unanswered();
    } else {
        device.send(0, hello());
    }
    thread::spawn(move || answer(device, behavior));
    link
}

/// Serve `device` as `behavior` says until the host closes: every request
/// it does not answer is unanswered.
pub(crate) fn answer(mut device: Device, behavior: Behavior) {
    while let Some(request) = device.request() {
        if matches!(behavior, Behavior::Answers) && request.decode::<GetHello>().is_some() {
            device.send(request.request_id, hello());
        } else if matches!(behavior, Behavior::Answers)
            && request.decode::<GetLinkHealth>().is_some()
        {
            device.send(request.request_id, LINK_HEALTH);
        } else {
            device.unanswered();
        }
    }
}

/// One rung of the fake board: whether it restarts the device, and whether
/// the ROM and the image answer after it.
pub(crate) struct Step {
    pub step: RecoveryStep,
    pub restarts: bool,
    pub rom: bool,
    pub image: bool,
}

/// A board whose ladder is `steps`.
pub(crate) struct FakeBoard {
    pub steps: Vec<Step>,
    pub image_up: Cell<bool>,
    pub resets: Cell<usize>,
    /// The device's running boot.
    pub boots: Cell<u64>,
    /// Links the board opens next on which the running image's Hello is
    /// lost: the device shows its boot by another frame and answers nothing.
    pub hellos_lost: Cell<usize>,
    /// Links the board opens next whose line closes at once: the old
    /// console of a device that left USB to enumerate again.
    pub closing_links: Cell<usize>,
    /// Connections the board refuses next: the device is away from USB.
    pub absent: Cell<usize>,
    /// How a device behaves on a link the board opens while its image runs,
    /// after its Hello.
    pub serve: fn(Device),
    /// The Hello of the image the board runs.
    pub hello: fn() -> Hello,
    /// The examinations the board was asked for, without a reset.
    pub examined: Cell<usize>,
}

/// What the fake board's examination answers: one hart halted at
/// [`EXAMINED_PC`], one not examined.
pub(crate) const EXAMINED_PC: u64 = 0x4200_0044;

impl FakeBoard {
    pub(crate) fn new(steps: Vec<Step>) -> Self {
        Self {
            serve: |device| answer(device, Behavior::Answers),
            hello,
            steps,
            image_up: Cell::new(false),
            resets: Cell::new(0),
            boots: Cell::new(100),
            hellos_lost: Cell::new(0),
            closing_links: Cell::new(0),
            absent: Cell::new(0),
            examined: Cell::new(0),
        }
    }
}

struct FakeRung<'a>(&'a FakeBoard, &'a Step);

impl Rung for FakeRung<'_> {
    fn step(&self) -> RecoveryStep {
        self.1.step
    }
    fn reset(&self) -> oer_lab_model::Result<Option<String>> {
        self.0.resets.set(self.0.resets.get() + 1);
        if self.1.restarts {
            self.0.boots.set(self.0.boots.get() + 1);
            self.0.image_up.set(self.1.image);
        }
        Ok(self.1.rom.then(|| ROM_LINE.to_owned()))
    }
}

impl Board for FakeBoard {
    fn examine(&self) -> Result<serde_json::Value, String> {
        self.examined.set(self.examined.get() + 1);
        Ok(serde_json::json!({
            "harts": [
                {"target": "chip.cpu0", "registers": {"pc": EXAMINED_PC, "mcause": 7, "mepc": EXAMINED_PC, "mtval": 0}},
                {"target": "chip.cpu1", "unexamined": "Target not examined yet"},
            ],
            "reset_cause": 3,
        }))
    }

    fn reset(&self) -> Result<(), String> {
        let step = self.steps.first().ok_or("no rung")?;
        FakeRung(self, step)
            .reset()
            .map(drop)
            .map_err(|error| error.to_string())
    }
    fn power_cycle(&self) -> Result<(), String> {
        self.reset()
    }
    fn connect(&self) -> Result<Link, String> {
        if self.absent.get() > 0 {
            self.absent.set(self.absent.get() - 1);
            return Err("the board is not on USB".to_owned());
        }
        if self.closing_links.get() > 0 {
            self.closing_links.set(self.closing_links.get() - 1);
            // The device end goes at once: the line closes.
            let (device, link) = Device::new(self.boots.get());
            drop(device);
            return Ok(link);
        }
        if !self.image_up.get() {
            return Ok(device(self.boots.get(), Behavior::Silent));
        }
        let (mut device, link) = Device::new(self.boots.get());
        if self.hellos_lost.get() > 0 {
            self.hellos_lost.set(self.hellos_lost.get() - 1);
            device.send(0, Rejected(RejectReason::Busy));
            device.unanswered();
            thread::spawn(move || answer(device, Behavior::Mute));
            return Ok(link);
        }
        device.send(0, (self.hello)());
        let serve = self.serve;
        thread::spawn(move || serve(device));
        Ok(link)
    }
}

pub(crate) fn rts(rom: bool, image: bool) -> Step {
    Step {
        step: RecoveryStep::RtsReset,
        restarts: true,
        rom,
        image,
    }
}

/// `step` taken without restarting the device: the running boot goes on.
pub(crate) fn unmoved(step: Step) -> Step {
    Step {
        restarts: false,
        ..step
    }
}
