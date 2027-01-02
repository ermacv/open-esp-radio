# Rules and what holds each

Each rule of [CLAUDE.md](../CLAUDE.md)'s "Code" section, and what holds it.
A rule may have several rows, one for each part that is held differently.

The kind of a row:

- **build**: a type, a const check, a denied lint or a test fails. The host
  checks (`cargo fmt --check`, the dependency check, `cargo lint`,
  `cargo test`) run in CI's `host` job on every
  pull request and on every push to `main`. Image
  checks (`cargo fw build`, the HIL image builds) and the chip target's
  Clippy run in CI's `chip` job once a day on `main` and by hand. A lint is
  in one of three lists of the root `Cargo.toml`: `[workspace.lints.clippy]`
  holds all code and all tests,
  `[workspace.metadata.open-radio.code-lints.clippy]` all code without its
  tests, the host's too, and `image-lints` beside it an image's code alone;
  `cargo lint` runs them ([tools/lint](../tools/lint/README.md)).
  Every warning is denied, so a lint at its default level is denied too.
- **stand**: a HIL scenario fails on a stand run. Nothing runs it on its own.
- **report**: a tool prints it and nothing fails.
- **review**: a person reads it.
- **nothing**: nothing holds it.

The layers tests are `tools/test/layers/tests/`, named by file and function; `layers/` is one
program, a file for each family of rules.
What the checks of a request leave to the daily run, for they read the packages that it changed:

- **a test of another package that compiles these sources.** It is cheap to run and easy to find:
  `git grep -l 'include_str!(".*<the package's path>/src/'`. For `portable/machine/riscv`,
  `portable/machine/mmio` and the staged runtime it is `cargo test -p oer-build-image-stack`, which a
  request to them runs too;
- **code that only the chip compiles.** `cargo lint --chip -p` of the package shows it, for one without an
  instrumentation's `cfg` and with its own features alone;
- **an image that takes apart what the package grew by a feature**, and the size of what an image moves at the
  level of speed: the images alone show these, and they are the daily run's.

A list that "only shrinks" is a test's table of existing sites: a new site
fails it, and so does a stale entry.

| Rule | Held by | Kind |
|---|---|---|
| Ask, never fall back; Keep your word | | review |
| No compatibility layers | `layers/` `compatibility_layers_are_listed_and_only_shrink`: a renamed re-export (`pub use … as …`), `deprecated` and `serde(default)`/`serde(alias)` in product code, listed in `COMPATIBILITY`, which only shrinks | build |
| | Any other shape of a layer kept for old callers | review |
| Chip ownership | `platform_crates.rs`: no `esp-*` package in the workspace, the lock or a manifest but `espflash`'s two, on which no other package depends; `espflash` a host tool only | build |
| | `layers/` (`pac_authority`): only the root, the chip's platform, its `ip` blocks, its models and three probes (hart 1's, the receive ring's, the case C sender) depend on the PAC; a driver on `ip` for its tests alone | build |
| | `clippy.toml` bans `oer_portable_machine_mmio::assume_owned`; the PAC's root claim and `Root::take` are types | build |
| Compile time first | The const checks themselves; the cases of the crates' `tests/ui` and `tests/chip-ui` fail when a refused value builds | build |
| | Lints: `meta_variable_misuse`, `mixed_read_write_in_expression` | build |
| | `layers/`: `places_claimed_at_run_time_are_listed_and_only_shrink` (`try_take`, `try_init`, `try_uninit` or an option's `take()` answered by a refusal, in the application entry only); `error_types_that_name_the_callers_state_are_listed_and_only_shrink` (an error variant that names the caller's state) | build |
| | Whether a runtime check could be built at compile time | review |
| Errors stay errors | Lints: `let_underscore_must_use`, `unwrap_in_result`, `panic_in_result_fn`, `unused_result_ok` | build |
| | `layers/`: `statuses_that_hold_a_failure_are_listed_and_only_shrink`, `results_dropped_or_replaced_are_listed_and_only_shrink` (`.ok();`, `unwrap_or_default()`, `unwrap_or_else(\|_\| …)`), `named_discards_are_listed_and_only_shrink` | build |
| | Acceptance points, temporary refusals and what they name | review |
| An anomaly is an indication | | review |
| A quantity has a type | The types themselves where a value is typed: a refused value does not build, and a typed value cannot be handed where another clock's or another table's is expected. That a quantity is typed at all: nothing in the build yet; the first reading of 2026-12-12 counted fields by name | review |
| Decisions are values | Lints: `else_if_without_else`, `match_wildcard_for_single_variants` | build |
| | `layers/` `contracts_answer_no_bare_yes_or_no`: a trait method of `protocols/` and `soc/` that answers `bool`, listed in `BOOL_TRAIT_METHODS` | build |
| | A free or inherent function another module calls that answers `bool` or a bare variant | review |
| State stays in its place | Lints: `large_types_passed_by_value`, `trivially_copy_pass_by_ref`; `disallowed_macros` over the library's `pin!`, which moves what it pins; the lifetime lints `unused_lifetimes`, `redundant_lifetimes`, `elided_lifetimes_in_paths`, `explicit_outlives_requirements` | build |
| | The image's check `frames`, without which no image goes on a board: no recorded function's frame is above `max_move_bytes` (4096) but by a reviewed exception of the stack policy | build |
| | The image's check `copies`, without which no image goes on a board: no copy of a constant size above `max_copy_bytes` (256) in a function a root reaches ([image checks](../build/image/checks/README.md)) | build |
| | The image's check `futures`, without which no image goes on a board: no future holds more than `max_future_own_bytes` (512) of its own across a wait, the futures nested in it not counted | build |
| | The image's copy report (`runtime-copies.txt`: each copy by its line, a future among them that a bare `.await` moved into its place, where [`pinned!`](../portable/memory/placement/README.md) moves none), futures report (`runtime-futures.txt`: every future, what it holds of its own across each wait, the large values copied in a poll) and frame reports (`runtime-frames.txt`, `bootstrap-frames.txt`) | report |
| One owner | `sync_impls.rs`: every `unsafe impl Sync`/`Send` is listed by its file and its type (`SHARED`); `wakes.rs`: the files that name an ordinary waker's cell, each with its mentions | build |
| | `layers/` `no_protocol_names_a_critical_section_or_a_blocking_mutex` | build |
| | Lints: `await_holding_lock`, `await_holding_refcell_ref` | build |
| | `clippy.toml` bans `core::cell::RefCell` (`disallowed_types`) in an image's code; the host's code, the testing packages and tests are outside the ban | build |
| | `// ORDERING:` at an atomic operation of product code ordered weaker than `SeqCst` | review |
| A machine stays on its task | The hand-over queue's `T: Send` bound on what crosses | build |
| | That a machine's handle, proof or view does not cross a task, and that no operation's future is dropped | review |
| DMA memory | Custody's types (`oer-portable-memory-dma`, the blocks' release proofs); a typed address has no constructor outside that package | build |
| A state is a sum | Lints: `struct_excessive_bools`, `fn_params_excessive_bools`, with the root `clippy.toml`'s thresholds (`layers/` `the_clippy_configuration_holds_the_rules_thresholds`, `no_source_allows_or_expects_a_bool_lint`) | build |
| | The lint `option_option`: an `Option` of an `Option` is an enum that names its cases | build |
| | `layers/`: `hidden_flags_are_listed_and_only_shrink`, `hidden_bool_parameters_are_listed_and_only_shrink` | build |
| | The lint `disallowed_methods`, over the methods of `clippy.toml` that fill or empty an `Option`: a site says whose owner is given away, or whose place it is | build |
| Set up, take down | `hil/scenarios/timer-facts`'s case `level-restart` (`level.rs`): ten restarts of a level's task, each judged | stand |
| | That a block is reset by its owner alone, goes into its reset by value and comes back as another type; that nothing is released by a token | types where the block has them, review elsewhere |
| | That a stop leaves the state its start begins from, and every split has its reunion | review |
| A level is a guard | Lints: `mem_forget` (the spelling and not the property: a guard can be leaked another way), `let_underscore_drop` (a guard dropped at once) | build |
| | `clippy.toml` bans `core::mem::ManuallyDrop` (`disallowed_types`): the taking of a start and the vacating of a filled place, whose handles drop what they hold, expect it at their unsafe homes with their reason; a site of debt expects it at the site, naming the request that ends it | build |
| | That a level's set-up has its guard | review |
| | A stop without a wait answers through its scope: the PHY's `scope::within` tests (the four outcomes in their order, a set-up failed in its middle taken down once, nested scopes taken down in reverse, a take-down's writes after its failed wait) and the receive leaves' journal tests of each level on either arm | build |
| | That such a level is run by its scope and held by no procedure | review |
| A device is lent | The types: a powered device is made from its device alone and its operations are its own; the compile-fail doctests of the PHY module's clocked view (`Clocked`: made by the module alone, nothing lent after its release) | build |
| | The proof that a block is on, where its clock, reset or power is another owner's: an argument of each operation that takes it, so a call without it does not compile; that an operation which needs one asks for it is read | build, review |
| | The order of a program's start: the chip whole until its adoption, the run by the time, the armed watchdog and its own rows of the table alone, no entry bound after it (`composition/tests/chip-ui`) | build |
| | The right to a handler: one value a row of the table, given by the bind, and the one way to open its line (the interrupt table's `line.rs` and its compile-fail cases) | build |
| | That a block's enable is one constant at its start and zero at its end, that its line is closed first at an end, and that no guard outlives its block | review |
| | That the root and the platform neither wait nor run a sequence by its words (`layers/`: `the_root_and_the_platform_gain_no_waits_or_sequences`); that they decide nothing | build, review |
| | That the composition owns a device, that a field has one writer, and whose a policy's number is | review |
| An application has handles | The ends that a role's desk gives are private to its handles and watches (`protocols/ieee80211/runtime/src/handles.rs`), so an application of a radio cannot hold one | build |
| | The rest: an application's own exchanges, its logic in its start, a default of what it decides | review |
| Runtime panics | Lints: `unwrap_used`, `expect_used`, `panic`, `unreachable`, `indexing_slicing`, `string_slice`, `arithmetic_side_effects`, `todo`, `unimplemented` | build |
| | Lints: `disallowed_macros`, `disallowed_methods` and `disallowed_types`, over the catalogue of `clippy.toml` (the assertions, the library's `pin!`, the methods that panic, the types an image does not name) | build |
| | A shift by the width or more, and an index of a map: no lint sees them | review |
| | The body of an exported macro, which Clippy does not read where it expands: such a body calls a function of its own crate | review |
| | `clippy.toml` bans what panics in a library: the core methods of its catalogue, and `embassy_futures::join`, whose `take_output` does | build |
| | A panic that an image's roots reach refuses the image, at either level of the optimiser (`runtime-panics.txt`, `bootstrap-panics.txt`); a probe whose subject is a panic states its number (`panic-budget`) | build |
| Sans-IO crates | `layers/`: `every_crate_above_the_unsafe_boundary_forbids_unsafe_code`, `root_policy_is_an_unconditional_inner_attribute`, `sans_io_has_no_normal_dependency_on_platform_or_terminal_fault_owners`, `no_protocol_reaches_a_software_engine_of_its_own`, `protocol_cores_never_wait_outside_their_tests`, `no_protocol_names_a_critical_section_or_a_blocking_mutex` | build |
| | Mutation testing of a pull request's diff in the sans-IO crates and in those tested on the register journal: CI's `mutants` job (`tools/README.md`, "Mutation testing"); a missed mutant is answered in the next pull request of that code | report |
| Panic lints | The three lists of the root `Cargo.toml` and `cargo lint`; `layers/`: `every_package_inherits_the_workspace_lints_and_no_more`, `each_lint_is_in_one_of_the_three_lists`, `one_clippy_configuration_serves_the_tree`, `no_source_silences_a_lint_in_silence_or_for_its_tests`, `no_crate_root_repeats_a_listed_lint`, `the_page_of_the_checks_and_the_lists_agree`, `no_clippy_configuration_hides_and_no_cargo_configuration_lowers_a_lint`, `no_code_switches_off_a_group_or_the_lints_that_ask_for_a_reason` | build |
| | Lints: `allow_attributes`, `allow_attributes_without_reason`: a silence is an expectation with its reason, which fails when the lint no longer fires | build |
| Panic lints: a table is read by its index | The lint `indexing_slicing`, which each site left expects with its reason; that `Index`'s own are the only ones without a debt, and that no crate writes a second index type | build; review |
| | Every warning of the compiler and of Clippy, in every package, `tools/` included: `warnings` denied in the workspace's table. The chip target's step fails by its exit code | build |
| | `allow_attributes`, `allow_attributes_without_reason`: an outer `allow` is an `expect` with its reason | build |
| | What `allow_attributes` does not see: an inner attribute, an attribute written inside a macro's invocation, and a macro's body expanded in another crate | review |
| Terminal decisions | `terminal_sites.rs`: every terminal site and every `HW_PANIC_SOURCE` proof matches `tools/test/layers/terminal-sites.toml` | build |
| | Lints: `exit`, `infinite_loop` | build |
| | No quarantine: the lint `mem_forget` | build |
| | No new quarantine: `layers/` `memory_kept_out_and_quarantines_are_listed_and_only_shrink` (`KEPT_OUT`) lists the names (`Poison`, `Quarantin`, `ResetRequired`, `Unfinished`) and doors (`ManuallyDrop`, `mem::forget`, `Box::leak`) left, by file, and fails on a new one | build |
| | That no quarantine is left | nothing (`KEPT_OUT` lists none by name) |
| | A quarantine beyond those names and doors; that a proof states an impossible state, and that a recovery path exists | review |
| Unsafe | `layers/` `every_crate_above_the_unsafe_boundary_forbids_unsafe_code` (the packages that hold it, `BELOW_THE_BOUNDARY`) and `the_page_on_unsafe_lists_the_packages_that_hold_it`; `sync_impls.rs`; `instructions.rs` (`asm!` only in `oer-portable-machine-riscv`, ABI assembly only in its listed files) | build |
| | CI's `miri` job: the tests of the libraries that hold `unsafe` reach no undefined behaviour, but for the packages `OUTSIDE_MIRI` names and the modules without `unsafe` of those in `PARTLY_UNDER_MIRI` | build |
| | Lints: `unsafe_op_in_unsafe_fn`, `undocumented_unsafe_blocks`, `multiple_unsafe_ops_per_block`, `unnecessary_safety_comment`, `unnecessary_safety_doc`, `unsafe_code` where no root forbids it | build |
| | The pointer-cast lints: `ptr_as_ptr`, `ptr_cast_constness`, `ref_as_ptr`, `cast_ptr_alignment`, `transmute_ptr_to_ptr`, `fn_to_numeric_cast_any` | build |
| | That safe code cannot break the blocks of the interrupt table and of the executor, in the ways once found: the compile-fail cases of `interrupt-table/tests/exports.rs` and `executor/tests/chip-ui` | build |
| | That a type on which the reason of a block rests lacks each trait that reason forbids: `assert_not_impl_any!` (`static_assertions`, for tests alone) in the tests beside the type | build |
| | That each such type has its assertion, and names every trait its reason forbids | review |
| | That no other way is open, that a site lies with the value whose private fields it relies on, and that a mechanism is written once | review |
| | That a change brings no `unsafe` into the tests of a package that is not listed (the layer test reads the roots of libraries and programs), and that the owner alone adds a package to the list | review |
| | That a move raises no total, and what new `unsafe` replaces | review |
| Execution | The routes, triggers and levels written once: the router writes them in `install` alone, and no operation of a bound entry reaches them (the interrupt table's `router.rs`) | build |
| | A handler says what it leaves: its type (`fn(&mut Part) -> Leaves`, the interrupt table's compile-fail cases) | build |
| | That what it says is so, how often it looks again after its clear, and that it writes no enable of its block | review |
| | One shared entry for the lines without a row: each word of the vector tables is the entry of a row's line or that one (`build/image/checks`, `roots.rs`) | build |
| | That it closes the line, marks it and returns (`hil/scenarios/hart-1`, `a-line-without-a-handler`) | a stand run |
| | That no task of the radio awaits an answer of another hart | review |
| | The image's check `polls`, without which no image goes on a board: no loop of the image's own functions loads one address behind the data cache again and again, or waits on one that the analysis cannot read; a poll through a call is not seen | build |
| | That the words by which two harts hand something over lie in SRAM | nothing |
| | The image's interrupt check (`cargo fw build`): each entry's class, strict code without a task poll or a waker call, placement in SRAM or ROM | build |
| | `deny.toml` refuses `critical-section`, a test's dependencies included | build |
| | No package of the runtime implements `critical-section`: a crate that enters one names two symbols nobody defines, and the image does not link | build |
| | The image's interrupt check (`cargo fw build`): the strict code of a hardware handler and of the terminal path references no cached data (`hardware and terminal data`); the image linker places what it reaches in SRAM (selected from its files in the link's part `link.x`) | build |
| | The lint `unused_async`: a function waits, or it is a plain one | build |
| | `clippy.toml` bans `core::hint::spin_loop`; `layers/`: `only_hardware_code_settles`, `a_package_that_must_not_wait_takes_neither_the_clock_nor_the_settle`, `the_root_and_the_platform_gain_no_waits_or_sequences` | build |
| | The instructions that mask interrupts or raise the threshold (`interrupt-masks.txt`) | report |
| | A declared longest length of each stretch that holds a level off | nothing |
| | Activities that share a level are one task: `interrupt_table!` refuses at compile time two `LevelTask` entries on one level and hart, and an entry with a source on the level of its hart's level task (the interrupt table's `lib.rs`) | build |
| | Several tasks of one executor on a level between the handlers and the application | nothing |
| | The order of service written in the task, the level's state held by `&mut`, and at most one activity that waits in the middle of its work | review |
| | A stretch counted against the deadline of each live source of each level it holds off, and not against a source of which it holds the proof that it is off | nothing |
| | A stretch at a raised threshold: its reason, the lowest level it names and its plain body (no such stretch exists) | nothing |
| Static call graph | Lints: `dbg_macro`, `use_debug`, `print_stdout`, `print_stderr`: no `Debug` formatting and no printing | build |
| | Whether an image reaches `core::fmt`, read from its symbols: the image's reachability reports (`runtime-reachability.txt`, `interrupt-reachability.txt`, `bootstrap-reachability.txt`), whose roots reach the linked `core::fmt` functions the family's `observed-functions` select by name. An uncalled `Debug` derive is allowed, and no lint bans the type `core::fmt::Formatter` | report |
| | `layers/` `library_code_holds_no_trait_object`: a `dyn` in a package an image reaches, listed in `TRAIT_OBJECTS`, which only shrinks | build |
| | The image's stack analysis: an indirect call it cannot resolve and a call that reaches `core::fmt` (a `Display` with `write!` in a library crate included) leave a task stack unbounded, which fails the link of an image that does not declare that stack's size (`stack`), and every interrupt stack of an image built by `cargo fw build` | build |
| | The image's stack analysis: an indirect site resolved by the compiler's classes (`Classes`) is admitted only where every target is a function of the image's one waker vtable (the census, `build/image/stack` `wakers.rs`). A site whose classes reach any other function (a function pointer or a trait object) is refused (`ClassBeyondWaker`, naming the site, its function and the classes beyond the vtable) and leaves its stack unbounded as above. A site the machine code resolves (`JumpTable`, `ValueAnalysis`) is admitted; the interrupt table's entries are declared roots | build |
| | A function pointer the optimiser turns into a direct call (inlined to its one value) leaves no indirect site for the analysis to refuse | nothing |
| | Recursion: the stack analysis refuses mutual and indirect recursion, and bounds a direct self-call only where it proves that the call's own call cannot recur. That holds an image with a proven stack; the image reports do not name the functions it bounds so | build |
| | A task stack whose size the image declares is at least the part of its need the analysis knows: the check `stack`, without which no image goes on a board ([image checks](../build/image/checks/README.md)) | build |
| | Recursion, and the rest of this rule, in an image that declares its task stack's size | nothing |
| | A probe built by `cargo fw probe` sizes its stacks as an image does: a proven bound, else the size it declares (`build/image/build` `probe.rs`) | build |
| Hardware facts | Vector tables and the linker layout generated by the build scripts from the chip facts | build |
| | That what a study finds of a register, an absence too, goes into the facts in its own request | review |
| | An image's interrupt table against the facts (`interrupt_table!`): a source or a line named twice, a line, a level or a hart the chip lacks | build |
| | That each value carries its `SOURCE:` | review |
| Hardware access | The PAC's typed accessors; `clippy.toml` bans `assume_owned`; `clippy.toml` bans `oer_portable_machine_mmio::LayoutWord::word` (a layout image's raw word, read by probes and tests alone); a layout image has no `from_bits` and its constructor is the PAC's (compile-fail cases in the PAC's crate documentation); a dictionary speaks the number of its width (`U32<W>`); `layers/`: `a_registers_record_word_is_taken_only_where_a_record_is_built` | build |
| | Reserved bits kept, and a written register not read again to decide | review |
| Hardware dictionaries and geometry | The register model loads and validates in its tests (`build/registers/model/tests/`, `tools/test/layers/tests/esp32s31_register_model.rs`) | build |
| | Lints: `cast_possible_truncation`, `cast_sign_loss`, `cast_possible_wrap`, `cast_lossless`, `cast_precision_loss`, `as_underscore`, `trivial_numeric_casts`, `float_cmp`, `lossy_float_literal`, `float_arithmetic` | build |
| Air formats | `layers/`: `raw_byte_access_in_protocols_is_listed_and_only_shrinks`, `the_strict_codecs_depend_on_oer_wire_and_on_the_ieee802_wire_alone`; the lint `host_endian_bytes` | build |
| | That each field names its clause | review |
| Tests | That a test holds no register's place or value as a number: the journal's access gives neither, `layers/`: `an_access_of_the_journal_has_its_numbers_for_the_vendors_comparison_alone`, `a_place_in_a_block_is_its_registers_generated_name` | build |
| Tests | That a `compile_fail` example fails by the error whose code stands beside it, and by no other: `.cargo/rustdoc`, by which `cargo test` compares the code | build |
| Tests | That a test is hermetic (no file it creates, no program it starts but the package's own binary and the pinned toolchain's), checks behaviour and takes its time from `oer-portable-time-model` | review |
| | That a test ends when the code it checks is broken: its own waits are bounded, and what did not come is a failed assertion | review |
| Generated files | The build scripts' outputs, made at every build | build |
| | The lint `iter_over_hash_type`: the same input gives the same bytes, so no result is made by walking a hashed container | build |
| | What a change does to the PAC and the linker scripts: CI prints them for a pull request and for its base (`cargo registers generate --print`) and reports the difference | report |
| Sources | `links.rs`: code, facts and pages cite a run by its record's `id` and never a note outside the checkout | build |
| | No vendor binary, disassembly or credential in git; from the works of others facts alone | review |
| | That a vendor's operation which looks redundant carries its `REDUNDANT:` mark with its evidence and what is not known, and that a mark changes nothing | review |
| | That a vendor's order kept though it looks arbitrary and costs our form carries its `VENDOR_ORDER:` mark with its evidence and what is not known, and that a mark changes nothing | review |
| | That a departure from a standard carries its `DEPARTURE:` mark with the clause, what we do and why, and the owner's word where the document says "shall" or "MUST" | review |
| | That a `#[used]` names its outside reader in a comment above it beginning `USED-BY:`: `used_readers.rs` `every_used_attribute_names_its_outside_reader`; that the reader named is real and outside the image | build; review |
| | That a linker script's `KEEP` names its outside reader at its line | review |
| A departure has its pair | `cargo vendor-run pair` and `all` in CI's daily job: a pair's cases hold or part; the table lists the pairs with their stated differences | report |
| | That a departure has its pair, that an expectation is computed from the vendor's steps, that nothing of the comparison is in product code | review |
| Where code goes | `layers/`: `the_name_follows_the_path`, `every_package_is_named_by_its_path`, the order of the roots (`a_package_uses_its_own_root_and_those_before_it`) and of the tests (`a_package_s_tests_keep_the_order_of_the_roots`), an interface is a contract by name (`an_interface_is_a_contract_by_name`), a chip's bootstrap where the image's maker looks (`a_chip_s_bootstrap_is_the_package_the_image_s_maker_names`), no circle of folders at any level (`no_folders_of_one_level_use_one_another_in_a_circle`), the roles, which follow from the paths (`every_package_has_the_role_its_path_says`, `every_chip_and_hil_package_depends_only_on_what_its_role_allows`), the edge rules (`portable_depends_on_no_protocol_and_no_chip`, `the_espressif_family_depends_on_no_chip`, `no_normal_edge_reaches_an_image_or_a_program`, `no_product_package_reaches_a_host_tool`), `the_name_rule_tells_libraries_from_programs_by_their_binary_targets` | build |
| | The analyzer names no vendor, no chip and nothing of this repository but `portable/`: `layers/` `the_analyzer_takes_only_the_analyzer_and_portable` (a package under `analysis/` depends, by every edge, only on `analysis/` and `portable/`) | build |
| | Its words, in names, comments and printed text | review |
| | A recipe names packages of `build/` alone and reaches nothing that fetches, reads a vendor's file or starts a program: `layers/` `a_recipe_names_what_an_image_is_made_with_and_opens_nothing_outside`; it compiles no product crate: `no_build_recipe_compiles_a_product_crate` | build |
| | `host-os/` stands on `portable/` alone: `layers/` `the_computers_system_takes_portable_alone` | build |
| | That a package lies with the most specific thing it knows | review |
| | `build/` stands on `portable/`, `analysis/` and `host-os/`: `layers/` `what_an_image_is_made_with_stands_below_every_program`, whose list names the two edges of one test into a chip's code | build |
| | A library of `portable/` lies in a group, and a group stands on `values/` and itself: `layers/` `a_library_of_portable_lies_in_a_group`, `a_group_of_portable_stands_on_values_and_itself`; that it answers the group's question | build; review |
| | `board/` knows of no laboratory: `layers/` `a_board_needs_no_laboratory` (no package of it takes one of `lab/`, by any edge); the clients of the LAB service do not reach it: `lab_service_boundary.rs` `clients_reach_the_hardware_only_through_the_lab_service`; `cargo fw` and `hil/host` know of a laboratory by `lab/access` alone, and beside the service nothing else opens a board: `layers/` `who_works_on_a_board_knows_of_the_laboratory_by_the_way_to_it_alone`, `lab_service_boundary.rs` `a_board_is_opened_by_the_service_and_by_the_way_to_a_board_alone` | build |
| | Lints: `wildcard_imports`, `enum_glob_use`, `macro_use_extern_crate`, `unused_macro_rules`, `unexpected_cfgs` | build |
| | A module read by one crate lives in that crate; `portable/` holds no mechanism of the platform | review |
| | A product takes test support for tests alone: `layers/` `test_support_is_reached_only_by_tests` | build |
| | That the maker of a proof lies with it, that data lies with what it tells of, that programs lie only in their roots, that no product crate holds a tool's code behind a feature, that a derived value is computed once | review |
| | That a page's relative link leads to a file and its anchor to a heading: `links.rs` `every_relative_link_of_a_page_leads_somewhere` | build |
| Names of standard mechanisms | The lint `non_ascii_idents` | build |
| | The names themselves | review |
| HIL | `lab_service_boundary.rs`; `layers/`: `hil_roles_keep_radio_out_of_the_framework_and_images_on_oer`, `every_hil_image_is_on_oer`; `oer_protocols_host_link_device::service!` gives every endpoint its handler | build |
| | That the HIL core stores nothing and knows no scenario | review |
