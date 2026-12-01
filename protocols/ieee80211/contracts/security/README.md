# oer-protocols-ieee80211-contracts-security

The IEEE 802.11 installed-protection contract. `Ccmp128Key` is the one
owner of a CCMP-128 temporal key between RSN, the port, the software cipher
and a backend:

- construction copies borrowed material into the owner, never a by-value
  array;
- it holds the key as `oer_portable_crypto::Aes128Key` and lends it: the
  bytes to a backend (`as_bytes`), the key to an AES engine (`aes_key`); there is no `Clone`, `Copy` or owned
  extraction, and `Debug` prints `Ccmp128Key(..)`;
- its drop zeroizes the owner's storage, however it is let go; no place of
  the build keeps an owner without its drop.

The codecs keep the syntax of the protection fields (CCMP header, packet
numbers, key IDs); this crate owns no format.
