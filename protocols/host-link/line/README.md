# A line of a program's log

`oer-protocols-host-link-line` says what a line is on both sides of
[the frame](../wire/README.md): on the device a number and the values, on the host the text that
the number's description makes of them. **Nobody uses it yet**; what programs print goes by
`oer-portable-records-diagnostics`.

## On the device

`Line` is the number of its text and up to 43 octets of values, 48 octets in all, and it is what
an entry of a lane holds of it. Nothing in it is a reference to a text, and nothing is formatted.

| Value | Octets | Shown |
| --- | --- | --- |
| `u8`, `u16`, `u32`, `u64`, `i8`, `i16`, `i32` | its own | decimal |
| `usize` | 8 | decimal |
| `bool` | 1 | `true`, `false` |
| `Hex` | 4 | `0x` and its digits |
| `Ipv4` | 4 | with its dots |
| `Text`, a word of a closed set | 1 to 3 | the word |
| an error that says its path (`DiagnosticPath`) | below | `Failed(Late) numbers=7` |

That the values fit is checked where the line compiles. A path is the last value, takes the room
that the others left, and is marked where something of it was left out.

**A secret is no value.** `LineValue` is sealed, and what it takes is `Copy`, while a type that
erases itself at its end cannot be. The case `tests/ui/a_secret_is_no_value.rs` names each type of
the tree that holds one, and octets and strings beside them. A secret that somebody made a number
of is not held back by it.

### An error's path

An octet: how many names (bits 0..3, 6 at the most), how many numbers (3..6, 4 at the most),
whether something was left out (6). Then the names, each the number of a text, from the outermost
variant to the innermost, and the numbers, four octets each.

## On the host

`Texts` is the table of one image under its name. `texts_of` gives the one that the speaking image
has, and none if it is not at hand, however alike another is; the line is then its numbers.
`Texts::show` reads a line whole before it gives anything to write: values that are not those of
the description are a defect, and are never half a line.

A description has the level, the source's file and line, the format, and what each value is
(`ValueKind`). Its kind `Octets` is text on the wire: what a record of the last start says, whose
image may be another than the one that tells it. No lane takes it.

How a description comes to lie in its image's ELF, and from there in a table, is not here yet.
