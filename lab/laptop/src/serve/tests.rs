use super::*;

#[test]
fn a_line_of_another_interface_says_nothing_of_ours() {
    assert!(says("wlan0: AP-ENABLED ", "wlan0", "AP-ENABLED"));
    assert!(says(
        "wlan0: AP-STA-CONNECTED 02:00:00:00:00:01",
        "wlan0",
        "AP-STA-CONNECTED"
    ));
    for line in ["wlan01: AP-ENABLED", "AP-ENABLED", "wlan0: AP-DISABLED"] {
        assert!(!says(line, "wlan0", "AP-ENABLED"), "{line}");
    }
}
