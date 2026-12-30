# The address map's type

`oer-soc-espressif-family-memory-map`: the types in which a chip's `platform/layout` has the address map that its facts
render (`oer-build-chip-render`). It has no hardware access and no `unsafe`.

`Region` keeps its geometry private. Its const constructor refuses an exclusive end beyond `u32::MAX`; `first` and `after`
refuse a part outside it. `Layout` is a chip's map: SRAM, Flash XIP, PSRAM and retained regions, the second-stage loader's
bound, the bootstrap's PSRAM probe page, the MMU page, the image headers before the bootstrap's text, the stage-two PSRAM
window, stack sizes and the hart count. Each derived region of it (the bootstrap's Flash text, the runtime's PSRAM) is
computed once by the facts' tool and rendered as a field; the generated map admits each region in a const initializer and
checks the whole in a const item (`Layout::fault`), which compares each derived field with what its memory gives.
