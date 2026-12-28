# Where a value lies

`oer-portable-memory-placement` gives a value its place and says who may enter it there: a static's
memory given once (`Place`), a cell lent to one holder at a time (`ClaimCell`), a value written once
(`OnceValue`), memory that the boot zeroes (`zeroed`) or that a reset leaves (`retained`), a borrow whose
type says that no cache stands before its value (`Uncached`), and a local that pins what is made in it
(`pinned!`). Each says its contract at its type; what their `unsafe` argues
from is in [docs/unsafe.md](../../../docs/unsafe.md).

## A future is awaited where it was made

`pinned!(name = value);` lays the value in a local and gives its pin. What it is for is a future: a
machine that stays where it is made and is not moved again.

**A future of 128 octets and more is awaited through `pinned!`**:

```rust
pinned!(series = rounds(parts, timer));
series.await
```

| Form | What it costs |
|---|---|
| `pinned!(x = f()); x.await` | what the future captured |
| `f().await` | the whole future copied into its place, wherever `f` is a call of its own |
| `core::pin::pin!(f())` | the same, since Rust 1.99; a lint refuses it |

Whether `f` is a call of its own the optimizer decides, by its size and by the code around it. So a bare
`.await` may copy nothing today and thousands of octets behind the next change. A small future costs as
little either way and needs no pin.

No lint finds a bare `.await` of a large future: the image's report of copies does
(`runtime-copies.txt`, by the line that awaits; [the image's checks](../../../build/image/checks/README.md)).

```console
cargo test -p oer-portable-memory-placement
```
