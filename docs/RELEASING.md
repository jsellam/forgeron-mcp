# Releasing Forgeron MCP

Releases are built by [dist](https://github.com/axodotdev/cargo-dist) 0.34 (`dist-workspace.toml`, generated `.github/workflows/release.yml`) and published to GitHub Releases, plus npm through the custom `publish-npm` job.

## One-time setup

1. **Repository URL.** `repository` in the root `Cargo.toml` and in `npm/forgeron-mcp/package.json`, and the install URLs in `README.md` and `docs/TECHNICAL.md`, use the placeholder `https://github.com/jsellam/forgeron-mcp`. Replace them with the real repository, then run `dist generate` (the installers download from that repository's releases).
2. **npm names.** The launcher is `forgeron-mcp` and the platform packages `forgeron-mcp-<os>-<cpu>`. Check they are free on npmjs.com. If they are not, use a scope (e.g. `@you/forgeron-mcp`, `@you/forgeron-mcp-darwin-arm64`): change `npm/forgeron-mcp/package.json` (name and `optionalDependencies`), the package prefix in `npm/forgeron-mcp/bin/forgeron-mcp.js` and `npm/build-packages.mjs`, and the `npx` lines of `README.md` and `docs/TECHNICAL.md`.
3. **Secret.** Add an npm automation token as the repository secret `NPM_TOKEN`. Without it the npm job fails after the GitHub release is published; the release itself is unaffected.

## Each release

1. Bump `version` in the root `Cargo.toml` (workspace) and `npm/forgeron-mcp/package.json` (and its `optionalDependencies`); `cargo build` to refresh `Cargo.lock`.
2. Make sure CI is green (`fmt`, `clippy -D warnings`, tests on Linux, macOS, Windows, binary size < 15 MB).
3. `dist plan` locally to check the artifact list.
4. Commit, tag `vX.Y.Z`, push the tag. `release.yml` builds the five targets, creates the GitHub release with archives, checksums and the shell / PowerShell installers, then runs `publish-npm.yml`.
5. Smoke test on a clean machine: the installer one-liner, `forgeron-mcp --version`, `npx -y forgeron-mcp --version`, and `claude mcp add` from the README.

## Local checks

```sh
dist build --artifacts=all --target aarch64-apple-darwin    # archives + installers in target/distrib
node npm/build-packages.mjs 0.1.0 <dir with forgeron-mcp-<target>/forgeron-mcp> /tmp/npm-out
```

The Linux targets are static musl builds; on GitHub runners dist cross-compiles the arm64 one, and the vendored xatlas C++ must compile there (it is plain C++11 with no system dependencies).
