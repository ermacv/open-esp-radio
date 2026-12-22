//! What a chip's register model and its facts say of one thing agrees: its
//! blocks lie where its harts may reach them, and the reset cause the facts
//! name is a field of the model.

use crate::chip_model::ChipModel;

/// Refuse a register model that disagrees with its chip's facts: a block
/// outside a secondary hart's windows ([`instances_in_windows`]), a reset
/// cause the model does not name ([`reset_cause_named`]). A chip whose facts
/// have no `[pma-chain]` or no `[reset-cause]` skips that check.
pub(crate) fn agrees_with_facts(
    model: &ChipModel,
    facts: &oer_build_chip_facts::Facts,
) -> Result<(), String> {
    if facts.pma_chain.is_some() {
        let windows =
            oer_build_chip_facts::PmaWindow::of(facts).map_err(|error| error.to_string())?;
        instances_in_windows(model, &windows)?;
    }
    if let Some(reset_cause) = &facts.reset_cause {
        reset_cause_named(model, reset_cause)?;
    }
    Ok(())
}

/// Refuse the facts' `[reset-cause]` unless the model has its field and the
/// field a value of its `power-on` name.
fn reset_cause_named(
    model: &ChipModel,
    reset_cause: &oer_build_chip_facts::ResetCause,
) -> Result<(), String> {
    model.field(&reset_cause.field).ok_or_else(|| {
        format!(
            "`[reset-cause] field` {} is no field of the register model",
            reset_cause.field
        )
    })?;
    model
        .field_value(&reset_cause.field, &reset_cause.power_on)
        .map(|_| ())
        .ok_or_else(|| {
            format!(
                "`[reset-cause] power-on` {} is no value of {}",
                reset_cause.power_on, reset_cause.field
            )
        })
}

/// Refuse an instance of `model` whose words do not all lie in one window of
/// `windows` (the `[pma-chain] ranges` every hart programs) that reads and writes:
/// the hart's entry gives every address outside its windows no access, so
/// such a block would fault on that hart.
fn instances_in_windows(
    model: &ChipModel,
    windows: &[oer_build_chip_facts::PmaWindow],
) -> Result<(), String> {
    for instance in model.instances() {
        let start = instance.base;
        let end = start.saturating_add(instance.extent.size);
        let inside = windows.iter().any(|window| {
            let (read, write, _) = window.access.bits();
            read && write && u64::from(window.start) <= start && end <= u64::from(window.end)
        });
        if !inside {
            return Err(format!(
                "instance {} at {start:#010x}..{end:#010x} lies in no `[pma-chain] ranges` window \
                 that reads and writes",
                instance.name
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthetic;
    use oer_build_chip_facts::{PmaAccess, PmaWindow};

    fn window(name: &str, start: u32, end: u32, access: PmaAccess) -> PmaWindow {
        PmaWindow {
            name: name.into(),
            start,
            end,
            access,
        }
    }

    /// The synthetic chip's four instances lie at 0x6000_0000..0x6000_5000.
    fn model() -> ChipModel {
        synthetic::load(&synthetic::edited::<&str, &str, &str>(&[]).expect("the fixture"))
            .expect("the fixture loads")
            .0
    }

    #[test]
    fn every_instance_in_a_read_write_window_passes() {
        let windows = [
            window("low", 0x1000_0000, 0x2000_0000, PmaAccess::Rwx),
            window("blocks", 0x6000_0000, 0x6001_0000, PmaAccess::Rw),
        ];
        instances_in_windows(&model(), &windows).expect("every instance is inside");
    }

    #[test]
    fn an_instance_outside_every_window_is_refused_by_name() {
        // The window ends inside COUNTER (0x6000_4000..0x6000_5000).
        let windows = [window("blocks", 0x6000_0000, 0x6000_4800, PmaAccess::Rw)];
        let error =
            instances_in_windows(&model(), &windows).expect_err("COUNTER crosses the window's end");
        assert!(error.contains("instance COUNTER"), "{error}");
    }

    fn reset_cause(field: &str, power_on: &str) -> oer_build_chip_facts::ResetCause {
        oer_build_chip_facts::ResetCause {
            field: field.into(),
            power_on: power_on.into(),
        }
    }

    #[test]
    fn the_reset_cause_names_a_field_and_one_of_its_values() {
        let model = model();
        reset_cause_named(&model, &reset_cause("RADIO0.RAD_CONFIG.MODE", "FAST"))
            .expect("FAST is a value of MODE");
        let error = reset_cause_named(&model, &reset_cause("RADIO0.RAD_CONFIG.MODE", "WARP"))
            .expect_err("WARP is no value");
        assert!(error.contains("power-on` WARP"), "{error}");
        let error = reset_cause_named(&model, &reset_cause("RADIO0.RAD_CONFIG.NONE", "FAST"))
            .expect_err("no such field");
        assert!(
            error.contains("RADIO0.RAD_CONFIG.NONE is no field"),
            "{error}"
        );
    }

    /// The S31's facts, whose windows and reset cause the synthetic model
    /// does not meet.
    fn s31() -> oer_build_chip_facts::Facts {
        oer_build_chip_facts::tracked::facts("esp32s31")
            .expect("the S31's facts load")
            .0
    }

    #[test]
    fn the_model_s_load_refuses_a_block_outside_the_facts_windows() {
        let mut facts = s31();
        facts.reset_cause = None;
        let error = agrees_with_facts(&model(), &facts)
            .expect_err("the synthetic blocks lie at 0x6000_0000, in no S31 window");
        assert!(
            error.contains("lies in no `[pma-chain] ranges` window"),
            "{error}"
        );
    }

    #[test]
    fn the_model_s_load_refuses_a_reset_cause_the_model_does_not_name() {
        let mut facts = s31();
        facts.pma_chain = None;
        let error = agrees_with_facts(&model(), &facts)
            .expect_err("the synthetic model has no reset-cause field");
        assert!(error.contains("`[reset-cause] field`"), "{error}");
    }

    #[test]
    fn a_chip_without_either_fact_skips_both_checks() {
        let mut facts = s31();
        facts.pma_chain = None;
        facts.reset_cause = None;
        agrees_with_facts(&model(), &facts).expect("nothing to check");
    }

    #[test]
    fn a_window_without_write_access_holds_no_instance() {
        let windows = [window("blocks", 0x6000_0000, 0x6001_0000, PmaAccess::Rx)];
        let error =
            instances_in_windows(&model(), &windows).expect_err("a read-only window refuses");
        assert!(error.contains("instance RADIO0"), "{error}");
    }
}
