# Examples

How one comes onto a board: [the first page](../README.md#a-first-program-on-a-board).

Applications on [`oer`](../oer/README.md): each names the capabilities it
uses as features of `oer`, and its chip in one module, its start (`start.rs`). The image
pipeline selects the
board's chip, builds the image for it and links it with the chip's staged
boot (ROM → ESP-IDF bootloader → flash bootstrap → stage two in PSRAM on the
ESP32-S31).

- `formatted-text`: an application whose own task formats text with
  `core::fmt` and calls through a trait object, its stack's size declared. CI
  builds it: its interrupt stacks and its other tasks are proven all the same.
- `log`: an application whose task says a line of its log once a second. The text of the line
  stays in the ELF; `cargo fw monitor log` shows it by the image's `texts.json`.
