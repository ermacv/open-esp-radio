//! The tree of the chip's peripherals: the bus, the clocks, the resets and the power domain of
//! each instance. A root that names its buses states it, and then every instance says each of the
//! four, or why it does not.

use std::collections::{BTreeMap, BTreeSet};

use oer_build_registers_shape::mmio::{self, Context, FieldClass, bits, check_name};

use super::{
    ExpandedField, ExpandedRegister, Location,
    error::{Error, ErrorKind, refused},
    joined::{Absent, Block, Feed, Joined},
    source::{Bus, Direction, Instance, PowerDomain, RootFile},
};

pub(super) fn check(
    context: Context<'_>,
    root: &RootFile,
    registers: &[ExpandedRegister],
) -> Result<(), Error> {
    let fields = registers
        .iter()
        .filter(|register| matches!(register.location, Location::Mmio { .. }))
        .flat_map(|register| &register.fields)
        .map(|field| (field.identity.as_str(), field))
        .collect::<BTreeMap<_, _>>();
    let clocks = root
        .clock_sources
        .iter()
        .map(|clock| clock.name.as_str())
        .collect::<BTreeSet<_>>();
    check_selectors(context, root, &fields, &clocks)?;
    check_buses(context, &root.buses)?;
    let domains = check_domains(context, &root.power_domains, &fields)?;
    check_requests(context, root)?;
    check_sleep(context, root, &fields)?;
    for instance in &root.instances {
        let context = Context {
            path: &instance.file,
            ..context
        };
        if let Block::Unread(why) = &instance.block
            && why.trim().is_empty()
        {
            return Err(refused(
                context,
                &instance.name,
                ErrorKind::Tree("`unread` needs its reason".to_owned()),
            ));
        }
        if root.buses.is_empty() {
            no_tree(context, instance)?;
        } else {
            check_instance(context, root, instance, &domains, &clocks)?;
        }
    }
    Ok(())
}

/// The bus whose range holds the whole of `instance`.
pub(super) fn bus_of<'a>(buses: &'a [Bus], instance: &Instance) -> Option<&'a Bus> {
    let end = instance.base.checked_add(instance.extent.size)?;
    buses.iter().find(|bus| {
        bus.ranges
            .iter()
            .any(|range| range.from <= instance.base && end <= range.to)
    })
}

/// Outside a tree an instance says nothing of it: who reads the row would take it for whole.
fn no_tree(context: Context<'_>, instance: &Instance) -> Result<(), Error> {
    let gates = [&instance.clocks, &instance.resets, &instance.powers];
    let absent = gates
        .into_iter()
        .any(|join| matches!(join, Joined::Absent(_)));
    let feeds = gates
        .into_iter()
        .flatten()
        .any(|control| control.feed.is_some());
    if absent || feeds || !matches!(&instance.power_domains, Joined::Rows(rows) if rows.is_empty())
    {
        return Err(refused(
            context,
            &instance.name,
            ErrorKind::Tree("is joined to a tree, and the root names no bus".to_owned()),
        ));
    }
    Ok(())
}

fn check_instance(
    context: Context<'_>,
    root: &RootFile,
    instance: &Instance,
    domains: &BTreeSet<&str>,
    clocks: &BTreeSet<&str>,
) -> Result<(), Error> {
    let fail = |reason: String| refused(context, &instance.name, ErrorKind::Tree(reason));
    if bus_of(&root.buses, instance).is_none() {
        return Err(fail("lies whole in no range of a bus".to_owned()));
    }
    let gated = !instance.clocks.is_empty() || !instance.ungated.is_empty();
    says(context, instance, "clocks", &instance.clocks, gated)?;
    let reset = !instance.resets.is_empty();
    says(context, instance, "resets", &instance.resets, reset)?;
    let domain = !instance.power_domains.is_empty();
    says(
        context,
        instance,
        "power-domains",
        &instance.power_domains,
        domain,
    )?;
    if matches!(instance.powers, Joined::Absent(_)) {
        return Err(fail("`powers` are the rows there are".to_owned()));
    }
    let mut named = BTreeSet::new();
    for row in &instance.power_domains {
        context.sources(
            &format!("{}.power-domains.{}", instance.name, row.name),
            &row.sources,
        )?;
        if !domains.contains(row.name.as_str()) {
            return Err(fail(format!("names no power domain: {}", row.name)));
        }
        if !named.insert(&row.name) {
            return Err(fail(format!("names the power domain {} twice", row.name)));
        }
    }
    if let Some(other) = instance
        .resets
        .iter()
        .chain(&instance.powers)
        .find(|control| control.feed.is_some())
    {
        return Err(fail(format!(
            "{} is no clock, and has no `feed`",
            other.role
        )));
    }
    for clock in &instance.clocks {
        let fail = |reason: String| fail(format!("clock {}: {reason}", clock.role));
        let selected = instance.muxes_of(&clock.role).next().is_some();
        match (&clock.feed, selected) {
            (Some(_), true) => {
                return Err(fail(
                    "its mux says what feeds it, and so does `feed`".into(),
                ));
            }
            (None, false) => {
                return Err(fail(
                    "no mux and no `feed` says what it lets through".into(),
                ));
            }
            (Some(Feed::Clock(source)), false) if !clocks.contains(source.as_str()) => {
                return Err(fail(format!("unknown clock source {source}")));
            }
            (Some(Feed::Unknown(searched)), false) if searched.trim().is_empty() => {
                return Err(fail("`unknown` tells what was searched".into()));
            }
            (None, true) | (Some(Feed::Clock(_) | Feed::Unknown(_)), false) => {}
        }
    }
    Ok(())
}

/// A join of an instance has a row, or the reason that it has none.
fn says<T>(
    context: Context<'_>,
    instance: &Instance,
    what: &str,
    join: &Joined<T>,
    rows: bool,
) -> Result<(), Error> {
    let fail = |reason: &str| {
        refused(
            context,
            &instance.name,
            ErrorKind::Tree(format!("{what}: {reason}")),
        )
    };
    match (join, rows) {
        (Joined::Rows(_), true) => Ok(()),
        (Joined::Rows(_), false) => Err(fail(
            "has no row; say `none` with its sources or `unknown` with what was searched",
        )),
        (Joined::Absent(_), true) => Err(fail("has a row, and says that it has none")),
        (Joined::Absent(Absent::None(sources)), false) => {
            Ok(context.sources(&format!("{}.{what}", instance.name), sources)?)
        }
        (Joined::Absent(Absent::Unknown(searched)), false) if searched.trim().is_empty() => {
            Err(fail("`unknown` tells what was searched"))
        }
        (Joined::Absent(Absent::Unknown(_)), false) => Ok(()),
    }
}

/// Buses have unique names, and no address lies in two.
fn check_buses(context: Context<'_>, buses: &[Bus]) -> Result<(), Error> {
    let mut names = BTreeSet::new();
    let mut ranges = Vec::new();
    for bus in buses {
        let fail = |reason: &str| refused(context, &bus.name, ErrorKind::Tree(reason.to_owned()));
        check_name(&bus.name, false).map_err(|kind| refused(context, &bus.name, kind))?;
        context.sources(&bus.name, &bus.sources)?;
        if !names.insert(&bus.name) {
            return Err(refused(
                context,
                &bus.name,
                mmio::ErrorKind::Duplicate(format!("bus {}", bus.name)),
            ));
        }
        if bus.ranges.is_empty() || bus.ranges.iter().any(|range| range.from >= range.to) {
            return Err(fail("needs ranges, each from an address to a later one"));
        }
        ranges.extend(bus.ranges.iter().map(|range| (range.from, range.to, bus)));
    }
    ranges.sort_by_key(|(from, ..)| *from);
    for pair in ranges.windows(2) {
        if let [(_, end, first), (from, _, second)] = pair
            && end > from
        {
            return Err(refused(
                context,
                &second.name,
                ErrorKind::AddressOverlap(format!("bus {}", first.name)),
            ));
        }
    }
    Ok(())
}

/// Power domains have unique names, a plain field that takes them off, and an order without a ring.
fn check_domains<'a>(
    context: Context<'_>,
    domains: &'a [PowerDomain],
    fields: &BTreeMap<&str, &ExpandedField>,
) -> Result<BTreeSet<&'a str>, Error> {
    let mut names = BTreeSet::new();
    for domain in domains {
        let fail = |reason: String| refused(context, &domain.name, ErrorKind::Tree(reason));
        check_name(&domain.name, false).map_err(|kind| refused(context, &domain.name, kind))?;
        context.sources(&domain.name, &domain.sources)?;
        if !names.insert(domain.name.as_str()) {
            return Err(refused(
                context,
                &domain.name,
                mmio::ErrorKind::Duplicate(format!("power domain {}", domain.name)),
            ));
        }
        if let Some(switch) = &domain.off_in_sleep {
            let field = fields.get(switch.as_str()).ok_or_else(|| {
                refused(
                    context,
                    &domain.name,
                    ErrorKind::UnknownField(switch.clone()),
                )
            })?;
            if field.class != FieldClass::Plain {
                return Err(fail(format!("{switch} is no plain field")));
            }
        }
    }
    let after = |name: &str| {
        domains
            .iter()
            .find(|domain| domain.name == name)
            .map_or([].as_slice(), |domain| domain.after.as_slice())
    };
    for domain in domains {
        if let Some(other) = domain
            .after
            .iter()
            .find(|other| !names.contains(other.as_str()))
        {
            return Err(refused(
                context,
                &domain.name,
                ErrorKind::Tree(format!("goes off after {other}, which is no power domain")),
            ));
        }
        if reaches(&domain.name, after) {
            return Err(refused(
                context,
                &domain.name,
                ErrorKind::Tree("goes off after itself".to_owned()),
            ));
        }
    }
    Ok(names)
}

/// A number of a DMA controller stands for one thing in one way, and two rows of one number only
/// where each says another part of one instance.
fn check_requests(context: Context<'_>, root: &RootFile) -> Result<(), Error> {
    let mut asked: BTreeMap<_, (&str, Option<&str>)> = BTreeMap::new();
    for request in &root.dma_requests {
        let entity = format!("{}.request.{}", request.controller, request.number);
        let fail = |reason: String| refused(context, &entity, ErrorKind::Tree(reason));
        context.sources(&entity, &request.sources)?;
        for name in [&request.controller, &request.instance] {
            if !root.instances.iter().any(|instance| instance.name == *name) {
                return Err(refused(
                    context,
                    &entity,
                    ErrorKind::UnknownInstance(name.clone()),
                ));
            }
        }
        doubted(context, &entity, request.doubt.as_deref())?;
        let ways = match request.direction {
            Some(way) => vec![way],
            None => vec![Direction::In, Direction::Out],
        };
        for way in ways {
            let who = (request.instance.as_str(), request.part.as_deref());
            if let Some((instance, part)) =
                asked.insert((&request.controller, request.number, way), who)
                && (instance != who.0 || part.is_none() || who.1.is_none() || part == who.1)
            {
                return Err(fail(format!("stands for {instance} too")));
            }
        }
    }
    Ok(())
}

/// A sleep's map has a row for each of its bits from 0 on, and two for one only where each says
/// why the number may be another.
fn check_sleep(
    context: Context<'_>,
    root: &RootFile,
    fields: &BTreeMap<&str, &ExpandedField>,
) -> Result<(), Error> {
    let mut maps = BTreeSet::new();
    for map in &root.sleep_maps {
        let fail = |reason: String| refused(context, &map.name, ErrorKind::Tree(reason));
        check_name(&map.name, false).map_err(|kind| refused(context, &map.name, kind))?;
        context.sources(&map.name, &map.sources)?;
        if !maps.insert(&map.name) {
            return Err(refused(
                context,
                &map.name,
                mmio::ErrorKind::Duplicate(format!("sleep map {}", map.name)),
            ));
        }
        let mut width = 0_u32;
        for identity in &map.fields {
            let field = fields.get(identity.as_str()).ok_or_else(|| {
                refused(
                    context,
                    &map.name,
                    ErrorKind::UnknownField(identity.clone()),
                )
            })?;
            width = width.saturating_add(bits(field.width));
        }
        let mut told: BTreeMap<u8, bool> = BTreeMap::new();
        let mut names = BTreeSet::new();
        for gate in &map.gates {
            let entity = format!("{}.{}", map.name, gate.name);
            doubted(context, &entity, gate.doubt.as_deref())?;
            if !names.insert(&gate.name) {
                return Err(fail(format!("names {} twice", gate.name)));
            }
            if u32::from(gate.bit) >= width {
                return Err(fail(format!("{} lies outside its fields", gate.name)));
            }
            if let Some(doubted) = told.insert(gate.bit, gate.doubt.is_some())
                && !(doubted && gate.doubt.is_some())
            {
                return Err(fail(format!(
                    "two rows of bit {}, and not both say why it may be another",
                    gate.bit
                )));
            }
            match &gate.of {
                Joined::Rows(rows) if rows.is_empty() => {
                    return Err(fail(format!("{} is of nobody, and no reason", gate.name)));
                }
                Joined::Rows(rows) => {
                    if let Some(unknown) = rows
                        .iter()
                        .find(|name| !root.instances.iter().any(|of| of.name == **name))
                    {
                        return Err(refused(
                            context,
                            &entity,
                            ErrorKind::UnknownInstance(unknown.clone()),
                        ));
                    }
                }
                Joined::Absent(Absent::None(sources)) => context.sources(&entity, sources)?,
                Joined::Absent(Absent::Unknown(searched)) => {
                    doubted(context, &entity, Some(searched))?;
                }
            }
        }
        if let Some(missing) = (0..=u8::MAX)
            .zip(told.keys())
            .find_map(|(bit, told)| (bit != *told).then_some(bit))
        {
            return Err(fail(format!("has no row of bit {missing}")));
        }
    }
    Ok(())
}

/// A doubt says its reason.
fn doubted(context: Context<'_>, entity: &str, doubt: Option<&str>) -> Result<(), Error> {
    match doubt {
        Some(reason) if reason.trim().is_empty() => Err(refused(
            context,
            entity,
            ErrorKind::Tree("a doubt says why".to_owned()),
        )),
        Some(_) | None => Ok(()),
    }
}

/// A clock source with a selector has no one parent, and each input is a source that does not come
/// of it.
fn check_selectors(
    context: Context<'_>,
    root: &RootFile,
    fields: &BTreeMap<&str, &ExpandedField>,
    clocks: &BTreeSet<&str>,
) -> Result<(), Error> {
    for clock in &root.clock_sources {
        let Some(selector) = &clock.selector else {
            continue;
        };
        let fail = |reason: String| refused(context, &clock.name, ErrorKind::ClockSource(reason));
        if clock.parent.is_some() {
            return Err(fail("has a selector or a parent, not both".to_owned()));
        }
        let field = fields.get(selector.field.as_str()).ok_or_else(|| {
            refused(
                context,
                &clock.name,
                ErrorKind::UnknownField(selector.field.clone()),
            )
        })?;
        if field.class != FieldClass::Plain {
            return Err(fail(format!("{} is no plain field", selector.field)));
        }
        if selector.inputs.is_empty() {
            return Err(fail("its selector needs at least one input".to_owned()));
        }
        for (encoding, input) in &selector.inputs {
            let fits = encoding.parse::<u32>().is_ok_and(|number| {
                number.to_string() == *encoding
                    && u64::from(number) < 1u64.checked_shl(bits(field.width)).unwrap_or(u64::MAX)
            });
            if !fits {
                return Err(fail(format!(
                    "selector input {encoding:?} is not a canonical decimal encoding within the field"
                )));
            }
            if !clocks.contains(input.as_str()) {
                return Err(fail(format!("unknown selector input {input}")));
            }
        }
    }
    let feeds = |name: &str| -> Vec<&String> {
        root.clock_sources
            .iter()
            .filter(|clock| clock.name == name)
            .flat_map(|clock| {
                clock
                    .parent
                    .iter()
                    .chain(clock.selector.iter().flat_map(|of| of.inputs.values()))
            })
            .collect()
    };
    for clock in &root.clock_sources {
        if reaches(&clock.name, feeds) {
            return Err(refused(
                context,
                &clock.name,
                ErrorKind::ClockSource("comes of itself".to_owned()),
            ));
        }
    }
    Ok(())
}

/// Whether the steps `next` lead from `start` back to it.
fn reaches<'a, I>(start: &str, next: impl Fn(&str) -> I) -> bool
where
    I: IntoIterator<Item = &'a String>,
{
    let mut seen = BTreeSet::new();
    let mut open: Vec<&String> = next(start).into_iter().collect();
    while let Some(name) = open.pop() {
        if name == start {
            return true;
        }
        if seen.insert(name) {
            open.extend(next(name));
        }
    }
    false
}
