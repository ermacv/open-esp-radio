oer_soc_espressif_family_interrupt_table::__fake_parts!();
pub fn timer(_: &mut TimerIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
pub fn radio(_: &mut RadioIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }

// Two entries of one hart on one line, at two levels.
macro_rules! table {
    ($second:literal) => {
        oer_soc_espressif_family_interrupt_table::interrupt_table! { // ui-error: E0080: evaluation panicked: two entries share a line and hart
            lines: FAKE_LINES,
            handler_attributes: [];
            byte: [FakeByte];
            contexts { low: 1; radio: 3; }
            timer: TimerToken = TimerIrq => timer, line 17, context low, hart 0, Hardware;
            radio: RadioToken = RadioIrq => radio, line $second, context radio, hart 0, Hardware;
        }
    };
}
#[cfg(ui_reject)]
table!(17);
#[cfg(not(ui_reject))]
table!(18);
