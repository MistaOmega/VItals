# vitals-host

Lets a runtime tell the VItals benchmark what only the runtime knows: which
frames were generated, GPU time, copies, draws and shaders that weren't ready.
MIT, no dependencies.

```rust
// Once, at startup.
vitals_host::init("MyRuntime", env!("CARGO_PKG_VERSION"));

// Around the swap chain's Present.
let begin = vitals_host::now();
let hr = swap_chain.Present(sync_interval, flags);
if hr.0 == 0 {
    vitals_host::frame(&vitals_host::Frame {
        begin,
        end: vitals_host::now(),
        kind: vitals_host::Kind::Rendered, // or Generated
        gpu_us: Some(gpu_time),
        shader_misses: Some(dropped_draws),
        ..Default::default()
    });
}
```

- Leave out what you don't measure. VItals shows it as not known and never guesses.
- These figures explain hitches. They don't change the score while VItals can time
  Present itself, so every runtime is measured the same way.
- `frame` is lock-free: one atomic add and nine stores into a 1 MB ring in shared memory,
  `Local\VItals-1-<pid>`. Without `init` it does nothing.
- Windows and Wine only for now. Elsewhere every call does nothing.
