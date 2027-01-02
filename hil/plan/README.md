# The plan of the network of a HIL image

What a network of the HIL images is opened as, and how much it has: numbers and the two traits of the network's runtime that
take them (`Plan`, `Birth`). It makes no network: [`echo`](../echo/README.md) does.

| Module | Holds |
| --- | --- |
| the root | port 7, its socket, its server, who waits for the one seat, and the terms of TCP |
| `radio` (`radio`) | the numbers of a network behind a radio: all of them follow from the longest chain that the image's radio sends and from the clients that it has places for, which the build reads (`build/image/radio`), and its feature `long-window` gives a stream the window and the texts to send of a network that is as fast as the radio, as one that shares no hart with it is |

It knows the network's core, its runtime and `portable/`: no `oer`, no chip and no image. Two read it: `hil/echo`, which makes
the network by it, and [`cargo passes`](../../tools/test/passes/README.md), whose cases have the image's numbers without the image's
entry. An image reads it through `hil/echo`.
