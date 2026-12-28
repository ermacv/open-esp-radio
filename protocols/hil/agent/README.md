# HIL agent

`oer-protocols-hil-agent` holds what an image under a hardware test needs on any chip besides the
[device's half of the host link](../../host-link/device/README.md): the evidence of its boot, and
the line to its worker. The [chip's agent](../../../hil/agent/README.md) mounts both. Host tests
exercise the same compiled code the firmware links.

| Module | |
| --- | --- |
| `evidence` | `Evidence` is the service of the boot's [evidence](../protocol/README.md), which the image's `Boot` observes. `Beside<R>` serves it beside the services `R`, and `Observers` has what observes for both |
| `image_keys!` | An image's key set: what every program over the link serves, the evidence, and the services the image mounts |
| `line` | `Line`: the asking end of an `oer-portable-memory-hand-over` exchange, in the commanding value that the link lends by reference, for an image whose radio lies on another level. The answer of a call that was let go is taken first and dropped, so no call takes another's. A question that the worker lets go ends its call by `LetGo` |
| `lent` | The same for an answer that is long: it lies in one static place, whose handle goes with the question, blank, and comes back with the answer. A blank place cannot be read, so neither its first value nor an earlier answer is ever taken for one. The place comes back also with a question that the worker lets go |

```console
cargo test -p oer-protocols-hil-agent
```
