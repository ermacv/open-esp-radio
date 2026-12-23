oer_soc_espressif_family_interrupt_table::__fake_parts!();

pub fn on_timer(_: &mut TimerIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
pub fn on_pair(_: &mut PairIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }
pub fn on_wake(_: &mut AbsentIrq) -> oer_soc_espressif_family_interrupt_table::Leaves { oer_soc_espressif_family_interrupt_table::Leaves::Over }

oer_soc_espressif_family_interrupt_table::interrupt_table! {
    lines: FAKE_LINES,
    handler_attributes: [];
    byte: [FakeByte];
    contexts { app_wake: 1; radio_executor: 2; radio: 3; }
    wake: WakeToken = AbsentIrq => on_wake, line 16, context app_wake, hart 0, Hardware;
    executor: ExecutorToken = RadioIrq => on_executor, line 17, context radio_executor, hart 0, Hardware;
    other: OtherHartToken = PairIrq => on_pair, line 18, context radio, hart 1, Hardware;
    irq: IrqToken = TimerIrq => on_timer, line 18, context radio, hart 0, Hardware;
}
