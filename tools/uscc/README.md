# `tools/uscc` — UnrealScript Phase 02 compiler

`uscc` scans `Classes/**/*.uc` in the checked-out `havaianasdestruido/p2unrealscript` tree and emits one deterministic, versioned IR file per script package. Run it with:

```sh
cargo test --manifest-path tools/uscc/Cargo.toml
cargo run --release --manifest-path tools/uscc/Cargo.toml -- p2script .build/scripts
```

Outputs:

- `<Package>.usir.json`: class source, token stream with source positions, class/superclass, top-level declaration inventory, and extracted `#exec` commands and attributes.
- `scripts-index.json`: compact package/class counts used by the site pipeline.
- `compile-report.json`: complete class/package inventory, dependency order, `.int`/`.ini` inventory, `#exec` count, and original-package comparison status.

The compiler decodes UTF-8 and BOM-marked UTF-16LE/UTF-16BE sources (needed by some fork files). It fails on unsupported encodings, unterminated comments/strings, missing class declarations/headers, duplicate class names within a package, or package inheritance cycles. Package order is derived from cross-package superclass dependencies. `#exec` references are recorded as metadata; the compiler does not import or embed assets. Delimiter/parser recovery diagnostics are retained per class and summarized in `compile-report.json` rather than silently dropping the source; the source and complete token stream remain available to downstream compiler/runtime stages.

## Important format and compatibility boundary

This implementation is the documented **fallback IR** from Phase 02, not a UE2 binary package compiler. A UE2 `.u` requires compatible package tables and UnrealScript bytecode (`EX_*`) serialization. The public script fork contains source `.uc`, `.upkg` packaging descriptors and a few auxiliary files; its packaging descriptors do not supply the game engine's native type definitions. The generated `.usir.json` files must not be renamed to `.u` or consumed as native UE2 packages. Comparison with desktop exports is not a build gate for this source-to-IR path; if such reference data is later available, it can be added as an optional compatibility test.

The IR preserves complete `.uc` source and lexical tokens so the runtime/compiler can evolve without losing source fidelity. `#exec` asset references are available in the IR for resolution against Phase 04 assets. `.int` and `.ini` files are inventoried, not interpreted or bundled by this compiler.

## Public tooling research

- [unreal-archive/unrealscript-browser](https://github.com/unreal-archive/unrealscript-browser) publishes an MIT-licensed ANTLR4 UnrealScript grammar. It is a useful grammar reference, but adopting it in the Rust CI compiler would introduce ANTLR/runtime generation dependencies and still would not provide UE2 package serialization.
- [S-Arkh/OpenUCC-Public](https://github.com/S-Arkh/OpenUCC-Public) is an MIT-licensed C++17 UE2/Lineage II compiler and package tool. Its own portable build instructions require a target `Core.u` (and sometimes other target dependencies) supplied by the user. The Postal2WASM source fork does not include those compiled engine packages, so this is not a self-contained, reproducible CI backend for this repository.
- [omka-1337/ue2tools](https://github.com/omka-1337/ue2tools) documents and reads UE2 package/bytecode structures in Python, but is a reader/decompiler, not a source compiler.

These projects are references rather than vendored code. No game binaries or package files are downloaded or redistributed by this pipeline.

### Phase 02 gate still open

The remaining acceptance gates are (1) full UnrealScript 2.x grammar/type/name resolution and UE2 `EX_*`/package serialization, (2) all scripts loading against original game packages, and (3) a non-blocking diff against original `.u` export tables. They require a compatible backend and reference `.u` files/export manifests that are not present in the source fork. The CI report records `originalPackageComparison.compared: false`; this is deliberate and must not be represented as a passing comparison.
