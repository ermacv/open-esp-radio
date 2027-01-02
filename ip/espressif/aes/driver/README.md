# Espressif's AES engine

`oer-ip-espressif-aes-driver` runs the CPU's Typical mode of the AES accelerator (`../block`) as
a synchronous AES-128 engine (`oer_portable_crypto_contracts_engine::block::Aes128Engine`). It
names no chip.

```text
AesBlocks::new(accelerator, supply, counter)   off
    .with_key(key, |keyed| ...)                on, the key in it, for as long as the closure runs
        keyed.encrypt(block), .decrypt(block)  one block, ended on return
```

- **What it is given.** The accelerator's registers, shut and lent, and its `Supply`: the interface by which the block
  asks its chip for the gate and the reset. On the S31 it is the root's `AesSupply`, over AES's view
  of the crypto clocks; the composition's `crypto::aes_engine` builds the engine in the task that
  owns them. The engine runs on the hart its composition places the AES owner on and never yields.
- **A key** switches the accelerator on from its reset: the interrupt, DMA and the pseudo-rounds
  off, the block held against RSA_DS, `STATE` checked, the key written. A caller has the keyed
  engine by reference alone, so the key cannot stay behind it.
- **A block** is written, started and waited for in place on the `STATE` flag within
  `BLOCK_SETTLE`, 10 us; its site has the measurements. The mode word is written when the direction
  changes.
- **A stop.** A block still working at the end of the settle is `AesStop::Timeout`, any status but
  idle or working `AesStop::InvalidState`. The caller sees `EngineStopped`; what was observed is
  the engine's record (`last_stop`). The block is erased, and later blocks of the run answer the
  stop and touch nothing.
- **Every way out** of a run, its end, a stop or a key that was refused, resets the accelerator,
  which erases its output, writes zeros over the key and the input, and closes the gate. The next
  key starts it as the first did.

The tests run it over the journal of the block's words, answered by a model whose cipher is
RustCrypto's, with the shared RFC 3394 conformance.
