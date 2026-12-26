#!/bin/sh
# 릴리스 CI 전용: 자체 서명 코드 서명 인증서를 임시 키체인에 넣고, 서명할 때 쓸 값을 GITHUB_ENV 로 넘긴다.
# 임시(adhoc) 서명은 macOS 권한(TCC)을 파일 해시에 묶어 업데이트마다 다시 묻게 한다. 같은 인증서로 서명하면
# 서명 요건이 "식별자 + 인증서"가 되어 업데이트 뒤에도 허락이 남는다.
# 입력(환경): MACOS_CODESIGN_P12(base64 .p12), MACOS_CODESIGN_PASSWORD, RUNNER_TEMP, GITHUB_ENV.
# 출력(GITHUB_ENV): DOCENT_CODESIGN_IDENTITY(인증서 SHA-1), DOCENT_CODESIGN_KEYCHAIN(키체인 경로).
set -eu
: "${MACOS_CODESIGN_P12:?MACOS_CODESIGN_P12 secret is missing}"
: "${MACOS_CODESIGN_PASSWORD:?MACOS_CODESIGN_PASSWORD secret is missing}"
kc="$RUNNER_TEMP/docent-codesign.keychain-db"
p12="$RUNNER_TEMP/docent-codesign.p12"
kcpass=$(openssl rand -hex 16)
security create-keychain -p "$kcpass" "$kc"
security set-keychain-settings -lut 3600 "$kc"
security unlock-keychain -p "$kcpass" "$kc"
trap 'rm -f "$p12"' EXIT
printf %s "$MACOS_CODESIGN_P12" | base64 --decode > "$p12"
security import "$p12" -k "$kc" -f pkcs12 -P "$MACOS_CODESIGN_PASSWORD" -T /usr/bin/codesign >/dev/null
security set-key-partition-list -S apple-tool:,apple: -s -k "$kcpass" "$kc" >/dev/null
# macOS 15 러너의 codesign 은 --keychain 만으로는 서명 주체를 못 찾는다("no identity found", 2026-12-07 v1.0.1). 검색 목록에도 넣는다.
existing=$(security list-keychains -d user | sed 's/^ *"//; s/"$//')
# shellcheck disable=SC2086
security list-keychains -d user -s "$kc" $existing
id=$(security find-certificate -a -Z "$kc" | awk '/^SHA-1 hash:/ { print $3; exit }')
[ -n "$id" ] || { echo "no certificate in $kc" >&2; exit 1; }
# 공개 로그에 인증서 지문이 남지 않게 대문자와 소문자 표기를 모두 가린다.
echo "::add-mask::$id"
echo "::add-mask::$(printf %s "$id" | tr 'A-F' 'a-f')"
echo "DOCENT_CODESIGN_IDENTITY=$id" >> "$GITHUB_ENV"
echo "DOCENT_CODESIGN_KEYCHAIN=$kc" >> "$GITHUB_ENV"
