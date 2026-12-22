use super::*;

#[test]
fn a_station_profile_without_a_width_is_twenty_megahertz() {
    let older = r#"{"router":"apply-station-profile","ssid":"s","passphrase":"p","channel":13}"#;
    let operation: RouterOperation = serde_json::from_str(older).unwrap();
    assert!(matches!(
        operation,
        RouterOperation::ApplyStationProfile {
            width: RouterChannelWidth::Ht20,
            ..
        }
    ));
}

#[test]
fn the_he20_station_profile_is_its_own_width() {
    let text = r#"{"router":"apply-station-profile","ssid":"s","passphrase":"p","channel":6,"width":"he20"}"#;
    let operation: RouterOperation = serde_json::from_str(text).unwrap();
    assert!(matches!(
        operation,
        RouterOperation::ApplyStationProfile {
            width: RouterChannelWidth::He20,
            ..
        }
    ));
    assert!(
        serde_json::to_string(&operation)
            .unwrap()
            .contains(r#""width":"he20""#)
    );
}

#[test]
fn a_station_link_names_its_station() {
    let operation = RouterOperation::StationLink {
        mac: "02:00:00:00:00:01".to_owned(),
    };
    let text = serde_json::to_string(&operation).unwrap();
    assert_eq!(
        text,
        r#"{"router":"station-link","mac":"02:00:00:00:00:01"}"#
    );
    assert_eq!(
        serde_json::from_str::<RouterOperation>(&text).unwrap(),
        operation
    );
}

#[test]
fn an_airtime_limit_names_its_category_and_both_limits() {
    let operation = RouterOperation::SetAirtimeLimit {
        ac: RouterAccessCategory::Be,
        low_us: 5000,
        high_us: 18000,
        station: None,
    };
    let text = serde_json::to_string(&operation).unwrap();
    assert_eq!(
        text,
        r#"{"router":"set-airtime-limit","ac":"be","low_us":5000,"high_us":18000}"#
    );
    assert_eq!(
        serde_json::from_str::<RouterOperation>(&text).unwrap(),
        operation
    );
    let read: RouterOperation = serde_json::from_str(r#"{"router":"airtime-limits"}"#).unwrap();
    assert_eq!(read, RouterOperation::AirtimeLimits { mac: None });
    assert!(
        serde_json::from_str::<RouterOperation>(
            r#"{"router":"set-airtime-limit","ac":"be","low_us":5000}"#
        )
        .is_err()
    );
}
