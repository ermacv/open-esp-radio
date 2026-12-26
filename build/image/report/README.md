# Image record

`oer-build-image-report` is the record of one image build: everything the
image pipeline's checks and reports know about the image, as one typed value
(`Report`). The pipeline writes it beside the image as `report.json`. The crate
holds the format only. `oer-build-image-build` begins the record, folds each
check's outcome into it and publishes it. `oer-build-image-checks` measures each
ELF's memory into it. `cargo fw sizes` reads it.

## Format

`report.json` is pretty JSON with a line end. Its top level:

| Field | Content |
| --- | --- |
| `provenance` | Commit and dirty status, rustc's verbose version, chip, package and binary, target, profile and its settings, features, default features, instrumentation classes, purpose, layout seed, configuration digests, stack policy and its sources' digests, compiler flags with the checkout normalized to `$ROOT`. Values that may contain stand credentials are SHA-256 digests |
| `memory` | `type_min_bytes`, the type inventory's threshold (`memory::TYPE_MIN_BYTES`, 256 B); `elfs`, each ELF's measurements by name (`runtime`, `bootstrap`; [format](../checks/README.md#size-summary-format)); `image_files`, the sizes of `runtime.bin` and the application; `embedded_payloads`, the runtime copy the bootstrap embeds |
| `analysis` | `{"gates": [...], "warnings": [...], "parts": [...]}` |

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

`parts` hold what the checks found that a text report beside the image
shows, each part its report's, in the order the checks made them. The text
report is the part's render (`Part::render`, under `Part::file`); the record
holds no report's text.

| `part` | Report | Content |
| --- | --- | --- |
| `stack-profiles` (`stack`: `runtime`, `bootstrap`, `interrupt`) | `<stack>-stack-profile.txt` | For each root of the stack report: its bound, the worst chain's steps, the cost of each function near the bound, the next chains and the shares of chains; or that the profile's worst chain differs from the bound |
| `frames` (`elf`) | `<elf>-frames.txt` | The move limit, the frames recorded, each frame of at least 1 024 B or above the limit, the frame exceptions with the frame each excepts, and the declarations' errors; what the check refuses is read from these |
| `reachability` (`stack`) | `<stack>-reachability.txt` | The observed functions and the unmatched selectors; for each root its entry, the first-discovery witness of each observed function it reaches, its holes |
| `polls` | `runtime-polls.txt` | Every load of the runtime that reads one address at every turn of a loop with no store, call, fence or `wfi` on the way: its address, what it reads (an address behind the data cache or not, its own stack, one that is not read), what ends the loop, its function and line ([checks](../checks/README.md)) |
| `copies` | `runtime-copies.txt` | Every memory copy call site of the runtime: its size where it is exact, its caller, source and roots, whether it repeats or lies in hot code; of each root the copies on its longest path, with how often the path passes each ([format](../checks/README.md)) |
| `futures` | `runtime-futures.txt` | Every future the runtime's DWARF describes: its function, block or closure, size, the largest future nested in it, the future whose state holds it, and each wait's line, what the future holds of its own across it, how many members of a doubled name it did not see, and its members of at least 128 B (listed for the futures of at least 512 B; a reference has a pointer's size); every copy of at least 1 024 B in a future's poll, with the future, its frame, its inline chain and what it is read as (returned by value, a future of that size, or a value) ([checks](../checks/README.md)) |
| `generics` | `runtime-generics.txt` | Each generic function of the runtime by its definition: the code of all its instances together and their number |
| `stacks` (`elf`) | `runtime-stack.txt`, `bootstrap-stack.txt` | The analysis' resources, trap entries, declared roots, layout bounds, bodiless calls, the compiler facts' refusals, frame coverage; each task stack's bound (`bound` or `partial`), deepest path and unresolved sites against its storage; the stage-two hand-off; each allocation's source |
