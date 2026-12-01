// 지금 살아 있는 세션 파일 찾기. 에이전트가 열어 둔 세션 파일만 센다.
// 세션이 끝나면 파일이 닫히므로 "지금 작업 중"을 프로세스 이름 대신 열린 파일로 판정한다 (ADR 0082).
// lsof 는 몇 초 걸릴 수 있어 짧게 기억한다. 못 알아보면 null 을 돌려주어 '모름'과 '끝남'을 구분한다.
import { execFile } from "node:child_process";

const TTL_MS = 5_000;
// 세션이 살아 있는 동안 파일을 열어 두는 것으로 확인된 프로세스만 본다. claude 는 파일을 열어 두지 않아 넣지 않는다.
const AGENTS = ["omp"];
// 한글 경로가 \xed\x95\x9c 처럼 찍히면 열린 파일과 맞지 않는다. 실행 환경에 로캘이 없을 때(Finder 로 켠 앱)를 대비해 못박는다.
const LOCALE = { LC_ALL: "en_US.UTF-8", LANG: "en_US.UTF-8" };
const SESSION_PATH = /(?:\.omp[\\/]agent[\\/]sessions|\.claude[\\/]projects|\.codex[\\/]sessions|\.gemini[\\/]|\.pi[\\/])/;

// launchd 서비스의 PATH 에는 /usr/sbin 이 없을 수 있다. 이름으로만 부르면 못 찾으므로 절대 경로부터 시도한다.
const LSOF_BINS = ["/usr/sbin/lsof", "/usr/bin/lsof", "lsof"];

/** lsof 로 열린 파일 목록. 없거나 믿을 수 없으면 null. */
function lsofOpenFiles(run) {
	return new Promise((done) => {
		if (run) return done(run());
		if (process.platform === "win32") return done(null);
		const args = [...AGENTS.flatMap((name) => ["-c", name]), "-w", "-F", "n"];
		const attempt = (index) => {
			if (index >= LSOF_BINS.length) return done(null);
			execFile(LSOF_BINS[index], args, { timeout: 4_000, maxBuffer: 32 * 1024 * 1024, env: { ...process.env, ...LOCALE } }, (error, stdout) => {
				// 이름으로 못 찾았으면 다음 후보로. 그 밖의 오류(시간 초과, 출력 넘침, 못 읽은 마운트)는 일부만 온 것이라 쓰지 않는다.
				if (error?.code === "ENOENT") return attempt(index + 1);
				// lsof 는 찾은 것이 없으면 1 로 끝난다.
				if (error && error.code !== 1) return done(null);
				done(stdout ?? "");
			});
		};
		attempt(0);
	});
}

// `at` 이 null 이면 아직 기억이 없다. 실패(value null)도 같은 시간 동안 기억해 느린 lsof 를 목록마다 다시 부르지 않는다.
const cache = { at: null, value: null, pending: null };

/**
 * 지금 열려 있는 세션 파일 경로 집합. 못 알아보면 null.
 * `run` 은 lsof 출력을 바로 주며 기억을 쓰지 않는다. `lsof` 는 기억을 거치는 조회 자리다(시험이 가짜를 넘긴다).
 * @returns {Promise<Set<string>|null>}
 */
export async function openSessionFiles({ now = Date.now(), run = null, lsof = lsofOpenFiles } = {}) {
	if (!run && cache.pending) return cache.pending;
	if (!run && cache.at !== null && now - cache.at < TTL_MS) return cache.value;
	const started = Date.now();
	const pending = (async () => {
		let output;
		try { output = await lsof(run); } catch { output = null; }
		const files = output == null ? null : new Set(output.split("\n").filter((line) => line.startsWith("n")).map((line) => line.slice(1)).filter((path) => SESSION_PATH.test(path)));
		// 기억 시간은 조회가 끝난 때부터 센다. 시간 초과로 실패한 조회도 TTL 을 다 쓴다.
		if (!run) { cache.value = files; cache.at = now + (Date.now() - started); cache.pending = null; }
		return files;
	})();
	if (!run) cache.pending = pending;
	return pending;
}

/** 시험에서 기억을 비운다. */
export function resetOpenSessionCache() {
	cache.at = null;
	cache.value = null;
	cache.pending = null;
}
