//! The default handler of an interrupt line no image entry binds. The vector
//! tables name it by its symbol; inside a constant's block it has no name in
//! the code.

const _: () = {
    // The export is sound: the vector table's script names this symbol for a
    // line no entry binds, with the C ABI and no argument, and it never
    // returns.
    #[unsafe(no_mangle)]
    #[expect(
        clippy::panic,
        reason = "fail-stop: an interrupt without a handler is an image defect; the panic handler records it"
    )]
    extern "C" fn oer_unhandled_interrupt() -> ! {
        panic!("unhandled interrupt");
    }
};
