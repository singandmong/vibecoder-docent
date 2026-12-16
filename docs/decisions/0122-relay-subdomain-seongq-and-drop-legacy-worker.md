# 0122: 기본 릴레이 주소를 seongq.workers.dev 로 바꾸고 옛 모바일 워커를 내린다

Date: 2026-12-17
Status: Accepted, 구현됨(2026-12-17)

## 문제

Cloudflare 계정의 기본 Workers 서브도메인이 예전 이름(`gisul-worker.workers.dev`)으로 남아 있었고, 1.7.0 호환용으로 남겨 둔 옛 모바일 화면 워커(`docent-mobile`)와 그 배포 설정(`relay/wrangler.pages.toml`)이 `vibecoder-docent.pages.dev`(ADR 0120)와 중복으로 유지되고 있었다.

## 결정

1. Cloudflare 계정의 기본 Workers 서브도메인을 `seongq.workers.dev`로 바꾸고, 프로그램의 기본 릴레이 서버 주소(`DEFAULT_RELAY_URL`)를 `wss://docent-relay.seongq.workers.dev`로 갱신한다. 환경변수(`DOCENT_RELAY_URL`)와 `config.json`(`relayUrl`)이 앞서는 순서는 그대로다.
2. 옛 모바일 화면 워커(`docent-mobile`)를 Cloudflare에서 삭제하고 저장소의 `relay/wrangler.pages.toml`을 제거한다. 모바일 웹앱 화면은 Cloudflare Pages(`https://vibecoder-docent.pages.dev`) 한 곳에만 배포한다.

## 치르는 값

- 1.8.0 이하 버전은 옛 기본 릴레이 주소를 프로그램에 담고 있어, 모바일 연결을 쓰려면 1.8.1 이상으로 업데이트하거나 `DOCENT_RELAY_URL` / `config.json`의 `relayUrl`을 새 주소로 적어야 한다.
- 이미 `https://vibecoder-docent.pages.dev`에서 페어링한 휴대폰도 새 QR의 릴레이 주소(`wss://docent-relay.seongq.workers.dev`)를 받도록 컴퓨터를 1.8.1로 올린 뒤 QR을 한 번 다시 찍는다.

영향 범위: `crates/docent-server/src/settings.rs`, `relay/wrangler.pages.toml`(삭제), `relay/README.md`, `README.md`, `README.en.md`, `SECURITY.md`, `AGENTS.md`.
