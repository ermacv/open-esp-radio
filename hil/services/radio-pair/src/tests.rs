extern crate std;

use oer_protocols_hil_protocol::{MAX_POSTCARD_BYTES, Service};
use serde::Serialize;
use std::collections::BTreeSet;

use super::*;

fn encoded_length(message: &impl Serialize) -> usize {
    let mut buffer = [0_u8; 2 * MAX_POSTCARD_BYTES];
    postcard::to_slice(message, &mut buffer)
        .expect("a test message fits twice the frame")
        .len()
}

#[test]
fn the_largest_answer_of_each_endpoint_fits_one_frame() {
    let reading = Reading {
        item: Item::WifiSharedIndexDc,
        index: u8::MAX,
        value: Value::Signed(i32::MIN),
    };
    let page = SnapshotPage::Readings {
        page: u8::MAX,
        pages: u8::MAX,
        readings: core::iter::repeat_n(reading, PAGE_READINGS).collect(),
    };
    let counters = Counters::Counted {
        mac: MacCounters {
            mpdu: u16::MAX,
            fcs_error: u16::MAX,
            abort: u16::MAX,
            abort_fcs_pass: u16::MAX,
            power_drop_error: u16::MAX,
            signal_field: u16::MAX,
            end: u16::MAX,
            data_success: u16::MAX,
            other_unicast: u16::MAX,
            buffer_full: u16::MAX,
            fifo_overflow: u16::MAX,
            last_unmatched_error: u16::MAX,
            ack_interrupt: u16::MAX,
            rts_interrupt: u16::MAX,
        },
        decode: DecodeCounters {
            brx_agc: u16::MAX,
            brx: u16::MAX,
            nrx: u16::MAX,
            nrx_abort: u16::MAX,
            nrx_agc_exit: u16::MAX,
            nrx_baseband_off: u16::MAX,
            nrx_fdm_watchdog: u16::MAX,
            nrx_restart: u16::MAX,
            nrx_service: u16::MAX,
            nrx_tx_over: u16::MAX,
            nrx_unsupported: u16::MAX,
        },
        hang: HangCounters {
            rx: u8::MAX,
            tx: u8::MAX,
            rx_tx_hang: u32::MAX,
            rx_tx_panic: u32::MAX,
        },
        ring: Some(RingState {
            standing: Standing {
                last: PointsAt::Ring(u8::MAX),
                next: PointsAt::Ring(u8::MAX),
                tail: u8::MAX,
                tail_word: TailWord::Completed,
                cursor: Cursor::Moved,
            },
            controls: core::iter::repeat_n(u32::MAX, RING_DESCRIPTORS).collect(),
            seats: core::iter::repeat_n(Seat::Done { length: u16::MAX }, RING_DESCRIPTORS)
                .collect(),
        }),
    };
    let ends = CaseEnds {
        tag: u32::MAX,
        acknowledged: [u32::MAX; BEFORE],
        timeouts: [u32::MAX; BEFORE],
        other: u32::MAX,
    };
    let sent = Sent::Sent {
        cases: core::iter::repeat_n(ends, CASES).collect(),
        micros: u32::MAX,
    };
    let counts = Counts {
        sender: u32::MAX,
        singles: u32::MAX,
        chains: u32::MAX,
        mismatched: u32::MAX,
        lengths: u32::MAX,
        headers: u32::MAX,
        foreign: u32::MAX,
        group: u32::MAX,
        indications: u32::MAX,
        patterns: u32::MAX,
        pattern_written: u32::MAX,
        interrupts: Interrupts {
            entries: u32::MAX,
            with_receive: u32::MAX,
            auxiliary_alone: u32::MAX,
            auxiliary_to_receive: Spans {
                count: u32::MAX,
                shortest: Some(u32::MAX),
                longest: u32::MAX,
            },
            longest_cycles: u32::MAX,
            tx_complete: u32::MAX,
            tx_queue_collision: u32::MAX,
            rx_success: u32::MAX,
            tx_timeout: u32::MAX,
            auxiliary: u32::MAX,
            unhandled: u32::MAX,
            fatal: u32::MAX,
            fatal_word_not_kept: u32::MAX,
            fatal_word: Some(u32::MAX),
        },
        keeper: KeeperTimes {
            serving: u32::MAX,
            units: u32::MAX,
            serving_cycles: u32::MAX,
            exchange: Longest {
                poll: u32::MAX,
                service: u32::MAX,
            },
            join: Longest {
                poll: u32::MAX,
                service: u32::MAX,
            },
            empty: u32::MAX,
            empty_cycles: u32::MAX,
            empty_longest: u32::MAX,
            wait_longest: u32::MAX,
            gaps: u32::MAX,
            gap_shortest: Some(u32::MAX),
            gap_longest: u32::MAX,
            least_spares: Some(u32::MAX),
        },
        rates: Rates {
            ofdm_6m: u32::MAX,
            ofdm_54m: u32::MAX,
            other: u32::MAX,
        },
    };
    let chain = ChainCase {
        tag: u32::MAX,
        chains: u32::MAX,
        mismatched: u32::MAX,
    };
    let foreign = ForeignUnit {
        transmitter: Some([u8::MAX; 6]),
        length: u32::MAX,
        kind: UnitKind::Joined,
    };
    let windowed = Windowed::Counted {
        counts,
        signal: Signal::Seen {
            frames: u32::MAX,
            least: i8::MIN,
            greatest: i8::MIN,
            sum: i64::MIN,
        },
        spares: u8::MAX,
        least_free: u8::MAX,
        rounds: Rounds {
            waiting: u32::MAX,
            first_micros: u32::MAX,
            most: u32::MAX,
            longest_gap_micros: u32::MAX,
        },
        chains: core::iter::repeat_n(chain, CASES).collect(),
        stream: StreamUnits {
            frames: u32::MAX,
            retried: u32::MAX,
            mismatched: u32::MAX,
            protected: u32::MAX,
            wide: u32::MAX,
            air: Some(UnitAir {
                format: UnitFormat::Other(u8::MAX),
                sig_a1: u32::MAX,
                sig_a2: u16::MAX,
            }),
            otherwise: u32::MAX,
            carried: Carried {
                single: u32::MAX,
                ampdu: u32::MAX,
                sole: u32::MAX,
                untold: u32::MAX,
            },
        },
        foreign: core::iter::repeat_n(foreign, FOREIGN).collect(),
    };
    let spans = CycleSpans {
        count: u16::MAX,
        least: u32::MAX,
        most: u32::MAX,
        sum: u32::MAX,
    };
    let block_ack = BlockAckSeen {
        head: u16::MAX,
        newest: u16::MAX,
        members: u8::MAX,
        start: u16::MAX,
        bitmap: u64::MAX,
    };
    let streamed = Streamed {
        ended: StreamEnded::Failed(Failure {
            phase: u32::MAX,
            index: u32::MAX,
        }),
        tally: StreamTally {
            laid: u16::MAX,
            withdrawn: u16::MAX,
            singles: u16::MAX,
            aggregates: u16::MAX,
            largest: u8::MAX,
            acknowledged: u16::MAX,
            kept: u16::MAX,
            lost: u16::MAX,
            unanswered: u16::MAX,
            other: u16::MAX,
            raised: u32::MAX,
            width_before: [u16::MAX; 4],
            width_after: [u16::MAX; 4],
            primary: [u32::MAX; 2],
        },
        intake: spans,
        publication: spans,
        chain: spans,
        block_acks: core::iter::repeat_n(block_ack, BLOCK_ACKS).collect(),
    };
    let agreed = Agreed::Entry(AgreementEntry {
        live: EntryIs::Live,
        tid: u8::MAX,
        window: u8::MAX,
        current: u16::MAX,
        loaded: u16::MAX,
        bitmap: u64::MAX,
    });
    let keeper = KeeperRecord {
        entries: u32::MAX,
        rebound: u32::MAX,
        joined: u32::MAX,
        longer: u32::MAX,
        no_spare: u32::MAX,
        no_place: u32::MAX,
        down_full: u32::MAX,
        blocked: u32::MAX,
        anomaly: Some(AnomalySeen::Length { word: u32::MAX }),
    };
    let record = PhyRecord {
        count: u16::MAX,
        last: Some(ExhaustedWait {
            site: WaitSite::CloseTemperature,
            transaction: Transaction::TemperatureDac,
        }),
    };
    let turned = Turned::Turned {
        before: counts,
        after: counts,
        handles: u8::MAX,
        stop_micros: u32::MAX,
        keeper,
        rf: TurnedRf::PowerTurned {
            close_micros: u32::MAX,
            begin_micros: u32::MAX,
        },
        start_micros: u32::MAX,
        channel_micros: u32::MAX,
        temperature_dac: Some(u8::MAX),
        record,
    };
    let wait = Wait {
        count: u32::MAX,
        asked_micros: u32::MAX,
        taken_micros: u32::MAX,
    };
    let poll = ReadinessPoll {
        count: u32::MAX,
        reads: u32::MAX,
        ready: u32::MAX,
        taken_micros: u32::MAX,
        most_reads: u32::MAX,
        longest_micros: u32::MAX,
    };
    let up = BroughtUp::Up {
        station: [u8::MAX; 6],
        ap: [u8::MAX; 6],
        lent_micros: u32::MAX,
        channel_micros: u32::MAX,
        phy: Some(BroughtUpPhy {
            register_micros: u32::MAX,
            register_polls: u32::MAX,
            temperature_dac: Some(u8::MAX),
            record,
        }),
    };
    let passes = PassesSet::Set(PassTally {
        passes: u32::MAX,
        recalibrated: u32::MAX,
        longest_light_micros: u32::MAX,
        longest_heavy_micros: u32::MAX,
        conversions: Conversions {
            ready: u32::MAX,
            not_ready: u32::MAX,
            earliest_micros: u32::MAX,
            latest_micros: u32::MAX,
            most_observations: u16::MAX,
        },
    });
    let waits = Waits {
        settle_spun: wait,
        settle_timed: wait,
        completion: wait,
        polls: ReadinessPolls {
            dc_iq_readiness: poll,
            tone_sar_ready: poll,
            pwdet_ready: poll,
            tx_dc_ready: poll,
            frequency_ready: poll,
            rfpll_lock: poll,
            bus_command: poll,
            pbus_force_test: poll,
            sdm_stable: poll,
            charge_pump_lock: poll,
        },
    };
    let hang = HangCounters {
        rx: u8::MAX,
        tx: u8::MAX,
        rx_tx_hang: u32::MAX,
        rx_tx_panic: u32::MAX,
    };
    let failed = Sent::Failed(RoundFailure {
        failure: Failure {
            phase: u32::MAX,
            index: u32::MAX,
        },
        round: u32::MAX,
        tag: u32::MAX,
        micros: u32::MAX,
        bound_millis: u32::MAX,
        queue: QueueState {
            ownership: QueueOwnership::Published,
            raised: QueueRaised {
                completion: QueueEvent::Raised,
                timeout: QueueEvent::Raised,
                collision: QueueEvent::Raised,
            },
            active_state: u8::MAX,
            hang,
        },
    });
    for (name, length) in [
        ("snapshot page", encoded_length(&page)),
        ("counters", encoded_length(&counters)),
        ("sent", encoded_length(&sent)),
        ("failed rounds", encoded_length(&failed)),
        ("windowed", encoded_length(&windowed)),
        ("streamed", encoded_length(&streamed)),
        ("agreed", encoded_length(&agreed)),
        ("turned", encoded_length(&turned)),
        ("passes set", encoded_length(&passes)),
        ("brought up", encoded_length(&up)),
        ("registration waits", encoded_length(&waits)),
        (
            "level waited",
            encoded_length(&LevelWaited::Waited {
                waits: core::iter::repeat_n(
                    WaitSample {
                        systimer_micros: u32::MAX,
                        cycles: u32::MAX,
                        alarm_to_poll_cycles: Some(u32::MAX),
                        alarms: u32::MAX,
                    },
                    LEVEL_WAITS,
                )
                .collect(),
                cycles_per_micro: u32::MAX,
                idle: Some(IdleSpan {
                    wakes: u32::MAX,
                    micros: u32::MAX,
                }),
            }),
        ),
        (
            "last passed",
            encoded_length(&LastPassed::Passed(TrackingPass {
                temperature: i16::MIN,
                rfpll: Child::Updated,
                wifi_i2c: Child::Updated,
                tx_power: Child::Updated,
                calibration_common: Branch::Committed,
                calibration_transmit: Branch::Committed,
            })),
        ),
        (
            "moved",
            encoded_length(&Moved::Moved {
                quiet_cycles: u32::MAX,
                deaf_micros: u32::MAX,
            }),
        ),
        (
            "reset words",
            encoded_length(&{
                let words = TakenBack {
                    rx_active: u8::MAX,
                    rx_ack: u8::MAX,
                    wifi_default: u8::MAX,
                    set: u32::MAX,
                };
                ResetWordsRead::Read {
                    first: words,
                    running: words,
                    reset: words,
                }
            }),
        ),
        (
            "level restarted",
            encoded_length(&LevelRestarted::Restarted {
                late_polls: u32::MAX,
                start_polls: u32::MAX,
            }),
        ),
        (
            "taken down",
            encoded_length(&TakenDown::Down {
                record: Some(TakeDownRecord {
                    close_control: Written::Missed,
                }),
                cycles: u32::MAX,
                polls: u32::MAX,
                finished: true,
                keeper,
            }),
        ),
        (
            "stopped",
            encoded_length(&Stopped::Stopped {
                micros: u32::MAX,
                keeper: Some(keeper),
            }),
        ),
        (
            "restore-table",
            encoded_length(&RestoreTable::Table {
                points: core::iter::repeat_n(
                    RestorePoint {
                        at: RestoreAt::Tracked { common: true },
                        start: u8::MAX,
                        read: FieldsRead::Read {
                            bus: BusForRead::Opened,
                            fields: RestoreFieldValues {
                                rx_dco_control: u8::MAX,
                                pwdet_table_low: u8::MAX,
                                pwdet_calibration: u8::MAX,
                                tone: ToneControl {
                                    selector_high: u8::MAX,
                                    bits_8_9: u8::MAX,
                                    negated_step_or_attenuation: u8::MAX,
                                    tone: ToneArm::Armed,
                                    bits_19_21: u8::MAX,
                                    bits_22_23: u8::MAX,
                                    txiq_polarity_image: u8::MAX,
                                    bits_28_31: u8::MAX,
                                },
                            },
                        },
                    },
                    RESTORE_POINTS,
                )
                .collect(),
                not_kept: u8::MAX,
            }),
        ),
        (
            "searches",
            encoded_length(&Searches::Read {
                vertices: Vertices::Missed {
                    last: MissedVertex {
                        row: u8::MAX,
                        component: u8::MAX,
                        fits: u8::MAX,
                        code: u16::MAX,
                    },
                    count: u16::MAX,
                },
                rx_dc: RxDcSearches::Limited {
                    last: RxDcQuality {
                        shared_baseband: u16::MAX,
                        wifi_baseband: u8::MAX,
                        wifi_fine: u8::MAX,
                    },
                    count: u16::MAX,
                },
            }),
        ),
        (
            "queue ran",
            encoded_length(&QueueRan::Ran {
                lane: LANE_ENDS,
                against: Some(LANE_ENDS),
                published_first: ORDER,
                published_second: ORDER,
                hung: Some(u8::MAX),
            }),
        ),
        (
            "marked",
            encoded_length(&Marked::Page {
                seen: u16::MAX,
                marks: core::iter::repeat_n(u16::MAX, PAGE_MARKS).collect(),
            }),
        ),
        (
            "strangers",
            encoded_length(&StrangersAre::Kinds(
                core::iter::repeat_n(
                    Stranger {
                        control: [u8::MAX; 2],
                        rx_state: u8::MAX,
                        count: u16::MAX,
                        signal_length: u16::MAX,
                        octets: [u8::MAX; 32],
                    },
                    STRANGERS,
                )
                .collect(),
            )),
        ),
        (
            "headers",
            encoded_length(&{
                let marked = Marked16 {
                    units: u32::MAX,
                    words: [u32::MAX; HEADER_WORDS],
                };
                HeadersAre::Seen(HeadersSeen {
                    singles: marked,
                    joined_before: marked,
                    joined_after: marked,
                    again: marked,
                    lapped: u32::MAX,
                    least: u32::MAX,
                    most: u32::MAX,
                    copied: [u32::MAX; HEADER_WORDS],
                    changed: [u32::MAX; HEADER_WORDS],
                })
            }),
        ),
        (
            "bursted",
            encoded_length(&Bursted::Sent {
                ended: u16::MAX,
                acknowledged: u16::MAX,
                reclaimed: u16::MAX,
                unheard: core::iter::repeat_n(
                    Unheard {
                        frame: u16::MAX,
                        micros: u32::MAX,
                        end: FrameEnd::Aborted,
                    },
                    UNHEARD,
                )
                .collect(),
            }),
        ),
    ] {
        assert!(
            length <= MAX_POSTCARD_BYTES,
            "{name}: {length} bytes, past the frame's {MAX_POSTCARD_BYTES}"
        );
    }
}

const LANE_ENDS: LaneEnds = LaneEnds {
    completed: u16::MAX,
    collided: u16::MAX,
    timed_out: u16::MAX,
    silent: u16::MAX,
    valid_at_stop: u16::MAX,
    interrupted: u16::MAX,
    shortest_micros: u32::MAX,
    longest_micros: u32::MAX,
    otherwise: u16::MAX,
};
const ORDER: Order = Order {
    lane: u16::MAX,
    against: u16::MAX,
    together: u16::MAX,
    neither: u16::MAX,
};

#[test]
fn a_mark_names_its_queue_and_its_repeat() {
    // A repeat of one queue and a queue of one repeat never share a mark.
    let mut marks: heapless::Vec<u16, { 8 * QUEUE_REPEATS as usize }> = heapless::Vec::new();
    for queue in 0..8 {
        for repeat in 0..QUEUE_REPEATS {
            let mark = mark(queue, repeat);
            assert!(!marks.contains(&mark));
            marks.push(mark).expect("one a frame");
        }
    }
}

#[test]
fn every_request_fits_one_frame() {
    const LANE: Lane = Lane {
        queue: u8::MAX,
        aifsn: u8::MAX,
        backoff: u16::MAX,
    };
    for length in [
        encoded_length(&QueueRun {
            lane: LANE,
            against: Some(LANE),
            repeats: u8::MAX,
        }),
        encoded_length(&Marks { page: u8::MAX }),
        encoded_length(&SnapshotCold { page: u8::MAX }),
        encoded_length(&SnapshotUp { page: u8::MAX }),
        encoded_length(&Round { rounds: u32::MAX }),
        encoded_length(&Single { length: u16::MAX }),
        encoded_length(&Expect { sender: [0xff; 6] }),
        encoded_length(&Target {
            receiver: [0xff; 6],
        }),
        encoded_length(&Window {
            millis: u32::MAX,
            record: Record::Chains,
        }),
        encoded_length(&Stall { millis: u32::MAX }),
        encoded_length(&Turn {
            millis: u32::MAX,
            kind: TurnKind::PowerTurn,
        }),
        encoded_length(&SetPasses {
            passes: Passes::Every {
                millis: u32::MAX,
                threshold: PassThreshold::Vendor,
            },
        }),
        encoded_length(&HandOver),
        encoded_length(&RestoreFields),
        encoded_length(&LevelWait {
            micros: u32::MAX,
            count: u8::MAX,
            withdraw: Withdraw::Dropped,
        }),
        encoded_length(&TakeDown {
            kind: TakeDownKind::LetGoRegistration { polls: u32::MAX },
        }),
        encoded_length(&LevelRestart {
            disabled: DisabledPend::With,
        }),
        encoded_length(&WarmReset {
            kind: WarmResetKind::Watchdog,
        }),
        encoded_length(&Burst {
            to: To::Receiver { length: u16::MAX },
            frames: u16::MAX,
            gap_micros: u32::MAX,
            rate: Rate::Ofdm6M,
        }),
    ] {
        assert!(length <= MAX_POSTCARD_BYTES, "{length} bytes");
    }
}

#[test]
fn both_images_share_the_radio_s_endpoints_and_keep_their_own_apart() {
    let sender: BTreeSet<_> = SenderRequest::KEYS.iter().copied().collect();
    let receiver: BTreeSet<_> = ReceiverRequest::KEYS.iter().copied().collect();
    let shared: BTreeSet<_> = sender.intersection(&receiver).copied().collect();
    // Six endpoints (two snapshots, the bring-up, the counters, the stop, the
    // level's restart) and their five answers: the two snapshots share their
    // page.
    assert_eq!(shared.len(), 13);
    // Each side's own: the sender seven endpoints and seven answers (the
    // keyed run's, the stream's and the transmit queues' among them),
    // the receiver eighteen and seventeen (the PHY's among them: the
    // registration's waits, the searches, the passes set; the power words
    // answer with the page).
    assert_eq!(sender.len(), 13 + 16);
    assert_eq!(receiver.len(), 13 + 41);
}

fn signal_of(values: &[i8]) -> Signal {
    let mut signal = Signal::NoFrame;
    for &value in values {
        signal.count(value);
    }
    signal
}

#[test]
fn a_window_without_a_unit_has_no_signal() {
    assert_eq!(signal_of(&[]), Signal::NoFrame);
}

#[test]
fn the_signal_is_the_count_the_least_the_greatest_and_the_sum() {
    assert_eq!(
        signal_of(&[-40, -60, -50]),
        Signal::Seen {
            frames: 3,
            least: -60,
            greatest: -40,
            sum: -150,
        }
    );
    // The byte's sign orders the values.
    assert_eq!(
        signal_of(&[i8::MAX, i8::MIN, 0, -1]),
        Signal::Seen {
            frames: 4,
            least: i8::MIN,
            greatest: i8::MAX,
            sum: -2,
        }
    );
    assert_eq!(
        signal_of(&[-30]),
        Signal::Seen {
            frames: 1,
            least: -30,
            greatest: -30,
            sum: -30,
        }
    );
}
