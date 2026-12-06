# 0096: 시험판 업데이트 채널

Date: 2026-12-06
Status: Accepted, 구현됨(2026-12-06, branch rust)

## 문제

rc.1 부터 rc.5 까지 업데이트 확인은 `releases/latest` 만 봤고 시험판(`1.0.0-rc.N`)은 읽지 않았다. 그래서 시험판을 쓰는 4747 은 다음 시험판이 나와도 웹 업데이트 버튼, 텔레그램 `/update`, `docent update`, `/api/update` 어디서도 올라가지 못했고, 설치 명령이나 DMG 를 직접 다시 받아야 했다.

## 결정

주인 결정(2026-12-06): "지금 버전이 시험판이면 시험판도 업데이트 대상으로 본다."

1. **채널은 지금 버전이 정한다.** 현재 버전(`docent_core::RELEASE`, 전체 버전)에 `-` 가 있으면 시험판 채널이다. 시험판 채널은 `releases?per_page=20` 목록에서 초안이 아닌 것 가운데 가장 새 버전(시험판 포함)을 받는다. 정식 버전은 지금처럼 `releases/latest`(정식만)를 본다. 정식 사용자의 동작은 달라지지 않는다.
2. **버전 순서는 SemVer 한 곳.** `docent_core::version` 이 서버, `docent update`, macOS 앱의 판단을 모두 맡는다. `1.0.0-rc.5 < 1.0.0-rc.10 < 1.0.0 < 1.0.1-rc.1`, 시험판 번호는 숫자로 비교한다. 읽을 수 없는 태그는 새 버전으로 치지 않는다.
3. **이름과 표시는 태그의 전체 버전.** 자산 이름(`docent-1.0.0-rc.6-<target>.tar.gz`, `Vibecoder-Docent-1.0.0-rc.6-macos-universal.dmg`), `/api/update` 의 `latest`, `to` 는 태그에서 `v` 를 뗀 값이다. `current`, `from` 도 전체 버전이다. 응답의 키는 그대로다.
4. **현재 버전은 어디서나 전체 버전.** 서버, `docent update`, `docent __app-update`, 텔레그램, macOS 앱이 모두 `RELEASE` 를 넘긴다. `/api/health.version`(`X.Y.Z`)과 `docent doctor` 의 서버 버전 맞대기는 계획 §7 대로 그대로 둔다.
5. **설치 뒤 새 서버 확인은 `/api/health.release` 우선.** 웹, 터미널, `docent update`, 텔레그램, macOS 앱 교체 실행자가 같은 규칙이다. `release` 가 없는 서버는 `version` 으로 비교한다.
6. **시험 모드.** `DOCENT_UPDATE_API` 는 릴리스 객체 하나나 배열을 모두 받는다. 확인 결과 캐시의 키에 채널을 넣는다.
7. **자동 주기 업데이트는 없다.** 사용자가 누를 때(웹 버튼, `/update`, `docent update`, API)만 확인하고 설치한다.

## 결과

- 시험판을 쓰는 사람이 정식(`1.0.0`)이 나오면 같은 경로로 올라간다.
- 정식 사용자는 시험판을 제안받지 않는다.
- 같은 `X.Y.Z` 의 rc 끼리는 `/api/health.version` 이 같으므로, 다른 컴퓨터(peers)의 버전 안내는 시험판 차이를 알리지 못한다.
- CHANGELOG 의 rc.1 에서 rc.5 안내문("앱 안의 업데이트 확인은 시험판을 고르지 않아…")은 그 시점의 기록이다. 이 결정부터 시험판을 쓰는 사람은 앱 안에서 올라간다.
