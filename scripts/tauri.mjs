#!/usr/bin/env node
// `pnpm tauri` runs the Tauri CLI through here so its built-in AppImage
// bundler can't be used: it fails on several distros (#301) and its
// AppImages don't run everywhere. The AppImage comes from build-scripts.
import { spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

export function appImageRequested(args) {
  if (args[0] !== "build" && args[0] !== "bundle") return false;
  const values = [];
  for (let i = 1; i < args.length; i++) {
    const arg = args[i];
    if (arg === "--bundles" || arg === "-b") {
      while (i + 1 < args.length && !args[i + 1].startsWith("-")) values.push(args[++i]);
    } else if (arg.startsWith("--bundles=")) {
      values.push(arg.slice("--bundles=".length));
    }
  }
  return values
    .flatMap((v) => v.split(","))
    .some((v) => v.trim().toLowerCase() === "appimage");
}

const MESSAGE = `SONE's AppImage can't be built with \`tauri build\`.
Build it with the script, which needs Docker:

  ./build-scripts/build/appimage.sh

For native packages use \`pnpm tauri build --bundles deb,rpm\`.`;

function main() {
  const args = process.argv.slice(2);
  if (appImageRequested(args)) {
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
