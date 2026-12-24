use super::*;

fn cause(code: u32) -> ResetCause {
    ResetCauseField {
        address: 0x2070_1030,
        bit_offset: Index::constant::<1>(),
        bit_width: Length::constant::<6>(),
        power_on: 1,
    }
    .cause(code << 1 | 1)
}

#[test]
fn a_power_cycle_needs_the_board_to_leave_and_return() {
    let after = Duration::from_millis(3100);
    let cycle = |left, returned| PowerCycle { left, returned };
    assert_eq!(cycle(true, Some(after)).verdict(), Ok(after));
    assert!(
        cycle(false, Some(after))
            .verdict()
            .unwrap_err()
            .contains("does not cut its power")
    );
    assert!(
        cycle(true, None)
            .verdict()
            .unwrap_err()
            .contains("did not return")
    );
}

#[test]
fn a_power_loss_also_needs_a_power_on_reset() {
    let after = Duration::from_millis(3100);
    let loss = |left, returned, reset| PowerLoss {
        cycle: PowerCycle { left, returned },
        reset,
    };
    assert_eq!(
        loss(true, Some(after), Some(Ok(cause(1)))).verdict(),
        Ok(after)
    );
    assert!(
        loss(false, Some(after), Some(Ok(cause(1))))
            .verdict()
            .is_err()
    );
    // Dropped from the bus and back without losing power: the board keeps
    // the cause of its last reset, a JTAG reset here.
    let kept_power = loss(true, Some(after), Some(Ok(cause(0x18))))
        .verdict()
        .unwrap_err();
    assert!(
        kept_power.contains("0x18, not a power-on reset"),
        "{kept_power}"
    );
    let unread = loss(true, Some(after), Some(Err(String::from("no JTAG"))))
        .verdict()
        .unwrap_err();
    assert!(unread.contains("could not be read: no JTAG"), "{unread}");
    assert!(loss(true, Some(after), None).verdict().is_err());
}

#[test]
fn a_watch_that_cannot_be_read_powers_the_port_on_again_and_is_the_fault() {
    let switched = std::cell::RefCell::new(Vec::new());
    let fault = observed_cycle(
        |switch: Switch| {
            switched.borrow_mut().push(switch.name());
            Ok(())
        },
        || {
            Err(oer_board_device::host::Unreadable::Ports(
                "no udev".to_owned(),
            ))
        },
    )
    .unwrap_err()
    .to_string();
    // Never "the board left" or "did not return": the cycle is named done
    // and the enumeration's cause given.
    assert!(fault.contains("switched off and on again"), "{fault}");
    assert!(
        fault.contains("could not be enumerated: no udev"),
        "{fault}"
    );
    assert_eq!(*switched.borrow(), ["off", "on"]);
    // An `off` that failed is the error, and nothing else is switched.
    let switched = std::cell::RefCell::new(Vec::new());
    let error = observed_cycle(
        |switch: Switch| {
            switched.borrow_mut().push(switch.name());
            Err("uhubctl could not off".into())
        },
        || Ok(true),
    )
    .unwrap_err()
    .to_string();
    assert_eq!(error, "uhubctl could not off");
    assert_eq!(*switched.borrow(), ["off"]);
}

#[test]
fn a_wait_ends_with_the_error_of_its_condition() {
    let asked = std::cell::Cell::new(0);
    let waited = wait_until(Duration::from_secs(60), || {
        asked.set(asked.get() + 1);
        Err::<bool, _>("unread")
    });
    assert_eq!(waited, Err("unread"));
    assert_eq!(asked.get(), 1);
    assert_eq!(wait_until(Duration::ZERO, || Ok::<_, ()>(false)), Ok(false));
}

#[test]
fn the_power_on_code_is_the_field_s_value_of_the_profile_s_name() {
    use oer_build_registers_model::synthetic;
    let fs = synthetic::edited::<&str, &str, &str>(&[]).expect("the synthetic chip");
    let model = synthetic::load(&fs).expect("the synthetic chip loads").0;
    let profile = |power_on: &str| oer_build_chip_facts::ResetCause {
        field: "RADIO0.RAD_CONFIG.MODE".into(),
        power_on: power_on.into(),
    };
    let field = ResetCauseField::of(&model, &profile("TURBO")).expect("TURBO is a value");
    assert_eq!(
        (
            field.bit_offset.get(),
            field.bit_width.get(),
            field.power_on
        ),
        (8, 2, 2)
    );
    let refusal = ResetCauseField::of(&model, &profile("WARP")).expect_err("WARP is none");
    assert!(refusal.contains("has no value WARP"), "{refusal}");
}
