# Espressif's SHA engine

`oer-ip-espressif-sha-driver` runs the CPU's Typical mode of the SHA accelerator (`../block`) as
an engine of SHA-1 and SHA-256 (`oer_portable_crypto_contracts_engine::hash::HashEngine`). It names
no chip.

```text
ShaBlocks::new(accelerator, supply, counter)    off
    .with_run(|run| ...)                        on, for as long as the closure runs
        run.write(&words)                       the first words of the block, the others stay
        run.compress(origin, &mut state)        one block, ended on return
```

- **What it is given.** The accelerator's registers, shut and lent, and its `Supply`: the interface by which the block
  asks its chip for the gate and the reset. On the S31 it is the root's `ShaSupply`, over SHA's view
  of the crypto clocks; the composition's `crypto::sha_engine` builds the engine in the task that
  owns them. The engine runs on the hart its composition places the SHA owner on and never yields.
- **A run** switches the accelerator on from its reset, whose zeros are the run's first block: the
  interrupt off, the block held against RSA_DS and HMAC, the hash selected. A caller has the run by
  reference alone, so nothing of it can stay behind.
- **A block** is hashed from the accelerator's own initial state, from a state that is given, or from
  the one in the place of the answer. It is waited for in place on the `BUSY` flag within
  `BLOCK_SETTLE`, 20 us; its site has the measurements. The message stays in the accelerator behind a
  calculation, so a run stores of its next block what differs. SHA-1 stores and reads five words
  of state. The bus is nine tenths of a block's time: a word that is not stored is what a run
  saves.
- **A stop.** A block still calculated at the end of the settle is `ShaStop::Timeout`. The caller
  sees `EngineStopped`; what was observed is the engine's record (`last_stop`). Later blocks of the
  run answer the stop and touch nothing.
- **Every way out** of a run is the accelerator's reset, which leaves zeros in both memories, and
  its gate closed. The next run starts it as the first did.

The tests run it over the journal of the block's words, answered by a model whose compressions are
RustCrypto's, with the shared conformance of hashes, HMAC and PBKDF2.
