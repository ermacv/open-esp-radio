//! The host link over the chip's USB console: the one mount of a program's services and of its
//! log's lanes ([`oer_protocols_host_link_device`]).

use oer_portable_records_diagnostics::{Name, Tally, name};
use oer_protocols_host_link_device::lanes::Lanes;
use oer_protocols_host_link_device::link::{self, Identity, Writer};
use oer_protocols_host_link_device::serve::{Run, Serve};
use oer_protocols_host_link_wire::{Table, base::ImageKeySet};
use oer_soc_espressif_family_platform_runtime::{layout, starts};

use crate::console::Console;
use crate::platform::Entropy;

/// What the link of a program is made of, all the program's: the writer's place, what observes
/// and what commands, split once at its composition, and its lanes: [`Lanes::none`] of a program
/// that logs nothing.
pub struct Mount<'a, 'l, O, C, const LANES: usize, const LINES: usize> {
    pub writer: &'a mut Writer,
    pub observer: &'a mut O,
    pub commander: &'a mut C,
    /// The link's ends of its log's lanes.
    pub lanes: &'a mut Lanes<'l, LANES, LINES>,
}

/// What the program announces in its Hello, the keys of its services, and who says that it is
/// well.
#[derive(Clone, Copy)]
pub struct Image {
    pub keys: ImageKeySet<'static>,
    pub well: SaysWell,
}

/// Who says that a start of the program is well: a start that nobody calls so is one more of its
/// row, and the second recorded failure of a row ends in the reset that takes the console away.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaysWell {
    /// The link, with each request it answers: a program that serves the host is well.
    Link,
    /// The program itself.
    Program,
}

impl link::Program for SaysWell {
    fn answered(&self) {
        match self {
            Self::Link => starts::well(),
            Self::Program => {}
        }
    }
}

/// This boot's identity, by which the host tells one boot from another: two words of
/// the generator, never zero, which the link keeps for itself.
///
/// # Errors
/// `boot-identity`: the generator's health test failed, and its flag stays set until
/// the next boot resets it, so that nothing is asked twice. The program ends by it: boots
/// that cannot be told apart give a host wrong answers.
pub fn boot_identity(entropy: &mut Entropy) -> Result<u64, Name<32>> {
    let mut word = || entropy.random().map_err(|_| name!("boot-identity"; 32));
    Ok((u64::from(word()?) << 32 | u64::from(word()?)).max(1))
}

/// The chip's console as the link's stream.
struct Usb<'a, 'd>(&'a mut Console<'d>);

impl link::Transport for Usb<'_, '_> {
    async fn receive<'p>(&mut self, place: &'p mut [u8]) -> &'p [u8] {
        self.0.receive(place).await
    }

    async fn send(&mut self, bytes: &[u8]) {
        self.0.send(bytes).await;
    }

    fn take_before(&mut self) -> Tally {
        self.0.take_before()
    }
}

/// Serve the host over `console` until the chip resets: who the program is, from this boot's
/// identity `boot`; the observations of the services `R` on `mount`'s observing value, in the step
/// that heard them; its commands on the commanding value, one at a time; and the lines of its
/// lanes, behind what the host asks. It ends for nothing but a command whose answer asks for a
/// trap, once that is written whole.
pub async fn serve<R, O, D, const LANES: usize, const LINES: usize>(
    console: &mut Console<'_>,
    boot: u64,
    image: Image,
    mount: Mount<'_, '_, O, D, LANES, LINES>,
) -> <R::Command as Run<D>>::Trap
where
    R: Serve<O>,
    R::Command: Run<D>,
{
    let identity = Identity {
        boot,
        // Without a number of its own a start is told by its boot's identity alone.
        start: starts::this().map_or(0, |start| start.get().to_le_bytes()[0]),
        image: layout::payload_crc32(),
        table: Table(layout::texts_name()),
        keys: image.keys,
    };
    let Mount {
        writer,
        observer,
        commander,
        lanes,
    } = mount;
    link::run::<R, O, D, _, LANES, LINES>(
        writer,
        observer,
        commander,
        &mut Usb(console),
        &identity,
        &image.well,
        lanes,
    )
    .await
}
