#!/usr/bin/env node
// `pnpm tauri` runs the Tauri CLI through here so packages are only built by
// the scripts in build-scripts/build (Tauri's own AppImage bundler fails on
// several distros, #301). `--no-bundle` builds stay allowed (Flathub uses
// one); the build scripts call the CLI directly with `pnpm exec tauri`.
import { spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

export function bundleRequested(args) {
  if (args[0] === "bundle") return true;
  return args[0] === "build" && !args.includes("--no-bundle");
}

const MESSAGE = `SONE's packages are built by the scripts in build-scripts/build (they need Docker):

  pnpm build                          # every package (runs build-scripts/build/all.sh)
  ./build-scripts/build/deb.sh        # or one: deb.sh, rpm.sh, pacman.sh, appimage.sh

To compile the binary only: pnpm tauri build --no-bundle`;

function main() {
  const args = process.argv.slice(2);
  if (bundleRequested(args)) {
    console.error(MESSAGE);
    process.exit(1);
  }
  const result = spawnSync("tauri", args, { stdio: "inherit" });
  if (result.error) {
    console.error(result.error.message);
    process.exit(1);
  }
  if (result.signal) process.kill(process.pid, result.signal);
  process.exit(result.status ?? 1);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) main();
