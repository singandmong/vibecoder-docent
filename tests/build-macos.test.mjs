import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, mkdir, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  APP_BUNDLE_ID, cargoWorkspaceVersion, checkVersions, ensureReplaceableApp, infoPlist, parseArgs, pickTargets,
} from "../scripts/build-macos.mjs";

test("Cargo 작업공간 버전은 [workspace.package] 에서만 읽는다", () => {
  const toml = '[workspace]\nmembers = []\n\n[workspace.package]\nedition = "2024"\nversion = "1.2.3"\n\n[workspace.dependencies]\nx = { version = "9.9.9" }\n';
  assert.equal(cargoWorkspaceVersion(toml), "1.2.3");
  assert.throws(() => cargoWorkspaceVersion('[package]\nversion = "1.2.3"\n'), /workspace\.package/);
  assert.throws(() => cargoWorkspaceVersion('[workspace.package]\nedition = "2024"\n[x]\nversion = "1.0.0"\n'), /workspace\.package/);
});

test("버전 셋과 태그가 맞지 않으면 실패한다", () => {
  assert.equal(checkVersions({ cargo: "1.0.0", tauri: "1.0.0", pkg: "1.0.0" }), "1.0.0");
  assert.equal(checkVersions({ cargo: "1.0.0-rc.3", tauri: "1.0.0-rc.3", pkg: "1.0.0-rc.3", tag: "v1.0.0-rc.3" }), "1.0.0-rc.3");
  assert.throws(() => checkVersions({ cargo: "1.0.0", tauri: "1.0.0", pkg: "1.0.0", tag: "v1.0.0-rc.3" }), /tag v1\.0\.0-rc\.3/);
  assert.throws(() => checkVersions({ cargo: "1.0.0-rc.3", tauri: "1.0.0-rc.3", pkg: "1.0.0-rc.3", tag: "v1.0.0" }), /tag v1\.0\.0=1\.0\.0/);
  assert.equal(checkVersions({ cargo: "1.0.0", tauri: "1.0.0", pkg: "1.0.0", tag: "v1.0.0" }), "1.0.0");
  assert.throws(() => checkVersions({ cargo: "1.0.0", tauri: "0.38.4", pkg: "1.0.0" }), /tauri\.conf\.json=0\.38\.4/);
  assert.throws(() => checkVersions({ cargo: "1.0.0", tauri: "1.0.0", pkg: "0.9.0" }), /package\.json=0\.9\.0/);
  assert.throws(() => checkVersions({ cargo: "1.0.0", tauri: "1.0.0", pkg: "1.0.0", tag: "v1.0.1-rc.1" }), /tag v1\.0\.1-rc\.1/);
  for (const tag of ["1.0.0", "v1.0.0-beta.1", "v1.0", "v1.0.0-rc."]) {
    assert.throws(() => checkVersions({ cargo: "1.0.0", tauri: "1.0.0", pkg: "1.0.0", tag }), /vX\.Y\.Z/);
  }
  assert.deepEqual(parseArgs(["--tag", "v1.0.0-rc.1"], "/r"), { output: "/r/dist/Vibecoder Docent.app", tag: "v1.0.0-rc.1" });
  assert.throws(() => parseArgs(["--tag"], "/r"), /requires a value/);
});

test("설치된 target 으로 universal 여부를 고른다", () => {
  assert.deepEqual(pickTargets(["aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-pc-windows-msvc"]),
    { targets: ["aarch64-apple-darwin", "x86_64-apple-darwin"], archs: ["arm64", "x86_64"], universal: true });
  assert.deepEqual(pickTargets(["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"]),
    { targets: ["aarch64-apple-darwin"], archs: ["arm64"], universal: false });
  assert.deepEqual(pickTargets(["x86_64-apple-darwin"]), { targets: ["x86_64-apple-darwin"], archs: ["x86_64"], universal: false });
  assert.throws(() => pickTargets(["x86_64-pc-windows-msvc"]), /No macOS Rust target/);
});

test("Info.plist 는 번들 id, 이름, 버전, 최소 OS, 실행 파일을 담는다", () => {
  const plist = infoPlist({ version: "1.0.0" });
  const value = (key) => plist.match(new RegExp(`<key>${key}</key>\\s*<(?:string>([^<]*)</string|(true)/)>`))?.slice(1).find(Boolean);
  assert.equal(value("CFBundleIdentifier"), APP_BUNDLE_ID);
  assert.equal(value("CFBundleName"), "바이브코더 도슨트");
  assert.equal(value("CFBundleDisplayName"), "바이브코더 도슨트");
  assert.equal(value("CFBundleExecutable"), "docent-app");
  assert.equal(value("CFBundleShortVersionString"), "1.0.0");
  assert.equal(value("CFBundleVersion"), "1.0.0");
  assert.equal(value("LSMinimumSystemVersion"), "14.5");
  assert.equal(value("CFBundleIconFile"), "icon");
  assert.equal(value("NSHighResolutionCapable"), "true");
  assert.ok(value("LSApplicationCategoryType"));
  assert.match(infoPlist({ version: "1<&>" }), /<string>1&lt;&amp;&gt;<\/string>/);
});

test("출력 경로 안전 검사: .app, 프로젝트 폴더, 심볼릭 링크, 다른 번들 id", async () => {
  const dir = await mkdtemp(join(tmpdir(), "build-macos-"));
  try {
    const root = join(dir, "repo");
    const ids = { [join(dir, "ours.app/Contents/Info.plist")]: APP_BUNDLE_ID, [join(dir, "other.app/Contents/Info.plist")]: "com.example.other" };
    const readId = (plist) => ids[plist] ?? null;
    await assert.rejects(ensureReplaceableApp(join(dir, "out"), root, readId), /end in \.app/);
    await mkdir(join(dir, "ours.app/Contents"), { recursive: true });
    await mkdir(join(dir, "other.app/Contents"), { recursive: true });
    await writeFile(join(dir, "file.app"), "");
    await symlink(join(dir, "ours.app"), join(dir, "link.app"));
    await ensureReplaceableApp(join(dir, "new.app"), root, readId);
    await ensureReplaceableApp(join(dir, "ours.app"), root, readId);
    await assert.rejects(ensureReplaceableApp(join(dir, "other.app"), root, readId), /another application/);
    await assert.rejects(ensureReplaceableApp(join(dir, "file.app"), root, readId), /non-app output/);
    await assert.rejects(ensureReplaceableApp(join(dir, "link.app"), root, readId), /non-app output/);
    await assert.rejects(ensureReplaceableApp(join(dir, "proj.app"), join(dir, "proj.app"), readId), /project directory/);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
