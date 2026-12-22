// Builds `signiff-mcp` and puts it where Tauri's `externalBin` expects it:
// src-tauri/binaries/signiff-mcp-<target triple>[.exe]
//
//   node scripts/sidecar.mjs                          host target
//   node scripts/sidecar.mjs universal-apple-darwin   arm64 + x86_64 joined with lipo
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const out = join(root, "app", "src-tauri", "binaries");
const run = (cmd, args) => execFileSync(cmd, args, { cwd: root, stdio: "inherit" });

const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)[1];
const wanted = process.argv[2] ?? host;
const exe = (triple) => (triple.includes("windows") ? ".exe" : "");

function build(triple) {
  // The host build lands in target/release, a cross build in target/<triple>/release.
  const cross = triple !== host;
  run("cargo", ["build", "--release", "-p", "signiff-mcp", ...(cross ? ["--target", triple] : [])]);
  return join(root, "target", ...(cross ? [triple] : []), "release", `signiff-mcp${exe(triple)}`);
}

mkdirSync(out, { recursive: true });
const destination = join(out, `signiff-mcp-${wanted}${exe(wanted)}`);

if (wanted === "universal-apple-darwin") {
  const parts = ["aarch64-apple-darwin", "x86_64-apple-darwin"].map((triple) => {
    const built = build(triple);
    copyFileSync(built, join(out, `signiff-mcp-${triple}${exe(triple)}`));
    return built;
  });
  run("lipo", ["-create", "-output", destination, ...parts]);
} else {
  copyFileSync(build(wanted), destination);
}
console.log(`sidecar: ${destination}`);
