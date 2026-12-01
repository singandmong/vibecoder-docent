// macOS 앱 안 업데이트 도우미 (ADR 0081). 내려받기는 가짜 fetch, 설치 스크립트는 임시 폴더의 가짜 묶음으로 확인한다.
import assert from "node:assert/strict";
import test from "node:test";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { checkLatest } from "../app/update.mjs";

const { downloadVerified, installTarget, installerScript, isNewer, pickAsset, shellQuote, unzipAndVerify } = createRequire(import.meta.url)("../app/desktop/updater.cjs");

const BYTES = Buffer.from("fake zip");
const SHA = createHash("sha256").update(BYTES).digest("hex");
const BASE = "https://github.com/singandmong/vibecoder-docent/releases/download/v0.50.0";
const zipAsset = (arch, extra = {}) => ({ name: `Vibecoder-Docent-0.50.0-macos-${arch}.zip`, digest: `sha256:${SHA}`, browser_download_url: `${BASE}/Vibecoder-Docent-0.50.0-macos-${arch}.zip`, ...extra });
const check = (assets, arch = "arm64", current = "0.49.0") => checkLatest({ current, arch, fresh: true, fetchImpl: async () => new Response(JSON.stringify({ tag_name: "v0.50.0", assets })) });

test("the release check offers only a trusted app asset for this CPU", async () => {
	const both = [zipAsset("arm64"), zipAsset("x64")];
	for (const arch of ["arm64", "x64"]) {
		const info = await check(both, arch);
		assert.deepEqual(info.app, { url: `${BASE}/Vibecoder-Docent-0.50.0-macos-${arch}.zip`, sha256: SHA });
		assert.equal(info.appReason, undefined);
		assert.deepEqual(pickAsset(info, arch), info.app);
	}
	for (const assets of [[zipAsset("x64")], [zipAsset("arm64", { digest: null })], [zipAsset("arm64", { browser_download_url: "https://evil.example/Vibecoder-Docent-0.50.0-macos-arm64.zip" })]]) {
		const info = await check(assets);
		assert.equal(info.app, undefined);
		assert.ok(info.appReason);
		assert.equal(pickAsset(info, "arm64").reason, info.appReason);
	}
	const current = await check(both, "arm64", "0.50.0");
	assert.ok(current.app, "an app older than its server still gets the file");
	assert.equal(current.available, false);
});

test("the app re-checks the CPU, address and hash the server sent", () => {
	const info = { latest: "0.50.0", app: { url: `${BASE}/Vibecoder-Docent-0.50.0-macos-x64.zip`, sha256: SHA } };
	assert.match(pickAsset(info, "arm64").reason, /arm64/);
	const elsewhere = { latest: "0.50.0", app: { url: "http://127.0.0.1/Vibecoder-Docent-0.50.0-macos-x64.zip", sha256: SHA } };
	assert.ok(pickAsset(elsewhere, "x64").reason);
	assert.equal(pickAsset(elsewhere, "x64", { trustAnyUrl: true }).sha256, SHA);
	assert.ok(pickAsset({ ...info, app: { ...info.app, url: `${BASE}/../../../../../other/repo/Vibecoder-Docent-0.50.0-macos-x64.zip` } }, "x64").reason);
	assert.ok(pickAsset({ ...info, latest: "0.50.0; rm -rf /" }, "x64").reason);
	assert.ok(pickAsset({ ...info, app: { ...info.app, sha256: "abc" } }, "x64").reason);
	assert.equal(isNewer("0.50.0", "0.9.0"), true);
	assert.equal(isNewer("0.50.0", "0.50.0"), false);
});

test("a download that does not match its sha256 is refused and deleted", async (t) => {
	const dir = await mkdtemp(join(tmpdir(), "docent-mac-dl-"));
	t.after(() => rm(dir, { recursive: true, force: true }));
	const dest = join(dir, "app.zip");
	const fetchImpl = async () => new Response(Buffer.from("tampered"));
	await assert.rejects(downloadVerified({ url: "https://x/y.zip", sha256: SHA, dest, fetchImpl }), /sha256/);
	assert.equal(existsSync(dest), false);
	await downloadVerified({ url: "https://x/y.zip", sha256: SHA, dest, fetchImpl: async () => new Response(BYTES) });
	assert.deepEqual(await readFile(dest), BYTES);
});

test("an unzipped bundle must be signed, ours, and the announced version", async (t) => {
	const dir = await mkdtemp(join(tmpdir(), "docent-mac-zip-"));
	t.after(() => rm(dir, { recursive: true, force: true }));
	await mkdir(join(dir, "Vibecoder Docent.app"));
	const run = (id, version, signed = true) => async (file, args) => {
		if (file.endsWith("codesign") && !signed) throw new Error("bad signature");
		return file.endsWith("plutil") ? `${args[1] === "CFBundleIdentifier" ? id : version}\n` : "";
	};
	const verify = (fake) => unzipAndVerify({ zip: "z", dir, version: "0.50.0", run: fake });
	assert.equal(await verify(run("com.vibecoder.docent", "0.50.0")), join(dir, "Vibecoder Docent.app"));
	await assert.rejects(verify(run("com.vibecoder.docent", "0.50.0", false)), /signature/);
	await assert.rejects(verify(run("com.example.other", "0.50.0")), /아니에요/);
	await assert.rejects(verify(run("com.vibecoder.docent", "0.49.0")), /버전/);
});

test("only a bundled app in a writable folder can be replaced", () => {
	const exec = "/Applications/Vibecoder Docent.app/Contents/MacOS/Vibecoder Docent";
	assert.deepEqual(installTarget(exec, () => {}), { bundle: "/Applications/Vibecoder Docent.app" });
	assert.ok(installTarget("/usr/local/bin/node", () => {}).reason);
	assert.match(installTarget(exec, () => { throw new Error("EACCES"); }).reason, /쓸 수 없어요/);
});

test("paths are quoted so the shell reads them back unchanged", { skip: process.platform === "win32" }, () => {
	const nasty = "/tmp/it's $(touch /tmp/nope) `x` \"q\"; &\n.app";
	assert.equal(execFileSync("/bin/sh", ["-c", `printf %s ${shellQuote(nasty)}`], { encoding: "utf8" }), nasty);
});

test("the installer script waits, backs up, copies, unquarantines, reopens and restores", () => {
	const script = installerScript({ pid: 4321, bundle: "/A pps/D.app", newBundle: "/w/D.app", workDir: "/w", logFile: "/h/Library/Logs/Vibecoder Docent/update.log" });
	const steps = ["kill -0 4321", '/bin/mv "$APP" "$BACKUP"', '/usr/bin/ditto "$NEW" "$APP" || restore', 'xattr -dr com.apple.quarantine "$APP" || restore', 'open_app || restore', '/bin/rm -rf "$BACKUP"'];
	const at = steps.map((step) => script.lastIndexOf(step));
	assert.ok(at.every((index, i) => index > (at[i - 1] ?? -1)), String(at));
	assert.match(script, /BACKUP='\/A pps\/D\.app\.old-4321'/);
	assert.match(script, /\/bin\/mv "\$BACKUP" "\$APP"/);
	assert.throws(() => installerScript({ pid: "1; rm", bundle: "/a", newBundle: "/b", workDir: "/w", logFile: "/l" }), /pid/);
});

test("the installer replaces the bundle, and restores it when a step fails", { skip: process.platform !== "darwin" }, async (t) => {
	const root = await mkdtemp(join(tmpdir(), "docent mac's install-"));
	t.after(() => rm(root, { recursive: true, force: true }));
	const bundle = join(root, "D.app"), logFile = join(root, "logs", "update.log");
	// 복사 뒤 서명 검사를 실제로 거치도록 임시 서명한다. 일부러 서명하지 않은 묶음은 복원 시험이 된다.
	// 복사 뒤 서명 검사를 실제로 거치도록 실행 파일과 Info.plist 를 두고 임시 서명한다. 서명하지 않은 묶음은 복원 시험이 된다.
	const make = async (path, text, { sign = true } = {}) => {
		await mkdir(join(path, "Contents", "MacOS"), { recursive: true });
		await writeFile(join(path, "Contents", "v"), text);
		await writeFile(join(path, "Contents", "MacOS", "D"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
		await writeFile(join(path, "Contents", "Info.plist"), "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>D</string><key>CFBundleIdentifier</key><string>com.example.d</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>\n");
		if (sign) execFileSync("/usr/bin/codesign", ["--force", "--deep", "--sign", "-", path], { stdio: "ignore" });
	};
	const run = async (workDir, newBundle) => {
		const script = installerScript({ pid: 999_999, bundle, newBundle, workDir, logFile });
		execFileSync("/bin/sh", ["-c", script], { env: { DOCENT_UPDATE_DRY_RUN: "1" } });
	};
	await make(bundle, "old");
	const work = join(root, "work");
	await make(join(work, "D.app"), "new");
	await run(work, join(work, "D.app"));
	assert.equal(await readFile(join(bundle, "Contents", "v"), "utf8"), "new");
	assert.equal(existsSync(`${bundle}.old-999999`), false);
	assert.equal(existsSync(work), false);
	// 새 묶음에 Contents/MacOS 가 없으면 열기 확인이 실패한다.
	const broken = join(root, "broken");
	await mkdir(join(broken, "D.app"), { recursive: true });
	await assert.rejects(run(broken, join(broken, "D.app")));
	assert.equal(await readFile(join(bundle, "Contents", "v"), "utf8"), "new");
	assert.equal(existsSync(`${bundle}.old-999999`), false);
	assert.match(await readFile(logFile, "utf8"), /restoring the previous app/);
});
