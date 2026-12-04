# oer-tools-analysis-function-identity

One function identity across binaries: what a function is
(`fingerprint`) and which function of another revision or build it is
(`correspond`). Its readers are
[`oer-tools-vendor-provenance`](../../vendor/provenance/README.md) (the
registry's fingerprints and `vendor-check diff`),
[`oer-tools-vendor-lineage`](../../vendor/lineage/README.md) (source names
across archive revisions), the vendor command line's `copies` and
`lineage`, and Blobray's `mmio-diff`
([`oer-tools-analysis-blobray-application`](../blobray-application)).

## Fingerprint

`fingerprint` is the one fingerprint of RV32 functions. It reads each
defined function of an archive's members, or of one ELF, through
[`oer-tools-analysis-elf`](../elf/README.md) and clears exactly the bits each
relocation patches with that crate's RV32 relocation table. A `Function`
carries:

- `member` and `symbol`: its archive member and the index of its symbol in
  that member's static symbol table, which tell apart two functions of one
  name;
- `name`, `size`;
- `code`: the masked bytes and the name-free relocation shape (types, and
  offsets of targets inside the function's own section);
- `named`: `code` plus the names of external targets, so a function whose
  obfuscated callees were renamed keeps its `code` fingerprint;
- `tokens`: one per instruction (RISC-V length encoding), compared by
  `similarity_ppm` (longest common subsequence) and `shingles`;
- `calls`: the named targets of its `call` and `jal` relocations.

A test pins one function's fingerprint and `oer-tools-analysis-elf` pins the
relocation table: changing either changes the fingerprints registered by
`oer-tools-vendor-provenance`.

## Correspondence

`correlate` pairs the functions of two revisions, each a slice of the
caller's records that give their `Function` (`Fingerprinted`). It answers
every function of each side once, in the order of its slice: an `Answer`
holds the function as a `Member` (the record by reference and its place,
issued by the correspondence alone) and its `Outcome`, `Paired` with its
counterpart, the evidence and the body similarity, or `Unpaired` with its
candidates, members of the other side. A pair is answered on both sides. Evidence is applied from
strongest to weakest, and every step pairs only functions that are still
unpaired on both sides:

1. the same symbol name, unique in both revisions. With
   `Names::SymbolsThenDemangled`, then the same demangled name (no crate
   disambiguators or legacy hashes), unique among all the functions of
   both, where both are still unpaired: two builds whose symbol hashes
   differ. A demangled name some other function shares pairs nothing;
2. the same normalized body, unique among the unpaired functions;
3. the call graph: paired callers vote for the callees at corresponding call
   positions; a pair needs a single, mutual vote and the call-graph minimum
   of body similarity;
4. body similarity, accepted only as a mutual best above the minimum with
   the margin over the next candidate, or above the dominance floor while
   the dominance ratio times the next candidate, both in both directions.
   Each function is compared with its prefiltered candidates only: the
   unpaired functions of a comparable size (within twice and sixteen bytes)
   whose four-instruction shingles best overlap its own, at most six.
   Among equal overlaps at that cut the higher places are kept, so a place
   can decide the pair: the function that matches better can be cut away,
   stay unpaired with no candidate, which a reader shows as added; a function
   under four instructions has no shingle and overlaps every other equally;
5. the neighbourhood: the unique, mutual best among the callees of paired
   callers' counterparts and the callers of paired callees' counterparts.

Steps 2 to 5 repeat until a round pairs nothing. Each pair carries its
`Evidence` and body similarity.

A function of no bytes (a symbol without a size) has no body: it pairs by
its name or the call graph alone. An unnamed function has no name: it pairs
by its body alone.

Apart from the prefilter's cut, ambiguity is never resolved by choice.
Every function no pair holds is listed with its candidates: every unpaired
function of the other side that shares its symbol name (or its demangled
name, where those pair), its body, or whose body reaches the lowest
similarity a similarity step accepts (the smaller of the minimum and the
dominance floor). The candidates are not prefiltered: every unpaired pair
of bodies is compared whatever their sizes, unless the tokens both hold
already bound their similarity below that floor. A function without
candidates has no unpaired counterpart of any kind on the other side; it
can still match a function better than the counterpart the prefilter's cut
gave that function.

The caller charges the work: every step calls the caller's `charge` with
the units it is about to spend (a body comparison the product of the two
token counts, shingles intersected, call lists aligned), and an error from
it ends the correspondence with that error.
