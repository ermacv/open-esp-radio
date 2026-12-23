//! The default handler of an interrupt line no image entry binds. The vector
//! tables name it by its symbol; inside a constant's block it has no name in
//! the code.

const _: () = {
    #[unsafe(no_mangle)]
    #[expect(
        clippy::panic,
        reason = "fail-stop: an interrupt without a handler is an image defect; the panic handler records it"
    )]
    extern "C" fn oer_unhandled_interrupt() -> ! {
        panic!("unhandled interrupt");
    }
};
