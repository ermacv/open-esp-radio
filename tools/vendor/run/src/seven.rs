//! Measure branch of 752/18: the seven groups of the MAC's writes that no pair ran, each of ours against
//! the vendor's calls in his order, over words of zeros and over words of ones.
#![allow(clippy::all, clippy::restriction, clippy::pedantic, dead_code)]

use core::num::NonZeroU16;
use std::collections::BTreeMap;

use oer_analysis_journal_run::{image::Image, planes::Mark, run};
use oer_analysis_riscv_execute::{Memory, Reg, Segment};
use oer_ip_espressif_wifi_mac_block::registers::{
    dictionaries::Interface,
    ersu_and_vht_control::AutoAckAllowErsu,
    multi_bssid_control::{BssColorEnable, PartialBssColorEnable},
};
use oer_ip_espressif_wifi_mac_block::*;
use oer_portable_machine_model::{Access, Direction, JournalLog};
use oer_portable_memory_dma::DmaRef;
use oer_portable_values_address_space::{Address, Image as Space, Offset};
use oer_portable_values_bounded::{Index, bits::U32};
use oer_soc_espressif_esp32s31_hal::layouts::{
    DmaWindow, WifiRxDmaDescriptor, WifiTxDmaDescriptor,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::journal::with_mac_parts;
use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_testing_models::regions;

use crate::pairs::{self, Devices, Step, mac_tx_program as tx, steps};

type Log = JournalLog<Devices, Mark>;

/// A call of the vendor's: his function and its arguments.
#[derive(Clone)]
struct Call(&'static str, Vec<u32>);

struct Case {
    label: String,
    calls: Vec<Call>,
    memory: Vec<Segment>,
    data: Vec<(&'static str, Offset, u32)>,
    unwritten: Option<u8>,
    ours: Box<dyn Fn(&Log, RadioMemories) -> Result<(), String>>,
}

impl Case {
    fn new(
        label: impl Into<String>,
        calls: Vec<Call>,
        ours: impl Fn(&Log, RadioMemories) -> Result<(), String> + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            calls,
            memory: pairs::mac_start::operating_system(),
            data: Vec::new(),
            unwritten: None,
            ours: Box::new(ours),
        }
    }
    fn with(mut self, segments: Vec<Segment>) -> Self {
        self.memory.extend(segments);
        self
    }
}

/// What ours is expected to do, from the steps of each call and what a word held first.
type Expect = fn(&[Vec<Step>], u32) -> Vec<Step>;

struct Check {
    name: &'static str,
    /// The expectations, the strictest first: the vendor's steps exactly, then each with a difference.
    expect: Vec<(&'static str, Expect)>,
    /// What is compared of a step; every one but for a part of a longer function of the vendor's.
    of: fn(&Step) -> bool,
    cases: Vec<Case>,
}

fn all(_: &Step) -> bool {
    true
}
fn exact(calls: &[Vec<Step>], _: u32) -> Vec<Step> {
    calls.concat()
}

const FILLS: [u32; 2] = [0, u32::MAX];

fn vendor(image: &Image, case: &Case, fill: u32) -> Result<Vec<Vec<Step>>, String> {
    let mut image = image.clone();
    for &(name, offset, value) in &case.data {
        image = pairs::stored(image, name, offset, value)?;
    }
    if let Some(octet) = case.unwritten {
        image = image.with_unwritten_stack(octet);
    }
    // The system's table, which the installer reads.
    for (name, pointee) in pairs::mac_start::OPERATING_SYSTEM {
        if let pairs::Pointee::Given(at) = pointee {
            image = pairs::stored(image, name, Offset::new(0), at.get())?;
        }
    }
    for segment in &case.memory {
        image
            .give(segment.clone())
            .map_err(|error| format!("{error:?}"))?;
    }
    let answered: Vec<_> = ["wifi_gpio_debug", "memcpy"]
        .iter()
        .filter_map(|name| image.function(name))
        .map(|at| (at, run::Answered::By(0)))
        .collect();
    let calls = run::Calls {
        hold: None,
        answered: &answered,
        marked: &[],
        paired: &[],
        weak: image.weak(),
    };
    let installer = image.function(pairs::MAC_INSTALLER).ok_or("no installer")?;
    let mut log = Log::marked(pairs::mac_quiet::models(()));
    let _placed = RadioMemories::new(&mut log, fill);
    log.block(regions::systimer::REGION, fill);
    let registers = [10, 11, 12, 13, 14, 15];
    let mut out = Vec::new();
    for Call(name, arguments) in &case.calls {
        let entry = image.function(name).ok_or_else(|| format!("no `{name}`"))?;
        let given: Vec<(Reg, u32)> = registers
            .iter()
            .zip(arguments)
            .map(|(&number, &value)| (reg(number), value))
            .collect();
        let before = log.entries().len();
        let (_, read) = run::run_after(
            &image,
            (installer, &[(reg(10), 0)]),
            &[],
            (entry, |_: &Memory| given),
            calls,
            &log,
        );
        let read = read.ok_or("the installer did not return")?;
        if read.begins != before {
            return Err("the installer made an access".into());
        }
        let run::Ended::Returned { .. } = read.run.ended else {
            return Err(format!("{name}: {:?}", read.run.ended));
        };
        out.push(steps(log.entries().get(read.begins..).unwrap_or_default()));
    }
    Ok(out)
}

fn reg(number: u8) -> Reg {
    match number {
        10 => Reg::A0,
        11 => Reg::A1,
        12 => Reg::A2,
        13 => Reg::A3,
        14 => Reg::constant::<14>(),
        _ => Reg::constant::<15>(),
    }
}

fn ours(case: &Case, fill: u32) -> Result<Vec<Step>, String> {
    let mut log = Log::marked(pairs::mac_quiet::models(()));
    let memories = RadioMemories::new(&mut log, fill);
    log.block(regions::systimer::REGION, fill);
    (case.ours)(&log, memories)?;
    Ok(steps(&log.entries()))
}

fn text(step: &Step) -> String {
    match step {
        Step::Access(access) => format!(
            "{:?} {:#07x} {:?} {:#010x}",
            access.region.name(),
            access.offset.get(),
            access.direction,
            access.value
        ),
        other => format!("{other:?}"),
    }
}

/// Every check, and 0 where each case is one of its expectations.
pub fn run(image: &Image) -> Result<(String, u8), String> {
    let mut out = String::new();
    let mut code = 0;
    let only = std::env::var("ONLY").ok();
    for check in checks() {
        if only
            .as_ref()
            .is_some_and(|only| !check.name.starts_with(only.as_str()))
        {
            continue;
        }
        // The vendor reads the BSS color back, enabled (bit 27) and 0x15 of the program's.
        let fills = if check.name == "1 tx-started" {
            [1 << 27 | 0x15 << 21, !(0x3f << 21) | 0x15 << 21]
        } else {
            FILLS
        };
        for fill in fills {
            let mut by: BTreeMap<&str, usize> = BTreeMap::new();
            let mut first: BTreeMap<&str, String> = BTreeMap::new();
            for case in &check.cases {
                let calls = vendor(image, case, fill)
                    .map_err(|e| format!("{} {}: {e}", check.name, case.label))?;
                let calls: Vec<Vec<Step>> = calls
                    .into_iter()
                    .map(|steps| steps.into_iter().filter(|step| (check.of)(step)).collect())
                    .collect();
                let made: Vec<Step> = ours(case, fill)
                    .map_err(|e| format!("{} {}: ours {e}", check.name, case.label))?
                    .into_iter()
                    .filter(|step| (check.of)(step))
                    .collect();
                let kind = check
                    .expect
                    .iter()
                    .find(|(_, expect)| expect(&calls, fill) == made)
                    .map_or("PARTS", |(kind, _)| kind);
                *by.entry(kind).or_default() += 1;
                if kind == "PARTS" && std::env::var("DIFF").is_ok() {
                    let expected = check.expect.last().expect("one").1(&calls, fill);
                    let at = expected.iter().zip(&made).position(|(a, b)| a != b);
                    let at = at.unwrap_or(expected.len().min(made.len()));
                    out.push_str(&format!(
                        "  DIFF {} at {at} of {}/{}\n",
                        case.label,
                        expected.len(),
                        made.len()
                    ));
                    for k in at.saturating_sub(1)..at + 5 {
                        out.push_str(&format!(
                            "    {} | {}\n",
                            expected.get(k).map(text).unwrap_or_default(),
                            made.get(k).map(text).unwrap_or_default()
                        ));
                    }
                }
                if kind != "exact" {
                    first.entry(kind).or_insert_with(|| {
                        let mut out = format!("    first `{kind}`: {}\n", case.label);
                        for (Call(name, arguments), steps) in case.calls.iter().zip(&calls) {
                            out.push_str(&format!("      vendor {name}{arguments:x?}\n"));
                            for step in steps {
                                out.push_str(&format!("        {}\n", text(step)));
                            }
                        }
                        out.push_str("      ours\n");
                        for step in &made {
                            out.push_str(&format!("        {}\n", text(step)));
                        }
                        out
                    });
                }
            }
            if by.contains_key("PARTS") {
                code = 1;
            }
            out.push_str(&format!(
                "{} over {fill:#010x}: {} cases, {by:?}\n",
                check.name,
                check.cases.len()
            ));
            for text in first.values() {
                out.push_str(text);
            }
        }
    }
    Ok((out, code))
}

/// `run` over the open MAC.
fn open(
    log: &Log,
    memories: RadioMemories,
    run: impl FnOnce(&mut Open<oer_portable_machine_mmio::hook::Hooked<'_, Log>>),
) -> Result<(), String> {
    with_open(log, memories.wifi_mac(), run).map_err(|error| format!("{error:?}"))
}

const ADDRESS_AT: u32 = 0xfff8_0000;
fn address(octets: [u8; 6]) -> Vec<Segment> {
    vec![pairs::structure(
        Address::<Space>::new(ADDRESS_AT),
        &[(0, &octets)],
    )]
}
/// Zeros, ones, a number a place, and each bit alone.
fn addresses() -> Vec<[u8; 6]> {
    let mut out = vec![[0; 6], [0xff; 6], [2, 0x34, 0x56, 0x78, 0x9a, 0xbc]];
    for bit in 0..48 {
        let mut one = [0; 6];
        one[bit / 8] = 1 << (bit % 8);
        out.push(one);
    }
    out
}

fn checks() -> Vec<Check> {
    vec![
        he_connected(),
        he_installed(),
        tx_timeout(),
        tx_enabled(),
        tx_started(),
        ring(),
        walker(),
        rules(),
        scan(),
        second_bank_added(),
        second_bank_ended(),
        softap_tsf(),
        foreign_power(),
        foreign_init(),
    ]
}

// Group 5.

fn enabled(on: bool) -> BssColorEnable {
    if on {
        BssColorEnable::Enabled
    } else {
        BssColorEnable::Disabled
    }
}
fn partial(on: bool) -> PartialBssColorEnable {
    if on {
        PartialBssColorEnable::Enabled
    } else {
        PartialBssColorEnable::Disabled
    }
}
fn color(value: u32) -> MacHeBssColor {
    MacHeBssColor::from_bits(U32::new(value).expect("six bits"))
}

fn he_connected() -> Check {
    let mut cases = Vec::new();
    for value in 0..64 {
        for flags in 0..4_u32 {
            let (on, part) = (flags & 1 != 0, flags & 2 != 0);
            cases.push(Case::new(
                format!("color {value} enabled {on} partial {part}"),
                vec![
                    Call("hal_he_bssid_init", vec![0]),
                    Call("hal_mac_color_clr_bitmap", vec![]),
                    Call(
                        "hal_he_set_bss_color",
                        vec![0, on.into(), value, part.into()],
                    ),
                ],
                move |log, memories| {
                    open(log, memories, |mac| {
                        mac.connect_he_bss(color(value), enabled(on), partial(part));
                    })
                },
            ));
        }
    }
    Check {
        name: "5 he-connected",
        expect: vec![("exact", exact)],
        of: all,
        cases,
    }
}

#[derive(Clone, Copy, Debug)]
struct Peer {
    padding: u32,
    pe: u32,
    color: u32,
    on: bool,
    partial: bool,
    hosted: Option<u32>,
    disable_ersu: bool,
    spacing: u32,
    aid: u32,
}

fn installed(peer: Peer) -> Case {
    Case::new(
        format!("{peer:?}"),
        vec![
            Call("hal_he_set_packet_padding_us", vec![peer.padding * 8]),
            Call(
                "hal_he_set_bss_color",
                vec![0, peer.on.into(), peer.color, peer.partial.into()],
            ),
            Call("hal_he_set_default_pe", vec![peer.pe]),
            Call(
                "hal_he_set_co_hosted_bss",
                vec![peer.hosted.is_some().into(), peer.hosted.unwrap_or(0)],
            ),
            Call("hal_he_disable_rts_threshold", vec![]),
            Call("hal_he_set_ersu", vec![peer.disable_ersu.into()]),
            Call(
                "hal_he_set_mmss_and_aid",
                vec![0, peer.spacing, peer.aid, 0],
            ),
            Call("hal_he_set_packet_padding_us", vec![peer.padding * 8]),
            Call("hal_he_bsr_init", vec![]),
        ],
        move |log, memories| {
            let association = MacHeAssociation {
                peer: MacHePeerConfig {
                    packet_padding: MacHePacketPaddings::all(match peer.padding {
                        0 => MacHePacketPadding::None,
                        1 => MacHePacketPadding::Us8,
                        _ => MacHePacketPadding::Us16,
                    }),
                    default_packet_extension: match peer.pe {
                        0 => MacHeDefaultPacketExtension::None,
                        1 => MacHeDefaultPacketExtension::Us4,
                        2 => MacHeDefaultPacketExtension::Us8,
                        3 => MacHeDefaultPacketExtension::Us12,
                        _ => MacHeDefaultPacketExtension::Us16,
                    },
                    bss_color: color(peer.color),
                    bss_color_enabled: enabled(peer.on),
                    partial_bss_color: partial(peer.partial),
                    max_co_hosted_bssid_indicator: peer
                        .hosted
                        .map(|indicator| Index::new(indicator as usize).expect("below nine")),
                    extended_range_single_user: if peer.disable_ersu {
                        AutoAckAllowErsu::Disallowed
                    } else {
                        AutoAckAllowErsu::Allowed
                    },
                },
                association_id: MacAssociationId::at(
                    Index::<2007>::new(peer.aid as usize - 1).expect("an identifier"),
                ),
                minimum_mpdu_start_spacing: MacMinimumMpduStartSpacing::code(
                    U32::new(peer.spacing).expect("three bits"),
                ),
            };
            open(log, memories, |mac| mac.install_he_association(association))
        },
    )
}

/// The fourth call's last step, a read of the word it has just written, left out.
fn without_the_logs_read(calls: &[Vec<Step>], _: u32) -> Vec<Step> {
    let mut calls = calls.to_vec();
    if let Some(hosted) = calls.get_mut(3)
        && hosted.len() == 6
    {
        hosted.pop();
    }
    calls.concat()
}

fn he_installed() -> Check {
    let base = Peer {
        padding: 2,
        pe: 4,
        color: 0x15,
        on: true,
        partial: false,
        hosted: None,
        disable_ersu: false,
        spacing: 5,
        aid: 0x123,
    };
    let mut peers = vec![base];
    peers.extend((0..3).map(|padding| Peer { padding, ..base }));
    peers.extend((0..5).map(|pe| Peer { pe, ..base }));
    for value in 0..64 {
        for flags in 0..4_u32 {
            peers.push(Peer {
                color: value,
                on: flags & 1 != 0,
                partial: flags & 2 != 0,
                ..base
            });
        }
    }
    peers.extend((0..9).map(|hosted| Peer {
        hosted: Some(hosted),
        ..base
    }));
    peers.extend([true, false].map(|disable_ersu| Peer {
        disable_ersu,
        ..base
    }));
    peers.extend((0..8).map(|spacing| Peer { spacing, ..base }));
    peers.extend((1..=2007).map(|aid| Peer { aid, ..base }));
    Check {
        name: "5 he-installed",
        expect: vec![
            ("exact", exact),
            ("without the log's read", without_the_logs_read),
        ],
        of: all,
        cases: peers.into_iter().map(installed).collect(),
    }
}

// Group 1.

const INSTANCE: u32 = 0xffe9_0000;
const WAITS: u32 = 0xffe9_1000;
const WAITS_FLAGS: u32 = 0xffe9_2000;

fn lifetime(queue: u8, timeout: u32) -> Vec<Segment> {
    vec![
        pairs::structure(
            Address::new(INSTANCE),
            &[(0, &WAITS.to_le_bytes()), (4, &[queue])],
        ),
        pairs::structure(Address::new(WAITS), &[(52, &WAITS_FLAGS.to_le_bytes())]),
        pairs::structure(
            Address::new(WAITS_FLAGS),
            &[(64, &(timeout << 10).to_le_bytes())],
        ),
    ]
}

fn tx_timeout() -> Check {
    let mut cases = Vec::new();
    for queue in MacTxQueueIndex::ALL {
        for timeout in 0..4096 {
            cases.push(
                Case::new(
                    format!("{queue:?} {timeout}"),
                    vec![Call("hal_mac_tx_config_timeout", vec![INSTANCE, 0])],
                    move |log, memories| {
                        open(log, memories, |mac| {
                            mac.transmit::<DmaWindow>().timeout_modelled(queue, timeout);
                        })
                    },
                )
                .with(lifetime(queue as u8, timeout)),
            );
        }
    }
    Check {
        name: "1 tx-timeout",
        expect: vec![("exact", exact)],
        of: all,
        cases,
    }
}

fn tx_enabled() -> Check {
    // The frame that `GetAccess` gives: the queue's instance of `our_instances_ptr`.
    let cases = MacTxQueueIndex::ALL
        .into_iter()
        .map(|queue| {
            let mut case = Case::new(
                format!("{queue:?}"),
                vec![Call("hal_mac_txq_enable", vec![queue as u32])],
                move |log, memories| {
                    open(log, memories, |mac| {
                        mac.transmit::<DmaWindow>().publish_modelled(queue);
                    })
                },
            )
            .with(vec![
                pairs::structure(Address::new(WAITS), &[(52, &WAITS_FLAGS.to_le_bytes())]),
                pairs::structure(Address::new(WAITS_FLAGS), &[]),
            ]);
            case.data.extend(instance(queue as u32, WAITS));
            case
        })
        .collect();
    Check {
        name: "1 tx-enabled",
        expect: vec![("exact", exact)],
        of: all,
        cases,
    }
}

/// The vendor's instance of queue `queue`, 0x38 octets each: its frame and its number.
fn instance(queue: u32, frame: u32) -> [(&'static str, Offset, u32); 2] {
    let at = |offset| Offset::new(queue * 0x38 + offset);
    [
        ("our_instances", at(0), frame),
        ("our_instances", at(4), queue),
    ]
}

fn program_and_more(calls: &[Vec<Step>], _: u32) -> Vec<Step> {
    let mut out = calls[0].clone();
    out.extend(tx::expected(&calls[1]));
    out.extend(calls[2].iter().copied());
    out.extend(calls[3].iter().copied());
    out
}

/// Queue one's protection.
const PROTECTION: Offset = Offset::new(0xd54);

fn with_protection(calls: &[Vec<Step>], _: u32) -> Vec<Step> {
    // Whether an RTS was asked inside the vendor's program.
    let asked = calls[1].iter().find_map(|step| match step {
        Step::Access(access)
            if access.offset == PROTECTION && access.direction == Direction::Write =>
        {
            Some(access.value & 1 << 31 != 0)
        }
        _ => None,
    });
    let program = tx::expected(&calls[1]);
    let last = program.iter().rev().find_map(|step| match step {
        Step::Access(access) if access.offset == PROTECTION => Some(*access),
        _ => None,
    });
    let mut out = calls[0].clone();
    out.extend(program.iter().copied());
    out.extend(calls[2].iter().copied());
    if let Some(last) = last {
        let held = last.value;
        out.push(Step::Access(Access {
            direction: Direction::Read,
            value: held,
            ..last
        }));
        let value = held & !(3 << 30) | u32::from(asked == Some(true)) << 31;
        out.push(Step::Access(Access {
            direction: Direction::Write,
            value,
            ..last
        }));
    }
    out.extend(calls[3].iter().copied());
    out
}

fn tx_started() -> Check {
    let cases = tx::CASES
        .into_iter()
        .filter(|case| *case != tx::Case::Beacon)
        .map(|which| {
            let mut case = Case::new(
                format!("{which:?}"),
                vec![
                    Call("hal_mac_tx_config_timeout", vec![INSTANCE, 0]),
                    Call(
                        "hal_mac_tx_set_ppdu",
                        vec![tx::QUEUE.get(), tx::TXOPS.get()],
                    ),
                    Call("hal_mac_tx_config_edca", vec![tx::QUEUE.get()]),
                    Call("hal_mac_txq_enable", vec![1]),
                ],
                move |log, memories| {
                    let program = tx::program(which)?;
                    open(log, memories, |mac| {
                        mac.transmit().start_modelled(
                            MacTxQueueIndex::One,
                            DmaRef::<WifiTxDmaDescriptor>::model(tx::HEAD),
                            program,
                        );
                    })
                },
            );
            case.memory = tx::given(which);
            // The queue's structure with the contention that ours has: AIFSN 2, backoff 1.
            for segment in &mut case.memory {
                if segment.base() == tx::QUEUE
                    && let oer_analysis_riscv_execute::Contents::Data(bytes) = segment.contents()
                {
                    let mut bytes = bytes.clone();
                    bytes[5] = 2;
                    bytes[6] = 1;
                    *segment =
                        Segment::new(tx::QUEUE, oer_analysis_riscv_execute::Contents::Data(bytes));
                }
            }
            // The interface, which the vendor's contention reads in bits 19:18 of the flags' word at +16.
            if which == tx::Case::Ht {
                for segment in &mut case.memory {
                    if segment.base() == tx::FLAGS
                        && let oer_analysis_riscv_execute::Contents::Data(bytes) =
                            segment.contents()
                    {
                        let mut bytes = bytes.clone();
                        bytes[18] = 1 << 2;
                        *segment = Segment::new(
                            tx::FLAGS,
                            oer_analysis_riscv_execute::Contents::Data(bytes),
                        );
                    }
                }
            }
            case.memory.extend(lifetime(1, 1));
            case.data = tx::DATA
                .iter()
                .map(|datum| (datum.object, datum.offset, datum.value))
                .chain(instance(1, tx::FRAME.get()))
                .collect();
            case.unwritten = match which {
                tx::Case::He { unwritten } => Some(unwritten),
                tx::Case::HeAlone | tx::Case::HeWithoutControl { .. } => Some(0),
                _ => None,
            };
            case
        })
        .collect();
    Check {
        name: "1 tx-started",
        expect: vec![
            ("exact", exact),
            ("the program's pair", program_and_more),
            (
                "the program's pair, both requests stored before the start",
                with_protection,
            ),
        ],
        of: all,
        cases,
    }
}

// Group 2.

const LIMITS: core::ops::Range<usize> = 0x2f00_5000..0x2f01_f300;

fn receive(log: &Log, memories: RadioMemories, which: u8, head: u32) -> Result<(), String> {
    let mut walker =
        receive::ReceiveWalker::hooked(log, memories.wifi_mac(), receive::Limits::round(LIMITS))
            .map_err(|error| format!("{error:?}"))?;
    walker.modelled(which, DmaRef::<WifiRxDmaDescriptor>::model(head));
    Ok(())
}

fn heads() -> Vec<u32> {
    let mut out = vec![0x2f00_5000, 0x2f01_2344];
    out.extend((2..20).map(|bit| 0x2f00_0000 | 1 << bit));
    out
}

/// The two limits hold the image's DMA memory, not the whole SRAM.
fn with_our_limits(calls: &[Vec<Step>], _: u32) -> Vec<Step> {
    let mut out = calls.concat();
    for step in &mut out {
        if let Step::Access(access) = step
            && access.direction == Direction::Write
        {
            let limit = match access.offset.get() {
                0xc68 => LIMITS.end as u32 - 1,
                0xc6c => LIMITS.start as u32,
                _ => continue,
            };
            access.value = access.value & !0xf_ffff | limit & 0xf_ffff;
        }
    }
    out
}

fn ring() -> Check {
    let cases = heads()
        .into_iter()
        .map(|head| {
            let mut case = Case::new(
                format!("{head:#x}"),
                vec![Call("mac_rxbuf_init", vec![])],
                move |log, memories| receive(log, memories, 0, head),
            );
            case.data.push(("wDevCtrl", Offset::new(0), head));
            case
        })
        .collect();
    Check {
        name: "2 ring-published",
        expect: vec![
            ("exact", exact),
            ("the limits are the image's", with_our_limits),
        ],
        of: all,
        cases,
    }
}

fn walker() -> Check {
    let mut cases: Vec<Case> = heads()
        .into_iter()
        .map(|head| {
            Case::new(
                format!("base {head:#x}"),
                vec![Call("hal_mac_rx_set_base", vec![head])],
                move |log, memories| receive(log, memories, 1, head),
            )
        })
        .collect();
    for (which, name) in [
        (2, "hal_mac_rx_enable"),
        (3, "hal_mac_rx_set_dscr_reload"),
        (4, "hal_mac_rx_is_dscr_reload"),
        (5, "hal_mac_rx_disable"),
    ] {
        cases.push(Case::new(
            name,
            vec![Call(name, vec![])],
            move |log, memories| receive(log, memories, which, 0x2f01_2344),
        ));
    }
    Check {
        name: "2 walker",
        expect: vec![("exact", exact)],
        of: all,
        cases,
    }
}

// Group 3.

fn rules() -> Check {
    let mut cases = Vec::new();
    for octets in addresses() {
        let bssid = MacBssid::new(octets);
        for mode in [StationPolicyMode::Mode1, StationPolicyMode::Mode2] {
            cases.push(
                Case::new(
                    format!("case six, {mode:?}, {octets:x?}"),
                    vec![
                        Call("ic_set_bssid", vec![0, ADDRESS_AT]),
                        Call(
                            "ic_set_rx_policy",
                            vec![
                                0,
                                if mode == StationPolicyMode::Mode1 {
                                    1
                                } else {
                                    2
                                },
                                1,
                                1,
                            ],
                        ),
                        Call("ic_set_rx_policy_ubssid_check", vec![0, 1]),
                    ],
                    move |log, memories| {
                        open(log, memories, |mac| {
                            mac.set_receive_policy(ReceivePolicy::Station { bssid, mode });
                        })
                    },
                )
                .with(address(octets)),
            );
        }
        cases.push(
            Case::new(
                format!("case eight, {octets:x?}"),
                vec![
                    Call("ic_set_mac", vec![1, ADDRESS_AT]),
                    Call("ic_set_bssid", vec![1, ADDRESS_AT]),
                    Call("ic_set_rx_policy", vec![1, 0, 1, 1]),
                ],
                move |log, memories| {
                    open(log, memories, |mac| {
                        mac.set_receive_policy(ReceivePolicy::AccessPoint {
                            address: MacAddress::new(octets),
                        });
                    })
                },
            )
            .with(address(octets)),
        );
        cases.push(
            Case::new(
                format!("the station's address, {octets:x?}"),
                vec![Call("ic_set_mac", vec![0, ADDRESS_AT])],
                move |log, memories| {
                    open(log, memories, |mac| {
                        mac.publish_address(Interface::Station, MacAddress::new(octets));
                    })
                },
            )
            .with(address(octets)),
        );
    }
    Check {
        name: "3 rules",
        expect: vec![("exact", exact)],
        of: all,
        cases,
    }
}

/// The first call and the third are no part of the vendor's case three: ours makes them all the same.
fn scan() -> Check {
    let cases = addresses()
        .into_iter()
        .map(|octets| {
            let bssid = MacBssid::new(octets);
            Case::new(
                format!("case three, a scan's, {octets:x?}"),
                vec![
                    Call("ic_set_bssid", vec![0, ADDRESS_AT]),
                    Call("ic_set_rx_policy", vec![0, 2, 1, 1]),
                    Call("ic_set_rx_policy_ubssid_check", vec![0, 1]),
                    Call("ic_set_rx_policy_ubssid_check", vec![0, 0]),
                ],
                move |log, memories| {
                    open(log, memories, |mac| mac.receive_as_scanning_station(bssid))
                },
            )
            .with(address(octets))
        })
        .collect();
    fn case_three(calls: &[Vec<Step>], _: u32) -> Vec<Step> {
        [calls[1].clone(), calls[3].clone()].concat()
    }
    fn more(calls: &[Vec<Step>], _: u32) -> Vec<Step> {
        calls.concat()
    }
    Check {
        name: "3 scan",
        expect: vec![
            ("exact", case_three),
            (
                "a BSSID first, and the unicast check on before it goes off",
                more,
            ),
        ],
        of: all,
        cases,
    }
}

// Group 4.

#[derive(Clone, Copy, Debug)]
struct Agreed {
    entry: u8,
    interface: Interface,
    peer: [u8; 6],
    tid: u32,
    start: u32,
    window: u32,
}

/// Every store follows a read of its word: a read stands before each that the vendor makes without one.
fn stores_behind_reads(calls: &[Vec<Step>], fill: u32) -> Vec<Step> {
    let mut out: Vec<Access> = Vec::new();
    for step in calls.concat() {
        let Step::Access(access) = step else { continue };
        if access.direction == Direction::Write {
            let held = out
                .iter()
                .rev()
                .find(|done| done.offset == access.offset)
                .map_or(fill, |done| done.value);
            let read = out.last().is_some_and(|last| {
                last.offset == access.offset && last.direction == Direction::Read
            });
            if !read {
                out.push(Access {
                    direction: Direction::Read,
                    value: held,
                    ..access
                });
            }
        }
        out.push(access);
    }
    out.into_iter().map(Step::Access).collect()
}

fn second_bank_added() -> Check {
    let base = Agreed {
        entry: 3,
        interface: Interface::AccessPoint,
        peer: [2, 0x34, 0x56, 0x78, 0x9a, 0xbc],
        tid: 5,
        start: 0x123,
        window: 64,
    };
    let mut all_of = vec![base];
    all_of.extend((0..8).map(|entry| Agreed { entry, ..base }));
    all_of.extend(
        [
            Interface::Station,
            Interface::AccessPoint,
            Interface::Context2,
            Interface::Context3,
        ]
        .map(|interface| Agreed { interface, ..base }),
    );
    all_of.extend(addresses().into_iter().map(|peer| Agreed { peer, ..base }));
    all_of.extend((0..16).map(|tid| Agreed { tid, ..base }));
    all_of.extend((0..4096).map(|start| Agreed { start, ..base }));
    all_of.extend((1..128).map(|window| Agreed { window, ..base }));
    let cases = all_of
        .into_iter()
        .map(|agreed| {
            Case::new(
                format!("{agreed:x?}"),
                vec![Call(
                    "hal_agreement_add_extra_softap_rx_ba",
                    vec![
                        agreed.entry.into(),
                        agreed.interface as u32,
                        ADDRESS_AT,
                        agreed.tid,
                        agreed.start,
                        agreed.window,
                    ],
                )],
                move |log, memories| {
                    open(log, memories, |mac| {
                        mac.program_extra_softap_rx_block_ack_entry(
                            Index::new(agreed.entry.into()).expect("an entry"),
                            agreed.interface,
                            MacAddress::new(agreed.peer),
                            U32::new(agreed.tid).expect("a TID"),
                            U32::new(agreed.start).expect("a number"),
                            MacRxAgreementWindow::new(U32::new(agreed.window).expect("a window"))
                                .expect("not zero"),
                        );
                    })
                },
            )
            .with(address(agreed.peer))
        })
        .collect();
    Check {
        name: "4 second-bank-added",
        expect: vec![
            ("exact", exact),
            ("every store follows a read", stores_behind_reads),
        ],
        of: all,
        cases,
    }
}

fn second_bank_ended() -> Check {
    let cases = (0..8_u8)
        .map(|entry| {
            Case::new(
                format!("{entry}"),
                vec![Call(
                    "hal_agreement_del_extra_softap_rx_ba",
                    vec![entry.into()],
                )],
                move |log, memories| {
                    open(log, memories, |mac| {
                        mac.delete_extra_softap_rx_block_ack_entry(
                            Index::new(entry.into()).expect("an entry"),
                        );
                    })
                },
            )
        })
        .collect();
    Check {
        name: "4 second-bank-ended",
        expect: vec![
            ("exact", exact),
            ("every store follows a read", stores_behind_reads),
        ],
        of: all,
        cases,
    }
}

// Groups 6 and 7.

fn softap_tsf() -> Check {
    Check {
        name: "6 softap-tsf",
        expect: vec![("exact", exact)],
        of: all,
        cases: vec![Case::new(
            "started",
            vec![Call("hal_mac_tsf_reset", vec![0])],
            |log, memories| {
                with_mac_parts(log, memories, |mut parts| {
                    parts
                        .access
                        .power_words_modelled()
                        .reset_and_start_softap_tsf();
                })
                .map_err(|error| format!("{error:?}"))
            },
        )],
    }
}

/// The PHY's nibble of the channel is written first, zero at 20 MHz, and the discarded read of the
/// baseband's word stands last.
fn foreign_order(calls: &[Vec<Step>], fill: u32) -> Vec<Step> {
    let steps = calls.concat();
    let access = |step: &Step| match step {
        Step::Access(access) => *access,
        _ => unreachable!("accesses alone"),
    };
    let (read, stores) = steps.split_first().expect("the read first");
    let first = access(&stores[0]);
    let mut out = vec![
        Step::Access(Access {
            direction: Direction::Read,
            value: fill,
            ..first
        }),
        Step::Access(Access {
            direction: Direction::Write,
            value: fill & !0xf,
            ..first
        }),
    ];
    out.extend(stores.iter().map(|step| {
        let access = access(step);
        Step::Access(Access {
            value: access.value & !0xf,
            ..access
        })
    }));
    out.push(*read);
    out
}

/// The channel offset's word, beyond the nibble of the channel, which is the PHY's.
fn foreign_power() -> Check {
    Check {
        name: "7 foreign-power",
        expect: vec![
            ("exact", exact),
            (
                "the channel's nibble first, the baseband's word read last",
                foreign_order,
            ),
        ],
        of: |step| {
            matches!(step, Step::Access(access)
            if access.region == regions::wifi_mac::REGION && access.offset.get() == 0x400
            || access.region.name() == "wifi_bb")
        },
        cases: vec![Case::new(
            "hal_he_init",
            vec![Call("hal_he_init", vec![])],
            foreign,
        )],
    }
}
fn foreign_init() -> Check {
    Check {
        name: "7 foreign-init",
        expect: vec![("exact", exact)],
        of: |step| {
            matches!(step, Step::Access(access)
            if access.region == regions::wifi_mac::REGION && access.offset.get() == 0xc24)
        },
        cases: vec![Case::new(
            "mac_txrx_init",
            vec![Call("mac_txrx_init", vec![])],
            foreign,
        )],
    }
}
fn foreign(log: &Log, memories: RadioMemories) -> Result<(), String> {
    with_mac_parts(log, memories, |mut parts| {
        parts.radio.foreign_modelled(PhyChannelWidth::Mhz20);
    })
    .map_err(|error| format!("{error:?}"))
}

const _: Option<NonZeroU16> = None;
