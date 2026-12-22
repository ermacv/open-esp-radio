# Images

Image packages share one directory, grouped by their contracts.

| Path | Owns |
| --- | --- |
| pipeline (`oer-build-image-build`) | `build(ImageSpec) -> ImageBundle`, boot flows, build exclusion and source inputs |
| `bundle/` (`oer-build-image-bundle`) | The bundle format, verified snapshots and flash segments; device writers consume it without the build pipeline |
| `encode/` (`oer-build-image-build`) | Build-time ESP image encoding and stage-two packing |
| `policy/` (`oer-build-chip-profile`) | Stack policy and compiler limits |
| `checks/` (`oer-build-image-checks`) | Optional pipeline checks assembled for a caller |
| `check/interrupts/`, `check/placement/`, `check/stack/` | Individual image audits over the shared ELF and RISC-V analysis layers |
| `build/image/linker` (`oer-image-linker`) | Link-input checks followed by the target's `rust-lld` |

The pipeline compiles, checks and encodes each image. Device operations
write the bundle's verified bytes without encoding them again. The bundle
and encoder belong to the foundation host layer; the pipeline, checks,
policy and linker belong to the build host layer.

ESP-IDF environment and catalog support stays in [`../esp-idf/`](../esp-idf).
