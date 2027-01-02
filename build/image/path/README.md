# The path of a frame

`oer-build-image-path`: which functions run for the frames of a role, in which order, and where an image places them.

A program of the role is run on a computer by its runner, a program of its own, which knows the chip and
plays its radio (`cargo passes`, [passes](../../../tools/test/passes/README.md)). This package knows neither. It has

- `form`: what the runner says, its one writer and its one reader: the ELF that was run by its digest, the
  cache of the code of the chip it ran for, the functions of the path, and of each case the goes, each as the
  stretches of code in the order in which they ran. A reader names the ELF that it gave, and refuses what is of
  another, of another version, or cut short. Cases that the image has no room for are in it too, with why and with the smaller one that ran instead;
- `names`: which functions of an image these are, by their paths without types, for the two are built apart. One
  of the name is it; several are all it, for nothing says which one runs; none is the function that has the
  most of it inlined; and what the image does not show is told;
- `choice`: the order, which is that of the first run, and which functions lie in the SRAM: those that spare the
  most lines of the cache an octet, each case weighed by the lines that it fills itself;
- `record`: what an image has of it, as its build keeps it (`runtime-path.txt`);
- `cache`: the cache of the code as a model. It says how many lines a go fills, with each function at a place that
  its caller chooses, or in no cache at all.

`cargo passes path` is the writer:

```
cargo passes path --elf FILE --manifest CARGO_TOML --program NAME --to FILE
```

It builds nothing and starts nothing: the program is given to it, and the cases are those that the program's table
in its manifest names (`path`).
