use super::*;

/// The shortest request: nothing of a list, of an end or of an address on the web.
const WHOLE: [u8; 7] = [10, 7, 0x5a, 0, 0, 0, 1];

#[test]
fn a_request_is_refused_by_its_own_number() {
    let longer = [10, 7, 1, 0x1d, 0x34, 0x12, 255, 4, 10, 0, 0, 9];
    for request in [WHOLE.as_slice(), &longer] {
        let token = transition_request(request).unwrap();
        assert_eq!(transition_refusal(token), [10, 8, request[2], 7, 0]);
    }
}

/// A query and an answer are no request, nor is the category that is never protected; zero is no number of one.
#[test]
fn what_is_no_whole_request_is_none() {
    for length in 0..WHOLE.len() {
        assert_eq!(transition_request(&WHOLE[..length]), None, "{length}");
    }
    for (at, octet) in [(0, 11), (0, 0), (1, 6), (1, 8), (2, 0)] {
        let mut other = WHOLE;
        other[at] = octet;
        assert_eq!(transition_request(&other), None, "{other:?}");
    }
}
