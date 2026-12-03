use super::*;
use oer_tools_lab_records::readiness::ROUTER;

#[test]
fn the_whole_stand_holds_every_resource_and_a_board_claim_its_board() {
    let stand = vec!["board:x".to_owned(), ROUTER.to_owned()];
    assert_eq!(held(&[Claim::stand()], &stand), vec!["board:x", ROUTER]);
    assert_eq!(held(&[Claim::board("x")], &stand), vec!["board:x"]);
    assert!(held(&[Claim::board("y")], &stand).is_empty());
}

#[test]
fn the_air_a_range_and_the_whole_stand_use_the_air() {
    assert!(uses_air(&[Claim::shared(AIR)]));
    assert!(uses_air(&[Claim::stand()]));
    assert!(!uses_air(&[Claim::board("x")]));
    assert!(uses_air(&[Claim::shared(
        "spectrum:2400000-2483500:tolerant:normal"
    )]));
}
