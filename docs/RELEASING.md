# Releasing Forgeron MCP

Releases are built by [dist](https://github.com/axodotdev/cargo-dist) 0.34 (`dist-workspace.toml`, generated `.github/workflows/release.yml`) and published to GitHub Releases.

## Each release

1. Bump `version` in the root `Cargo.toml` (workspace); `cargo build` to refresh `Cargo.lock`. Add a `## vX.Y.Z` section to `CHANGELOG.md`: dist puts it at the top of the GitHub release.
2. Make sure CI is green (`fmt`, `clippy -D warnings`, tests on Linux, macOS, Windows, binary size < 15 MB).
3. `dist plan` locally to check the artifact list.
4. Commit, tag `vX.Y.Z`, push the tag. `release.yml` builds the five targets, creates the GitHub release with archives, checksums and the shell / PowerShell installers.
5. Smoke test on a clean machine: the installer one-liner, `forgeron-mcp --version`, and `claude mcp add` from the README.

## Local checks

```sh
dist build --artifacts=all --target aarch64-apple-darwin    # archives + installers in target/distrib
```

The Linux targets are glibc builds, each made natively on an Ubuntu 22.04 runner (x86_64 and arm64), so they need glibc 2.35 or newer.
