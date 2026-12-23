use super::{TAG_LEN, VlanTag};
use oer_protocols_ieee802_wire::EtherType;

#[test]
fn a_vlan_tag_reads_its_priority_and_inner_type() {
    // PCP 5, DEI 0, VID 0x123; inner IPv6.
    let tag = [0xa1, 0x23, 0x86, 0xdd, 0x60];
    let (parsed, rest) = VlanTag::parse(&tag).unwrap();
    assert_eq!(parsed.tci.pcp(), 5);
    assert!(!parsed.tci.dei());
    assert_eq!(parsed.tci.vid(), 0x123);
    assert_eq!(parsed.ether_type, EtherType::IPV6);
    assert_eq!(rest, &[0x60]);
    assert!(VlanTag::parse(&tag[..TAG_LEN - 1]).is_err());
}
