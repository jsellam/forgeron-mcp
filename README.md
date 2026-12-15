# MeshForge

MeshForge is a headless, CPU-only 3D modeling engine for low-poly game assets, built to be driven by LLM agents. It is one native binary that runs as a daemon holding the scene, as an MCP server (stdio and Streamable HTTP), and as a CLI.

> Status: under construction (milestone M0, skeleton).

## Build

```sh
cargo build --release
./target/release/meshforge tools          # list the tools
./target/release/meshforge tools server_info
```

## Conventions

Meters, right-handed, +Y up, asset front faces +Z (glTF conventions). Rotations are Euler angles in degrees, XYZ order.

## Documentation

- `docs/DECISIONS.md`: design decisions taken during implementation.
