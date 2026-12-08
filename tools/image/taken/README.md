# Taken-address facts' format

`oer-tools-image-taken` is the one description of the files that carry the
taken-address facts from the compiler to the link: each crate's sidecar
(`Sidecar`, `<crate><extra-filename>.taken.json`) and a link's list
(`List`, `<output>.taken-link.json`), with the paths of both
(`sidecar_path`, `list_path`). The compiler wrapper
(`tools/image/compiler-facts`) writes them with these types and the link's
assembler (`oer_tools_image_stack::taken`) reads them with the same types:
neither holds a description of its own.

The crate is apart because the wrapper is built on the pinned compiler's
`rustc-dev` and cannot be a dependency of the link's analysis, and the
format has these two readers in the build. Between the two processes the
facts are JSON files. A class (`Class`) stays text in the file: a
signature, a method's path or a trait object type, in the compiler's own
words; in the analysis it is a value of this type, compared as such and
never taken apart again.

```console
cargo test -p oer-tools-image-taken
```
