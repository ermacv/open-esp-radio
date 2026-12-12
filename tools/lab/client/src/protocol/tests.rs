use super::*;

fn round_trip(frame: &Frame) -> Frame {
    let mut wire = Vec::new();
    frame.write(&mut wire).unwrap();
    let mut input = wire.as_slice();
    let read = Frame::read(&mut input).unwrap().unwrap();
    assert!(Frame::read(&mut input).unwrap().is_none());
    read
}

#[test]
fn messages_and_data_cross_the_wire_unchanged() {
    let message = Frame::message(&Request::Hello {
        protocol: PROTOCOL,
        client: "test".to_owned(),
        run: None,
    })
    .unwrap();
    assert_eq!(round_trip(&message), message);
    let data = Frame::Data {
        operation: u64::MAX,
        bytes: b"console".to_vec(),
    };
    assert_eq!(round_trip(&data), data);
}

#[test]
fn a_frame_beyond_the_limit_is_neither_sent_nor_read() {
    let large = Frame::Data {
        operation: 1,
        bytes: vec![0; MAX_FRAME],
    };
    assert!(large.write(&mut Vec::new()).is_err());
    let mut wire = u32::try_from(MAX_FRAME + 1).unwrap().to_be_bytes().to_vec();
    wire.push(0);
    assert_eq!(
        Frame::read(&mut wire.as_slice()).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn a_truncated_or_unknown_frame_is_an_error() {
    let mut wire = Vec::new();
    Frame::Message(b"{}".to_vec()).write(&mut wire).unwrap();
    wire.pop();
    assert!(Frame::read(&mut wire.as_slice()).is_err());
    let unknown = [0, 0, 0, 1, 9];
    assert!(Frame::read(&mut unknown.as_slice()).is_err());
    let short_data = [0, 0, 0, 3, DATA, 0, 0];
    assert!(Frame::read(&mut short_data.as_slice()).is_err());
}

#[test]
fn a_flash_names_no_way_to_the_board() {
    let operation = Operation::Flash {
        board: "s31-a".to_owned(),
        bundle: "/bundles/probe".to_owned(),
        image: ImageIdentity {
            name: "probe".to_owned(),
            sha256: "4c1b".to_owned(),
            commit: None,
            dirty: None,
            origin: "test".to_owned(),
        },
        owner: "ann".to_owned(),
        skip_carried: true,
    };
    let mut json = serde_json::to_value(&operation).unwrap();
    assert_eq!(json["operation"], "flash");
    assert!(json.get("via").is_none(), "{json}");
    assert_eq!(
        serde_json::from_value::<Operation>(json.clone()).unwrap(),
        operation
    );
    // The request of protocol 5 named its way: it is no request of this one.
    json["via"] = serde_json::json!("usb");
    assert!(serde_json::from_value::<Operation>(json).is_err());
}

#[test]
fn a_flash_into_console_crosses_the_wire_as_its_own_operation() {
    let operation = Operation::FlashConsole {
        board: "s31-a".to_owned(),
        bundle: "/bundles/probe".to_owned(),
        image: ImageIdentity {
            name: "esp32s31-beacon-stamp".to_owned(),
            sha256: "4c1b".to_owned(),
            commit: Some("2583c01c7".to_owned()),
            dirty: Some(false),
            origin: "test".to_owned(),
        },
        owner: "claude-wt11".to_owned(),
    };
    let json = serde_json::to_value(&operation).unwrap();
    assert_eq!(json["operation"], "flash-console");
    assert_eq!(
        serde_json::from_value::<Operation>(json).unwrap(),
        operation
    );
}

/// The hello and its answers keep their bytes across every protocol
/// version: a client and a service of different versions read each
/// other's first exchange, whatever else changed.
#[test]
fn the_hello_and_its_answers_keep_their_bytes() {
    let json = |value: &dyn erased::Json| value.json();
    assert_eq!(
        json(&Request::Hello {
            protocol: 8,
            client: "cargo stand queue".to_owned(),
            run: Some("0123456789abcdef".to_owned()),
        }),
        r#"{"request":"hello","protocol":8,"client":"cargo stand queue","run":"0123456789abcdef"}"#
    );
    assert_eq!(
        json(&Request::Hello {
            protocol: 8,
            client: "hil radio-pair".to_owned(),
            run: None,
        }),
        r#"{"request":"hello","protocol":8,"client":"hil radio-pair","run":null}"#
    );
    assert_eq!(json(&Reply::Retiring), r#"{"reply":"retiring"}"#);
    assert_eq!(
        json(&Reply::Busy {
            protocol: 8,
            run: "0123456789abcdef".to_owned(),
            holder: "architect".to_owned(),
        }),
        r#"{"reply":"busy","protocol":8,"run":"0123456789abcdef","holder":"architect"}"#
    );
    assert_eq!(
        json(&Reply::Refused {
            reason: "no".to_owned()
        }),
        r#"{"reply":"refused","reason":"no"}"#
    );
    // And they read back from those bytes.
    let busy: Reply =
        serde_json::from_str(r#"{"reply":"busy","protocol":9,"run":"r","holder":"h"}"#).unwrap();
    assert!(matches!(busy, Reply::Busy { protocol: 9, .. }));
}

mod erased {
    /// A value's JSON text.
    pub(super) trait Json {
        fn json(&self) -> String;
    }

    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> String {
            serde_json::to_string(self).unwrap()
        }
    }
}
