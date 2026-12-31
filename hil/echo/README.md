# What the HIL images with a network have in common

A library of the chip's side over [`oer`](../../oer/README.md), which names no chip. An image keeps how much its network has,
over which port and on which hart it runs, and who asks it.

| Module | Holds | Who takes it |
| --- | --- | --- |
| `place` | the network's storage and its making. The image's numbers are constant parameters, compared with its `Plan` as it is built | every image with a network |
| `echo` | the echoes on port 7: each datagram and each stream back as it comes | the same |
| `radio` (`radio`) | the numbers of a network behind a radio, by the longest chain that the image's radio sends | the images with a radio |
| `users` (`radio`) | its echoes, which measure the link where the host asks, and who says its address | the same |
| `speed` (`radio`) | datagrams and a stream one way, as fast as they go | the same |
| `link` (`radio`) | the [link service](../services/link/README.md): those measurements, and what the radio counted | the same |

The feature `radio` has the build read the image's numbers of its radio (`build/image/radio`). An image without a radio leaves it out.
