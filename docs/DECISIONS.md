# Design decisions

Decisions taken where the specification left a detail open (spec §0.3). Newest last.

## M0

- **D1. Toolchain.** Pinned to Rust 1.97.1 (`rust-toolchain.toml`), edition 2024, resolver 3.
- **D2. Error type lives in `mf-core`.** `ToolError`/`ErrorCode` are defined in `mf-core::error` (still I/O-free) and re-exported by `mf-tools`, so geometry operations can return the same structured errors as tools without a conversion layer.
- **D3. Common parameters are handled by the registry.** `agent_id` and `expected_version` are stripped from the arguments before the typed parameter struct is deserialized, and injected into every generated JSON Schema. Parameter structs use `deny_unknown_fields`, so a misspelled parameter fails with `INVALID_ARGUMENT` instead of being ignored.
- **D4. Inline JSON Schemas.** Schemas are generated with `schemars` (draft 2020-12) with `inline_subschemas = true`, so MCP clients that do not resolve `$ref` still see complete parameter descriptions.
- **D5. Serialization format.** `bincode` 3.0.0 is an unmaintained tombstone release, so persistence uses `postcard` 1.x.
