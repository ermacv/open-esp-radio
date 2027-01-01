//! The tree of a chip's peripherals as text: who hangs from what.

use std::collections::{BTreeMap, BTreeSet};

use oer_build_registers_model::chip_model::{
    Absent, Block, ChipModel, ClockSource, Control, Direction, Feed, Instance, Joined,
};

/// By what the instances are put together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum By {
    Bus,
    Clock,
    Power,
    Reset,
    /// The maps of the gates that a sleep leaves open.
    Sleep,
}

/// `model`'s tree put together `by`, its last lines what is not told.
pub fn print(model: &ChipModel, by: By) -> String {
    let mut out = Vec::new();
    match by {
        By::Bus => buses(&mut out, model),
        By::Clock => clocks(&mut out, model),
        By::Power => power(&mut out, model),
        By::Reset => resets(&mut out, model),
        By::Sleep => sleep(&mut out, model),
    }
    untold(&mut out, model);
    text(&out)
}

/// Everything of the instance `name`; none where the chip has no such one.
pub fn instance(model: &ChipModel, name: &str) -> Option<String> {
    let instance = model.instances().iter().find(|of| of.name == name)?;
    let mut out = Vec::new();
    out.push(format!("{name}  {}", registers(model, instance)));
    out.push(format!(
        "  at {:#010x}, {:#x} octets{}",
        instance.base,
        instance.extent.size,
        if instance.extent.partial {
            ", as far as its sources show"
        } else {
            ""
        }
    ));
    cite(&mut out, &instance.sources);
    if let Some(bus) = model.bus_of(instance) {
        out.push(format!("  bus {}", bus.name));
        cite(&mut out, &bus.sources);
    }
    join(&mut out, "clock", &instance.clocks, |out, clock| {
        out.push(format!(
            "  clock {} from {} by {}",
            clock.role,
            from(instance, clock).join(" or "),
            clock.field
        ));
        cite(out, &clock.sources);
    });
    for clock in &instance.ungated {
        out.push(format!(
            "  clock {} from {}, no gate",
            clock.role,
            selected(instance, &clock.role).join(" or ")
        ));
        cite(&mut out, &clock.sources);
    }
    join(&mut out, "reset", &instance.resets, |out, reset| {
        out.push(format!("  reset {} by {}", reset.role, reset.field));
        cite(out, &reset.sources);
    });
    for power in &instance.powers {
        out.push(format!("  power of {} by {}", power.role, power.field));
        cite(&mut out, &power.sources);
    }
    join(
        &mut out,
        "power domain",
        &instance.power_domains,
        |out, domain| {
            out.push(format!("  power domain {}", domain.name));
            cite(out, &domain.sources);
        },
    );
    for interrupt in model
        .interrupts()
        .iter()
        .filter(|interrupt| interrupt.instance == name)
    {
        out.push(format!(
            "  interrupt {} ({}){}",
            interrupt.source,
            interrupt.name,
            interrupt
                .output
                .as_ref()
                .map_or_else(String::new, |output| format!(", its output {output}"))
        ));
        cite(&mut out, &interrupt.sources);
    }
    for request in model.dma_requests() {
        if request.instance != name {
            continue;
        }
        let way = match request.direction {
            Some(Direction::In) => " into the memory",
            Some(Direction::Out) => " out of the memory",
            None => "",
        };
        let part = request
            .part
            .as_ref()
            .map_or_else(String::new, |part| format!(" for its {part}"));
        out.push(format!(
            "  request {} of {}{way}{part}{}",
            request.number,
            request.controller,
            doubt(request.doubt.as_deref())
        ));
        cite(&mut out, &request.sources);
    }
    for map in model.sleep_maps() {
        for gate in &map.gates {
            if gate.of.iter().any(|of| of == name) {
                out.push(format!(
                    "  open in a sleep by bit {} of {}{}",
                    gate.bit,
                    map.name,
                    doubt(gate.doubt.as_deref())
                ));
                cite(&mut out, &map.sources);
            }
        }
    }
    Some(text(&out))
}

fn text(lines: &[String]) -> String {
    lines
        .iter()
        .flat_map(|line| [line.as_str(), "\n"])
        .collect()
}

fn cite(out: &mut Vec<String>, sources: &[String]) {
    out.push(format!("      SOURCE: {}", sources.join(", ")));
}

fn join<T>(
    out: &mut Vec<String>,
    what: &str,
    join: &Joined<T>,
    row: impl Fn(&mut Vec<String>, &T),
) {
    match join {
        Joined::Rows(rows) => rows.iter().for_each(|of| row(out, of)),
        Joined::Absent(Absent::None(sources)) => {
            out.push(format!("  no {what}"));
            cite(out, sources);
        }
        Joined::Absent(Absent::Unknown(searched)) => {
            out.push(format!("  {what} not told: {searched}"));
        }
    }
}

/// The unit or the type that has the registers of `instance`.
fn registers(model: &ChipModel, instance: &Instance) -> String {
    match &instance.block {
        Block::Unread(why) => format!("unread: {why}"),
        Block::Type(name) => model.unit_of(&instance.name).map_or_else(
            || format!("type {name}"),
            |placed| format!("unit {}", placed.directory),
        ),
    }
}

/// The clock sources before the clock `role` of `instance`, by its selectors.
fn selected(instance: &Instance, role: &str) -> Vec<String> {
    let mut found = Vec::new();
    for mux in instance.muxes_of(role) {
        for input in mux.inputs.values() {
            if !found.contains(input) {
                found.push(input.clone());
            }
        }
    }
    if found.is_empty() {
        found.push("what is not told".to_owned());
    }
    found
}

/// What `clock` of `instance` lets through.
fn from(instance: &Instance, clock: &Control) -> Vec<String> {
    match &clock.feed {
        Some(Feed::Clock(source)) => vec![source.clone()],
        Some(Feed::Unknown(_)) => vec!["what is not told".to_owned()],
        None => selected(instance, &clock.role),
    }
}

fn buses(out: &mut Vec<String>, model: &ChipModel) {
    for bus in model.buses() {
        let ranges = bus
            .ranges
            .iter()
            .map(|range| format!("{:#010x}..{:#010x}", range.from, range.to))
            .collect::<Vec<_>>();
        out.push(format!("{}  {}", bus.name, ranges.join(" ")));
        let mut members = model
            .instances()
            .iter()
            .filter(|instance| model.bus_of(instance).is_some_and(|of| of.name == bus.name))
            .collect::<Vec<_>>();
        members.sort_by_key(|instance| instance.base);
        for instance in members {
            out.push(format!(
                "  {:#010x} {:18} {}",
                instance.base,
                instance.name,
                registers(model, instance)
            ));
        }
    }
}

/// The clocks from the roots on, each with what runs from it. A source with a selector stands
/// below each of its inputs, and what comes of it below the first alone.
fn clocks(out: &mut Vec<String>, model: &ChipModel) {
    let mut users: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut add = |source: String, user: String| users.entry(source).or_default().push(user);
    for instance in model.instances() {
        for clock in &instance.clocks {
            let sources = from(instance, clock);
            let choice = if sources.len() > 1 { " (one of)" } else { "" };
            for source in sources {
                add(
                    source,
                    format!(
                        "{}.{}{choice} by {}",
                        instance.name, clock.role, clock.field
                    ),
                );
            }
        }
        for clock in &instance.ungated {
            for source in selected(instance, &clock.role) {
                add(source, format!("{}.{}, no gate", instance.name, clock.role));
            }
        }
    }
    let inputs = |clock: &ClockSource| -> Vec<String> {
        clock
            .parent
            .iter()
            .cloned()
            .chain(
                clock
                    .selector
                    .iter()
                    .flat_map(|selector| selector.inputs.values().cloned()),
            )
            .collect()
    };
    let sources = model.clock_sources();
    let mut open = sources
        .iter()
        .rev()
        .filter(|clock| inputs(clock).is_empty())
        .map(|clock| (0_usize, clock))
        .collect::<Vec<_>>();
    let mut told = BTreeSet::new();
    while let Some((depth, clock)) = open.pop() {
        let pad = "  ".repeat(depth);
        let rate = clock
            .frequency_hz
            .map_or_else(String::new, |hz| format!("  {hz} Hz"));
        let choice = if clock.selector.is_some() {
            " (one of its inputs)"
        } else {
            ""
        };
        if !told.insert(clock.name.as_str()) {
            out.push(format!("{pad}{}{choice}: above", clock.name));
            continue;
        }
        out.push(format!("{pad}{}{choice}{rate}", clock.name));
        for user in users.get(&clock.name).into_iter().flatten() {
            out.push(format!("{pad}  - {user}"));
        }
        open.extend(
            sources
                .iter()
                .rev()
                .filter(|child| inputs(child).contains(&clock.name))
                .map(|child| (depth.saturating_add(1), child)),
        );
    }
    let unknown = users
        .iter()
        .filter(|(source, _)| sources.iter().all(|clock| clock.name != **source));
    for (source, users) in unknown {
        out.push(source.clone());
        for user in users {
            out.push(format!("  - {user}"));
        }
    }
}

fn power(out: &mut Vec<String>, model: &ChipModel) {
    for domain in model.power_domains() {
        let switch = domain
            .off_in_sleep
            .as_ref()
            .map_or_else(String::new, |switch| {
                format!("  off in a sleep by {switch}")
            });
        let after = if domain.after.is_empty() {
            String::new()
        } else {
            format!(", after {}", domain.after.join(", "))
        };
        out.push(format!("{}{switch}{after}", domain.name));
        for instance in model.instances() {
            for row in &instance.power_domains {
                if row.name == domain.name {
                    out.push(format!("  {:18} {}", instance.name, row.sources.join(", ")));
                }
            }
        }
    }
    out.push("not told".to_owned());
    for instance in model.instances() {
        if let Joined::Absent(Absent::Unknown(searched)) = &instance.power_domains {
            out.push(format!("  {:18} {searched}", instance.name));
        }
    }
}

fn resets(out: &mut Vec<String>, model: &ChipModel) {
    let mut lines: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for instance in model.instances() {
        for reset in &instance.resets {
            lines
                .entry(&reset.field)
                .or_default()
                .push(format!("{}.{}", instance.name, reset.role));
        }
    }
    for (line, held) in lines {
        out.push(format!("{line}  {}", held.join(", ")));
    }
}

fn sleep(out: &mut Vec<String>, model: &ChipModel) {
    for map in model.sleep_maps() {
        out.push(format!("{}  {}", map.name, map.fields.join(" ")));
        for gate in &map.gates {
            let of = match &gate.of {
                Joined::Rows(names) => names.join(", "),
                Joined::Absent(Absent::None(_)) => "nobody's".to_owned(),
                Joined::Absent(Absent::Unknown(searched)) => format!("not told: {searched}"),
            };
            out.push(format!(
                "  {:3} {:14} {of}{}",
                gate.bit,
                gate.name,
                doubt(gate.doubt.as_deref())
            ));
        }
    }
}

fn doubt(why: Option<&str>) -> String {
    why.map_or_else(String::new, |why| format!("  (in doubt: {why})"))
}

/// How much no source told.
fn untold(out: &mut Vec<String>, model: &ChipModel) {
    fn unknown<T>(join: &Joined<T>) -> bool {
        matches!(join, Joined::Absent(Absent::Unknown(_)))
    }
    let of = model.instances();
    let count = |is: &dyn Fn(&Instance) -> bool| of.iter().filter(|instance| is(instance)).count();
    let feeds = of
        .iter()
        .flat_map(|instance| &instance.clocks)
        .filter(|clock| matches!(clock.feed, Some(Feed::Unknown(_))))
        .count();
    out.push(format!("{} instances, {} unread; not told: the clocks of {}, what feeds {feeds} gates, the resets of {}, the power domain of {}",
        of.len(),
        count(&|instance| matches!(instance.block, Block::Unread(_))),
        count(&|instance| unknown(&instance.clocks)),
        count(&|instance| unknown(&instance.resets)),
        count(&|instance| unknown(&instance.power_domains)),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_build_registers_model::synthetic;

    /// The synthetic chip with a tree: what nobody has told, a clock behind a selector, a shared
    /// reset and a block that nobody has read.
    fn planted() -> ChipModel {
        const UNKNOWN: &str =
            "resets = { unknown = \"a header\" }\npower-domains = { unknown = \"a header\" }\n";
        let row = |name: &str| format!("name = \"{name}\"\n");
        let mut edits = vec![(
            "chip.toml",
            String::new(),
            "buses = [{ name = \"NEAR\", ranges = [{ from = 0x60000000, to = 0x60003000 }], sources = [\"SRC_HEADER\"] }, { name = \"FAR\", ranges = [{ from = 0x60003000, to = 0x60006000 }], sources = [\"SRC_HEADER\"] }]\n\
             power-domains = [{ name = \"MAIN\", after = [\"SIDE\"], sources = [\"SRC_HEADER\"] }, { name = \"SIDE\", sources = [\"SRC_HEADER\"] }]\n\
             clock-sources = [{ name = \"XTAL\", frequency-hz = 40000000, sources = [\"SRC_HEADER\"] }, { name = \"PLL\", parent = \"XTAL\", sources = [\"SRC_HEADER\"] }]\n"
                .to_owned(),
        )];
        for name in ["RADIO0", "RADIO1", "COUNTER"] {
            edits.push((
                "chip.toml",
                row(name),
                format!(
                    "{}clocks = {{ unknown = \"a header\" }}\n{UNKNOWN}",
                    row(name)
                ),
            ));
        }
        edits.push((
            "chip.toml",
            row("ETM"),
            format!(
                "{}clocks = {{ none = [\"SRC_HEADER\"] }}\nresets = {{ none = [\"SRC_HEADER\"] }}\npower-domains = [{{ name = \"MAIN\", sources = [\"SRC_HEADER\"] }}]\n",
                row("ETM")
            ),
        ));
        edits.push((
            "chip.toml",
            "[[interrupts]]\n".to_owned(),
            format!(
                "[[dma-requests]]\ncontroller = \"ETM\"\nnumber = 3\ndirection = \"in\"\ninstance = \"PULSE\"\npart = \"edge\"\nsources = [\"SRC_HEADER\"]\n\n\
                 [[sleep-maps]]\nname = \"BUS\"\nfields = [\"RADIO0.RAD_CONFIG.RAD_ENABLE\"]\nsources = [\"SRC_HEADER\"]\ngates = [{{ bit = 0, name = \"PULSES\", of = [\"PULSE\"], doubt = \"another has it\" }}]\n\n\
                 [[instances]]\n{}type = {{ unread = \"no code touches it\" }}\nbase = 0x60005000\nextent = {{ size = 0x1000 }}\nsources = [\"SRC_HEADER\"]\nungated = [{{ role = \"count\", sources = [\"SRC_HEADER\"] }}]\n{UNKNOWN}\n[[interrupts]]\n",
                row("PULSE")
            ),
        ));
        let fs = synthetic::edited(&edits).unwrap();
        synthetic::load(&fs).unwrap().0
    }

    #[test]
    fn each_instance_stands_below_its_bus_and_what_is_untold_is_counted() {
        let text = print(&planted(), By::Bus);
        let lines = text.lines().collect::<Vec<_>>();
        assert_eq!(
            lines,
            [
                "NEAR  0x60000000..0x60003000",
                "  0x60000000 RADIO0             type RADIO",
                "  0x60001000 RADIO1             type RADIO",
                "FAR  0x60003000..0x60006000",
                "  0x60003000 ETM                type ETM",
                "  0x60004000 COUNTER            type COUNTER",
                "  0x60005000 PULSE              unread: no code touches it",
                "5 instances, 1 unread; not told: the clocks of 3, what feeds 0 gates, the resets of 4, the power domain of 4",
            ]
        );
    }

    #[test]
    fn a_domain_names_its_members_and_those_of_none_are_told() {
        let text = print(&planted(), By::Power);
        assert!(
            text.starts_with(
                "MAIN, after SIDE\n  ETM                SRC_HEADER\nSIDE\nnot told\n  RADIO0"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_clock_stands_below_its_parent_and_one_without_a_source_apart() {
        let text = print(&planted(), By::Clock);
        assert!(
            text.starts_with(
                "XTAL  40000000 Hz\n  PLL\nwhat is not told\n  - PULSE.count, no gate\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn what_a_dma_and_a_sleep_have_of_it_is_told() {
        let model = planted();
        let text = instance(&model, "PULSE").unwrap();
        for line in [
            "  request 3 of ETM into the memory for its edge\n",
            "  open in a sleep by bit 0 of BUS  (in doubt: another has it)\n",
        ] {
            assert!(text.contains(line), "{text}");
        }
        assert!(
            print(&model, By::Sleep)
                .contains("\n    0 PULSES         PULSE  (in doubt: another has it)\n"),
        );
    }

    #[test]
    fn one_instance_is_told_with_its_sources() {
        let model = planted();
        let text = instance(&model, "ETM").unwrap();
        for line in [
            "  bus FAR",
            "  no clock",
            "  no reset",
            "  power domain MAIN",
        ] {
            assert!(
                text.contains(&format!("{line}\n      SOURCE: SRC_HEADER\n")),
                "{text}"
            );
        }
        assert!(instance(&model, "NONE").is_none());
    }
}
