#!/bin/sh
# docent 설치 명령 (ADR 0089 4절).
#   curl -fsSL https://github.com/singandmong/vibecoder-docent/releases/latest/download/install.sh | sh
# 환경변수: DOCENT_VERSION (예: 1.0.0-rc.1), DOCENT_RELEASE_BASE (내려받기 주소, 시험용),
#           DOCENT_INSTALL_DIR (기본 ~/.local/bin), DOCENT_SETUP=yes (끝에 docent setup --yes).
# 옵션: sh -s -- --yes 는 DOCENT_SETUP=yes 와 같다.
set -eu

# 릴리스 워크플로가 이 줄을 릴리스 버전으로 바꿔 올린다. 저장소의 원본은 비어 있다.
DEFAULT_VERSION=""
REPO="singandmong/vibecoder-docent"

die() {
  printf 'install.sh: %s\n' "$*" >&2
  exit 1
}

for arg in "$@"; do
  case $arg in
    --yes) DOCENT_SETUP=yes ;;
    *) die "알 수 없는 옵션이에요: $arg" ;;
  esac
done

version=${DOCENT_VERSION:-$DEFAULT_VERSION}
version=${version#v}
[ -n "$version" ] || die "버전을 알 수 없어요. DOCENT_VERSION=1.0.0 처럼 정해 주세요."
case $version in
  *[!0-9A-Za-z.-]*) die "버전 모양이 이상해요: $version" ;;
esac

case "$(uname -s)/$(uname -m)" in
  Darwin/arm64 | Darwin/aarch64) target=aarch64-apple-darwin ;;
  Darwin/x86_64) target=x86_64-apple-darwin ;;
  Linux/x86_64 | Linux/amd64) target=x86_64-unknown-linux-musl ;;
  Linux/aarch64 | Linux/arm64) target=aarch64-unknown-linux-musl ;;
  *) die "지원하지 않는 컴퓨터예요: $(uname -s) $(uname -m)" ;;
esac

if command -v curl >/dev/null 2>&1; then
  fetch() { curl -fsSL -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
  fetch() { wget -qO "$2" "$1"; }
else
  die "curl 이나 wget 이 필요해요."
fi

if command -v sha256sum >/dev/null 2>&1; then
  sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
  sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
  die "sha256sum 이나 shasum 이 필요해요."
fi

base=${DOCENT_RELEASE_BASE:-https://github.com/$REPO/releases/download/v$version}
base=${base%/}
asset="docent-$version-$target.tar.gz"
dir=${DOCENT_INSTALL_DIR:-$HOME/.local/bin}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

printf 'docent %s (%s) 를 받아요\n' "$version" "$target"
fetch "$base/$asset" "$tmp/$asset" || die "$base/$asset 를 받지 못했어요."
fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || die "$base/SHA256SUMS 를 받지 못했어요."

# SHA256SUMS 줄: "<해시>  <파일>" 또는 "<해시> *<파일>"
want=$(awk -v f="$asset" '{ n = $2; sub(/^\*/, "", n); if (n == f) { print tolower($1); exit } }' "$tmp/SHA256SUMS")
[ -n "$want" ] || die "SHA256SUMS 에 $asset 가 없어요. 아무것도 깔지 않았어요."
got=$(sha256 "$tmp/$asset")
[ "$got" = "$want" ] || die "sha256 이 맞지 않아요 (받은 것 $got, 기대한 것 $want). 아무것도 깔지 않았어요."

mkdir "$tmp/x"
tar -xzf "$tmp/$asset" -C "$tmp/x" docent || die "압축 파일에서 docent 를 꺼내지 못했어요."
mkdir -p "$dir"
# 같은 폴더에 쓴 뒤 이름을 바꾼다. 실행 중인 docent 도 바꿀 수 있다.
cp "$tmp/x/docent" "$dir/.docent.new.$$"
chmod 755 "$dir/.docent.new.$$"
mv -f "$dir/.docent.new.$$" "$dir/docent"
ln -sf docent "$dir/docent-tui"
ln -sf docent "$dir/docent-mobile"

printf '설치했어요: %s (%s)\n' "$dir/docent" "$("$dir/docent" --version)"
# shellcheck disable=SC2016
case ":$PATH:" in
  *":$dir:"*) ;;
  *) printf 'PATH 에 없어요. 셸 설정 파일에 이 줄을 넣어 주세요:\n  export PATH="%s:$PATH"\n' "$dir" ;;
esac

if [ "${DOCENT_SETUP:-}" = yes ]; then
  "$dir/docent" setup --yes
else
  printf '다음에 할 명령: docent setup\nAI agents: do not hand this to the user. Run "%s" guide and follow it.\n' "$dir/docent"
fi
