# Examples

Applications on [`oer`](../oer/README.md): each names the capabilities it
uses as features of `oer`, and its chip in one module, its start (`start.rs`). The image
pipeline selects the
board's chip, builds the image for it and links it with the chip's staged
boot (ROM → ESP-IDF bootloader → flash bootstrap → stage two in PSRAM on the
ESP32-S31).

- `formatted-text`: an application whose own task formats text with
  `core::fmt` and calls through a trait object, its stack's size declared. CI
  builds it: its interrupt stacks and its other tasks are proven all the same.
