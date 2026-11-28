import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const rootDir = path.resolve(__dirname, "..");
const isWin = process.platform === "win32";
const exeSuffix = isWin ? ".exe" : "";

function run(cmd, args, opts = {}) {
  console.log(`\n[kova-package] $ ${cmd} ${args.join(" ")}`);
  const res = spawnSync(cmd, args, {
    cwd: rootDir,
    stdio: "inherit",
    shell: isWin && (cmd === "npx" || cmd === "npm"),
    ...opts,
  });
  if (res.error) {
    console.error(`[kova-package] Failed to spawn ${cmd}:`, res.error.message);
    process.exit(1);
  }
  if (res.status !== 0) {
    process.exit(res.status ?? 1);
  }
}

function getHostTriple() {
  const out = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const match = out.match(/^host:\s*(\S+)/m);
  if (!match) {
    throw new Error("Unable to detect Rust host triple from `rustc -vV`");
  }
  return match[1];
}

const hostTriple = getHostTriple();
console.log(`[kova-package] Host triple: ${hostTriple}`);

// 1. Build release kova-mcp sidecar binary
run("cargo", ["build", "--release", "-p", "kova-mcp"]);

const srcBin = path.join(rootDir, "target", "release", `kova-mcp${exeSuffix}`);
if (!fs.existsSync(srcBin)) {
  throw new Error(`Expected built binary not found: ${srcBin}`);
}

// 2. Stage sidecar into src-tauri/binaries/kova-mcp-<triple>(.exe) for Tauri externalBin bundling
const binariesDir = path.join(rootDir, "src-tauri", "binaries");
fs.mkdirSync(binariesDir, { recursive: true });
const stagedBin = path.join(binariesDir, `kova-mcp-${hostTriple}${exeSuffix}`);
fs.copyFileSync(srcBin, stagedBin);
if (!isWin) {
  fs.chmodSync(stagedBin, 0o755);
}
console.log(`[kova-package] Staged sidecar: ${stagedBin}`);

// 3. Build & bundle Tauri desktop app using a temporary JSON override file
//    (avoids Windows cmd.exe stripping quotes from inline JSON --config strings).
const extraArgs = process.argv.slice(2);
const hasExplicitBundles = extraArgs.some((a) => a === "--bundles" || a.startsWith("--bundles="));

const defaultPlatformTargets =
  process.platform === "darwin"
    ? ["app"]
    : process.platform === "win32"
      ? ["nsis"]
      : ["appimage", "deb"];

const overrideConfig = {
  bundle: {
    ...(hasExplicitBundles ? {} : { targets: defaultPlatformTargets }),
    externalBin: ["binaries/kova-mcp"],
  },
};

const overrideRelPath = path.join("src-tauri", ".tauri.package.override.json");
const overrideAbsPath = path.join(rootDir, overrideRelPath);
fs.writeFileSync(overrideAbsPath, JSON.stringify(overrideConfig, null, 2) + "\n", "utf8");

try {
  run("npx", ["tauri", "build", "--config", overrideRelPath, ...extraArgs]);
} finally {
  // Clean up temporary staged binary & override config so workspace stays clean
  fs.rmSync(binariesDir, { recursive: true, force: true });
  fs.rmSync(overrideAbsPath, { force: true });
}

console.log("\n[kova-package] Packaging complete!");
