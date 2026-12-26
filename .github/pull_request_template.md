## 변경 요약

<!-- 무엇을, 왜 바꿨는지 두세 줄로. 파일 목록은 diff가 대신한다. -->

## 관련 이슈

<!-- 예: Closes #12. 없으면 "없음". -->

## 확인 목록

- [ ] `cargo test --workspace` 통과
- [ ] `node --test tests/*.test.mjs app/*.test.mjs` 통과 (`relay/`를 고쳤으면 `cd relay && bun test core.test.ts`도)
- [ ] 서버를 띄워 바뀐 경로를 실제로 써 봤다. 확인한 방법: <!-- 예: 세션 열고 카드 클릭 → 답 도착까지 -->
- [ ] 프런트엔드(`app/markdown.jsx`, `app/icons.mjs` 등)를 고쳤으면 `npm run build`를 돌리고 `app/assets/` 변경분을 함께 커밋했다
- [ ] 화면을 고쳤으면 `npm run check:design`을 세 언어로 통과했다 (`docs/design-check.md`)
- [ ] `prompt/docent.md`를 고쳤으면 `docent install-omp` 재실행이 필요하다는 점을 README·설치 안내에 반영했다 (코어는 호스트·도구·경로 이름을 쓰지 않는다)
- [ ] `CHANGELOG.md`에 항목을 추가했다
- [ ] 결정을 바꾸는 변경이면 `docs/decisions/`에 새 ADR을 썼다 (기존 ADR의 결론을 문서에서 조용히 뒤집지 않는다)
- [ ] 비밀값, 개인 세션 기록, 개인 경로가 코드·문서·스크린샷에 들어가지 않았다
- [ ] 커밋 메시지가 `feat:`, `fix:`, `docs:` 같은 접두어를 쓰고 한 가지 일만 담는다

## 남은 일 / 판단이 필요한 것

<!-- 없으면 "없음". 있다면 무엇을 누가 정해야 하는지. -->
