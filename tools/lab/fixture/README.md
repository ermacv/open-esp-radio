# Linux fixture contract

`oer-tools-lab-fixture` is the library of the Linux fixture software of the HIL
stand: its versioned provisioning (`cargo stand fixture install`), the fixed
launchers' admission, and the requests and reports of the finite helper
`open-radio-probe`, and the pinned builds of the
fixture's `hostapd` and `udhcpc` (`cargo stand fixture build-hostapd|build-udhcpc`).

The programs are packages without a library, so the contract has one
definition: `tools/lab/fixture-install` (the privileged
`open-radio-fixture-install` and the fixed launchers) and `tools/lab/fixture-helpers`
(the finite helpers). The privileged programs' repository dependencies are this library and
`oer-tools-os-process`, without its `linux-socket` feature; nothing else of the
stand (SSH, the router, the boards) reaches root through them. The library's
repository dependencies are `oer-tools-os-durable`, `oer-tools-os-process`
and `oer-tools-repository-checkout`.

Updates classify the installed artifact set from the receipt of the selected
generation. Roles added by the new bundle must have absent stable paths; an
artifact already listed in the installed receipt must still be intact. An
update that fails within its run restores the previous generation and removes
newly introduced paths.

The installer writes its files plainly and keeps no log of a run. Each
generation keeps its own manifest (`bundle.json`) beside its artifacts and
policy. A run that is cut after its commit leaves `current` on its
generation, perhaps without the receipt: admission and the dry run refuse
it, naming the apply, and the next apply of any bundle first verifies what
is installed as that generation (by its manifest, or by the bundle itself
when it is the same) and writes its receipt again, then installs as usual. A
generation that does not verify is backed out as the in-run rollback does.
When its manifest proves every stable entry and the policy its own, or
already the earlier generation's, the earlier generation's entries and
policy are put back from its directory, or, with no earlier generation,
they are removed. Then `current` is switched back to the generation the
receipt proves, or removed, and the generation is removed. A back-out cut
short is done again by the next apply. A receipt whose generation is gone
is refused, naming it: removing the receipt makes the next apply a fresh
installation. A generation an earlier installer wrote has no manifest: applying
its own bundle verifies it, and any other apply backs it out, after which
what it cannot prove is refused with its remedies. A run
cut before its commit leaves stable paths or a policy the installer cannot
prove it wrote, beside the selected generation's receipt; it never
overwrites such a system file, so admission and the next apply refuse,
naming in one refusal each path and what to do with it (remove it, copy
the installed generation's file over it, or link it to `current`), and the
apply runs once that is done. A generation directory `current` does not
name, a transaction directory and a temporary named `.open-radio-*` beside
a stable path, the policy or `current` are a cut run's: the next apply
writes the generation again and removes the others. `cargo stand fixture install` prepares its bundle in
place under `target/lab/fixture-install`; one cut short is written again by
the next preparation, and the pinned `hostapd` and `udhcpc` builds download an
archive again when it is absent or fails its digest.
`cargo stand fixture install --provider linux-net --dry-run` checks this
classification without changing the installation or running privileged checks.
Sudoers presence, ownership and mode remain mandatory checks in root apply;
the preview lists them as pending because the policy directory can be private.
