use oer_lab_records::router::HeBasicSet;

use super::*;

const SSID: &str = "Made Up 'Lab' Net";
/// The stand SSID as `uci show` quotes it.
const SSID_UCI: &str = r"Made Up '\''Lab'\'' Net";
const TARGET: &str = "made-up-router.lab";
const INTERFACE: &str = "phy7-ap3";
const BSSID: &str = "02:5e:c0:de:f6:d0";
const DE: Country = match Country::new(*b"DE") {
    Ok(country) => country,
    Err(_) => panic!("two uppercase letters"),
};
const PASSPHRASE: &str = "made-up-passphrase";

/// The HT20 profile's channel `primary`.
fn on(primary: u8) -> StationChannel {
    StationChannel::new(primary, RouterFormat::Ht(RouterChannelWidth::Mhz20)).unwrap()
}

/// `primary` at 20 MHz.
fn narrow(primary: u8) -> Ghz2_4Channel {
    Ghz2_4Channel::mhz20(primary).unwrap()
}

fn profile() -> Profile {
    Profile::new("radio9", "lab_ap", INTERFACE, on(6), SSID).unwrap()
}

/// What `uci show wireless` prints on a made-up router, secrets included.
fn raw_show(radio: &str, ap: &str) -> String {
    format!(
        "wireless.radio9=wifi-device\n\
         wireless.radio9.type='mac80211'\n\
         wireless.radio9.path='platform/soc/18000000.wifi'\n\
         wireless.radio9.band='2g'\n\
         wireless.radio9.country='DE'\n\
         wireless.radio9.cell_density='0'\n\
         {radio}\
         wireless.radio8=wifi-device\n\
         wireless.radio8.band='5g'\n\
         wireless.lab_ap=wifi-iface\n\
         wireless.lab_ap.device='radio9'\n\
         wireless.lab_ap.network='lan'\n\
         wireless.lab_ap.mode='ap'\n\
         wireless.lab_ap.encryption='psk2'\n\
         wireless.lab_ap.key='{PASSPHRASE}'\n\
         wireless.lab_ap.sae_password='made-up-sae'\n\
         wireless.lab_ap.auth_secret='made-up-radius'\n\
         wireless.lab_ap.wpa_psk_file='/etc/made-up-psk'\n\
         {ap}\
         wireless.five=wifi-iface\n\
         wireless.five.device='radio8'\n\
         wireless.five.mode='ap'\n\
         wireless.five.ssid='{SSID_UCI}'\n\
         wireless.five.key='made-up-five-key'\n\
         wireless.vlan1=wifi-vlan\n\
         wireless.vlan1.device='radio9'\n\
         wireless.vlan1.name='made-up-vlan'\n"
    )
}

/// The radio's and the AP section's profile options as `uci show` prints
/// them.
fn profiled(channel: &str) -> (String, String) {
    (
        format!(
            "wireless.radio9.channel='{channel}'\nwireless.radio9.htmode='HT20'\n\
             wireless.radio9.beacon_int='100'\nwireless.radio9.disabled='0'\n"
        ),
        format!(
            "wireless.lab_ap.ssid='{SSID_UCI}'\nwireless.lab_ap.disabled='0'\n\
             wireless.lab_ap.hidden='0'\n"
        ),
    )
}

/// `raw_show` as the router's allowlist filter passes it.
fn show(radio: &str, ap: &str) -> String {
    raw_show(radio, ap)
        .lines()
        .filter(|line| {
            let Some((path, value)) = line.split_once('=') else {
                return false;
            };
            match path.split('.').collect::<Vec<_>>().as_slice() {
                ["wireless", _] => ALLOWED_TYPES.contains(&value),
                ["wireless", _, option] => ALLOWED_OPTIONS.contains(option),
                _ => false,
            }
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

fn show_profiled() -> String {
    let (radio, ap) = profiled("6");
    show(&radio, &ap)
}

/// The router's state before the first HIL run: another channel, HE40, the
/// radio disabled, the AP hidden with another SSID.
fn show_before() -> String {
    show(
        "wireless.radio9.channel='1'\nwireless.radio9.htmode='HE40'\nwireless.radio9.disabled='1'\n",
        "wireless.lab_ap.ssid='Old Net'\nwireless.lab_ap.hidden='1'\n",
    )
}

/// `iw phy <phy> info`'s frequency lines.
const CHANNELS: &str = "\t\t\t* 2412.0 MHz [1] (20.0 dBm)\n\
                        \t\t\t* 2437.0 MHz [6] (20.0 dBm)\n\
                        \t\t\t* 2462.0 MHz [11] (20.0 dBm)\n\
                        \t\t\t* 2467.0 MHz [12] (20.0 dBm) (no IR)\n\
                        \t\t\t* 2472 MHz [13] (disabled)\n";

/// `iw dev <interface> info` in full.
fn raw_iw(channel: u8, width: &str, ssid: &str) -> String {
    let frequency = 2407 + 5 * u32::from(channel);
    format!(
        "Interface {INTERFACE}\n\
         \tifindex 12\n\
         \twdev 0x2\n\
         \taddr {BSSID}\n\
         \tssid {ssid}\n\
         \ttype AP\n\
         \twiphy 0\n\
         \tchannel {channel} ({frequency} MHz), width: {width}, center1: {frequency} MHz\n\
         \ttxpower 20.00 dBm\n"
    )
}

/// `raw_iw` as the router's filter passes it.
fn iw(channel: u8, width: &str, ssid: &str) -> String {
    raw_iw(channel, width, ssid)
        .lines()
        .filter(|line| {
            let word = line.trim().split(' ').next().unwrap_or_default();
            matches!(word, "addr" | "ssid" | "type" | "channel")
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// Canned answers, matched by the script's start; records every script.
struct Canned {
    answers: Vec<(&'static str, Vec<Result<String>>)>,
    scripts: Vec<String>,
    pauses: u32,
}

impl Canned {
    fn new(answers: Vec<(&'static str, Vec<Result<String>>)>) -> Self {
        Self {
            answers,
            scripts: Vec::new(),
            pauses: 0,
        }
    }

    fn answer(&mut self, prefix: &str, answers: Vec<Result<String>>) {
        let (_, slot) = self
            .answers
            .iter_mut()
            .find(|(start, _)| *start == prefix)
            .expect("a canned prefix");
        *slot = answers;
    }
}

impl Remote for Canned {
    fn run(&mut self, script: &str) -> Result<String> {
        self.scripts.push(script.to_owned());
        let (_, answers) = self
            .answers
            .iter_mut()
            .find(|(prefix, _)| script.starts_with(prefix))
            .expect("a canned answer");
        if answers.len() > 1 {
            answers.remove(0)
        } else {
            answers[0].clone()
        }
    }
    fn pause(&mut self, _: Duration) {
        self.pauses += 1;
    }
}

const CHANGES_PREFIX: &str = "changes=";
const SHOW_PREFIX: &str = "config=";
const CHANNELS_PREFIX: &str = "phy=";
const REGULATORY_PREFIX: &str = "iw reg set";
const SET_PREFIX: &str = "uci set";
const IW_PREFIX: &str = "info=";

/// A router on its first HIL run: it settles after two reads.
fn first_run() -> Canned {
    Canned::new(vec![
        (CHANGES_PREFIX, vec![Ok("\n".to_owned())]),
        (SHOW_PREFIX, vec![Ok(show_before()), Ok(show_profiled())]),
        (REGULATORY_PREFIX, vec![Ok(String::new())]),
        (CHANNELS_PREFIX, vec![Ok(CHANNELS.to_owned())]),
        (SET_PREFIX, vec![Ok(String::new())]),
        (
            IW_PREFIX,
            vec![
                Err("the remote command exited with 1".to_owned()),
                Ok(iw(1, "40 MHz", "Old\\x20Net")),
                Ok(iw(6, "20 MHz", SSID)),
            ],
        ),
    ])
}

/// A router already in the profile.
fn profiled_router() -> Canned {
    Canned::new(vec![
        (CHANGES_PREFIX, vec![Ok("\n".to_owned())]),
        (SHOW_PREFIX, vec![Ok(show_profiled())]),
        (REGULATORY_PREFIX, vec![Ok(String::new())]),
        (CHANNELS_PREFIX, vec![Ok(CHANNELS.to_owned())]),
        (SET_PREFIX, vec![Ok(String::new())]),
        (IW_PREFIX, vec![Ok(iw(6, "20 MHz", SSID))]),
    ])
}

const APPLY: &str = "uci set 'wireless.radio9.channel=6' && uci set 'wireless.radio9.htmode=HT20' \
                     && uci set 'wireless.radio9.beacon_int=100' \
                     && uci set 'wireless.radio9.disabled=0' \
                     && uci set \"wireless.lab_ap.ssid=Made Up 'Lab' Net\" \
                     && uci set 'wireless.lab_ap.disabled=0' && uci set 'wireless.lab_ap.hidden=0' \
                     && uci commit wireless && wifi reload";

#[test]
fn the_profile_is_applied_verified_and_settles() {
    let mut remote = first_run();
    let applied = apply(&mut remote, &profile()).unwrap();
    assert_eq!(applied.bssid.octets(), [0x02, 0x5e, 0xc0, 0xde, 0xf6, 0xd0]);
    assert_eq!(applied.channel.primary(), 6);
    assert_eq!(applied.country, DE);
    assert_eq!(remote.pauses, 2);
    let iw = iw_script(INTERFACE).unwrap();
    assert_eq!(
        remote.scripts,
        [
            CHANGES.to_owned(),
            show_script(),
            regulatory_script(DE),
            profile().channels_script().unwrap(),
            APPLY.to_owned(),
            show_script(),
            iw.clone(),
            iw.clone(),
            iw,
        ]
    );
}

#[test]
fn the_profile_enables_the_radio_and_shows_the_ssid() {
    // The router before: radio disabled, AP hidden; the profile sets both,
    // and the committed configuration must show them set.
    let mut remote = first_run();
    apply(&mut remote, &profile()).unwrap();
    let set = &remote.scripts[4];
    assert!(set.contains("'wireless.radio9.disabled=0'"), "{set}");
    assert!(set.contains("'wireless.lab_ap.hidden=0'"), "{set}");
    for (radio, ap, reason) in [
        ("wireless.radio9.disabled='1'\n", "", "radio9.disabled is 1"),
        ("", "wireless.lab_ap.hidden='1'\n", "lab_ap.hidden is 1"),
        ("", "wireless.lab_ap.disabled='1'\n", "lab_ap.disabled is 1"),
    ] {
        let (mut profiled_radio, mut profiled_ap) = profiled("6");
        if !radio.is_empty() {
            profiled_radio = profiled_radio.replace("wireless.radio9.disabled='0'\n", radio);
        }
        if !ap.is_empty() {
            let option = ap.split('=').next().unwrap();
            profiled_ap = profiled_ap
                .lines()
                .filter(|line| !line.starts_with(option))
                .map(|line| format!("{line}\n"))
                .collect::<String>()
                + ap;
        }
        let error = Wireless::parse(&show(&profiled_radio, &profiled_ap), SSID)
            .unwrap()
            .check_after(&profile())
            .unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
    }
}

#[test]
fn a_second_apply_changes_nothing_and_verifies_the_same() {
    let mut remote = profiled_router();
    let first = apply(&mut remote, &profile()).unwrap();
    let scripts = std::mem::take(&mut remote.scripts);
    let second = apply(&mut remote, &profile()).unwrap();
    assert_eq!(first, second);
    assert_eq!(scripts, remote.scripts);
    assert_eq!(remote.pauses, 0);
}

#[test]
fn the_plan_lists_placeholders_only() {
    let plan = plan().unwrap();
    assert_eq!(plan.len(), 7);
    assert_eq!(
        plan[2],
        "iw reg set <country> && attempt=0 && until iw reg get | grep -q '^country <country>:'; \
         do attempt=$((attempt + 1)) && test \"$attempt\" -lt 10 && sleep 1 || exit 1; done"
    );
    assert_eq!(
        plan[4],
        "uci set 'wireless.<radio>.channel=<channel>' && uci set 'wireless.<radio>.htmode=HT20' \
         && uci set 'wireless.<radio>.beacon_int=100' && uci set 'wireless.<radio>.disabled=0' \
         && uci set 'wireless.<ap_section>.ssid=<ssid>' && uci set 'wireless.<ap_section>.disabled=0' \
         && uci set 'wireless.<ap_section>.hidden=0' && uci commit wireless && wifi reload"
    );
    assert_eq!(
        plan[6],
        "info=$(iw dev '<wireless_interface>' info) && printf '%s\\n' \"$info\" | grep -E \
         '^[[:space:]]*(addr|ssid|type|channel) '"
    );
    // The README lists the very plan.
    let readme = include_str!("../../README.md");
    for script in &plan {
        assert!(readme.contains(script.as_str()), "README lacks `{script}`");
    }
}

#[test]
fn the_host_refuses_lines_outside_the_allowlist() {
    for line in [
        format!("wireless.lab_ap.key='{PASSPHRASE}'"),
        "wireless.lab_ap.auth_secret='made-up-secret'".to_owned(),
        "wireless.vlan1=wifi-vlan".to_owned(),
        "network.lan=interface".to_owned(),
        "garbage".to_owned(),
        "wireless.a.b.c='x'".to_owned(),
    ] {
        let error = Wireless::parse(&format!("{}{line}\n", show_profiled()), SSID).unwrap_err();
        assert!(error.contains("outside the allowlist"), "{error}");
        assert!(
            !error.contains("made-up") && !error.contains("psk2"),
            "{error}"
        );
    }
    let error = parse_iw_info(
        &format!("{}\ttxpower 20.00 dBm\n", iw(6, "20 MHz", SSID)),
        SSID,
    )
    .unwrap_err();
    assert!(error.contains("outside the allowlist"), "{error}");
    let error = check_channel(&format!("{CHANNELS}Wiphy phy0\n"), narrow(6), None).unwrap_err();
    assert!(error.contains("outside the allowlist"), "{error}");
}

fn station_wpa2_profile() -> Profile {
    station_wpa2_on(on(6))
}

/// WPA2 without the protection of management frames, whose neighbours are ignored.
const PLAIN: Station<'static> = Station {
    ssid: SSID,
    passphrase: PASSPHRASE,
    password_identifier: None,
    security: RouterSecurity::Wpa2(ManagementProtection::Off),
    coexistence: RouterCoexistence::Ignored,
};

/// An HE network with `hostapd`'s own demand.
const fn he(width: RouterChannelWidth) -> RouterFormat {
    RouterFormat::He {
        width,
        basic: HeBasicSet::To7,
    }
}

fn station_wpa2_on(channel: StationChannel) -> Profile {
    Profile::station("radio9", "lab_ap", INTERFACE, channel, &PLAIN).unwrap()
}

fn station_of(security: RouterSecurity, coexistence: RouterCoexistence) -> Profile {
    let station = Station {
        security,
        coexistence,
        ..PLAIN
    };
    Profile::station("radio9", "lab_ap", INTERFACE, on(6), &station).unwrap()
}

fn show_station_wpa2() -> String {
    show_profiled().replace("encryption='psk2'", "encryption='psk2+ccmp'")
        + "wireless.radio9.ieee80211ax='0'\nwireless.lab_ap.ieee80211r='0'\n\
           wireless.lab_ap.ieee80211w='0'\n\
           wireless.lab_ap.wpa_group_rekey='30'\nwireless.lab_ap.rsn_override='0'\n\
           wireless.radio9.ht_coex='0'\nwireless.radio9.noscan='1'\n"
}

fn station_wpa2_router() -> Canned {
    let mut remote = profiled_router();
    remote.answer(
        SHOW_PREFIX,
        vec![Ok(show_before()), Ok(show_station_wpa2())],
    );
    remote.answers.extend([
        ("set -e\nfor package", vec![Ok(String::new())]),
        (
            "set -e\ncommand -v",
            vec![Ok("default\n192.168.178.0/24\n".to_owned())],
        ),
        ("set -e\nconfig=", vec![Ok("a".repeat(64))]),
        ("set -e\nuci delete", vec![Ok(String::new())]),
        // Even an unexpected echo of the key must not escape apply().
        ("set +x\n", vec![Ok(PASSPHRASE.to_owned())]),
        ("/etc/init.d/firewall reload", vec![Ok(String::new())]),
        ("set -e\ntest \"$(uci", vec![Ok("verified\n".to_owned())]),
        ("/etc/init.d/dnsmasq reload", vec![Ok(String::new())]),
        ("set -e\ntest -r", vec![Ok("ready\n".to_owned())]),
    ]);
    remote
}

#[test]
fn station_wpa2_scripted_router_applies_wpa2_ccmp_ht20_without_pmf_and_short_gtk_rekey() {
    let mut remote = station_wpa2_router();
    let profile = station_wpa2_profile();
    let applied = apply(&mut remote, &profile).unwrap();
    assert_eq!(applied.channel.primary(), 6);
    let script = remote
        .scripts
        .iter()
        .find(|s| s.starts_with("set +x\n"))
        .unwrap();
    for setting in [
        "wireless.lab_ap.encryption=psk2+ccmp",
        "wireless.lab_ap.ieee80211r=0",
        "wireless.lab_ap.ieee80211w=0",
        "wireless.lab_ap.wpa_group_rekey=30",
        "wireless.radio9.htmode=HT20",
        "wireless.radio9.ieee80211ax=0",
        "wireless.lab_ap.network=oer_station",
        "wireless.lab_ap.isolate=1",
    ] {
        assert!(script.contains(setting));
    }
    assert!(script.contains("uci commit wireless"));
    assert!(script.contains("wifi down radio9"));
    assert!(script.contains("wifi up radio9"));
    assert!(remote.scripts.iter().any(|s| s.contains("fw4 check")));
    assert!(remote.scripts.iter().any(|s| s.contains("/master")));
    assert_eq!(remote.pauses, 0);
    for shown in [
        profile.describe(),
        format!("{profile:?}"),
        applied.describe(),
        format!("{applied:?}"),
    ] {
        assert!(!shown.contains(PASSPHRASE));
        assert!(!shown.contains(SSID));
        assert!(!shown.contains(INTERFACE));
        assert!(!shown.contains(BSSID));
    }
}

#[test]
fn station_wpa2_key_is_only_in_uci_stdin_and_is_quoted_without_shell_expansion() {
    // Include every shell-sensitive character that shlex may quote differently.
    for passphrase in [PASSPHRASE, "space ' \" $ ` \\ ; # $(false)"] {
        let profile = Profile::station(
            "radio9",
            "lab_ap",
            INTERFACE,
            on(6),
            &Station {
                passphrase,
                ..PLAIN
            },
        )
        .unwrap();
        let script = profile.apply_script().unwrap();
        let (prefix, rest) = script
            .split_once("uci batch 2>&1 <<'OER_STATION_WPA2_KEY'\n")
            .unwrap();
        let (batch, suffix) = rest.split_once("\nOER_STATION_WPA2_KEY\n").unwrap();
        assert_eq!(
            prefix,
            "set +x\n{\nif uci -q get wireless.oer_told >/dev/null; then uci delete wireless.oer_told; \
             { uci -q delete wireless.radio9.mbssid || true; }; fi\n\
             uci -q delete wireless.lab_ap.hostapd_bss_options\ndiagnostic=$("
        );
        assert_eq!(
            shlex::split(batch).unwrap(),
            [
                "set".to_owned(),
                format!("wireless.lab_ap.key={passphrase}")
            ]
        );
        assert!(!prefix.contains(passphrase));
        assert!(!suffix.contains(passphrase));
        assert!(suffix.contains("printf '%s\\n' \"$diagnostic\" >&2; exit 1;"));
        assert!(suffix.ends_with("} >/dev/null"));
    }
}

#[test]
fn station_wpa2_configuration_reads_exclude_the_key_and_refuse_a_leaked_key() {
    let config = show_station_wpa2();
    assert!(!config.contains(PASSPHRASE));
    assert!(!config.contains(".key="));
    assert!(
        Wireless::parse(&config, SSID)
            .unwrap()
            .check_after(&station_wpa2_profile())
            .is_ok()
    );
    // The exact remote grep and the host parser share this allowlist.
    assert!(!ALLOWED_OPTIONS.contains(&"key"));
    assert!(!ALLOWED_OPTIONS.contains(&"sae_password"));
    assert!(show_script().contains(&format!("({})=", ALLOWED_OPTIONS.join("|"))));
    let mut remote = station_wpa2_router();
    remote.answer(
        SHOW_PREFIX,
        vec![Ok(format!("{config}wireless.lab_ap.key='{PASSPHRASE}'\n"))],
    );
    let error = apply(&mut remote, &station_wpa2_profile()).unwrap_err();
    assert!(!error.contains(PASSPHRASE));
    assert!(!remote.scripts.iter().any(|s| s.starts_with("set +x\n")));
}

#[test]
fn station_wpa2_refuses_incorrect_committed_security_width_and_rekey() {
    let config = show_station_wpa2();
    for broken in [
        config.replace("encryption='psk2+ccmp'", "encryption='sae-mixed'"),
        config.replace("encryption='psk2+ccmp'", "encryption='psk2+tkip'"),
        config.replace("ieee80211r='0'", "ieee80211r='1'"),
        config.replace("ieee80211w='0'", "ieee80211w='1'"),
        config.replace("ieee80211w='0'", "ieee80211w='2'"),
        config.replace("htmode='HT20'", "htmode='HT40'"),
        config.replace("ieee80211ax='0'", "ieee80211ax='1'"),
        config.replace("wpa_group_rekey='30'", "wpa_group_rekey='0'"),
        config.replace("rsn_override='0'", "rsn_override='1'"),
        config.replace("ht_coex='0'", "ht_coex='1'"),
        config.replace("noscan='1'", "noscan='0'"),
        config.replace("wireless.lab_ap.wpa_group_rekey='30'\n", ""),
    ] {
        let mut remote = station_wpa2_router();
        remote.answer(SHOW_PREFIX, vec![Ok(show_before()), Ok(broken)]);
        assert!(apply(&mut remote, &station_wpa2_profile()).is_err());
    }
}

#[test]
fn an_he20_station_profile_turns_he_on_and_verifies_it() {
    let profile = station_wpa2_on(StationChannel::new(6, he(RouterChannelWidth::Mhz20)).unwrap());
    let script = profile.apply_script().unwrap();
    assert!(
        script.contains("'wireless.radio9.htmode=HE20'"),
        "{}",
        script.as_str()
    );
    assert!(
        script.contains("'wireless.radio9.ieee80211ax=1'"),
        "{}",
        script.as_str()
    );
    assert!(
        profile.describe().contains("HE20"),
        "{}",
        profile.describe()
    );
    let he = show_station_wpa2()
        .replace("htmode='HT20'", "htmode='HE20'")
        .replace("ieee80211ax='0'", "ieee80211ax='1'");
    let wireless = Wireless::parse(&he, SSID).unwrap();
    assert!(wireless.check_after(&profile).is_ok());
    // HE off, or the HT20 htmode, is not the HE20 profile; HE on is not
    // the HT20 one.
    for broken in [
        he.replace("ieee80211ax='1'", "ieee80211ax='0'"),
        he.replace("htmode='HE20'", "htmode='HT20'"),
    ] {
        assert!(
            Wireless::parse(&broken, SSID)
                .unwrap()
                .check_after(&profile)
                .is_err()
        );
    }
    assert!(wireless.check_after(&station_wpa2_profile()).is_err());
}

#[test]
fn an_he20_ap_is_20_mhz_wide() {
    let ht20 = parse_iw_info(&iw(6, "20 MHz", SSID), SSID).unwrap();
    assert_eq!(
        ht20.mismatch(
            StationChannel::new(6, he(RouterChannelWidth::Mhz20)).unwrap(),
            false
        ),
        None
    );
    let wide = parse_iw_info(&iw40(13, 2462), SSID).unwrap();
    assert!(
        wide.mismatch(
            StationChannel::new(13, he(RouterChannelWidth::Mhz20)).unwrap(),
            false
        )
        .is_some()
    );
}

#[test]
fn station_wpa2_remote_failures_never_repeat_the_key_in_errors_or_debug() {
    for prefix in [
        CHANGES_PREFIX,
        SHOW_PREFIX,
        REGULATORY_PREFIX,
        CHANNELS_PREFIX,
        "set +x\n",
        IW_PREFIX,
    ] {
        let mut remote = station_wpa2_router();
        remote.answer(
            prefix,
            vec![Err(format!(
                "script stdout stderr log: {PASSPHRASE} {SSID}"
            ))],
        );
        let error = apply(&mut remote, &station_wpa2_profile()).unwrap_err();
        assert_eq!(
            error,
            "router: applying or verifying the station profile failed"
        );
        assert!(!format!("{error:?}").contains(PASSPHRASE));
    }
    let mut remote = station_wpa2_router();
    remote.answer(
        SHOW_PREFIX,
        vec![
            Ok(show_before()),
            Ok(show_station_wpa2().replace("htmode='HT20'", &format!("htmode='{PASSPHRASE}'"))),
        ],
    );
    assert!(
        !apply(&mut remote, &station_wpa2_profile())
            .unwrap_err()
            .contains(PASSPHRASE)
    );
}

#[test]
fn station_wpa2_passphrase_admission_is_bounded_and_never_quotes_rejected_input() {
    for length in [8, 63] {
        assert!(
            Profile::station(
                "radio9",
                "lab_ap",
                INTERFACE,
                on(6),
                &Station {
                    passphrase: &"x".repeat(length),
                    ..PLAIN
                }
            )
            .is_ok()
        );
    }
    for passphrase in [
        String::new(),
        "x".repeat(7),
        "x".repeat(64),
        "bad\npassword".into(),
        "bad\0password".into(),
        "non-ascii-ä".into(),
    ] {
        let error = Profile::station(
            "radio9",
            "lab_ap",
            INTERFACE,
            on(6),
            &Station {
                passphrase: &passphrase,
                ..PLAIN
            },
        )
        .unwrap_err();
        assert_eq!(
            error,
            "the passphrase must be 8 to 63 printable ASCII bytes"
        );
    }
}

#[test]
fn staged_changes_refuse_before_anything_is_set() {
    let mut remote = first_run();
    remote.answer(
        CHANGES_PREFIX,
        vec![Ok(
            "wireless.radio9.txpower\nwireless.lab_ap.key\n".to_owned()
        )],
    );
    let error = apply(&mut remote, &profile()).unwrap_err();
    assert!(
        error.contains("wireless.radio9.txpower, wireless.lab_ap.key"),
        "{error}"
    );
    assert_eq!(remote.scripts.len(), 1);
}

#[test]
fn the_radio_s_country_is_set_as_the_regulatory_domain_before_its_channels_are_read() {
    // A freshly booted router keeps the world domain, where channels 12
    // and 13 are no-IR, until a radio starts with its country.
    let mut remote = first_run();
    apply(&mut remote, &profile()).unwrap();
    let regulatory = remote
        .scripts
        .iter()
        .position(|script| script.starts_with(REGULATORY_PREFIX))
        .expect("the regulatory domain is set");
    let channels = remote
        .scripts
        .iter()
        .position(|script| script.starts_with(CHANNELS_PREFIX))
        .expect("the channels are read");
    assert!(regulatory < channels);
    assert!(remote.scripts[regulatory].starts_with("iw reg set DE && "));
    // A domain that never takes refuses before anything is set.
    let mut remote = first_run();
    remote.answer(
        REGULATORY_PREFIX,
        vec![Err("the remote command exited with 1".to_owned())],
    );
    let error = apply(&mut remote, &profile()).unwrap_err();
    assert!(error.contains("regulatory domain"), "{error}");
    assert!(
        !remote
            .scripts
            .iter()
            .any(|script| script.starts_with(SET_PREFIX) || script.starts_with(CHANNELS_PREFIX)),
        "{:?}",
        remote.scripts
    );
}

#[test]
fn a_country_that_is_not_two_uppercase_letters_is_refused() {
    let radio = |country: &str| Section {
        options: vec![("country".to_owned(), country.to_owned())],
        ..Section::default()
    };
    assert_eq!(radio("DE").country(), Ok(Some(DE)));
    assert_eq!(Section::default().country(), Ok(None));
    for country in ["de", "D", "DEU", "D;", "$(x)", ""] {
        assert!(radio(country).country().is_err(), "{country}");
    }
}

#[test]
fn the_regulatory_domain_refuses_before_anything_is_set() {
    check_channel(CHANNELS, narrow(6), Some(DE)).unwrap();
    for (channel, reason) in [
        (
            12,
            "regulatory domain (country DE) forbids initiating radiation (no IR) on channel 12",
        ),
        (13, "regulatory domain (country DE) disables channel 13"),
        (2, "does not offer channel 2"),
    ] {
        let error = check_channel(CHANNELS, narrow(channel), Some(DE)).unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
    }
    // A channel number at another band's frequency is not the channel.
    assert!(check_channel("* 5180.0 MHz [6] (20.0 dBm)\n", narrow(6), None).is_err());
    let error = check_channel(CHANNELS, narrow(13), None).unwrap_err();
    assert!(error.contains("no country set"), "{error}");
    // Through apply: nothing is set.
    let mut remote = first_run();
    remote.answer(
        CHANNELS_PREFIX,
        vec![Ok(
            CHANNELS.replace("[6] (20.0 dBm)", "[6] (20.0 dBm) (no IR)")
        )],
    );
    let error = apply(&mut remote, &profile()).unwrap_err();
    assert!(error.contains("no IR"), "{error}");
    assert!(
        !remote
            .scripts
            .iter()
            .any(|script| script.starts_with(SET_PREFIX)),
        "{:?}",
        remote.scripts
    );
}

#[test]
fn uci_values_are_parsed_and_only_whether_an_ssid_is_the_stands_kept() {
    let wireless = Wireless::parse(&show_profiled(), SSID).unwrap();
    let debug = format!("{wireless:?}");
    for secret in ["Made Up", "Lab'", PASSPHRASE] {
        assert!(!debug.contains(secret), "{secret}: {debug}");
    }
    let ap = wireless.section("lab_ap").unwrap();
    assert!(ap.stand_ssid);
    assert_eq!(ap.option("mode"), Some("ap"));
    // The quote-escaped SSID of the 5 GHz section is the stand's too.
    assert!(wireless.section("five").unwrap().stand_ssid);
    // The allowed options of a dropped section type are ignored.
    assert!(wireless.section("vlan1").is_none());
    assert!(
        !Wireless::parse(&show_before(), SSID)
            .unwrap()
            .section("lab_ap")
            .unwrap()
            .stand_ssid
    );
}

#[test]
fn malformed_uci_values_are_named_by_line_only() {
    for (text, reason) in [
        (
            "wireless.radio9=wifi-device\nwireless.radio9.channel=6\n",
            "line 2 holds no quoted value",
        ),
        (
            "wireless.radio9=wifi-device\nwireless.radio9.channel='6\n",
            "line 2 holds no quoted value",
        ),
        (
            "wireless.radio9=wifi-device\nwireless.radio9.channel='6'\nwireless.radio9.channel='7'\n",
            "line 3 repeats radio9.channel",
        ),
        (
            "wireless.radio9=wifi-device\nwireless.radio9.channel='1' '6'\n",
            "is a list",
        ),
    ] {
        let error = Wireless::parse(text, SSID).unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
    }
}

#[test]
fn the_sections_must_fit_before_anything_is_set() {
    let profile = profile();
    let check = |text: String| {
        Wireless::parse(&text, SSID)
            .unwrap()
            .check_before(&profile)
            .map(|_| ())
    };
    // Disabled and hidden are the profile's to fix.
    check(show_before()).unwrap();
    let error = check(show(
        "",
        "wireless.guest=wifi-iface\nwireless.guest.device='radio9'\nwireless.guest.mode='ap'\n\
         wireless.guest.ssid='Made Up '\\''Lab'\\'' Net'\n",
    ))
    .unwrap_err();
    assert!(error.contains("carry the stand's SSID: guest;"), "{error}");
    assert!(!error.contains("Made Up"), "{error}");
    // A disabled duplicate is no second stand.
    check(show(
        "",
        "wireless.guest=wifi-iface\nwireless.guest.device='radio9'\n\
         wireless.guest.ssid='Made Up '\\''Lab'\\'' Net'\nwireless.guest.disabled='1'\n",
    ))
    .unwrap();
    for (from, to, reason) in [
        (
            "lab_ap.device='radio9'",
            "lab_ap.device='radio8'",
            "belongs to another radio",
        ),
        ("lab_ap.mode='ap'", "lab_ap.mode='sta'", "is not in mode ap"),
        (
            "radio9.band='2g'",
            "radio9.band='5g'",
            "not a 2.4 GHz radio",
        ),
        (
            "wireless.lab_ap=wifi-iface",
            "wireless.lab_ap=wifi-device",
            "no wifi-iface section lab_ap",
        ),
    ] {
        let error = check(show_before().replace(from, to)).unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
    }
}

#[test]
fn the_committed_profile_is_checked() {
    let check = |radio: &str, ap: &str| {
        Wireless::parse(&show(radio, ap), SSID)
            .unwrap()
            .check_after(&profile())
    };
    let (radio, ap) = profiled("6");
    check(&radio, &ap).unwrap();
    for (radio, ap, reason) in [
        (
            profiled("11").0,
            ap.clone(),
            "radio9.channel is 11, not the profile's 6",
        ),
        (
            radio.replace("HT20", "HE20"),
            ap.clone(),
            "radio9.htmode is HE20",
        ),
        (
            radio.clone(),
            ap.replace(SSID_UCI, "Other"),
            "lab_ap.ssid is not the stand's SSID",
        ),
    ] {
        let error = check(&radio, &ap).unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
    }
}

#[test]
fn iw_info_parses_and_refuses_garbage() {
    let info = parse_iw_info(&iw(6, "20 MHz", SSID), SSID).unwrap();
    assert_eq!(info.bssid.octets(), [0x02, 0x5e, 0xc0, 0xde, 0xf6, 0xd0]);
    assert_eq!((info.on, info.ap), (Tuned::On(narrow(6)), true));
    assert!(info.stand_ssid);
    assert_eq!(info.mismatch(on(6), false), None);
    assert_eq!(
        parse_iw_info(&iw(6, "20 MHz (no HT)", SSID), SSID)
            .unwrap()
            .on,
        Tuned::NoHt(narrow(6))
    );
    // iw escapes what it does not print.
    let escaped = parse_iw_info(&iw(6, "20 MHz", "\\x20lead"), " lead").unwrap();
    assert!(escaped.stand_ssid);
    let other = parse_iw_info(&iw(11, "20 MHz", "Other"), SSID).unwrap();
    assert!(!other.stand_ssid);
    assert!(other.mismatch(on(6), false).unwrap().contains("channel 11"));
    let good = iw(6, "20 MHz", SSID);
    for (text, reason) in [
        (
            good.replace("\taddr 02:5e:c0:de:f6:d0\n", ""),
            "no addr line",
        ),
        (
            good.replace("02:5e:c0:de:f6:d0", "03:5e:c0:de:f6:d0"),
            "no unicast MAC",
        ),
        (
            good.replace("02:5e:c0:de:f6:d0", "02:5e:c0:de:f6"),
            "no unicast MAC",
        ),
        (
            good.lines()
                .filter(|line| !line.contains("channel"))
                .collect::<Vec<_>>()
                .join("\n"),
            "no channel line",
        ),
        (
            good.replace("(2437 MHz)", "(2412 MHz)"),
            "the channel line is not",
        ),
        (
            good.replace("channel 6 ", "channel 36 "),
            "the channel line is not",
        ),
        (format!("{good}\taddr {BSSID}\n"), "two addr lines"),
        (
            "command failed: No such device (-19)\n".to_owned(),
            "outside the allowlist",
        ),
        ("\u{0}\u{1}garbage\n".to_owned(), "outside the allowlist"),
        (String::new(), "no addr line"),
    ] {
        let error = parse_iw_info(&text, SSID).unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
        assert!(
            !error.contains("02:5e") && !error.contains(INTERFACE),
            "{error}"
        );
    }
}

#[test]
fn an_ap_that_never_settles_refuses_after_the_bounded_wait() {
    let mut remote = first_run();
    remote.answer(IW_PREFIX, vec![Ok(iw(1, "20 MHz", SSID))]);
    let error = apply(&mut remote, &profile()).unwrap_err();
    assert!(error.contains("within 30 s"), "{error}");
    assert!(error.contains("channel 1, the profile's is 6"), "{error}");
    assert_eq!(remote.pauses, SETTLE_ATTEMPTS - 1);
}

#[test]
fn a_failing_ssh_is_an_error_without_the_target() {
    let mut remote = Canned::new(vec![(
        "",
        vec![Err(
            "ssh could not reach the router or was refused (exit 255; BatchMode needs a loaded key)"
                .to_owned(),
        )],
    )]);
    let error = apply(&mut remote, &profile()).unwrap_err();
    assert!(
        error.starts_with("router, reading the staged changes: ssh could not"),
        "{error}"
    );
    assert_eq!(remote.scripts.len(), 1);
}

#[test]
fn values_are_validated_without_being_repeated() {
    for (radio, ap, interface, channel, ssid) in [
        ("radio 9", "lab_ap", INTERFACE, 6, SSID),
        ("radio9", "@wifi-iface[0]", INTERFACE, 6, SSID),
        ("radio9", "lab_ap", "phy7 ap3", 6, SSID),
        ("radio9", "lab_ap", INTERFACE, 6, ""),
        (
            "radio9",
            "lab_ap",
            INTERFACE,
            6,
            "Made Up Lab Net Made Up Lab Net Made Up",
        ),
        ("radio9", "lab_ap", INTERFACE, 6, "Made\nUp"),
    ] {
        let error = Profile::new(radio, ap, interface, on(channel), ssid).unwrap_err();
        assert!(
            !error.contains("Made") && !error.contains("phy7"),
            "{error}"
        );
    }
}

#[test]
fn nothing_secret_is_shown() {
    let profile = profile();
    let applied = apply(&mut first_run(), &profile).unwrap();
    let ssh = crate::ssh::Ssh::new(oer_host_os_process::Parent::test_owner(), TARGET).unwrap();
    let info = parse_iw_info(&iw(6, "20 MHz", SSID), SSID).unwrap();
    let wireless = Wireless::parse(&show_profiled(), SSID).unwrap();
    let shown = [
        format!("{profile:?}"),
        profile.describe(),
        format!("{applied:?}"),
        applied.describe(),
        format!("{ssh:?}"),
        format!("{info:?}"),
        format!("{wireless:?}"),
        plan().unwrap().join("\n"),
    ]
    .join("\n");
    for secret in [
        SSID,
        "Made Up",
        TARGET,
        INTERFACE,
        BSSID,
        "02:5E:C0:DE:F6:D0",
        "5e:c0",
        PASSPHRASE,
    ] {
        assert!(!shown.contains(secret), "{secret}: {shown}");
    }
    assert!(shown.contains("xx:xx:xx:xx:F6:D0"), "{shown}");
}

#[test]
fn shell_quote_rejects_nul_and_preserves_other_words() {
    assert!(quote("nul\0byte").unwrap_err().contains("nul"));
    for value in [
        "",
        "plain",
        "line\nbreak",
        "two words",
        "a'\"b",
        "$(exit 9); #",
        "ä\\b",
    ] {
        let quoted = quote(value).unwrap();
        let words = shlex::split(&quoted).unwrap();
        assert_eq!(words, [value]);
    }
}

#[test]
fn a_40_mhz_profile_takes_its_secondary_below_where_it_may() {
    let wide = station_wpa2_on(
        StationChannel::new(6, RouterFormat::Ht(RouterChannelWidth::Mhz40Below)).unwrap(),
    );
    let set = wide.apply_script().unwrap();
    assert!(
        set.contains("'wireless.radio9.htmode=HT40-'"),
        "{}",
        set.as_str()
    );
    assert!(wide.describe().contains("HT40-"), "{}", wide.describe());
}

/// `iw dev <interface> info`'s filtered lines of a 40 MHz AP on `channel`
/// centred at `centre` MHz.
fn iw40(channel: u8, centre: u32) -> String {
    let frequency = 2407 + 5 * u32::from(channel);
    format!(
        "\taddr {BSSID}\n\tssid {SSID}\n\ttype AP\n\
         \tchannel {channel} ({frequency} MHz), width: 40 MHz, center1: {centre} MHz\n"
    )
}

#[test]
fn iw_names_a_40_mhz_channel_by_its_centre() {
    let info = parse_iw_info(&iw40(13, 2462), SSID).unwrap();
    assert_eq!(
        info.mismatch(
            StationChannel::new(13, RouterFormat::Ht(RouterChannelWidth::Mhz40Below)).unwrap(),
            false
        ),
        None
    );
    // The secondary above, or 20 MHz, is not the profile's HT40-.
    let above = parse_iw_info(&iw40(9, 2462), SSID).unwrap();
    assert!(
        above
            .mismatch(
                StationChannel::new(9, RouterFormat::Ht(RouterChannelWidth::Mhz40Below)).unwrap(),
                false
            )
            .is_some()
    );
    let ht20 = parse_iw_info(&iw(13, "20 MHz", SSID), SSID).unwrap();
    assert!(
        ht20.mismatch(
            StationChannel::new(13, RouterFormat::Ht(RouterChannelWidth::Mhz40Below)).unwrap(),
            false
        )
        .is_some_and(|reason| reason.contains("HT40-"))
    );
    assert_eq!(ht20.mismatch(on(13), false), None);
    // A 40 MHz line without its centre is no width the profile names.
    let unnamed = parse_iw_info(&iw40(13, 2462).replace(", center1: 2462 MHz", ""), SSID).unwrap();
    assert!(matches!(unnamed.on, Tuned::Other(_)));
}

/// What the running program's file says of a profile, by its lines that leave the router.
fn running(extra: &str) -> String {
    format!(
        "ieee80211n=1\nht_coex=0\nht_capab=[SHORT-GI-20]\nnoscan=1\nfound=1\nwpa=2\n\
         wpa_key_mgmt=WPA-PSK\nwpa_pairwise=CCMP\n{extra}"
    )
}

fn answering(answer: Result<String>) -> Canned {
    Canned::new(vec![("", vec![answer])])
}

const fn mixed(overriding: RsnOverriding, transition: PersonalTransition) -> RouterSecurity {
    RouterSecurity::Wpa2AndWpa3 {
        overriding,
        transition,
    }
}

/// OpenWrt has no setting for it: our line goes into the network's own list, one alone, and only where it is asked for.
#[test]
fn a_transition_that_is_over_is_one_line_of_the_network_s_own() {
    let script = |transition| {
        let security = mixed(RsnOverriding::Without, transition);
        let profile = station_of(security, RouterCoexistence::Ignored);
        profile.apply_script().unwrap()
    };
    let line = "add_list 'wireless.lab_ap.hostapd_bss_options=transition_disable=0x01'";
    let over = script(PersonalTransition::Over);
    let clears = over
        .find("uci -q delete wireless.lab_ap.hostapd_bss_options")
        .or_else(|| over.find("uci -q delete 'wireless.lab_ap.hostapd_bss_options'"));
    assert!(clears.unwrap() < over.find(line).unwrap());
    let open = script(PersonalTransition::Open);
    assert!(!open.contains("transition_disable") && open.contains("lab_ap.hostapd_bss_options"));
}

/// The password goes to the program with its identifier and by the shell's input alone, as the key does, and no other way
/// from it to an element is left. The router says the identifier back, and never the password.
#[test]
fn a_password_with_an_identifier_is_a_line_that_no_command_names() {
    let of = |security, passphrase, password_identifier| {
        let station = Station {
            security,
            passphrase,
            password_identifier,
            ..PLAIN
        };
        Profile::station("radio9", "lab_ap", INTERFACE, on(6), &station)
    };
    let named = of(RouterSecurity::Wpa3, "a-made-up-key", Some("one")).unwrap();
    let script = named.apply_script().unwrap();
    let (before, rest) = script.split_once("<<'OER_STATION_WPA2_KEY'\n").unwrap();
    let (batch, behind) = rest.split_once("\nOER_STATION_WPA2_KEY\n").unwrap();
    assert!(before.contains("uci -q delete") && before.contains("lab_ap.hostapd_bss_options"));
    assert!(batch.contains("wireless.lab_ap.hostapd_bss_options=sae_pwe=1\n"));
    assert!(
        batch.contains("sae_password=a-made-up-key|id=one"),
        "{batch}"
    );
    assert!(!before.contains("made-up") && !behind.contains("made-up"));

    let says = |lines: &str| running(lines).replace("wpa_key_mgmt=WPA-PSK\n", "wpa_key_mgmt=SAE\n");
    let held =
        |profile: &Profile, lines: &str| runs(&mut answering(Ok(says(lines))), profile).is_ok();
    let whole = "ieee80211w=2\nsae_pwe=2\nsae_pwe=1\npassword_identifier=one\n";
    assert!(held(&named, whole));
    for lines in [
        "ieee80211w=2\nsae_pwe=1\n",
        "ieee80211w=2\nsae_pwe=1\npassword_identifier=two\n",
        "ieee80211w=2\nsae_pwe=2\npassword_identifier=one\n",
    ] {
        assert!(!held(&named, lines), "{lines}");
    }
    let plain = of(RouterSecurity::Wpa3, "a-made-up-key", None).unwrap();
    assert!(held(&plain, "ieee80211w=2\nsae_pwe=2\n") && !held(&plain, whole));

    for (security, passphrase, identifier) in [
        (PLAIN.security, "a-made-up-key", "one"),
        (RouterSecurity::Wpa3, "a-made-up-key", ""),
        (RouterSecurity::Wpa3, "a-made-up-key", "one|mac=x"),
        (RouterSecurity::Wpa3, "a made-up key", "one"),
        (RouterSecurity::Wpa3, "a-made-up|key", "one"),
    ] {
        assert!(
            of(security, passphrase, Some(identifier)).is_err(),
            "{identifier}"
        );
    }
}

#[test]
fn each_security_has_openwrt_s_words_and_its_own_offers() {
    use ManagementProtection::{Off, Offered, Required};
    let sae = "wpa_key_mgmt=SAE";
    let both = "wpa_key_mgmt=SAE WPA-PSK WPA-PSK-SHA256";
    let protected = "wpa_key_mgmt=WPA-PSK WPA-PSK-SHA256";
    for (security, settings, mgmt, extra) in [
        (
            RouterSecurity::Wpa2(Off),
            ["encryption=psk2+ccmp", "ieee80211w=0", "rsn_override=0"],
            "wpa_key_mgmt=WPA-PSK",
            "",
        ),
        (
            RouterSecurity::Wpa2(Offered),
            ["encryption=psk2+ccmp", "ieee80211w=1", "rsn_override=0"],
            protected,
            "ieee80211w=1\n",
        ),
        (
            RouterSecurity::Wpa2(Required),
            ["encryption=psk2+ccmp", "ieee80211w=2", "rsn_override=0"],
            protected,
            "ieee80211w=2\n",
        ),
        (
            RouterSecurity::Wpa3,
            ["encryption=sae+ccmp", "ieee80211w=2", "rsn_override=0"],
            sae,
            "ieee80211w=2\n",
        ),
        (
            mixed(RsnOverriding::Without, PersonalTransition::Open),
            [
                "encryption=sae-mixed+ccmp",
                "ieee80211w=1",
                "rsn_override=0",
            ],
            both,
            "ieee80211w=1\n",
        ),
        (
            mixed(RsnOverriding::With, PersonalTransition::Open),
            [
                "encryption=sae-mixed+ccmp",
                "ieee80211w=1",
                "rsn_override=1",
            ],
            both,
            "ieee80211w=1\nrsn_override_key_mgmt=SAE\n",
        ),
        (
            mixed(RsnOverriding::Alone, PersonalTransition::Open),
            [
                "encryption=sae-mixed+ccmp",
                "ieee80211w=1",
                "rsn_override=2",
            ],
            protected,
            "ieee80211w=1\nrsn_override_key_mgmt=SAE\n",
        ),
        (
            mixed(RsnOverriding::Without, PersonalTransition::Over),
            [
                "encryption=sae-mixed+ccmp",
                "ieee80211w=1",
                "rsn_override=0",
            ],
            both,
            "ieee80211w=1\ntransition_disable=0x01\n",
        ),
    ] {
        let profile = station_of(security, RouterCoexistence::Ignored);
        let script = profile.apply_script().unwrap();
        for setting in settings {
            assert!(
                script.contains(&format!("wireless.lab_ap.{setting}'")),
                "{setting}"
            );
        }
        let says = running(extra).replace("wpa_key_mgmt=WPA-PSK\n", &format!("{mgmt}\n"));
        assert_eq!(runs(&mut answering(Ok(says.clone())), &profile), Ok(()));
        // The same network is no other profile's, but where they differ in nothing.
        for other in [
            RouterSecurity::Wpa2(Off),
            RouterSecurity::Wpa2(Required),
            RouterSecurity::Wpa3,
            mixed(RsnOverriding::Without, PersonalTransition::Open),
            mixed(RsnOverriding::With, PersonalTransition::Open),
            mixed(RsnOverriding::Alone, PersonalTransition::Open),
            mixed(RsnOverriding::Without, PersonalTransition::Over),
        ] {
            let another = station_of(other, RouterCoexistence::Ignored);
            let held = runs(&mut answering(Ok(says.clone())), &another);
            assert_eq!(held.is_ok(), other == security, "{security:?} {other:?}");
        }
    }
}

#[test]
fn a_network_that_heeds_others_reads_reports_and_asks_for_scans() {
    let heeded =
        |scan_seconds| station_of(PLAIN.security, RouterCoexistence::Heeded { scan_seconds });
    let script = heeded(30).apply_script().unwrap();
    for setting in [
        "uci set wireless.radio9.ht_coex=1",
        "uci set wireless.radio9.noscan=0",
        "uci add_list wireless.radio9.hostapd_options=obss_interval=30",
    ] {
        let quoted = setting.replacen("wireless", "'wireless", 1) + "'";
        assert!(script.contains(&quoted), "{setting}");
    }
    let clears = script.find("uci -q delete").unwrap();
    assert!(
        clears < script.find("add_list").unwrap(),
        "one line of ours"
    );
    let says = running("")
        .replace("ht_coex=0", "ht_coex=1")
        .replace("noscan=1", "noscan=0")
        + "obss_interval=30\n";
    assert_eq!(runs(&mut answering(Ok(says.clone())), &heeded(30)), Ok(()));
    assert!(runs(&mut answering(Ok(says.clone())), &heeded(40)).is_err());
    assert!(runs(&mut answering(Ok(says)), &station_wpa2_profile()).is_err());
    for scan_seconds in [0, 9, 901] {
        let station = Station {
            coexistence: RouterCoexistence::Heeded { scan_seconds },
            ..PLAIN
        };
        assert!(Profile::station("radio9", "lab_ap", INTERFACE, on(6), &station).is_err());
    }
}

/// The set that an HE network demands is written, and the running network is held against it: one of another set, and
/// one whose line is not there, are not the profile's.
#[test]
fn an_he_network_demands_the_set_of_its_profile() {
    use HeBasicSet::{EightStreams, To7, To9, To11};
    let of = |basic| {
        let width = RouterChannelWidth::Mhz20;
        let format = RouterFormat::He { width, basic };
        station_wpa2_on(StationChannel::new(6, format).unwrap())
    };
    let he = running("ieee80211ax=1\n");
    let sets = [(To7, 65532), (To9, 65533), (To11, 65534), (EightStreams, 0)];
    for (basic, number) in sets {
        let line = format!("he_basic_mcs_nss_set={number}");
        let script = of(basic).apply_script().unwrap();
        assert!(
            script.contains(&format!("hostapd_options={line}'")),
            "{line}"
        );
        let says = format!("{he}{line}\n");
        for (other, _) in sets {
            let held = runs(&mut answering(Ok(says.clone())), &of(other));
            assert_eq!(held.is_ok(), other == basic, "{basic:?} {other:?}");
        }
        assert!(runs(&mut answering(Ok(he.clone())), &of(basic)).is_err());
    }
    assert!(
        !station_wpa2_profile()
            .apply_script()
            .unwrap()
            .contains("he_basic")
    );
}

/// What is not one of the lines we ask for is refused, and in no error.
#[test]
fn what_the_router_runs_is_told_without_its_credentials() {
    let profile = station_wpa2_profile();
    let mut remote = answering(Ok(running("")));
    runs(&mut remote, &profile).unwrap();
    assert!(!remote.scripts[0].contains("wpa_passphrase"));
    // Of the line with SAE's password what stands behind the identifier's word is printed, and nothing else.
    let of_the_password = remote.scripts[0]
        .lines()
        .filter(|line| line.contains("sae_password") || line.contains("substr"))
        .collect::<Vec<_>>();
    assert_eq!(
        of_the_password,
        [
            r#"selected && $1=="sae_password" && match($0, /[|]id=[^|]*$/) {print "password_identifier=" substr($0, RSTART+4)}' "/var/run/hostapd-$phy.conf""#
        ]
    );
    for answer in [
        Ok(running(&format!("wpa_passphrase={PASSPHRASE}\n"))),
        Ok(PASSPHRASE.to_owned()),
        Err(PASSPHRASE.to_owned()),
        Ok(running("").replace("found=1\n", "")),
    ] {
        let error = runs(&mut answering(answer), &profile).unwrap_err();
        assert!(!error.contains(PASSPHRASE), "{error}");
    }
}

#[test]
fn a_mode_is_admitted_by_the_stand_file_and_the_radio_before_anything_is_set() {
    let phys = ["legacy", "ht20", "he40"].map(str::to_owned);
    let offers = "HT20\nHT40\nHE20\n";
    let of_both = |format, options: &str, network: &str| {
        let channel = StationChannel::new(6, format).unwrap();
        let mut remote = answering(Ok(format!("{options}\n{network}\n{offers}")));
        let answer = admit(&mut remote, ("radio9", "lab_ap"), channel, &phys);
        for script in &remote.scripts {
            assert!(!script.contains("uci set") && !script.contains("commit"));
        }
        answer
    };
    let admits = |format, options: &str| of_both(format, options, "nobody");
    let ht20 = RouterFormat::Ht(RouterChannelWidth::Mhz20);
    assert_eq!(admits(ht20, "nobody"), Ok(()));
    assert_eq!(admits(RouterFormat::NonHt, "nobody"), Ok(()));
    let refused = |format| admits(format, "nobody").unwrap_err();
    assert!(refused(RouterFormat::Ht(RouterChannelWidth::Mhz40Above)).contains("`ht40`"));
    assert!(refused(he(RouterChannelWidth::Mhz40Above)).contains("offer HE40"));
    // A line that a cut run of ours left is no reason to refuse the next one.
    assert_eq!(admits(ht20, "us"), Ok(()));
    assert!(admits(ht20, "another").unwrap_err().contains("not ours"));
    assert!(admits(ht20, "").is_err());
    // The same of the network's own lines.
    assert_eq!(of_both(ht20, "nobody", "us"), Ok(()));
    let refused = of_both(ht20, "us", "another").unwrap_err();
    assert!(refused.contains("lab_ap.hostapd_bss_options"), "{refused}");
}

#[test]
fn the_end_state_takes_our_line_away_and_leaves_another_s() {
    let script = park_script("radio9", "lab_ap").unwrap().replace('\'', "");
    for option in ["radio9.hostapd_options", "lab_ap.hostapd_bss_options"] {
        let asks = script
            .find(&format!("uci -q get wireless.{option}"))
            .unwrap();
        let takes = format!("if test \"$whose\" = us; then uci delete wireless.{option}; fi");
        assert!(asks < script.find(&takes).unwrap(), "{option}");
    }
    let off = script.find("lab_ap.disabled=1").unwrap();
    assert!(off < script.find("uci commit wireless").unwrap());
}

#[test]
fn an_access_point_is_stopped_once_its_interface_is_gone() {
    let mut remote = Canned::new(vec![
        ("wifi down", vec![Ok(String::new())]),
        (
            "if iw dev",
            vec![Ok("there\n".to_owned()), Ok("gone\n".to_owned())],
        ),
    ]);
    stop(&mut remote, "radio9", INTERFACE).unwrap();
    assert_eq!(remote.pauses, 1);
    remote.answer("if iw dev", vec![Ok("there\n".to_owned())]);
    assert!(stop(&mut remote, "radio9", INTERFACE).is_err());
}

/// Its interface goes down and nothing of OpenWrt's is asked, which would tell the stations.
#[test]
fn an_access_point_vanishes_without_its_program() {
    let vanishes = |answer: &str| {
        let mut remote = Canned::new(vec![("ip link set", vec![Ok(answer.to_owned())])]);
        let done = vanish(&mut remote, INTERFACE);
        assert!(!remote.scripts.iter().any(|script| script.contains("wifi")));
        done
    };
    assert_eq!(vanishes("gone\n"), Ok(()));
    assert!(vanishes("there\n").is_err());
}

#[test]
fn an_access_point_starts_as_it_was_applied_and_not_out_of_nothing() {
    let answers = |applied: &str, info: Vec<Result<String>>| {
        Canned::new(vec![
            ("echo", vec![Ok(applied.to_owned())]),
            ("wifi up", vec![Ok(String::new())]),
            (IW_PREFIX, info),
        ])
    };
    let starts = |remote: &mut Canned| start(remote, "radio9", "lab_ap", INTERFACE);
    let not_yet = || Err("no such device".to_owned());
    let mut remote = answers("0 6\n", vec![not_yet(), Ok(iw(6, "20 MHz", SSID))]);
    starts(&mut remote).unwrap();
    assert_eq!(remote.pauses, 1);
    assert!(starts(&mut answers("0 6\n", vec![Ok(iw(11, "20 MHz", SSID))])).is_err());
    // Parked, or never applied.
    for applied in ["1 6\n", " 6\n"] {
        let mut remote = answers(applied, vec![not_yet()]);
        assert!(starts(&mut remote).is_err());
        assert!(
            !remote
                .scripts
                .iter()
                .any(|script| script.starts_with("wifi up"))
        );
    }
}

/// It found others before it came up, or a station told it of some: that is what it was asked for.
#[test]
fn a_network_that_heeds_others_may_be_narrow_and_one_that_ignores_them_may_not() {
    let wide = StationChannel::new(13, RouterFormat::Ht(RouterChannelWidth::Mhz40Below)).unwrap();
    let narrow = parse_iw_info(&iw(13, "20 MHz", SSID), SSID).unwrap();
    assert_eq!(narrow.mismatch(wide, true), None);
    assert!(narrow.mismatch(wide, false).is_some());
    let elsewhere = parse_iw_info(&iw(6, "20 MHz", SSID), SSID).unwrap();
    assert!(elsewhere.mismatch(wide, true).is_some());
}

/// The network of which the made-up router tells.
fn told_network() -> RouterToldNetwork {
    RouterToldNetwork {
        ssid: "made-up-guest".to_owned(),
        passphrase: "another made-up key".to_owned(),
        security: RouterSecurity::Wpa3,
    }
}

fn telling() -> Profile {
    station_wpa2_on(StationChannel::new(6, he(RouterChannelWidth::Mhz20)).unwrap())
        .telling(&told_network())
        .unwrap()
}

/// Each profile takes a cut run's told network away before it makes its own, and no command names its key.
#[test]
fn a_told_network_is_a_section_of_ours_and_goes_by_each_profile_and_by_the_end() {
    let away = "uci delete wireless.oer_told;";
    let plain = station_wpa2_profile();
    let plain = plain.apply_script().unwrap();
    assert!(plain.contains(away) && !plain.contains("oer_told=wifi-iface"));
    assert!(!plain.contains("mbssid=1"));

    let telling = telling();
    let script = telling.apply_script().unwrap();
    let (before, rest) = script.split_once("<<'OER_STATION_WPA2_KEY'\n").unwrap();
    let (batch, behind) = rest.split_once("\nOER_STATION_WPA2_KEY\n").unwrap();
    assert!(before.contains(away));
    assert!(batch.contains("set wireless.oer_told=wifi-iface\n"));
    assert!(batch.contains("another made-up key"));
    assert!(!before.contains("another") && !behind.contains("another"));
    for setting in [
        "radio9.mbssid=1",
        "oer_told.device=radio9",
        "oer_told.ssid=made-up-guest",
        "oer_told.encryption=sae+ccmp",
        "oer_told.ieee80211w=2",
        "oer_told.disabled=0",
    ] {
        let at = behind.find(&format!("uci set wireless.{setting}"));
        let at = at.or_else(|| behind.find(&format!("uci set 'wireless.{setting}'")));
        assert!(at.unwrap() < behind.find("uci commit wireless").unwrap());
    }

    let end = park_script("radio9", "lab_ap").unwrap();
    assert!(end.find(away).unwrap() < end.find("uci commit wireless").unwrap());
    assert!(end.contains("wireless.radio9.mbssid"));
}

#[test]
fn a_network_without_he_tells_of_none() {
    assert!(station_wpa2_profile().telling(&told_network()).is_err());
    let he = || station_wpa2_on(StationChannel::new(6, he(RouterChannelWidth::Mhz20)).unwrap());
    let named = |ssid: &str, passphrase: &str| {
        let network = RouterToldNetwork {
            ssid: ssid.to_owned(),
            passphrase: passphrase.to_owned(),
            ..told_network()
        };
        he().telling(&network).is_ok()
    };
    assert!(named("another", "long enough"));
    assert!(!named(SSID, "long enough") && !named("another", "short") && !named("", "long enough"));
}

#[test]
fn the_told_network_is_held_against_what_runs() {
    let applied = Applied {
        bssid: Mac::parse("02:5e:c0:de:f6:d0").unwrap(),
        channel: on(6).channel(),
        country: PLACEHOLDER,
    };
    let held = |answer: &str| {
        let mut remote = Canned::new(vec![("set +x", vec![Ok(answer.to_owned())])]);
        tells(&mut remote, &telling(), &applied)
    };
    let whole = "mbssid=1\nieee80211w=2\nwpa_key_mgmt=SAE\naddr=02:5e:c0:de:f6:d1\n";
    assert_eq!(held(whole), Ok(()));
    for (from, to) in [
        ("mbssid=1", "mbssid=0"),
        ("ieee80211w=2", "ieee80211w=1"),
        ("=SAE", "=WPA-PSK"),
        ("SAE\n", "SAE\nrsn_override_key_mgmt=SAE\n"),
        ("f6:d1", "f6:d3"),
        ("addr=02:5e:c0:de:f6:d1\n", ""),
    ] {
        assert!(held(&whole.replace(from, to)).is_err(), "{to}");
    }
    // A profile that tells of none asks nothing.
    let mut nobody = Canned::new(Vec::new());
    assert_eq!(
        tells(&mut nobody, &station_wpa2_profile(), &applied),
        Ok(())
    );
}

#[test]
fn a_told_network_has_ended_once_its_interface_is_gone() {
    let mut remote = Canned::new(vec![
        ("set -e\ntest", vec![Ok(String::new())]),
        (
            "if iw dev oer-told",
            vec![Ok("there\n".to_owned()), Ok("gone\n".to_owned())],
        ),
    ]);
    end_told(&mut remote).unwrap();
    assert_eq!(remote.pauses, 1);
}
