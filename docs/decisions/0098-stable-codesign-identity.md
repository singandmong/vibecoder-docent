# 0098: macOS 실행 파일과 앱을 고정 자체 서명 인증서로 서명

Date: 2026-12-07
Status: Accepted, 구현됨(2026-12-07, branch rust)

## 문제

1.0.0 까지 macOS 의 `docent` 실행 파일(릴리스 tar.gz)은 링커가 붙인 임시(adhoc) 서명, 앱(DMG)은 `codesign --sign -` 임시 서명이었다. 임시 서명의 서명 요건은 `designated => cdhash H"…"` 처럼 파일 해시다. macOS 개인정보 보호(TCC)는 허락을 이 요건에 묶으므로, 업데이트로 파일이 바뀌면 이전 허락이 맞지 않아 다시 묻는다.

2026-12-06 맥미니 실측: `~/.docent` 가 외장 SSD 에 있어 1.0.0 업데이트 뒤 서버가 이동식 볼륨 권한 대답을 기다리며 `config.json` 열기에서 멈췄고, 재부팅 뒤에는 거부(EPERM)로 빈 상태로 떠서 허락된 순간 `telegram.json` 을 빈 상태로 덮어썼다(설명 방식, 답장 기록 152개 손실). 덮어쓰기는 같은 날 별도로 고쳤다(읽지 못하면 시작하지 않고, 읽지 못한 파일은 쓰지 않는다).

## 결정

1. 릴리스 CI 는 macOS `docent`(두 대상)와 앱 묶음(안의 `docent` 포함)을 같은 자체 서명 코드 서명 인증서로 서명한다. 서명 요건은 `identifier docent and certificate root = H"<인증서 SHA-1>"`(앱은 `identifier "com.vibecoder.docent" …`)가 되어 버전이 바뀌어도 같다. TCC 허락이 업데이트 뒤에도 남는다.
2. 인증서: `CN=Vibecoder Docent Code Signing, O=singandmong`, RSA 3072, 2046-12-01 만료, 확장 키 용도 codeSigning. 개인키(.p12)와 암호는 GitHub Secrets `MACOS_CODESIGN_P12`(base64), `MACOS_CODESIGN_PASSWORD` 와 1Password `Runtime` 금고 `VIBECODER_DOCENT_MACOS_CODESIGN_P12` 에만 둔다. 인증서를 바꾸면 모든 사용자가 권한을 한 번 다시 허락해야 하므로 만료 전까지 바꾸지 않는다.
3. CI 는 `scripts/ci-macos-codesign.sh` 로 임시 키체인에 넣고(사용자 키체인 검색 목록은 건드리지 않음) `--keychain` 으로 서명한다. 비밀값이 없으면 릴리스가 실패한다. 임시 서명 빌드가 하나라도 섞이면 그 버전에서 다시 묻기 때문이다. 서명 뒤 `codesign -d -r-` 에 `certificate` 가 있는지 확인한다.
4. 로컬 빌드(`npm run build:macos`)는 `DOCENT_CODESIGN_IDENTITY` 가 없으면 지금처럼 임시 서명이다.

## 하지 않는 것

- Apple Developer ID 와 공증. 연 비용과 Apple 계정이 필요하다. Gatekeeper 의 첫 "그래도 열기"는 그대로 남는다. 키체인 항목 접근 재허락은 팀 ID 가 없는 자체 서명으로는 남을 수 있다(확인 안 함).
- 인증서를 신뢰 목록에 넣기. TCC 서명 요건 비교에는 필요 없다.

## 결과

- 임시 서명 버전에서 이 방식의 첫 버전으로 올라갈 때 한 번 다시 묻는다. 그 뒤로는 묻지 않는다.
- 앱 안 업데이트의 `codesign --verify --deep --strict` 는 자체 서명 인증서에서도 통과한다(2026-12-07 로컬 확인).
