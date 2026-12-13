# Image record

`oer-tools-image-report` is the record of one image build: everything the
image pipeline's checks and reports know about the image, as one typed value
(`Report`). The pipeline writes it beside the image as `report.json`. The crate
holds the format only. `oer-tools-image-build` begins the record, folds each
check's outcome into it and publishes it. `oer-tools-image-checks` measures each
ELF's memory into it. `cargo fw sizes` reads it.

## Format

`report.json` is pretty JSON with a line end. Its top level:

| Field | Content |
| --- | --- |
| `schema` | The format, `1`; a reader refuses another |
| `provenance` | Commit and dirty status, rustc's verbose version, chip, package and binary, target, profile and its settings, features, default features, instrumentation classes, purpose, layout seed, configuration digests, stack policy and its sources' digests, compiler flags with the checkout normalized to `$ROOT`. Values that may contain stand credentials are SHA-256 digests |
| `memory` | `type_min_bytes`, the type inventory's threshold (`memory::TYPE_MIN_BYTES`, 256 B); `elfs`, each ELF's measurements by name (`runtime`, `bootstrap`; [format](../checks/README.md#size-summary-format)); `image_files`, the sizes of `runtime.bin` and the application; `embedded_payloads`, the runtime copy the bootstrap embeds |
| `analysis` | `{"state": "analyzed", "gates": [...], "warnings": [...]}`, or `{"state": "not-analyzed", "reason": "..."}` |

Each gate is one requested check of one ELF (`elf`: `runtime` or
`bootstrap`; `check`: its name) with its `verdict`:

| `verdict` | `result` |
| --- | --- |
| `passed` | `holds`, or `not-applicable` with the reason the property does not apply |
| `refused` | `failed` with what the check found, or `missing-contract` with what the chip data lacks: the check is enforced and the build failed |
| `report-only` | the same findings; the check reports only |

`warnings` are what the checks passed with: partial or conditional bounds,
frames above their limit, budgets to lower. `Report::warnings` gives what a
build prints: each gate that does not apply or reports only, then these.

A record a size refresh writes (`cargo fw sizes-refresh`) has the memory of a
saved build measured again and its analysis `not-analyzed`: the refresh runs
no check.
