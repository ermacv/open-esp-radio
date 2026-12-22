
#![no_std]
pub struct Payload<T> {
    pub value: T,
    pub tag: u16,
}

#[inline(never)]
pub fn consume(payload: &mut Payload<u32>, extra: Option<&u8>) -> u32 {
    payload.tag = payload.tag.wrapping_add(1);
    payload.value + extra.map_or(0, |extra| u32::from(*extra))
}
