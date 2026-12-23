# Examples

Applications on the application entry `oer`: each names the capabilities it
uses as features of `oer` and no chip. The image pipeline selects the
board's chip, builds the image for it and links it with the chip's staged
boot (ROM → ESP-IDF bootloader → flash bootstrap → stage two in PSRAM on the
ESP32-S31).

- `formatted-text`: an application whose own task formats text with
  `core::fmt`, unwraps and calls through a trait object, its stack's size
  declared. CI builds it: its interrupt stacks and its other tasks are proven
  all the same.
