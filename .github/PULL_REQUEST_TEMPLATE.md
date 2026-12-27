## What changes

<!-- The reason, and the effect for whoever uses Sumiya. A screenshot helps if the interface changes. -->

## Checks

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets --locked -- -D warnings`
- [ ] `cargo test --workspace --locked`
- [ ] `cargo test --locked -p sumiya --features headless`, if the interface or a service changed
- [ ] New texts in both `en.ftl` and `it.ftl`
- [ ] An entry in `CHANGELOG.md`, if the change can be noticed
