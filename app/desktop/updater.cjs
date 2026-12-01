"use strict";

// macOS 앱의 앱 안 업데이트 도우미 (ADR 0081). Electron 없이 node 에서 시험할 수 있게 여기에 둔다.
const { execFile, spawn } = require("node:child_process");
const { createHash } = require("node:crypto");
const { accessSync, constants, createWriteStream } = require("node:fs");
const { lstat, rm, writeFile } = require("node:fs/promises");
const path = require("node:path");
const { Readable, Transform } = require("node:stream");
const { pipeline } = require("node:stream/promises");
const { promisify } = require("node:util");

const execFileAsync = promisify(execFile);
const APP_BUNDLE_ID = "com.vibecoder.docent";
const BUNDLE_NAME = "Vibecoder Docent.app";
const DOWNLOAD_PREFIX = "https://github.com/singandmong/vibecoder-docent/releases/download/";
const RELEASE_PAGE = "https://github.com/singandmong/vibecoder-docent/releases/latest";
const DOWNLOAD_TIMEOUT_MS = 15 * 60_000;
const QUIT_WAIT_SECONDS = 30;
const VERSION_PATTERN = /^(\d+)\.(\d+)\.(\d+)$/;

/** latest 가 current 보다 새 버전인가. 읽을 수 없으면 거짓. */
function isNewer(latest, current) {
  const a = VERSION_PATTERN.exec(String(latest)), b = VERSION_PATTERN.exec(String(current));
  if (!a || !b) return false;
  for (let i = 1; i <= 3; i += 1) if (Number(a[i]) !== Number(b[i])) return Number(a[i]) > Number(b[i]);
  return false;
}

/**
 * 서버의 /api/update 응답에서 이 CPU 용 앱 파일을 고른다. 서버가 다른 CPU 로 돌 수 있어 파일 이름을 다시 확인한다.
 * @returns {{ url: string, sha256: string } | { reason: string }}
 */
function pickAsset(info, arch, { trustAnyUrl = false } = {}) {
  if (!VERSION_PATTERN.test(String(info?.latest))) return { reason: "새 버전 번호를 읽을 수 없어요." };
  const asset = info.app;
  if (!asset) return { reason: typeof info.appReason === "string" ? info.appReason : "이 릴리스에는 macOS 앱이 없어요." };
  const name = `Vibecoder-Docent-${info.latest}-macos-${arch}.zip`;
  if (typeof asset.url !== "string" || !asset.url.endsWith(`/${name}`)) {
    return { reason: `이 Mac(${arch})에 맞는 앱 파일이 아니에요.` };
  }
  if (!trustAnyUrl && !new URL(asset.url).href.startsWith(DOWNLOAD_PREFIX)) {
    return { reason: "릴리스 파일 주소가 이 프로젝트의 것이 아니에요." };
  }
  if (!/^[a-f0-9]{64}$/.test(String(asset.sha256))) return { reason: "릴리스 파일의 sha256 을 확인할 수 없어 설치하지 않아요." };
  return { url: asset.url, sha256: asset.sha256 };
}

/** url 을 dest 에 받고 sha256 을 확인한다. 실패하거나 다르면 파일을 지우고 던진다. */
async function downloadVerified({ url, sha256, dest, fetchImpl = fetch, timeoutMs = DOWNLOAD_TIMEOUT_MS }) {
  const hash = createHash("sha256");
  try {
    const signal = AbortSignal.timeout(timeoutMs);
    const response = await fetchImpl(url, { headers: { "user-agent": "vibecoder-docent" }, signal });
    if (!response.ok || !response.body) throw new Error(`HTTP ${response.status}`);
    const digest = new Transform({
      transform(chunk, _encoding, done) {
        hash.update(chunk);
        done(null, chunk);
      },
    });
    await pipeline(Readable.fromWeb(response.body), digest, createWriteStream(dest, { mode: 0o600 }), { signal });
  } catch (error) {
    await rm(dest, { force: true });
    throw new Error(`새 버전을 내려받지 못했어요 (${error.message || "연결 실패"}).`);
  }
  if (hash.digest("hex") !== sha256) {
    await rm(dest, { force: true });
    throw new Error("내려받은 파일이 GitHub 가 알려 준 sha256 과 달라요. 설치하지 않았어요.");
  }
}

const runTool = async (file, args) => (await execFileAsync(file, args, { timeout: 120_000, maxBuffer: 1_000_000 })).stdout;

/**
 * zip 을 dir 에 풀고 앱 묶음의 서명, 식별자, 버전을 확인한다.
 * @returns {Promise<string>} 확인한 앱 묶음 경로
 */
async function unzipAndVerify({ zip, dir, version, run = runTool }) {
  await run("/usr/bin/ditto", ["-x", "-k", zip, dir]);
  const bundle = path.join(dir, BUNDLE_NAME);
  const info = await lstat(bundle).catch(() => null);
  if (!info?.isDirectory()) throw new Error(`압축 파일에 ${BUNDLE_NAME} 이 없어요.`);
  await run("/usr/bin/codesign", ["--verify", "--deep", "--strict", bundle]);
  const plist = path.join(bundle, "Contents", "Info.plist");
  const read = async (key) => (await run("/usr/bin/plutil", ["-extract", key, "raw", "-o", "-", plist])).trim();
  if (await read("CFBundleIdentifier") !== APP_BUNDLE_ID) throw new Error("내려받은 앱이 바이브코더 도슨트가 아니에요.");
  if (await read("CFBundleShortVersionString") !== version) throw new Error("내려받은 앱의 버전이 릴리스와 달라요.");
  return bundle;
}

/**
 * 지금 실행 중인 앱 묶음을 바꿀 수 있는가.
 * @returns {{ bundle: string } | { reason: string }}
 */
function installTarget(execPath, access = accessSync) {
  const bundle = /^(\/.+\.app)\/Contents\/MacOS\/[^/]+$/.exec(execPath)?.[1];
  if (!bundle) return { reason: "앱 묶음(.app)으로 실행한 경우에만 앱 안에서 업데이트할 수 있어요." };
  try {
    access(path.dirname(bundle), constants.W_OK);
  } catch {
    return { reason: `앱이 있는 폴더에 쓸 수 없어요: ${path.dirname(bundle)}\n앱을 Applications 폴더로 옮긴 뒤 다시 시도하거나 직접 설치하세요.` };
  }
  return { bundle };
}

/** POSIX 셸에서 값 하나로 읽히게 감싼다. */
const shellQuote = (value) => `'${String(value).replaceAll("'", "'\\''")}'`;

/**
 * 앱이 끝난 뒤 묶음을 바꾸고 다시 여는 스크립트. 어느 단계든 실패하면 이전 앱을 되돌려 연다.
 * DOCENT_UPDATE_DRY_RUN 이 있으면 앱을 열지 않고 묶음 경로만 확인한다.
 * @param {{ pid: number, bundle: string, newBundle: string, workDir: string, logFile: string }} options
 */
function installerScript({ pid, bundle, newBundle, workDir, logFile }) {
  if (!Number.isInteger(pid) || pid <= 1) throw new Error(`pid 가 올바르지 않아요: ${pid}`);
  return `#!/bin/sh
set -u
APP=${shellQuote(bundle)}
NEW=${shellQuote(newBundle)}
BACKUP=${shellQuote(`${bundle}.old-${pid}`)}
WORK=${shellQuote(workDir)}
LOG=${shellQuote(logFile)}

/bin/mkdir -p ${shellQuote(path.dirname(logFile))} && exec >>"$LOG" 2>&1

log() { echo "$(/bin/date '+%Y-%m-%d %H:%M:%S') $*"; }
finish() { /bin/rm -rf "$WORK"; exit "$1"; }
open_app() {
  if [ -n "\${DOCENT_UPDATE_DRY_RUN:-}" ]; then
    log "DRY_RUN: open $APP"
    [ -d "$APP/Contents/MacOS" ]
  else
    /usr/bin/open "$APP"
  fi
}
restore() {
  log "failed: $1. restoring the previous app"
  if /bin/rm -rf "$APP" && /bin/mv "$BACKUP" "$APP"; then
    open_app || log "could not open the previous app"
  else
    log "could not restore. the previous app is at $BACKUP"
  fi
  finish 1
}

log "update started"
waited=0
while /bin/kill -0 ${pid} 2>/dev/null; do
  if [ "$waited" -ge ${QUIT_WAIT_SECONDS * 5} ]; then
    log "the app (pid ${pid}) did not quit in ${QUIT_WAIT_SECONDS}s. nothing changed"
    finish 1
  fi
  /bin/sleep 0.2
  waited=$((waited + 1))
done

if [ ! -d "$NEW" ] || [ -e "$BACKUP" ] || ! /bin/mv "$APP" "$BACKUP"; then
  log "could not back up the app. nothing changed"
  open_app || log "could not open the app"
  finish 1
fi
/usr/bin/ditto "$NEW" "$APP" || restore "copy"
/usr/bin/codesign --verify --deep --strict "$APP" || restore "verify"
/usr/bin/xattr -dr com.apple.quarantine "$APP" || restore "remove quarantine"
open_app || restore "open"
/bin/rm -rf "$BACKUP" || log "could not remove $BACKUP"
log "update finished"
finish 0
`;
}

/** 스크립트를 workDir 에 0700 으로 쓰고 떨어진 프로세스로 실행한다. 프로세스가 뜨면 끝난다. */
async function runInstaller({ script, workDir, spawnImpl = spawn }) {
  const file = path.join(workDir, "install.sh");
  await writeFile(file, script, { mode: 0o700, flag: "wx" });
  const child = spawnImpl("/bin/sh", [file], { cwd: "/", detached: true, stdio: "ignore" });
  await new Promise((resolve, reject) => {
    child.once("spawn", resolve);
    child.once("error", reject);
  });
  child.unref();
}

module.exports = {
  RELEASE_PAGE,
  downloadVerified,
  installTarget,
  installerScript,
  isNewer,
  pickAsset,
  runInstaller,
  shellQuote,
  unzipAndVerify,
};
