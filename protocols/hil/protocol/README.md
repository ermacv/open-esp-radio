# HIL protocol

`oer-protocols-hil-protocol` is the radio-independent message and frame skeleton: keys, `Message`/`Endpoint`, a service's key lists (`Service`), `messages!`, bounded framing and the envelope. `base` owns discovery, image-key pages, boot evidence (the reset, how the last start ended and how many came in a row), link health and request admission (a device answers an observation at once and works on one command of the image's at a time: a second command that arrives meanwhile is answered `Rejected(Busy)`).

- [Wire contract](wire.md): framing, version checks, the channel, discovery and boot identity.

Each message's key hashes its path and postcard schema. A semantic change with the same schema requires a new path. `messages!` emits typed endpoints and topics (an endpoint's response) and their compile-time `KEYS`. There are no radio-family features or dependencies.

A changed path or schema changes the key, so an image and a scenario built from different vocabularies disagree on the keys the image announces, which the host checks before any case. Domain crates depend on the framework, never the reverse; the framework knows no other owner's messages.

An image's advertised keys come from its mounted [services](../agent/README.md#image-keys), each a `Service`: `KEYS` are the keys of the endpoints it serves and of their responses, `REQUESTS` the endpoints' keys. A scenario requires the `KEYS` of the services it uses; unrelated extra keys remain accepted. A refusal is `base::Rejected`; an endpoint has exactly one typed response. A device sends replies to requests and its boot's `Hello`, nothing else ([the channel](wire.md#the-channel)).
