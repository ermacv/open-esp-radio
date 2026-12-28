# The frame between a program and its host

`oer-protocols-host-link-wire` is the one form in which a program on a chip and a computer
speak: a line of the program's log, a request and its answer, an event. It says what a frame is,
makes one, finds one in a stream and says which were lost. It knows no carrier, waits for
nothing and keeps no clock. The [device's half](../device/README.md) and the
[computer's](../../../board/host-link/README.md) speak it; the images under a hardware test and
their scenarios are the first to use them.

A line's text is not in its frame. The frame has the text's number, and a table that the build
of the image makes has the text ([lines](../line/README.md)).

This page is the contract. All numbers are little-endian.

## The frame

```text
00 | COBS( head 4 | body | CRC-32C 4 ) | 00
```

| Field of the head | Bits | |
| --- | --- | --- |
| kind | 0..4 | below |
| version | 4..8 | 1 |
| start | 8..16 | the low octet of the number of the device's start; in a host's frame, that of the start it speaks to |
| number | 16..32 | one sequence for all that its sender sends in a start, whatever the kind |

The CRC-32C (reflected, polynomial `0x1edc6f41`, register and result inverted) is taken over the
head and the body. COBS is that of S. Cheshire and M. Baker, 1999. A frame costs its body and 11
octets, and one more for each 254 (`framed`).

`write` makes a frame in its caller's place as the body is said: the stuffing and the check go
along, and there is no second buffer. A place that is too short gives `Full` and nothing to send.

## The kinds

| Code | Kind | Side | Body |
| --- | --- | --- | --- |
| 1 | `Stage` | device | [below](#stage) |
| 2 | `Hello` | device | [below](#hello) |
| 3 | `Answer` | device | [below](#answer) |
| 4 | `Refusal` | device | [below](#refusal) |
| 5 | `Log` | device | [below](#log) |
| 6 | `Lost` | device | [below](#lost) |
| 7 | `Event` | device | [below](#event) |
| 8 | `Request` | host | [below](#request) |
| 9 | `Credit` | host | [below](#credit) |
| 10 | `CrashStack` | device | [below](#crashstack) |

### Stage

Which image speaks from here on (1): 1 the bootstrap, 2 the program. Whether it spoke before (1):
1 no, this is its first frame; 2 yes, it says its name again. The name of its table of texts (4).
The program adds the name of the bootstrap's table (4), a zero where it knows none.

A start has two images, linked apart, so one number is two texts. Each image sends this before
anything else, and all behind it is of its table until the next. Where the bootstrap's own frame
was lost, its lines are read by the name that the program says. An image says it again before the
line that ends a start. What stood before a first `Stage` of the program is the bootstrap's; what
stood before one that comes again may be the program's own, whose first was lost.

### Hello

The boot's identity (8), the CRC of the program's loaded image (4), the name of the program's table
of texts (4), how many keys the program answers (2) and their digest (8). Then for each lane, 16 at
the most, the number of its name and the last level that it lets through (1): 0 nothing, 1 error,
2 warn, 3 info, 4 debug.

It is a program's first frame, and what it says when it is asked who it is. A boot's identity is
never zero.

### Answer

The request's number (2), and the payload: the message that answers the request's key.

### Refusal

The request's number (2), and why (1).

| Code | Why |
| --- | --- |
| 1 | it names another boot |
| 2 | its payload is not its key's |
| 3 | the program serves no such key |
| 4 | a command is in work |
| 5 | its command gave no answer, or one that fits no frame; what it did is not known |

### Log

The lane (1): 0 is the early writer's. When it was said (4): the low 32 bits of the microseconds
since the start. The number of the text, and the kinds and values of the line
([their form](../line/README.md#the-kinds)).

### Lost

The lane (1), and how many of its lines were dropped since the last such frame (4). It is what
found no room; what the way lost shows as a gap in the frames' numbers.

### CrashStack

What an exception inside an interrupt left on its stack: the number of the start that it ended (4),
its `mepc` (4), `ra` (4) and `sp` (4). Then for each address of the image's code that lay above
`sp`, from there up and forty at the most, the address (4), and behind all of them for each the
words between `sp` and it (2). No other word of a stack is said: it may be of a key. The early
writer of the next start says it, behind the line of the exception; the host tells the chain of
calls from it by the image's ELF.

### Event

The number of the request that opened its stream (2), and the payload.

### Request

The boot's identity (8), the request's number (2), the key (8), the payload. A program refuses the
request of another boot. The one request that may name none, by a zero, is `base::GetHello`.

### Credit

The number of the request that opened a stream (2), and how many more of its events may come (2).

## A message

What a request asks and an answer tells is a `Message` in postcard's encoding, 560 octets at the
most. Its key is a hash of its path and its whole schema, so two builds give it the same key exactly
where they encode it the same way: a changed message is another key, and a change of meaning alone
takes a new path. `messages!` declares a module's messages, which of them are asked (`Endpoint`), what
answers each, and which open a stream (`Opens`) of what events. An answer has no key: the host knows by the request what it is.

A message may borrow its octets, from where they lie as it is sent and from the frame as it is
read.

A program says in its Hello how many keys it serves and their digest, and pages them out sorted
(`base::GetImageKeys`), so a host knows before it asks whether both mean the same
(`base::ImageKeysCheck`). What every program is asked by itself lies in `base`: who
it is, its keys, the health of its side, and down to which level a lane lets its lines through
(`SetLevels`), by a bit a lane, the first of the Hello the lowest.

## A text's number

A place in the section of texts of its image, from 1 up to 2 097 151, in groups of seven bits,
the lowest first; the highest bit of an octet says that another follows. So it takes one octet
below 128, two below 16 384, and else three. Zero, a number that is written longer than it is,
and a fourth octet are refused.

**A table's name** is the CRC-32C of the section's octets. The image's own CRC does not do: a
text that was mended at the same length leaves the loaded image as it was. No table has the name
zero, which says that none is known: the build refuses such a section.

## What a receiver says

`Receiver` cuts the stream at its zeros. What stands between two is a frame, or it is given back
as it came with why it is none: the ROM's text before the first frame, a torn frame, a corrupt
one, one of another version or of an unknown kind. What is longer than the receiver's place is
given in parts. An octet that is lost or changed, a zero too, costs its own frame and no other.

A piece is lent from the receiver's place, where a frame's body was unstuffed over itself. What a
frame says (`Frame::sent`, `Frame::asked`) borrows its octets there, so a request can be worked on
where it came to lie, and nothing of it is copied. The next piece that is asked for erases it. An
answer's frame borrows what it tells in the same way, or is written by `write` as it is told.

`Order` says of a whole frame, by its number, that it is the next, that so many before it did not
come, that it is the last one again and says nothing new, or that it is of another start.
A loss of exactly 65 536 frames is not seen, and neither is a change of exactly 256 starts, nor one
of a chip that lost its supply and counts anew: there the Hello's identity tells.

`Speaking` says which image a frame is of. **A line is never given to the wrong table**: behind a
gap in the bootstrap's frames, which may hide the program's `Stage`, and in a stream that the host
joined in its middle, nobody is known to speak until a `Stage` or a `Hello` is heard. The same
holds where the number went back, and behind a reset that was seen (`Order::reset`): a chip that
lost its supply counts its starts anew.

## What it does not do

Nobody is asked who they are, nothing is encrypted, and a frame that is sent twice by a stranger
is taken twice: the check is against the way's faults alone. So its carrier is one that a person
holds in the hand.
