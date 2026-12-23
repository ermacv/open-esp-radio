#[path = "__HART_BINDING__"]
mod hart_binding;

oer_soc_espressif_family_interrupt_table::__fake_parts!();

macro_rules! table {
    ($hart:literal) => {
        oer_soc_espressif_family_interrupt_table::interrupt_table! {
            lines: FAKE_LINES,
            handler_attributes: [];
            byte: [FakeByte];
            contexts { executor: 1; peer_executor: 2; }
            wake: Wake = RadioIrq => on_executor, line 17, context executor, hart $hart, Hardware;
            // An executor on the non-boot hart, whose startup names hart 1.
            peer: Peer = AbsentIrq => on_executor, line 18, context peer_executor, hart 1, Hardware;
        }
    };
}
#[cfg(not(ui_reject))]
table!(0);
#[cfg(ui_reject)]
table!(1);

pub fn startup() {
    hart_binding::check::<0, Wake>();
}

pub fn startup_on_hart_1() {
    hart_binding::check::<1, Peer>();
}
