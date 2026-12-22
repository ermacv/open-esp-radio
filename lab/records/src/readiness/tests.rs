use super::*;

#[test]
fn only_a_resource_in_recovery_or_unconfirmed_may_radiate() {
    assert!(Readiness::Ready { generation: 1 }.emission_known());
    assert!(
        Readiness::InUse {
            lease: 1,
            generation: 1
        }
        .emission_known()
    );
    assert!(
        !Readiness::Recovering {
            lease: None,
            generation: 1
        }
        .emission_known()
    );
    let unavailable = |emission| Readiness::Unavailable {
        reason: String::new(),
        emission,
        generation: 1,
    };
    assert!(unavailable(Emission::Quiet).emission_known());
    assert!(!unavailable(Emission::Unknown).emission_known());
}
