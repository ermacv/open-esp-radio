//! An interrupt of a line that the image's table has no row for: what no hardware of ours
//! does. The probe makes one, as nothing else can.

use oer_hil_services_hart_1::{OPENED, STRAY_LINE, Strayed};
use oer_ip_riscv_clic_block::registers::{Enables, EnablesWords, Lines as Wiring, LinesWords, ip};
use oer_portable_machine_mmio::{At, Block, InterruptSource as _, assume_owned};
use oer_portable_machine_riscv::OnHart;
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::software_interrupt::FromCpu3Irq,
    system::platform::{Hart, interrupt_controller::unserved},
};
use oer_soc_espressif_esp32s31_pac::{
    instances,
    interrupt_core::{
        InterruptCore0, InterruptCore0Claim, InterruptCore1, InterruptCore1Claim, route,
    },
};

const INDEX: Index<{ ip::COUNT }> = Index::constant::<{ STRAY_LINE as usize }>();
/// The route of the source that stands: a software interrupt line that nobody else uses.
const SOURCE: Index<{ route::COUNT }> = match Index::new(FromCpu3Irq::SOURCE.get() as usize) {
    Ok(source) => source,
    Err(_) => panic!("the source lies inside the matrix"),
};
/// How often the enable byte is looked at before the line counts as open still.
const LOOKS: u32 = 10_000;

/// A second claim of hart `H`'s lines.
struct Lines<const H: u8> {
    seen: Wiring<H, At<instances::Clic>>,
    enables: Enables<H, At<instances::Clic>>,
}

impl<const H: u8> Lines<H> {
    /// Open the line, and say whether it is closed again: the hart is entered between, and
    /// goes on.
    fn opened(&self, on: &OnHart<H>) -> bool {
        self.enables.enable_line(INDEX, on);
        (0..LOOKS).any(|_| !self.seen.read_ie(INDEX).ie())
    }
}

/// The probe's second claim of both harts' lines and routes.
fn claimed() -> (Claimed, InterruptCore0, InterruptCore1) {
    #[expect(
        unsafe_code,
        clippy::disallowed_methods,
        reason = "the probe's second claim of a line and a source that no code has a right to"
    )]
    // SAFETY: the words are the root's; the letter of `assume_owned`'s contract is not kept.
    // The claims read a hart's own line bytes, and store the enable byte of one line and the
    // route of one source, which the table has no row for: no owner's word is written. The
    // blocks are volatile accesses at fixed addresses with no reference to memory.
    let (clic, enables, bank0, bank1) = unsafe {
        assume_owned::<(
            Block<At<instances::Clic>, LinesWords>,
            Block<At<instances::Clic>, EnablesWords>,
            InterruptCore0Claim,
            InterruptCore1Claim,
        )>()
    };
    (
        (clic, enables),
        InterruptCore0::new(bank0),
        InterruptCore1::new(bank1),
    )
}
type Claimed = (
    Block<At<instances::Clic>, LinesWords>,
    Block<At<instances::Clic>, EnablesWords>,
);

/// Route the source, which stands, to the line on hart `H`, by `route`, and open the line
/// twice.
fn stray<const H: u8>(
    on: &OnHart<H>,
    hart: Hart,
    (clic, enables): Claimed,
    mut route: impl FnMut(U32<6>),
) -> Strayed {
    let lines = Lines::<H> {
        seen: Wiring::new(clic),
        enables: Enables::new(enables),
    };
    route(U32::constant::<{ STRAY_LINE as u32 }>());
    let closed = (0..OPENED).fold(0_u32, |closed, _| {
        closed.saturating_add(u32::from(lines.opened(on)))
    });
    route(route::Map::Disconnected.bits());
    let mut marked = unserved(hart);
    Strayed {
        closed,
        line: marked.next().map(Index::to_u8),
        others: marked.fold(0, |others, _| others.saturating_add(1)),
    }
}

/// On hart 0.
pub fn on_hart0(on: &OnHart<0>) -> Strayed {
    let (claimed, mut bank, _) = claimed();
    stray(on, Hart::H0, claimed, |line| {
        bank.modify_route(SOURCE, |route| {
            route.set_map(line);
        });
    })
}

/// On hart 1.
pub fn on_hart1(on: &OnHart<1>) -> Strayed {
    let (claimed, _, mut bank) = claimed();
    stray(on, Hart::H1, claimed, |line| {
        bank.modify_route(SOURCE, |route| {
            route.set_map(line);
        });
    })
}
