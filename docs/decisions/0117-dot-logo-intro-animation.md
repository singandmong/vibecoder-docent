# 0117: 글자에서 D 로 바뀌는 점 로고

Date: 2026-12-09
Status: Accepted, 구현됨(2026-12-09, branch rust). ADR 0113 의 화면 로고 배치(마크와 워드마크 나란히)를 대신한다. 점을 원으로 그리는 방식은 그대로다.

## 문제

워드마크 점을 키우자(ADR 0113) D 마크(높이 19.2px)와 글자(높이 14.4px)의 크기가 비슷해져, 둘을 나란히 두면 어느 쪽이 주인공인지 애매했다. 점 간격도 4px 와 3px 로 달랐다.

## 결정

1. 마크와 글자를 한 장의 점 글꼴로 합친다. 높이 14.4px, 점 간격 3px, 지름 2.4px 로 같다. D 마크는 글자 `DOCENT` 의 D 에 안쪽 사선 점 세 개(지름 1.8px)를 더한 모양이다.
2. 둘을 동시에 보이지 않는다. 처음 열 때 `VIBECODER DOCENT` 를 0.8초 보인 뒤, D 를 뺀 글자가 D 에서 먼 쪽으로 차례로 줄어 사라지고, D 가 왼쪽 끝으로 미끄러지며 로고 폭이 224.4px 에서 11.4px 로 줄고, 마지막에 사선 점이 켜진다. 약 2초.
3. 애니메이션 없는 기본 모습이 끝난 D 마크다. 동작 줄이기 설정과 접힌 사이드바에서는 처음부터 D 마크다. CSS 애니메이션만 쓰고 스크립트는 없다.
4. 원본 파일(`docs/brand/`): `logo-mark.svg`(currentColor)와 `logo-mark-yellow.svg` 는 D 마크, `logo-wordmark.svg` 는 전체 글자, `logo-intro.svg` 는 같은 애니메이션을 담은 SVG. 마크와 글자를 나란히 둔 잠금 파일(lockup)은 쓰지 않으므로 지운다.
5. 파비콘(`app/favicon.svg`), PWA 아이콘(`app/assets/app-icon-192.png`, `-512.png`), macOS 앱 아이콘(`crates/docent-app/icons/icon.icns`, `icon.png`)도 같은 D 마크다. 잉크 바탕(#221a33)의 둥근 정사각에 노란 점(#ffd23f), 예전 노란 판에 검은 점은 쓰지 않는다. macOS 아이콘은 1024 칸에 824 판(macOS 아이콘 격자)을 둔다.
