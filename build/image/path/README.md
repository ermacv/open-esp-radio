# The path of a frame

`oer-build-image-path`: which functions run for the frames of a role, and in which order.

A program of the role is run on a computer by its runner, a program of its own, which knows the chip and
plays its radio (`cargo passes`, [passes](../../../tools/test/passes/README.md)). This package knows neither. It has

- `form`: what the runner says, its one writer and its one reader: the ELF that was run by its digest, the
  cache of the code of the chip it ran for, the functions of the path, and of each case the goes, each as the
  stretches of code in the order in which they ran. A reader names the ELF that it gave, and refuses what is of
  another, of another version, or cut short;
- `cache`: the cache of the code as a model. It says how many lines a go fills, with each function at a place that
  its caller chooses, or in no cache at all.

`cargo passes path` is the writer:

```
cargo passes path --elf FILE --manifest CARGO_TOML --program NAME --to FILE
```

It builds nothing and starts nothing: the program is given to it, and the cases are those that the program's table
in its manifest names (`path`).
