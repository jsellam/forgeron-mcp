#!/usr/bin/env node
// Launcher: runs the native forgeron-mcp binary from the platform package npm installed
// (one of the optionalDependencies), forwarding arguments, stdio, exit code and signals.
"use strict";
const { spawn } = require("child_process");
const path = require("path");

const exe = process.platform === "win32" ? "forgeron-mcp.exe" : "forgeron-mcp";
const pkg = `forgeron-mcp-${process.platform}-${process.arch}`;

let bin = process.env.FORGERON_MCP_BINARY;
if (!bin) {
  try {
    bin = path.join(path.dirname(require.resolve(`${pkg}/package.json`)), "bin", exe);
  } catch {
    console.error(
      `forgeron-mcp: no prebuilt binary for ${process.platform}-${process.arch} (package ${pkg} is not installed).\n` +
        "Supported: darwin-arm64, darwin-x64, linux-arm64, linux-x64, win32-x64. " +
        "If you installed with --no-optional, reinstall without it; otherwise see the README for the shell installer."
    );
    process.exit(1);
  }
}

const child = spawn(bin, process.argv.slice(2), { stdio: "inherit", windowsHide: true });
for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(sig, () => {
    if (!child.killed) child.kill(sig);
  });
}
child.on("error", (e) => {
  console.error(`forgeron-mcp: cannot run ${bin}: ${e.message}`);
  process.exit(1);
});
child.on("exit", (code, signal) => {
  if (signal) process.kill(process.pid, signal);
  else process.exit(code ?? 1);
});
