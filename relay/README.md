# Docent relay

휴대폰이 PC의 Docent 화면을 밖에서 볼 수 있게 이어 주는 릴레이 서버입니다. 릴레이 서버는 암호화된 내용만 전달하고 내용을 읽지 못합니다.

## 1. 릴레이 서버 배포 (Cloudflare Workers)

처음 배포하기 전에 `relay/wrangler.toml`의 Rate Limiting `namespace_id` 자리표시 값 `1001`, `1002`를 내 Cloudflare 계정에서 겹치지 않는 값으로 바꾸세요.

```sh
cd relay
npx wrangler deploy
```

## 2. 휴대폰 화면 배포 (Cloudflare Pages)

저장소 루트에서 실행합니다. 현재 1차 호스팅 빌드는 한국어(ko) 단일 정적 판이며, 빌드된 `dist-pages/`만 Cloudflare Pages(`vibecoder-docent.pages.dev`)에 올립니다(루트 `app/`의 서버 파일은 올리지 않습니다).

```sh
npm run build:pages
npx wrangler pages deploy dist-pages --project-name vibecoder-docent --branch main
curl -I https://vibecoder-docent.pages.dev/   # Content-Security-Policy, X-Content-Type-Options, Cache-Control 확인
```

정식 릴리스(`v<버전>` 태그, 버전에 `-` 없음)는 릴리스 워크플로의 `mobile-pages` 작업이 같은 커밋으로 위 두 명령을 대신 실행하고 `version.json` 이 새 버전인지 확인합니다. 저장소 비밀값 `CLOUDFLARE_API_TOKEN`(Cloudflare Pages 편집 권한)과 `CLOUDFLARE_ACCOUNT_ID` 가 있어야 합니다.

## 3. 직접 운영하는 서버(VPS)에서 실행

Cloudflare 대신 Bun으로 릴레이 서버를 띄울 수 있습니다. 앞단에 HTTPS(wss)와 IP당 연결 수 제한(리버스 프록시 속도 제한)을 붙여 주세요.

```sh
RELAY_HOST=0.0.0.0 PORT=8787 bun relay/bun-server.ts
```

## 4. PC 설정

따로 정하지 않으면 PC의 Docent는 프로그램에 든 기본 주소(`wss://docent-relay.seongq.workers.dev`, `https://vibecoder-docent.pages.dev`)를 씁니다. 직접 띄운 서버를 쓰려면 환경 변수나 `config.json`으로 알려 줍니다.

- `DOCENT_RELAY_URL` 또는 `config.json`의 `relayUrl`: 릴레이 서버 주소 (예: `wss://docent-relay.example.workers.dev`)
- `DOCENT_RELAY_APP_URL` 또는 `config.json`의 `relayAppUrl`: 휴대폰 화면 주소 (예: `https://docent.pages.dev`)
