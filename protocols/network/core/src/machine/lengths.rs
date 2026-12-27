//! The longest data whose headers still count it.

use super::DatagramSize;

#[test]
fn data_fits_while_its_ipv4_total_length_does() {
    // RFC 791, 3.1: a total length of 65 535, with twenty octets of header,
    // and eight of UDP's.
    let most = DatagramSize::new(65_507).map(DatagramSize::octets);
    assert_eq!(most, Some(65_507));
    assert_eq!(DatagramSize::new(65_508), None);
    assert_eq!(DatagramSize::new(65_536), None);
    let none = DatagramSize::new(0).map(DatagramSize::octets);
    assert_eq!(none, Some(0));
}
