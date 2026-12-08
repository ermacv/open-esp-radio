//! Each form of a taken address, each mechanism of an indirect call and
//! each refused cast, once. A small function a crate does not use is
//! generated where it is used, so each is kept out of line.
#![no_std]

#[inline(never)]
pub fn plain(value: &u32) -> u32 {
    *value
}

/// # Safety
/// None: the fixture's `unsafe` is the class's subject.
#[inline(never)]
pub unsafe fn unsafe_one(value: &u32) -> u32 {
    *value
}

#[inline(never)]
pub extern "C" fn c_abi(value: u32) -> u32 {
    value
}

#[inline(never)]
pub fn reify() -> fn(&u32) -> u32 {
    plain
}

#[inline(never)]
pub fn reify_unsafe() -> unsafe fn(&'static u32) -> u32 {
    unsafe_one
}

#[inline(never)]
pub fn reify_c() -> extern "C" fn(u32) -> u32 {
    c_abi
}

#[inline(never)]
pub fn coerce_unsafe(function: fn(&u32) -> u32) -> unsafe fn(&u32) -> u32 {
    function
}

#[inline(never)]
pub fn closure() -> fn(u32) -> u32 {
    |value| value.wrapping_add(1)
}

#[inline(never)]
pub fn call_pointer(function: fn(&u32) -> u32, value: &u32) -> u32 {
    function(value)
}

#[inline(never)]
pub fn call_unsafe_pointer(function: unsafe fn(&'static u32) -> u32) -> u32 {
    // SAFETY: the fixture's functions read their argument.
    unsafe { function(&7) }
}

pub trait Speak {
    fn speak(&self) -> u32;
}

pub struct Quiet(pub u32);

impl Speak for Quiet {
    fn speak(&self) -> u32 {
        self.0
    }
}

pub struct Loud(pub u32);

impl Speak for Loud {
    fn speak(&self) -> u32 {
        self.0.wrapping_mul(2)
    }
}

impl Drop for Loud {
    fn drop(&mut self) {
        // SAFETY: the place is this value's own.
        unsafe { core::ptr::write_volatile(&mut self.0, 0) }
    }
}

#[inline(never)]
pub fn unsize(value: &Loud) -> &dyn Speak {
    value
}

#[inline(never)]
pub fn call_virtual(object: &dyn Speak) -> u32 {
    object.speak()
}

/// # Safety
/// `object` is a valid trait object to drop.
#[inline(never)]
pub unsafe fn drop_object(object: *mut dyn Speak) {
    // SAFETY: the caller's.
    unsafe { core::ptr::drop_in_place(object) }
}

pub static TABLE: [fn(&u32) -> u32; 1] = [plain];

pub static OBJECT: &(dyn Speak + Sync) = &Quiet(3);

#[inline(never)]
pub fn constant() -> &'static [extern "C" fn(u32) -> u32] {
    const TABLE: &[extern "C" fn(u32) -> u32] = &[c_abi];
    TABLE
}

#[inline(never)]
pub fn erase(pointer: *const fn()) -> *const u8 {
    pointer.cast()
}

#[inline(never)]
pub fn first(table: *mut [fn(&u32) -> u32]) -> *mut fn(&u32) -> u32 {
    table.cast()
}

#[inline(never)]
pub fn forge_cast(pointer: *const usize) -> *const fn() {
    pointer.cast()
}

#[inline(never)]
pub fn forge_transmute(address: usize) -> fn() {
    // SAFETY: none; the fixture's transmute is the refusal's subject.
    unsafe { core::mem::transmute(address) }
}

#[inline(never)]
pub fn same_class(function: fn(&'static u32) -> u32) -> fn(&u32) -> u32 {
    // SAFETY: the same signature but for a lifetime.
    unsafe { core::mem::transmute(function) }
}

#[inline(never)]
pub fn retype_transmute(function: fn(u32)) -> fn(u64) {
    // SAFETY: none; the fixture's transmute is the retyping's subject.
    unsafe { core::mem::transmute(function) }
}

#[inline(never)]
pub fn retype_cast(table: *const fn(u32)) -> *const fn(u64) {
    table.cast()
}

pub union Pun {
    pub narrow: fn(u32),
    pub wide: fn(u64),
}

#[inline(never)]
pub fn pun(function: fn(u32)) -> fn(u64) {
    // SAFETY: none; the fixture's union is the refusal's subject.
    unsafe { Pun { narrow: function }.wide }
}

/// An async closure: a type whose kind the pinned public API cannot lower.
#[inline(never)]
pub fn async_closure(function: fn(u32)) {
    let closure = async move || {
        function(1);
    };
    core::hint::black_box(closure);
}

#[inline(never)]
pub fn calls_direct() -> u32 {
    plain(&3)
}

/// `core`'s generic body, generated here through its pointer: its MIR keeps
/// the UB checks' precondition call, a callee with a body no crate
/// generates.
#[inline(never)]
pub fn raw_parts() -> unsafe fn(*const u32, usize) -> &'static [u32] {
    core::slice::from_raw_parts::<u32>
}

unsafe extern "C" {
    fn external(value: u32) -> u32;
}

#[inline(never)]
pub fn calls_external() -> u32 {
    // SAFETY: the fixture is compiled, never run.
    unsafe { external(1) }
}

#[inline(never)]
pub fn wrapped(value: Option<u32>) -> Option<Option<u32>> {
    value.map(Some)
}
