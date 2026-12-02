#!/usr/bin/env node
// `node bin/docent.mjs "$@"` 와 같은 Node 포장. 시험이 DOCENT_BIN 으로 받는 실행 파일 자리를 0.x 에서 채운다.
// 같은 프로세스에서 bin/docent.mjs 를 불러오므로 인자, 표준 입출력, 종료 코드, 신호가 그대로 전달된다.
await import("../bin/docent.mjs");
