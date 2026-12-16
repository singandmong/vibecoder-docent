# 0120: 모바일 화면의 기본 주소는 vibecoder-docent.pages.dev

Date: 2026-12-16
Status: Accepted, 구현됨(2026-12-16)

## 문제

모바일 화면의 기본 주소(ADR 0118)는 `https://docent-mobile.gisul-worker.workers.dev`였다. 계정 이름이 섞여 있고 제품 이름이 드러나지 않는다. 사용자가 QR을 찍으면 주소창에 이 주소가 보인다.

## 결정

1. 모바일 화면의 기본 주소를 `https://vibecoder-docent.pages.dev`로 바꾼다(`DEFAULT_RELAY_APP_URL`). 환경변수와 config.json 이 앞서는 순서는 그대로다.
2. 릴레이 서버 주소(`wss://docent-relay.gisul-worker.workers.dev`)는 바꾸지 않는다. 사용자에게 보이지 않고, 릴레이 서버는 화면 주소를 검사하지 않는다.
3. 이전 주소는 내리지 않는다. 1.7.0은 이전 주소를 프로그램에 담고 있어, 내리면 그 버전의 QR이 열리지 않는다.

## 치르는 값

- 브라우저 저장 공간은 주소마다 따로다. 이전 주소에서 페어링한 휴대폰은 업데이트 뒤 새 QR로 한 번 더 페어링해야 한다. 이전 주소에 남은 페어링은 컴퓨터의 기기 목록에서 끊을 수 있다.
- 두 주소에 같은 화면을 배포해야 한다. 한쪽만 올리면 버전에 따라 화면이 달라진다. 1.7.0 사용자가 충분히 줄면 이전 주소를 내린다.

영향 범위: `crates/docent-server/src/settings.rs`, `README.md`, `README.en.md`, `SECURITY.md`, `relay/README.md`.
