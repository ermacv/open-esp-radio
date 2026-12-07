use oer_tools_analysis_blobray_application::parameter_origins::{Leaf, Origin, Stop};

#[test]
fn an_origin_reads_from_its_value_out_through_its_chain() {
    assert_eq!(
        super::human(&Origin::Value {
            value: Leaf::Constant { value: 7 },
            chain: Vec::new(),
        }),
        "0x7"
    );
    assert_eq!(
        super::human(&Origin::Unknown {
            chain: Vec::new(),
            stop: Stop::NoCaller,
        }),
        "stop: no caller"
    );
}
