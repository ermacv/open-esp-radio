//! MEASURE: the receiver's TSFs beside its system timer, and the slow clock's word.

use oer_hil_host_harness::{Cx, Failure};
use oer_hil_services_radio_pair::{TsfIs, TsfRead};

use crate::first_frame::{fresh_receiver, fresh_sender, stop_receiver};
use crate::{RECEIVER, STEP, keep};

pub(crate) fn tsf(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let sender = fresh_sender(cx, None)?;
    let _receiver = fresh_receiver(cx, sender)?;
    let mut table = Vec::new();
    let mut read = |cx: &mut Cx<'_>, request| -> Result<(), Failure> {
        let TsfIs::Read {
            before,
            access_point,
            between,
            station,
            after,
            period,
            updates,
            rate,
        } = cx.device(RECEIVER)?.call(request, STEP)?
        else {
            return Err(Failure::Fail("the TSF is refused".into()));
        };
        println!(
            "tsf period {period} updates {updates} rate {rate} at {before}: access point {}..{}, station {}..{}",
            before.wrapping_sub(access_point).cast_signed(),
            between.wrapping_sub(access_point).cast_signed(),
            between.wrapping_sub(station).cast_signed(),
            after.wrapping_sub(station).cast_signed(),
        );
        table.push([
            before,
            access_point,
            between,
            station,
            after,
            period.into(),
            updates.into(),
            rate.into(),
        ]);
        Ok(())
    };
    read(cx, TsfRead::Start)?;
    for _ in 0..3 {
        read(cx, TsfRead::Read)?;
    }
    for _ in 0..5 {
        std::thread::sleep(std::time::Duration::from_secs(2));
        read(cx, TsfRead::Read)?;
    }
    keep(cx, RECEIVER, "tsf", &table);
    stop_receiver(cx)
}
