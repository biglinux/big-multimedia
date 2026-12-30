# relm4 0.11.0, patched

A copy of the relm4 0.11.0 library from crates.io, with one code change in
`src/runtime_util.rs`: before a component's shutdown sender is added to the
global `SHUTDOWN_SENDERS` list, the senders of components that have already
shut down are dropped. Upstream only drains that list in `shutdown_all`, so each
component launched during a session keeps its channel until the process ends.
Pruning occurs at the next component launch, so the senders of the last ones to
close stay until then.

`Cargo.toml` declares `rust-version = "1.100.0"`, the workspace MSRV, in place
of upstream's 1.93, so the whole build states one minimum toolchain. The copy
leaves out upstream's examples, benches and tests, with their targets and
dev-dependencies.

Remove this directory and the `[patch.crates-io]` entry in the workspace
`Cargo.toml` when relm4 prunes the list itself.
