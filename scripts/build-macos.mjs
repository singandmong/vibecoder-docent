#!/usr/bin/env node
// macOS 앱 빌드(계획 §7, P5 계약 7): Tauri 앱과 `docent` 를 한 `.app` 에 담고 서명한 뒤 DMG 를 만든다.
// 서명은 DOCENT_CODESIGN_IDENTITY 가 있으면 그 인증서(릴리스 CI, ADR 0098), 없으면 ad-hoc.
// Tauri CLI 없이 cargo 로 빌드하고 Info.plist 는 여기서 쓴다. 두 macOS target 이 있으면 `lipo` 로 universal.
import { copyFile, lstat, mkdir, mkdtemp, readFile, rename, rm, symlink, writeFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { execFileSync } from "node:child_process";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const APP_NAME = "Vibecoder Docent";
export const APP_BUNDLE_ID = "com.vibecoder.docent";
export const DISPLAY_NAME = "바이브코더 도슨트";
export const MIN_MACOS = "14.5";
// 앱 실행 파일(cargo 바이너리 이름 그대로). 앱은 같은 폴더의 `docent` 만 찾는다(crates/docent-app/src/app.rs).
export const APP_EXECUTABLE = "docent-app";
const ICON = "icon";
const MAC_TARGETS = { "aarch64-apple-darwin": "arm64", "x86_64-apple-darwin": "x86_64" };

function usage() {
  console.log([
    "Usage: node scripts/build-macos.mjs [--output <path.app>] [--tag v1.0.0-rc.1]",
    "Builds a signed (not notarized) macOS app bundle and DMG: DOCENT_CODESIGN_IDENTITY (and DOCENT_CODESIGN_KEYCHAIN) if set, otherwise ad-hoc.",
    "Universal when both aarch64-apple-darwin and x86_64-apple-darwin targets are installed; otherwise one architecture (universal: false).",
  ].join("\n"));
}

export function parseArgs(args, root = ROOT) {
  const options = { output: join(root, "dist", `${APP_NAME}.app`), tag: null };
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (arg === "--help" || arg === "-h") return { help: true };
    if (arg === "--output" || arg === "--tag") {
      const value = args[index + 1];
      if (!value || value.startsWith("--")) throw new Error(`${arg} requires a value.`);
      if (arg === "--output") options.output = resolve(value);
      else options.tag = value;
      index += 1;
      continue;
    }
    throw new Error(`Unknown argument: ${arg}`);
  }
  return options;
}

/** `Cargo.toml` 의 `[workspace.package]` `version`. */
export function cargoWorkspaceVersion(toml) {
  const section = toml.match(/^\[workspace\.package\]\s*$([\s\S]*?)(?=^\[|(?![\s\S]))/m);
  const version = section?.[1].match(/^version\s*=\s*"([^"]+)"/m)?.[1];
  if (!version) throw new Error("Cargo.toml has no [workspace.package] version.");
  return version;
}

/** 버전 원천은 Cargo 작업공간. `tauri.conf.json`, `package.json`, 그리고 주어지면 태그(`v` 를 뗀 값 전체, `-rc.N` 포함)가 같아야 한다. */
export function checkVersions({ cargo, tauri, pkg, tag = null }) {
  const wrong = [["tauri.conf.json", tauri], ["package.json", pkg]].filter(([, v]) => v !== cargo);
  if (tag !== null) {
    const version = tag.match(/^v(\d+\.\d+\.\d+(?:-rc\.\d+)?)$/)?.[1];
    if (!version) throw new Error(`Tag must look like vX.Y.Z or vX.Y.Z-rc.N: ${tag}`);
    if (version !== cargo) wrong.push([`tag ${tag}`, version]);
  }
  if (wrong.length) {
    throw new Error(`Version mismatch with Cargo workspace ${cargo}: ${wrong.map(([n, v]) => `${n}=${v}`).join(", ")}`);
  }
  return cargo;
}

/** 설치된 target 목록 → 빌드할 macOS target 과 universal 여부. */
export function pickTargets(installed) {
  const targets = Object.keys(MAC_TARGETS).filter((t) => installed.includes(t));
  if (!targets.length) throw new Error("No macOS Rust target installed (aarch64-apple-darwin or x86_64-apple-darwin).");
  return { targets, archs: targets.map((t) => MAC_TARGETS[t]), universal: targets.length === 2 };
}

const xml = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

export function infoPlist({ version, executable = APP_EXECUTABLE, iconFile = ICON }) {
  const entries = [
    ["CFBundleDevelopmentRegion", "ko"],
    ["CFBundleDisplayName", DISPLAY_NAME],
    ["CFBundleExecutable", executable],
    ["CFBundleIconFile", iconFile],
    ["CFBundleIdentifier", APP_BUNDLE_ID],
    ["CFBundleInfoDictionaryVersion", "6.0"],
    ["CFBundleName", DISPLAY_NAME],
    ["CFBundlePackageType", "APPL"],
    ["CFBundleShortVersionString", version],
    ["CFBundleVersion", version],
    ["LSApplicationCategoryType", "public.app-category.developer-tools"],
    ["LSMinimumSystemVersion", MIN_MACOS],
    ["NSHighResolutionCapable", true],
  ];
  const body = entries.map(([k, v]) => `\t<key>${k}</key>\n\t${v === true ? "<true/>" : `<string>${xml(v)}</string>`}`).join("\n");
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
${body}
</dict>
</plist>
`;
}

/** 출력 경로 검사(0.x 와 같음): `.app` 로 끝나고, 프로젝트 폴더가 아니고, 있으면 우리 번들 id 인 폴더여야 교체한다. */
export async function ensureReplaceableApp(output, root = ROOT, readId = plistValue) {
  if (!output.endsWith(".app")) throw new Error("--output must end in .app.");
  if (output === root || output === dirname(root)) throw new Error("Refusing to replace a project directory.");
  const existing = await lstat(output).catch(() => null);
  if (existing && (!existing.isDirectory() || existing.isSymbolicLink())) {
    throw new Error(`Refusing to replace non-app output: ${output}`);
  }
  if (existing && readId(join(output, "Contents/Info.plist"), "CFBundleIdentifier") !== APP_BUNDLE_ID) {
    throw new Error(`Refusing to replace another application: ${output}`);
  }
}

function plistValue(plist, key) {
  try {
    return execFileSync("/usr/bin/plutil", ["-extract", key, "raw", "-o", "-", plist], { encoding: "utf8" }).trim();
  } catch {
    return null;
  }
}

const run = (cmd, args, opts = {}) => execFileSync(cmd, args, { stdio: "inherit", ...opts });
const read = (cmd, args) => execFileSync(cmd, args, { encoding: "utf8" }).trim();

function installedTargets() {
  try {
    return read("rustup", ["target", "list", "--installed"]).split("\n").map((s) => s.trim());
  } catch {
    // rustup 이 없으면 rustc 의 host 하나.
    return [read("rustc", ["-vV"]).match(/^host: (\S+)/m)?.[1]].filter(Boolean);
  }
}

async function sha256(path) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest("hex");
}

function verifyBundle(app, { version, archs }) {
  run("codesign", ["--verify", "--deep", "--strict", app]);
  const plist = join(app, "Contents/Info.plist");
  const id = plistValue(plist, "CFBundleIdentifier");
  const found = plistValue(plist, "CFBundleShortVersionString");
  if (id !== APP_BUNDLE_ID || found !== version) throw new Error(`Bundle id/version mismatch in DMG: ${id} ${found}`);
  const want = [...archs].sort().join(" ");
  for (const exe of [APP_EXECUTABLE, "docent"]) {
    const got = read("lipo", ["-archs", join(app, "Contents/MacOS", exe)]).split(/\s+/).sort().join(" ");
    if (got !== want) throw new Error(`${exe} slices are "${got}", expected "${want}".`);
  }
}

async function main() {
  if (process.platform !== "darwin") throw new Error("This build script must run on macOS.");
  const options = parseArgs(process.argv.slice(2));
  if (options.help) return usage();
  const { output, tag } = options;
  await ensureReplaceableApp(output);

  const version = checkVersions({
    cargo: cargoWorkspaceVersion(await readFile(join(ROOT, "Cargo.toml"), "utf8")),
    tauri: JSON.parse(await readFile(join(ROOT, "crates/docent-app/tauri.conf.json"), "utf8")).version,
    pkg: JSON.parse(await readFile(join(ROOT, "package.json"), "utf8")).version,
    tag,
  });
  const { targets, archs, universal } = pickTargets(installedTargets());
  if (!universal) console.warn(`universal: false — only ${targets[0]} is installed; this DMG is ${archs[0]}-only (test build).`);

  const targetDir = resolve(ROOT, process.env.CARGO_TARGET_DIR || "target");
  for (const target of targets) {
    run("cargo", ["build", "--locked", "--release", "-p", "docent", "-p", "docent-app", "--target", target], { cwd: ROOT });
  }

  const outputParent = dirname(output);
  await mkdir(outputParent, { recursive: true });
  const tempRoot = await mkdtemp(join(outputParent, ".docent-macos-build-"));
  const dmg = join(outputParent, `Vibecoder-Docent-${version}-macos-universal.dmg`);
  const mount = join(tempRoot, "mnt");
  try {
    const app = join(tempRoot, `${APP_NAME}.app`);
    await mkdir(join(app, "Contents/MacOS"), { recursive: true });
    await mkdir(join(app, "Contents/Resources"), { recursive: true });
    for (const exe of [APP_EXECUTABLE, "docent"]) {
      const slices = targets.map((t) => join(targetDir, t, "release", exe));
      const dest = join(app, "Contents/MacOS", exe);
      if (slices.length === 1) await copyFile(slices[0], dest);
      else run("lipo", ["-create", ...slices, "-output", dest]);
    }
    await copyFile(join(ROOT, "crates/docent-app/icons/icon.icns"), join(app, "Contents/Resources", `${ICON}.icns`));
    await writeFile(join(app, "Contents/Info.plist"), infoPlist({ version }));
    run("/usr/bin/plutil", ["-lint", "-s", join(app, "Contents/Info.plist")]);
    // Developer ID 서명과 공증이 아니므로 내려받은 앱은 처음 한 번 Gatekeeper 확인이 필요하다 (ADR 0073). DMG 를 만들기 전에 서명한다.
    // 릴리스 CI 는 DOCENT_CODESIGN_IDENTITY(자체 서명 인증서)로 서명해 macOS 권한이 업데이트 뒤에도 남게 한다. 없으면 임시(adhoc) 서명.
    const identity = process.env.DOCENT_CODESIGN_IDENTITY || "-";
    const keychain = identity !== "-" && process.env.DOCENT_CODESIGN_KEYCHAIN ? ["--keychain", process.env.DOCENT_CODESIGN_KEYCHAIN] : [];
    run("codesign", ["--force", "--deep", "--sign", identity, ...keychain, app]);
    run("codesign", ["--verify", "--deep", "--strict", app]);
    if (identity !== "-") {
      for (const path of [app, join(app, "Contents/MacOS/docent")]) {
        const requirement = execFileSync("codesign", ["-d", "-r-", path], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
        if (!requirement.includes("certificate")) throw new Error(`${path} is not signed with the certificate: ${requirement.trim()}`);
      }
    }

    if (await lstat(output).catch(() => null)) await rm(output, { recursive: true });
    await rename(app, output);

    const stage = join(tempRoot, "dmg");
    await mkdir(stage);
    run("ditto", [output, join(stage, `${APP_NAME}.app`)]);
    await symlink("/Applications", join(stage, "Applications"));
    run("hdiutil", ["create", "-volname", APP_NAME, "-srcfolder", stage, "-format", "UDZO", "-ov", dmg]);

    await mkdir(mount);
    run("hdiutil", ["attach", "-nobrowse", "-readonly", "-mountpoint", mount, dmg]);
    try {
      verifyBundle(join(mount, `${APP_NAME}.app`), { version, archs });
    } finally {
      run("hdiutil", ["detach", mount]);
    }
  } finally {
    await rm(tempRoot, { recursive: true, force: true });
  }

  const digest = await sha256(dmg);
  await writeFile(join(outputParent, "SHA256SUMS"), `${digest}  ${basename(dmg)}\n`);
  const size = (await lstat(dmg)).size;
  console.log(`${digest}  ${basename(dmg)}`);
  console.log(JSON.stringify({ app: output, dmg, version, targets, archs, universal, size, sha256: digest }));
  console.log("Not notarized. A downloaded copy needs a one-time Gatekeeper approval (right-click > Open, or xattr -dr com.apple.quarantine).");
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  main().catch((error) => {
    console.error(`macOS app build failed: ${error.stack || error.message}`);
    process.exitCode = 1;
  });
}
