# What a HIL image tells besides

`oer-protocols-hil-protocol` is the evidence of a boot, which every image under a hardware test
gives its host: the reset (`ResetReason`, with the chip's own code of each hart), where each hart
stood, how the start before this one ended (`End`) and how many came in a row. The host asks it by
`GetBootStatus` and is told a `BootEvidence`. And how deep each hart's stacks were written since
the start: asked by `GetStackDepths`, told as `StackDepths`. And which interrupts came though the image
serves none of them: asked by `GetUnservedLines`, told as `UnservedLines`. And which addresses of
the image's code lay on the interrupt stack of the exception that ended the last start: asked by
`GetCrashStack`, told as `CrashStack`.

Everything else that crosses between an image and its scenario is the
[host link](../../host-link/wire/README.md): the frames, the requests and their answers, who the
image is and which keys it serves. A service's messages lie with the service.

```console
cargo test -p oer-protocols-hil-protocol
```
