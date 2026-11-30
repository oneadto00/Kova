#!/usr/bin/env node
/**
 * Self-contained macOS packaging pipeline for Kova v2:
 * 1. Builds stripped release binaries for `kovad`, `kova` CLI, `kova-mcp`, `kova-db-sidecar`, `kova-docs-sidecar`
 * 2. Stages them into gitignored `src-tauri/binaries/<bin>-<target-triple>`
 * 3. Generates gitignored `src-tauri/macos.tauri.package.override.json` with `bundle.externalBin`
 * 4. Runs `tauri build --bundles app,dmg` to produce a self-contained Kova.app + .dmg
 */

import { execFileSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const desktopDir = path.resolve(__dirname, "..");
const repoRoot = path.resolve(desktopDir, "..", "..");
const tauriDir = path.join(desktopDir, "src-tauri");
const binariesDir = path.join(tauriDir, "binaries");
const overrideConfigPath = path.join(tauriDir, "macos.tauri.package.override.json");

function run(cmd, args, cwd) {
  console.log(`\n$ ${cmd} ${args.join(" ")}`);
  execFileSync(cmd, args, { cwd, stdio: "inherit" });
}

function hostTargetTriple() {
  const rustcOut = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const match = /^host:\s*(\S+)/m.exec(rustcOut);
  if (!match) {
    throw new Error("Could not determine rustc host target triple");
  }
  return match[1];
}

const targetTriple = hostTargetTriple();
const companionBins = [
  "kovad",
  "kova",
  "kova-mcp",
  "kova-db-sidecar",
  "kova-docs-sidecar",
];

console.log(`Packaging Kova v2 macOS bundle for target: ${targetTriple}`);

// 1. Build stripped release companion binaries
run(
  "cargo",
  [
    "build",
    "--release",
    ...companionBins.flatMap((b) => ["--bin", b]),
  ],
  repoRoot,
);

// 2. Stage companion binaries with Tauri target-triple suffix
rmSync(binariesDir, { recursive: true, force: true });
mkdirSync(binariesDir, { recursive: true });

const releaseDir = path.join(repoRoot, "target", "release");
for (const bin of companionBins) {
  const src = path.join(releaseDir, bin);
  if (!existsSync(src)) {
    throw new Error(`Expected release binary not found: ${src}`);
  }
  const dest = path.join(binariesDir, `${bin}-${targetTriple}`);
  copyFileSync(src, dest);
  chmodSync(dest, 0o755);
}

// 3. Write temporary gitignored Tauri bundle override declaring externalBin
const overrideConfig = {
  bundle: {
    externalBin: companionBins.map((b) => `binaries/${b}`),
  },
};
writeFileSync(overrideConfigPath, `${JSON.stringify(overrideConfig, null, 2)}\n`, "utf8");

// 4. Execute Tauri macOS build (.app + .dmg)
const tauriBin = path.join(desktopDir, "node_modules", ".bin", "tauri");
run(
  tauriBin,
  ["build", "--bundles", "app,dmg", "--config", overrideConfigPath],
  desktopDir,
);

// 5. Verify bundled macOS outputs
const bundleRoot = path.join(repoRoot, "target", "release", "bundle");
const appMacOsDir = path.join(bundleRoot, "macos", "Kova.app", "Contents", "MacOS");
const appResourcesModules = path.join(bundleRoot, "macos", "Kova.app", "Contents", "Resources", "modules");

for (const bin of ["kova-desktop", ...companionBins]) {
  const full = path.join(appMacOsDir, bin);
  if (!existsSync(full)) {
    throw new Error(`Missing bundled executable inside Kova.app: ${full}`);
  }
}
for (const mod of ["kova-db", "kova-docs", "kova-fullstack", "kova-git"]) {
  const manifest = path.join(appResourcesModules, mod, "module.toml");
  if (!existsSync(manifest)) {
    throw new Error(`Missing bundled module manifest inside Kova.app: ${manifest}`);
  }
}

const infoPlistPath = path.join(bundleRoot, "macos", "Kova.app", "Contents", "Info.plist");
if (!existsSync(infoPlistPath)) {
  throw new Error(`Missing Info.plist inside Kova.app: ${infoPlistPath}`);
}
const infoPlist = readFileSync(infoPlistPath, "utf8");
if (!infoPlist.includes("zh_CN") || !infoPlist.includes("CFBundleLocalizations")) {
  throw new Error(`Info.plist missing zh_CN localization declaration: ${infoPlistPath}`);
}

console.log(`\n✓ Self-contained macOS Kova.app & .dmg verified under: ${bundleRoot}`);
