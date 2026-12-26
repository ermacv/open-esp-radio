use crate::flash::Words;
use oer_protocols_host_link_line::text;

#[test]
fn the_boot_line_s_word_names_what_the_take_did_with_what_it_found() {
    assert_eq!(Words::Equal.start(), text!("kept"));
    assert_eq!(Words::Differs.start(), text!("set-up"));
}
