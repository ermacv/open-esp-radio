//! The JSON form of every record the stand's programs exchange or store:
//! one value of each variant, as its bytes. A change of a form fails here.

use std::{collections::BTreeMap, fmt::Debug, net::Ipv4Addr, time::Duration};

use serde::{Serialize, de::DeserializeOwned};

use oer_lab_model::rom::{RecoveryStep, ResetPath};
use oer_lab_records::{
    claims::{Claim, Mode},
    health::{Health, HealthState},
    history::{GrantReason, LeaseOutcome, LeaseRecord, OwnerBalance},
    journal::{
        AirtimeChange, AirtimePhase, BoardEvent, BoardEventKind, Confirmation, ImageIdentity,
    },
    maintenance::Maintenance,
    owner::Owner,
    preempt::Preemption,
    readiness::{Emission, Readiness},
    router::{
        CaptureWidth, EchoCount, HeBasicSet, HeGuard, HeldRate, ManagementProtection,
        PersonalTransition, RouterAccessCategory, RouterChannelWidth, RouterCoexistence,
        RouterFormat, RouterOperation, RouterSecurity, RouterToldNetwork, RsnOverriding,
    },
    standing::Standing,
    station_link::{
        Bitrate, RateFormat, RouterInstant, StationLink, Survey,
        queue::{
            Association, Balance, Change, Counts, Delta, Invalid, Kind, Observed, QueueWindow,
            RadioEntry, RadioQueues, Raw, Remainder, Scope, StationQueues, TidChange, TidQueue,
            Unit,
        },
    },
    status::Status,
};

/// `value` is written as `json`, and `json` reads back as `value`.
fn form<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: &T, json: &str) {
    assert_eq!(serde_json::to_string(value).unwrap(), json);
    assert_eq!(&serde_json::from_str::<T>(json).unwrap(), value);
}

/// `json` reads and is written back as itself: for a record without
/// equality or with private fields.
fn same<T: Serialize + DeserializeOwned>(json: &str) {
    let value: T = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_string(&value).unwrap(), json);
}

#[test]
fn a_claim_names_its_resource_and_mode() {
    form(&Mode::Exclusive, r#""exclusive""#);
    form(&Mode::Shared, r#""shared""#);
    form(
        &Claim::board("02:00:00:00:00:01"),
        r#"{"resource":"board:02:00:00:00:00:01","mode":"exclusive"}"#,
    );
}

#[test]
fn a_resource_s_readiness_is_tagged_by_its_state() {
    form(&Emission::Quiet, r#""quiet""#);
    form(&Emission::Unknown, r#""unknown""#);
    form(
        &Readiness::Ready { generation: 1 },
        r#"{"state":"ready","generation":1}"#,
    );
    form(
        &Readiness::InUse {
            lease: 2,
            generation: 3,
        },
        r#"{"state":"in-use","lease":2,"generation":3}"#,
    );
    form(
        &Readiness::Recovering {
            lease: Some(4),
            generation: 5,
        },
        r#"{"state":"recovering","lease":4,"generation":5}"#,
    );
    form(
        &Readiness::Unavailable {
            reason: "no answer".to_owned(),
            emission: Emission::Unknown,
            generation: 6,
        },
        r#"{"state":"unavailable","reason":"no answer","emission":"unknown","generation":6}"#,
    );
}

fn event(kind: BoardEventKind) -> BoardEvent {
    BoardEvent {
        unix: 7,
        owner: "wifi".to_owned(),
        checkout: Some("/c".to_owned()),
        device: Some("02:00:00:00:00:01".to_owned()),
        kind,
    }
}

#[test]
fn a_board_event_is_tagged_by_its_kind() {
    form(
        &event(BoardEventKind::Flashed {
            image: "smoke".to_owned(),
            application_sha256: "ab".to_owned(),
            commit: Some("c0".to_owned()),
            dirty: Some(false),
            origin: "run".to_owned(),
        }),
        r#"{"unix":7,"owner":"wifi","checkout":"/c","device":"02:00:00:00:00:01","kind":"flashed","image":"smoke","application_sha256":"ab","commit":"c0","dirty":false,"origin":"run"}"#,
    );
    form(
        &event(BoardEventKind::StartupArtifactUploaded {
            path: "/p".to_owned(),
            sha256: "cd".to_owned(),
        }),
        r#"{"unix":7,"owner":"wifi","checkout":"/c","device":"02:00:00:00:00:01","kind":"startup-artifact-uploaded","path":"/p","sha256":"cd"}"#,
    );
    form(
        &event(BoardEventKind::StartupArtifactWritten {
            path: "/p".to_owned(),
            sha256: "cd".to_owned(),
            disposition: "kept".to_owned(),
        }),
        r#"{"unix":7,"owner":"wifi","checkout":"/c","device":"02:00:00:00:00:01","kind":"startup-artifact-written","path":"/p","sha256":"cd","disposition":"kept"}"#,
    );
    form(
        &event(BoardEventKind::Recovered {
            step: RecoveryStep::PowerCycle,
            hardware: true,
            reset_line: None,
            origin: "run".to_owned(),
        }),
        r#"{"unix":7,"owner":"wifi","checkout":"/c","device":"02:00:00:00:00:01","kind":"recovered","step":"power-cycle","hardware":true,"reset_line":null,"origin":"run"}"#,
    );
    form(
        &event(BoardEventKind::QuarantineReleased {
            confirmation: Confirmation::RomAnswers,
            check: "rom".to_owned(),
        }),
        r#"{"unix":7,"owner":"wifi","checkout":"/c","device":"02:00:00:00:00:01","kind":"quarantine-released","confirmation":"rom-answers","check":"rom"}"#,
    );
    form(
        &event(BoardEventKind::Soaked {
            paths: vec![ResetPath::Rts, ResetPath::Jtag],
            cycles: 2,
            resets: 4,
            failure: Some("silent".to_owned()),
        }),
        r#"{"unix":7,"owner":"wifi","checkout":"/c","device":"02:00:00:00:00:01","kind":"soaked","paths":["rts","jtag"],"cycles":2,"resets":4,"failure":"silent"}"#,
    );
    form(
        &event(BoardEventKind::RouterAirtimeLimit {
            phase: AirtimePhase::Unconfirmed,
            changes: vec![AirtimeChange {
                ac: "be".to_owned(),
                before: [5000, 12000],
                after: [2000, 8000],
            }],
            station: true,
            restored: false,
            reason: Some("read back failed".to_owned()),
        }),
        r#"{"unix":7,"owner":"wifi","checkout":"/c","device":"02:00:00:00:00:01","kind":"router-airtime-limit","phase":"unconfirmed","changes":[{"ac":"be","before":[5000,12000],"after":[2000,8000]}],"station":true,"restored":false,"reason":"read back failed"}"#,
    );
    for (confirmation, json) in [
        (Confirmation::Reset, r#""reset""#),
        (Confirmation::PowerCycle, r#""power-cycle""#),
        (Confirmation::RomAnswers, r#""rom-answers""#),
    ] {
        form(&confirmation, json);
    }
    for (phase, json) in [
        (AirtimePhase::Intended, r#""intended""#),
        (AirtimePhase::Confirmed, r#""confirmed""#),
        (AirtimePhase::Unconfirmed, r#""unconfirmed""#),
    ] {
        form(&phase, json);
    }
}

#[test]
fn an_image_is_named_by_its_identity() {
    form(
        &ImageIdentity {
            name: "smoke".to_owned(),
            sha256: "ab".to_owned(),
            commit: None,
            dirty: Some(true),
            origin: "cargo fw".to_owned(),
        },
        r#"{"name":"smoke","sha256":"ab","commit":null,"dirty":true,"origin":"cargo fw"}"#,
    );
}

#[test]
fn a_board_s_health_names_its_state_and_recoveries() {
    for (state, json) in [
        (HealthState::Ok, r#""ok""#),
        (HealthState::RecoveredRecently, r#""recovered-recently""#),
        (HealthState::Maintenance, r#""maintenance""#),
        (HealthState::Quarantined, r#""quarantined""#),
        (HealthState::NotAttached, r#""not-attached""#),
    ] {
        form(&state, json);
    }
    form(
        &Health {
            state: HealthState::RecoveredRecently,
            recoveries: 2,
            hardware_recoveries: 1,
            last_recovery_unix: Some(9),
        },
        r#"{"state":"recovered-recently","recoveries":2,"hardware_recoveries":1,"last_recovery_unix":9}"#,
    );
}

#[test]
fn a_lease_record_keeps_its_outcome_reason_and_unknown_fields() {
    for (outcome, json) in [
        (LeaseOutcome::Released, r#""released""#),
        (LeaseOutcome::Abandoned, r#""abandoned""#),
        (LeaseOutcome::YieldedToBalance, r#""yielded-to-balance""#),
        (LeaseOutcome::HardLimit, r#""hard-limit""#),
        (
            LeaseOutcome::PreemptedOnRequest,
            r#""preempted-on-request""#,
        ),
    ] {
        form(&outcome, json);
    }
    let (mut waited, mut used) = (Standing::ZERO, Standing::ZERO);
    waited.credit(Duration::from_millis(5));
    used.charge(Duration::from_millis(3));
    form(
        &GrantReason {
            balance: waited,
            over: vec![OwnerBalance {
                owner: "phy".to_owned(),
                balance: used,
            }],
        },
        r#"{"balance_ms":5,"over":[{"owner":"phy","balance_ms":-3}]}"#,
    );
    same::<Preemption>(r#"{"by":"amy","reason":"urgent","unix_ms":11,"future":1}"#);
    same::<LeaseRecord>(
        r#"{"id":1,"owner":"wifi","work":"hil","granted_unix":10,"released_unix":70,"outcome":"preempted-on-request","charged_ms":60000,"balance_after_ms":-60000,"reason":{"balance_ms":5,"over":[{"owner":"phy","balance_ms":-3}]},"preempted":{"by":"amy","reason":"urgent","unix_ms":11},"scenarios":["radio-pair"],"run":"r1","future":true}"#,
    );
    same::<LeaseRecord>(
        r#"{"id":2,"owner":"wifi","work":"hil","granted_unix":10,"released_unix":70,"outcome":"released","charged_ms":0,"balance_after_ms":0}"#,
    );
}

#[test]
fn a_maintenance_entry_keeps_its_unknown_fields() {
    same::<Maintenance>(
        r#"{"mac":"stand","owner":"wifi","reason":"rewiring","since_unix":3,"future":"kept"}"#,
    );
}

#[test]
fn an_owner_is_its_name() {
    form(&Owner::new("wifi").unwrap(), r#""wifi""#);
}

#[test]
fn the_stand_s_report_names_every_part() {
    same::<Status>(
        r#"{"holders":[{"id":1,"owner":"wifi","work":"hil","pid":42,"elapsed_secs":5,"estimate_secs":60,"balance_ms":-5,"claims":"board:x","run":"r1"}],"queue":[{"id":2,"owner":"phy","work":"cal","pid":43,"waiting_secs":3,"estimate_secs":120,"balance_ms":7,"ahead":0,"expected_start_secs":55,"claims":"air (shared)","blocked_by":["router (down)"]}],"balances":[{"owner":"phy","balance_ms":7,"holding":false,"waiting":true,"last_active_unix_ms":1000}],"devices":[{"mac":"02:00:00:00:00:01","label":"dut","port":"/dev/ttyACM0","firmware":{"unix":7,"owner":"wifi","checkout":null,"device":"02:00:00:00:00:01","kind":"flashed","image":"smoke","application_sha256":"ab","commit":null,"dirty":null,"origin":"run"},"health":{"state":"ok","recoveries":0,"hardware_recoveries":0,"last_recovery_unix":null}}],"startup_artifacts":[],"recent":[{"id":0,"owner":"wifi","work":"hil","granted_unix":1,"released_unix":2,"outcome":"abandoned","charged_ms":1000,"balance_after_ms":0}],"maintenance":[{"mac":"stand","owner":"wifi","reason":"r","since_unix":3}],"resources":[["router",{"state":"ready","generation":1}]]}"#,
    );
}

#[test]
fn a_laptop_operation_keeps_its_form() {
    use oer_lab_records::laptop::{
        LaptopBeacons, LaptopCoexistence, LaptopName, LaptopNetwork, LaptopOperation, LaptopServed,
    };
    let serve = |network| LaptopOperation::Serve {
        ssid: "s".to_owned(),
        passphrase: "a-secret".to_owned(),
        channel: 9,
        network,
    };
    form(
        &serve(LaptopNetwork::Dsss),
        r#"{"laptop":"serve","ssid":"s","passphrase":"a-secret","channel":9,"network":"dsss"}"#,
    );
    let wide = serve(LaptopNetwork::Ht {
        width: RouterChannelWidth::Mhz40Below,
        security: RouterSecurity::Wpa3,
        coexistence: LaptopCoexistence::HeededUnscanned { scan_seconds: 30 },
        beacons: LaptopBeacons::Protected,
        name: LaptopName::Protected,
    });
    form(
        &wide,
        r#"{"laptop":"serve","ssid":"s","passphrase":"a-secret","channel":9,"network":{"ht":{"width":"mhz40-below","security":"wpa3","coexistence":{"heeded-unscanned":{"scan_seconds":30}},"beacons":"protected","name":"protected"}}}"#,
    );
    assert!(!format!("{wide:?}").contains("a-secret"));
    form(
        &LaptopServed {
            began: RouterChannelWidth::Mhz40Below,
            ended: RouterChannelWidth::Mhz20,
            joins: 1,
        },
        r#"{"began":"mhz40-below","ended":"mhz20","joins":1}"#,
    );
    form(
        &oer_lab_records::laptop::LaptopOperation::Listen {
            channel: 13,
            width: CaptureWidth::Ht40Below,
            octets: 128,
        },
        r#"{"laptop":"listen","channel":13,"width":"ht40-below","octets":128}"#,
    );
}

#[test]
fn a_phone_operation_and_its_results_keep_their_forms() {
    use oer_lab_records::phone::{
        PhoneCountry, PhoneEchoes, PhoneFound, PhoneHears, PhoneJoined, PhoneKey, PhoneLink,
        PhoneOperation, PhoneSecurity, PhoneWifi,
    };
    let address = Ipv4Addr::new(10, 0, 0, 1);
    form(&PhoneOperation::State, r#"{"phone":"state"}"#);
    form(&PhoneOperation::Country, r#"{"phone":"country"}"#);
    form(&PhoneCountry { code: "DE".into() }, r#"{"code":"DE"}"#);
    form(
        &PhoneOperation::Hears { ssid: "s".into() },
        r#"{"phone":"hears","ssid":"s"}"#,
    );
    form(&PhoneOperation::RestartWifi, r#"{"phone":"restart-wifi"}"#);
    form(&PhoneHears::Nothing, r#"{"hears":"nothing"}"#);
    form(
        &PhoneHears::It {
            frequency_mhz: 2_472,
            dbm: -45,
        },
        r#"{"hears":"it","frequency_mhz":2472,"dbm":-45}"#,
    );
    let join = PhoneOperation::Join {
        ssid: "s".to_owned(),
        by: PhoneKey::Wpa3("a-secret".to_owned()),
    };
    form(
        &join,
        r#"{"phone":"join","ssid":"s","by":{"wpa3":"a-secret"}}"#,
    );
    form(&PhoneKey::Open, r#""open""#);
    assert!(!format!("{join:?}").contains("a-secret"));
    form(
        &PhoneOperation::Ping {
            address,
            count: EchoCount::Ten,
        },
        r#"{"phone":"ping","address":"10.0.0.1","count":10}"#,
    );
    form(
        &PhoneOperation::Find {
            name: "lamp".to_owned(),
        },
        r#"{"phone":"find","name":"lamp"}"#,
    );
    form(
        &PhoneFound {
            address: Some(address),
        },
        r#"{"address":"10.0.0.1"}"#,
    );
    form(
        &PhoneOperation::Forget {
            ssid: "s".to_owned(),
        },
        r#"{"phone":"forget","ssid":"s"}"#,
    );
    let link = PhoneLink {
        ssid: "s".to_owned(),
        address: Some(address),
        security: PhoneSecurity::Wpa3,
        frequency_mhz: 2472,
    };
    form(&PhoneWifi::Another, r#"{"wifi":"another"}"#);
    form(
        &PhoneWifi::Ours(link.clone()),
        r#"{"wifi":"ours","ssid":"s","address":"10.0.0.1","security":"wpa3","frequency_mhz":2472}"#,
    );
    form(
        &PhoneJoined { link, took_ms: 7 },
        r#"{"link":{"ssid":"s","address":"10.0.0.1","security":"wpa3","frequency_mhz":2472},"took_ms":7}"#,
    );
    form(
        &PhoneEchoes {
            sent: 10,
            answered_us: vec![3_250],
        },
        r#"{"sent":10,"answered_us":[3250]}"#,
    );
}

#[test]
fn a_router_operation_is_tagged_by_its_name() {
    let mac = || "02:00:00:00:00:01".to_owned();
    let address = Ipv4Addr::new(10, 0, 0, 1);
    for (operation, json) in [
        (
            RouterOperation::ApplyStationProfile {
                ssid: "s".to_owned(),
                passphrase: "p".to_owned(),
                password_identifier: Some("i".to_owned()),
                channel: 6,
                format: RouterFormat::Ht(RouterChannelWidth::Mhz40Below),
                security: RouterSecurity::Wpa2AndWpa3 {
                    overriding: RsnOverriding::Without,
                    transition: PersonalTransition::Open,
                },
                coexistence: RouterCoexistence::Heeded { scan_seconds: 30 },
                forward_host: Some(address),
                told: Some(RouterToldNetwork {
                    ssid: "t".to_owned(),
                    passphrase: "q".to_owned(),
                    security: RouterSecurity::Wpa3,
                }),
            },
            r#"{"router":"apply-station-profile","ssid":"s","passphrase":"p","password_identifier":"i","channel":6,"format":{"ht":"mhz40-below"},"security":{"wpa2-and-wpa3":{"overriding":"without","transition":"open"}},"coexistence":{"heeded":{"scan_seconds":30}},"forward_host":"10.0.0.1","told":{"ssid":"t","passphrase":"q","security":"wpa3"}}"#,
        ),
        (
            RouterOperation::EndToldNetwork,
            r#"{"router":"end-told-network"}"#,
        ),
        (
            RouterOperation::VerifyObservationTools,
            r#"{"router":"verify-observation-tools"}"#,
        ),
        (
            RouterOperation::StopAccessPoint,
            r#"{"router":"stop-access-point"}"#,
        ),
        (
            RouterOperation::VanishAccessPoint,
            r#"{"router":"vanish-access-point"}"#,
        ),
        (
            RouterOperation::StartAccessPoint,
            r#"{"router":"start-access-point"}"#,
        ),
        (
            RouterOperation::GroupRekeySeconds,
            r#"{"router":"group-rekey-seconds"}"#,
        ),
        (
            RouterOperation::Station { mac: mac() },
            r#"{"router":"station","mac":"02:00:00:00:00:01"}"#,
        ),
        (
            RouterOperation::StationLink { mac: mac() },
            r#"{"router":"station-link","mac":"02:00:00:00:00:01"}"#,
        ),
        (
            RouterOperation::Lease { mac: mac() },
            r#"{"router":"lease","mac":"02:00:00:00:00:01"}"#,
        ),
        (
            RouterOperation::Ping {
                address,
                count: EchoCount::Ten,
            },
            r#"{"router":"ping","address":"10.0.0.1","count":10}"#,
        ),
        (
            RouterOperation::Deauthenticate { mac: mac() },
            r#"{"router":"deauthenticate","mac":"02:00:00:00:00:01"}"#,
        ),
        (
            RouterOperation::StationDhcp { serve: false },
            r#"{"router":"station-dhcp","serve":false}"#,
        ),
        (
            RouterOperation::StationNames { serve: true },
            r#"{"router":"station-names","serve":true}"#,
        ),
        (
            RouterOperation::StationUnreached {
                address,
                seconds: 35,
            },
            r#"{"router":"station-unreached","address":"10.0.0.1","seconds":35}"#,
        ),
        (
            RouterOperation::ForgetStation { address },
            r#"{"router":"forget-station","address":"10.0.0.1"}"#,
        ),
        (
            RouterOperation::StationReached,
            r#"{"router":"station-reached"}"#,
        ),
        (
            RouterOperation::PrepareNetwork,
            r#"{"router":"prepare-network"}"#,
        ),
        (
            RouterOperation::VerifyNetwork {
                before: "b".to_owned(),
            },
            r#"{"router":"verify-network","before":"b"}"#,
        ),
        (
            RouterOperation::CaptureEchoes {
                address,
                count: EchoCount::Hundred,
            },
            r#"{"router":"capture-echoes","address":"10.0.0.1","count":100}"#,
        ),
        (
            RouterOperation::Departure { mac: mac() },
            r#"{"router":"departure","mac":"02:00:00:00:00:01"}"#,
        ),
        (
            RouterOperation::SetAirtimeLimit {
                ac: RouterAccessCategory::Vi,
                low_us: 1,
                high_us: 2,
                station: Some(mac()),
            },
            r#"{"router":"set-airtime-limit","ac":"vi","low_us":1,"high_us":2,"station":"02:00:00:00:00:01"}"#,
        ),
        (
            RouterOperation::HoldRate {
                rate: HeldRate::He {
                    mcs: 9,
                    guard: HeGuard::Ns1600,
                },
            },
            r#"{"router":"hold-rate","rate":{"he":{"mcs":9,"guard":"ns1600"}}}"#,
        ),
        (
            RouterOperation::HoldRate {
                rate: HeldRate::Ht { mcs: 7 },
            },
            r#"{"router":"hold-rate","rate":{"ht":{"mcs":7}}}"#,
        ),
        (
            RouterOperation::LimitPower { dbm: 5 },
            r#"{"router":"limit-power","dbm":5}"#,
        ),
        (
            RouterOperation::CountSharedPpdus,
            r#"{"router":"count-shared-ppdus"}"#,
        ),
        (
            RouterOperation::AirtimeLimits { mac: Some(mac()) },
            r#"{"router":"airtime-limits","mac":"02:00:00:00:00:01"}"#,
        ),
        (
            RouterOperation::MonitorCapture {
                channel: 11,
                width: CaptureWidth::Ht40Below,
                octets: 256,
            },
            r#"{"router":"monitor-capture","channel":11,"width":"ht40-below","octets":256}"#,
        ),
    ] {
        form(&operation, json);
    }
    for (format, json) in [
        (RouterFormat::NonHt, r#""non-ht""#),
        (
            RouterFormat::Ht(RouterChannelWidth::Mhz20),
            r#"{"ht":"mhz20"}"#,
        ),
        (
            RouterFormat::He {
                width: RouterChannelWidth::Mhz40Above,
                basic: HeBasicSet::To9,
            },
            r#"{"he":{"width":"mhz40-above","basic":"to9"}}"#,
        ),
        (
            RouterFormat::He {
                width: RouterChannelWidth::Mhz20,
                basic: HeBasicSet::EightStreams,
            },
            r#"{"he":{"width":"mhz20","basic":"eight-streams"}}"#,
        ),
    ] {
        form(&format, json);
    }
    for (security, json) in [
        (
            RouterSecurity::Wpa2(ManagementProtection::Off),
            r#"{"wpa2":"off"}"#,
        ),
        (
            RouterSecurity::Wpa2(ManagementProtection::Offered),
            r#"{"wpa2":"offered"}"#,
        ),
        (
            RouterSecurity::Wpa2(ManagementProtection::Required),
            r#"{"wpa2":"required"}"#,
        ),
        (RouterSecurity::Wpa3, r#""wpa3""#),
        (
            RouterSecurity::Wpa2AndWpa3 {
                overriding: RsnOverriding::Alone,
                transition: PersonalTransition::Over,
            },
            r#"{"wpa2-and-wpa3":{"overriding":"alone","transition":"over"}}"#,
        ),
    ] {
        form(&security, json);
    }
    form(&RouterCoexistence::Ignored, r#""ignored""#);
    for (ac, json) in [
        (RouterAccessCategory::Vo, r#""vo""#),
        (RouterAccessCategory::Vi, r#""vi""#),
        (RouterAccessCategory::Be, r#""be""#),
        (RouterAccessCategory::Bk, r#""bk""#),
    ] {
        form(&ac, json);
    }
}

fn observed(counts: Counts, scope: Scope) -> Observed {
    Observed::new(12, counts, scope, RouterInstant::from_micros(1_000_000))
}

#[test]
fn a_station_link_names_every_read() {
    let tid = TidQueue {
        tid: 0,
        ac: Some(2),
        backlog_bytes: Some(observed(Counts::QueuedBytes, Scope::StationTid { tid: 0 })),
        backlog_packets: None,
        new_flows: None,
        drops: Some(observed(Counts::CodelDrops, Scope::StationTid { tid: 0 })),
        marks: None,
        overlimit: None,
        collisions: None,
        tx_bytes: None,
        tx_packets: None,
        flags: Some("0x6(RUN AMPDU NO-AMSDU)".to_owned()),
        unknown: BTreeMap::from([("new".to_owned(), "1".to_owned())]),
    };
    let raw = Raw {
        observed_at_ms: 1000,
        header: "tid ac".to_owned(),
        lines: vec!["0 2".to_owned()],
    };
    let link = StationLink {
        observed_at_ms: 1000,
        associated_at_boottime_ms: Some(500),
        rx_bytes: 1,
        rx_packets: 2,
        tx_bytes: 3,
        tx_packets: 4,
        tx_retries: 5,
        tx_failed: 6,
        rx_drop_misc: Some(7),
        rx_duration_us: None,
        tx_duration_us: Some(8),
        signal_avg_dbm: Some(-40),
        rx_bitrate: Some(Bitrate {
            text: "144.4 MBit/s MCS 15 short GI".to_owned(),
            kbit_per_s: Some(144_400),
            format: RateFormat::Ht,
            mcs: Some(15),
            streams: None,
            width_mhz: 20,
            short_gi: true,
        }),
        tx_bitrate: None,
        channel: Some(6),
        frequency_mhz: Some(2437),
        width_mhz: Some(20),
        survey: Some(Survey {
            frequency_mhz: 2437,
            noise_dbm: Some(-90),
            active_ms: Some(1),
            busy_ms: Some(2),
            receive_ms: None,
            bss_receive_ms: None,
            transmit_ms: Some(3),
        }),
        tid0_aqm_drops: Some(12),
        station_queues: Some(StationQueues {
            raw: raw.clone(),
            unknown_columns: vec!["new".to_owned()],
            missing_columns: vec!["marks".to_owned()],
            cut_row: Some("1 0".to_owned()),
            tids: vec![tid],
        }),
        radio_queues: Some(RadioQueues {
            raw,
            unknown_columns: Vec::new(),
            unknown_names: vec!["fq_new".to_owned()],
            missing_names: Vec::new(),
            cut_names: Vec::new(),
            values: BTreeMap::from([(
                "fq_backlog".to_owned(),
                RadioEntry {
                    access: Some("R".to_owned()),
                    value: Some(observed(Counts::RadioQueuedPackets, Scope::Radio)),
                },
            )]),
        }),
        radio: BTreeMap::from([("fcs".to_owned(), 9)]),
    };
    form(
        &link,
        r#"{"observed_at_ms":1000,"associated_at_boottime_ms":500,"rx_bytes":1,"rx_packets":2,"tx_bytes":3,"tx_packets":4,"tx_retries":5,"tx_failed":6,"rx_drop_misc":7,"rx_duration_us":null,"tx_duration_us":8,"signal_avg_dbm":-40,"rx_bitrate":{"text":"144.4 MBit/s MCS 15 short GI","kbit_per_s":144400,"format":"ht","mcs":15,"streams":null,"width_mhz":20,"short_gi":true},"tx_bitrate":null,"channel":6,"frequency_mhz":2437,"width_mhz":20,"survey":{"frequency_mhz":2437,"noise_dbm":-90,"active_ms":1,"busy_ms":2,"receive_ms":null,"bss_receive_ms":null,"transmit_ms":3},"tid0_aqm_drops":12,"station_queues":{"raw":{"observed_at_ms":1000,"header":"tid ac","lines":["0 2"]},"unknown_columns":["new"],"missing_columns":["marks"],"cut_row":"1 0","tids":[{"tid":0,"ac":2,"backlog_bytes":{"value":12,"unit":"byte","kind":"level","counts":"queued-bytes","scope":{"station-tid":{"tid":0}},"observed_at_ms":1000},"backlog_packets":null,"new_flows":null,"drops":{"value":12,"unit":"packet","kind":"counter","counts":"codel-drops","scope":{"station-tid":{"tid":0}},"observed_at_ms":1000},"marks":null,"overlimit":null,"collisions":null,"tx_bytes":null,"tx_packets":null,"flags":"0x6(RUN AMPDU NO-AMSDU)","unknown":{"new":"1"}}]},"radio_queues":{"raw":{"observed_at_ms":1000,"header":"tid ac","lines":["0 2"]},"unknown_columns":[],"unknown_names":["fq_new"],"missing_names":[],"cut_names":[],"values":{"fq_backlog":{"access":"R","value":{"value":12,"unit":"packet","kind":"level","counts":"radio-queued-packets","scope":"radio","observed_at_ms":1000}}}},"radio":{"fcs":9}}"#,
    );
    for (format, json) in [
        (RateFormat::Legacy, r#""legacy""#),
        (RateFormat::Ht, r#""ht""#),
        (RateFormat::Vht, r#""vht""#),
        (RateFormat::He, r#""he""#),
        (RateFormat::Eht, r#""eht""#),
    ] {
        form(&format, json);
    }
}

#[test]
fn a_queue_value_names_what_it_counts() {
    for (unit, json) in [
        (Unit::Packet, r#""packet""#),
        (Unit::Byte, r#""byte""#),
        (Unit::Operation, r#""operation""#),
        (Unit::Flow, r#""flow""#),
    ] {
        form(&unit, json);
    }
    for (kind, json) in [
        (Kind::Counter, r#""counter""#),
        (Kind::Level, r#""level""#),
        (Kind::Setting, r#""setting""#),
    ] {
        form(&kind, json);
    }
    for (scope, json) in [
        (Scope::Station, r#""station""#),
        (Scope::StationTid { tid: 3 }, r#"{"station-tid":{"tid":3}}"#),
        (Scope::Radio, r#""radio""#),
    ] {
        form(&scope, json);
    }
    for (counts, json) in [
        (Counts::StationTxPackets, r#""station-tx-packets""#),
        (Counts::QueuedBytes, r#""queued-bytes""#),
        (Counts::QueuedPackets, r#""queued-packets""#),
        (Counts::FlowActivations, r#""flow-activations""#),
        (Counts::CodelDrops, r#""codel-drops""#),
        (Counts::EcnMarks, r#""ecn-marks""#),
        (
            Counts::OverlimitDropOperations,
            r#""overlimit-drop-operations""#,
        ),
        (Counts::CollidedEnqueues, r#""collided-enqueues""#),
        (Counts::DequeuedBytes, r#""dequeued-bytes""#),
        (Counts::DequeuedPackets, r#""dequeued-packets""#),
        (Counts::RadioFlowSlots, r#""radio-flow-slots""#),
        (Counts::RadioQueuedPackets, r#""radio-queued-packets""#),
        (
            Counts::RadioOvermemoryDropOperations,
            r#""radio-overmemory-drop-operations""#,
        ),
        (Counts::RadioDropOperations, r#""radio-drop-operations""#),
        (
            Counts::RadioCollidedEnqueues,
            r#""radio-collided-enqueues""#,
        ),
        (Counts::RadioMemoryUsage, r#""radio-memory-usage""#),
        (Counts::RadioMemoryLimit, r#""radio-memory-limit""#),
        (Counts::RadioPacketLimit, r#""radio-packet-limit""#),
        (Counts::RadioQuantum, r#""radio-quantum""#),
    ] {
        form(&counts, json);
    }
    form(
        &observed(Counts::DequeuedPackets, Scope::Station),
        r#"{"value":12,"unit":"packet","kind":"counter","counts":"dequeued-packets","scope":"station","observed_at_ms":1000}"#,
    );
}

#[test]
fn a_queue_window_names_every_change() {
    for (association, json) in [
        (Association::Same, r#""same""#),
        (Association::Changed, r#""changed""#),
        (Association::Unconfirmed, r#""unconfirmed""#),
    ] {
        form(&association, json);
    }
    for (invalid, json) in [
        (Invalid::ClockWentBack, r#""clock-went-back""#),
        (Invalid::Reassociated, r#""reassociated""#),
        (
            Invalid::AssociationUnconfirmed,
            r#""association-unconfirmed""#,
        ),
        (Invalid::WentBack, r#""went-back""#),
        (Invalid::Mismatched, r#""mismatched""#),
        (Invalid::OutOfRange, r#""out-of-range""#),
    ] {
        form(&invalid, json);
    }
    let valid = Change::Valid(Delta {
        change: -2,
        unit: Unit::Packet,
        kind: Kind::Level,
        counts: Counts::QueuedPackets,
        scope: Scope::StationTid { tid: 0 },
        from_ms: 10,
        to_ms: 20,
    });
    let invalid = Change::Invalid(Invalid::WentBack);
    let window = QueueWindow {
        association: Association::Same,
        tids: BTreeMap::from([(
            0,
            TidChange {
                backlog_bytes: Change::Unavailable,
                backlog_packets: valid,
                new_flows: invalid,
                drops: Change::Unavailable,
                marks: Change::Unavailable,
                overlimit: Change::Unavailable,
                collisions: Change::Unavailable,
                tx_bytes: Change::Unavailable,
                tx_packets: Change::Unavailable,
            },
        )]),
        radio: BTreeMap::from([("fq_backlog".to_owned(), invalid)]),
        balance: Balance {
            entry: valid,
            remainder: Remainder::Packets(3),
            skew_ms: Some(4),
        },
    };
    form(
        &window,
        r#"{"association":"same","tids":{"0":{"backlog_bytes":"unavailable","backlog_packets":{"valid":{"change":-2,"unit":"packet","kind":"level","counts":"queued-packets","scope":{"station-tid":{"tid":0}},"from_ms":10,"to_ms":20}},"new_flows":{"invalid":"went-back"},"drops":"unavailable","marks":"unavailable","overlimit":"unavailable","collisions":"unavailable","tx_bytes":"unavailable","tx_packets":"unavailable"}},"radio":{"fq_backlog":{"invalid":"went-back"}},"balance":{"entry":{"valid":{"change":-2,"unit":"packet","kind":"level","counts":"queued-packets","scope":{"station-tid":{"tid":0}},"from_ms":10,"to_ms":20}},"remainder":{"packets":3},"skew_ms":4}}"#,
    );
    form(
        &Remainder::Open("a term is not the window's".to_owned()),
        r#"{"open":"a term is not the window's"}"#,
    );
}

/// The same words join the laptop's radio and the router's.
#[test]
fn a_station_s_membership_keeps_its_form() {
    use oer_lab_records::{
        laptop::LaptopOperation,
        router::{EchoCount, RouterChannelWidth, RouterOperation},
        station::{
            StationAddress, StationJoined, StationLeft, StationPower, StationProfile,
            StationSecurity, StationTells, StationTried,
        },
    };
    let address = core::net::Ipv4Addr::new(192, 0, 2, 8);
    let access_point = core::net::Ipv4Addr::new(192, 0, 2, 1);
    let profile = |security, address| StationProfile {
        ssid: "s".into(),
        passphrase: "a-secret".into(),
        password_identifier: None,
        channel: 9,
        security,
        address,
        power: StationPower::Awake,
        tells: StationTells::Events,
    };
    let laptop = LaptopOperation::Join {
        profile: profile(StationSecurity::Wpa3, StationAddress::Dhcp),
    };
    form(
        &laptop,
        r#"{"laptop":"join","profile":{"ssid":"s","passphrase":"a-secret","channel":9,"security":"wpa3","address":"dhcp","power":"awake","tells":"events"}}"#,
    );
    assert!(!format!("{laptop:?}").contains("a-secret"));
    let router = RouterOperation::Join {
        profile: profile(
            StationSecurity::Wpa2,
            StationAddress::Static {
                address,
                prefix: 24,
                access_point,
            },
        ),
        forward_host: Some(address),
    };
    form(
        &router,
        r#"{"router":"join","profile":{"ssid":"s","passphrase":"a-secret","channel":9,"security":"wpa2","address":{"static":{"address":"192.0.2.8","prefix":24,"access_point":"192.0.2.1"}},"power":"awake","tells":"events"},"forward_host":"192.0.2.8"}"#,
    );
    assert!(!format!("{router:?}").contains("a-secret"));
    let many = RouterOperation::JoinMany {
        profile: profile(StationSecurity::Wpa2, StationAddress::Dhcp),
        clients: 15,
        held: Some(HeldRate::Ht { mcs: 7 }),
        forward_host: Some(address),
    };
    form(
        &many,
        r#"{"router":"join-many","profile":{"ssid":"s","passphrase":"a-secret","channel":9,"security":"wpa2","address":"dhcp","power":"awake","tells":"events"},"clients":15,"held":{"ht":{"mcs":7}},"forward_host":"192.0.2.8"}"#,
    );
    assert!(!format!("{many:?}").contains("a-secret"));
    form(
        &RouterOperation::LeaveOne { client: 3 },
        r#"{"router":"leave-one","client":3}"#,
    );
    form(
        &LaptopOperation::Ping {
            address,
            count: EchoCount::Ten,
        },
        r#"{"laptop":"ping","address":"192.0.2.8","count":10}"#,
    );
    form(
        &StationJoined {
            address,
            access_point,
            width: RouterChannelWidth::Mhz40Below,
            management_protected: true,
        },
        r#"{"address":"192.0.2.8","access_point":"192.0.2.1","width":"mhz40-below","management_protected":true}"#,
    );
    let tries = LaptopOperation::Try {
        profile: StationProfile {
            power: StationPower::Saves,
            ..profile(StationSecurity::Wpa2, StationAddress::Dhcp)
        },
        seconds: 15,
    };
    form(
        &tries,
        r#"{"laptop":"try","profile":{"ssid":"s","passphrase":"a-secret","channel":9,"security":"wpa2","address":"dhcp","power":"saves","tells":"events"},"seconds":15}"#,
    );
    assert!(!format!("{tries:?}").contains("a-secret"));
    form(&StationSecurity::Wpa2Unprotected, r#""wpa2-unprotected""#);
    form(
        &StationTried {
            joins: 0,
            refusals: vec!["DISCONNECTED reason=15".into()],
        },
        r#"{"joins":0,"refusals":["DISCONNECTED reason=15"]}"#,
    );
    form(
        &StationLeft {
            joins: 1,
            sent: 2,
            received: 3,
            igtk: None,
        },
        r#"{"joins":1,"sent":2,"received":3}"#,
    );
    form(
        &StationLeft {
            joins: 1,
            sent: 2,
            received: 3,
            igtk: Some(4),
        },
        r#"{"joins":1,"sent":2,"received":3,"igtk":4}"#,
    );
    form(&StationTells::Keys, r#""keys""#);
}
