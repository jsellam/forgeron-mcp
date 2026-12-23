#!/usr/bin/env node
// Build the npm packages for a release.
//
//   node npm/build-packages.mjs <version> <binaries-dir> <out-dir>
//
// <binaries-dir> holds one native binary per target, named as dist's archives are
// (forgeron-mcp-<target triple>/forgeron-mcp[.exe], or extracted archives with that layout).
// Writes <out-dir>/forgeron-mcp (the launcher package) and <out-dir>/forgeron-mcp-<os>-<cpu>
// for every target found, each ready for `npm publish`.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const TARGETS = {
  "aarch64-apple-darwin": ["darwin", "arm64"],
  "x86_64-apple-darwin": ["darwin", "x64"],
  "aarch64-unknown-linux-musl": ["linux", "arm64"],
  "x86_64-unknown-linux-musl": ["linux", "x64"],
  "x86_64-pc-windows-msvc": ["win32", "x64"],
};

const [version, binDir, outDir] = process.argv.slice(2);
if (!version || !binDir || !outDir) {
  console.error("usage: node npm/build-packages.mjs <version> <binaries-dir> <out-dir>");
  process.exit(2);
}
const here = path.dirname(fileURLToPath(import.meta.url));
const launcher = JSON.parse(fs.readFileSync(path.join(here, "forgeron-mcp", "package.json"), "utf8"));
fs.mkdirSync(outDir, { recursive: true });

const found = [];
for (const [triple, [os, cpu]] of Object.entries(TARGETS)) {
  const exe = os === "win32" ? "forgeron-mcp.exe" : "forgeron-mcp";
  const src = path.join(binDir, `forgeron-mcp-${triple}`, exe);
  if (!fs.existsSync(src)) continue;
  const name = `forgeron-mcp-${os}-${cpu}`;
  const dir = path.join(outDir, name);
  fs.mkdirSync(path.join(dir, "bin"), { recursive: true });
  fs.copyFileSync(src, path.join(dir, "bin", exe));
  fs.chmodSync(path.join(dir, "bin", exe), 0o755);
  fs.writeFileSync(
    path.join(dir, "package.json"),
    JSON.stringify(
      {
        name,
        version,
        description: `Forgeron MCP native binary for ${os}-${cpu}`,
        license: launcher.license,
        repository: launcher.repository,
        os: [os],
        cpu: [cpu],
        files: [`bin/${exe}`],
        preferUnplugged: true,
      },
      null,
      2
    ) + "\n"
  );
  found.push(name);
}
if (found.length === 0) {
  console.error(`no binaries found under ${binDir} (expected forgeron-mcp-<target>/forgeron-mcp)`);
  process.exit(1);
}

const main = path.join(outDir, "forgeron-mcp");
fs.mkdirSync(path.join(main, "bin"), { recursive: true });
fs.copyFileSync(path.join(here, "forgeron-mcp", "bin", "forgeron-mcp.js"), path.join(main, "bin", "forgeron-mcp.js"));
fs.chmodSync(path.join(main, "bin", "forgeron-mcp.js"), 0o755);
const readme = path.join(here, "..", "README.md");
if (fs.existsSync(readme)) fs.copyFileSync(readme, path.join(main, "README.md"));
launcher.version = version;
launcher.optionalDependencies = Object.fromEntries(Object.keys(launcher.optionalDependencies).map((n) => [n, version]));
fs.writeFileSync(path.join(main, "package.json"), JSON.stringify(launcher, null, 2) + "\n");
console.log(`built forgeron-mcp@${version} with ${found.join(", ")}`);
