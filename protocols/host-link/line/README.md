# A line of a program's log

`oer-protocols-host-link-line` says what a line is on both sides of
[the frame](../wire/README.md): on the device a number and the values, on the host the text that
the number's description makes of them. A program says one on a
[lane](../device/README.md#a-log) by `log!`. Before the link runs the early writer says it
([`Early`](../../../soc/espressif/family/drivers/usb-serial-jtag/src/early.rs)).

## On the device

`line!(Info, "ipv4 {}/{}", Ipv4(address), prefix)` makes a `Line`: the number of its text, and up
to 43 octets of its values and their kinds, 48 octets in all. It is what an entry of a lane holds
of it. Nothing in it is a reference to a text, and nothing is formatted. `text!("kept")` is the
number of a word: an error's variant, a lane's name, a value of a closed set.

| Value | Octets | Shown |
| --- | --- | --- |
| `u8`, `u16`, `u32`, `u64`, `i8`, `i16`, `i32` | its own | decimal |
| `bool` | 1 | `true`, `false` |
| `Hex` | 4 | `0x` and its digits |
| `Code`, an address of code | 5: which (0 an instruction's, 1 where a call returns to), the address | as `Hex`, and where the reader has the ELF with its function |
| `Ipv4` | 4 | with its dots |
| `Text`, a word of a closed set | 1 to 3 | the word |
| an error that says its path (`DiagnosticPath`) | below | `Failed(Late) numbers=7` |

A `usize` is none: its octets are the machine's, and a length has a type of its own. That the
format has a bare `{}` for each value, and that the values fit, is checked where the line
compiles. A path is the last value, takes the room
that the others left, and is marked where something of it was left out.

**A secret is no value.** `LineValue` is sealed, and what it takes is `Copy`, while a type that
erases itself at its end cannot be. The case `tests/ui/a_secret_is_no_value.rs` names each type of
the tree that holds one, and octets and strings beside them. A secret that somebody made a number
of is not held back by it.

### The kinds

Before the values stands what each is, half an octet a value, the lower half first, and behind the
last an empty half; the rest of the octet is empty too. So one value takes an octet more and eight
take five, and whoever has no table still finds where the values begin. A line without values has
neither.

| Code | Kind | Code | Kind | Code | Kind |
| --- | --- | --- | --- | --- | --- |
| 1 | `u8` | 6 | `i16` | 11 | a text |
| 2 | `u16` | 7 | `i32` | 12 | an error's path |
| 3 | `u32` | 8 | `bool` | 13 | octets behind the octet that counts them |
| 4 | `u64` | 9 | `Hex` | 14 | `Code` |
| 5 | `i8` | 10 | `Ipv4` | | |

Zero ends them, so half an octet has 15: one is free, 15. A reader that is older than the image
does not know a newer kind, and shows such a line as one that does not read.

### An error's path

An octet: how many names (bits 0..3, 6 at the most), how many numbers (3..6, 4 at the most),
whether something was left out (6). Then the names, each the number of a text, from the outermost
variant to the innermost, and the numbers, four octets each.

## On the host

`Texts` is the table of one image under its name. `texts_of` gives the one that the speaking image
has, and none if it is not at hand, however alike another is; the line is then its numbers.
`Texts::show` reads a line whole before it gives anything to write: values that are not those of
the description are a defect, and are never half a line.

`Shown::write_with` writes the same line and lets the reader add behind each address of code what it
knows of it.

`Bare` shows a line without a table: its values, and a text as its number.

The kind `Octets` is text on the wire: what a record of the last start says, whose image may be
another than the one that tells it. `Octets` holds it, with the most octets it may have in its type. A
line of a lane does not take it; one of the early writer does, `early_line!`, which has room for
132 octets of values.

## In the section

What a number stands for is a description in the section `.oer.text` of its image, which the link
keeps in the ELF and loads nowhere ([why that is sound](../../../docs/unsafe.md#the-text-of-a-line)).
The number is the description's place there. The section's first octet is zero and none of a
description's, so no text is number zero, and the descriptions stand behind it one after the
other:

| Description | Octets |
| --- | --- |
| Of a line | 1; its level (1); the line in the source (4); the source's file; the format |
| Of a word | 2; the word |

Each of the texts in it stands behind its length (2). `Descriptions` reads a section and names
the place of what does not read. It refuses a source that is named by a path of the machine that
built it, and a place that no number reaches.

The build of an image makes the tables of its bootstrap and of its program from their sections
([`texts.json`](../../../build/image/bundle/README.md#the-texts)). On a computer there is no
such section: a test's text has a number that is made of its octets, and no table has it.
