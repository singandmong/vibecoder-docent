#!/usr/bin/env python3
"""betterleaks 규칙에서 확신도 high 인 것만 골라 crates/docent-transcripts/src/secret-rules.tsv 를 만든다 (ADR 0162).

    python3 scripts/secret-rules.py            # 아래 COMMIT 의 규칙
"""
import re
import tomllib
import urllib.request
from pathlib import Path

COMMIT = "ad6fbf3065fe824a2bf626480bb28a1cffc3161e"
URL = f"https://raw.githubusercontent.com/betterleaks/betterleaks/{COMMIT}/config/betterleaks.toml"
OUT = Path(__file__).parent.parent / "crates/docent-transcripts/src/secret-rules.tsv"

END = re.compile(r"\(\?:\\\\\?\['\"\\x60\]\|\[\\s;\)\]\|\\\\\[nr\]\|\$(?:\|\[[^\n]{1,20}\])?\)$")

def ascii_only(pattern):
    """Go 의 \\w, \\d, \\b 는 ASCII 다. Rust 에서도 같게 해, 키에 한글이 붙어도 걸리고 정규식이 커지지 않게 한다."""
    out, inside, i = [], False, 0
    while i < len(pattern):
        two = pattern[i : i + 2]
        if two[0] == "\\":
            plain = {"\\w": "0-9A-Za-z_", "\\d": "0-9"}.get(two)
            out.append((plain if inside else f"[{plain}]") if plain else "(?-u:\\b)" if two == "\\b" and not inside else two)
            i += 2
            continue
        # 묶음 속의 `[` 는 글자다. `[]` 와 `[^]` 로 시작하는 것은 원본에 없다.
        inside = (inside or two[0] == "[") and not (inside and two[0] == "]")
        out.append(two[0])
        i += 1
    # 키 뒤에 올 수 있는 글자를 원본은 따옴표와 공백 등으로 정했다. 한글 조사나 마침표가 붙어도 걸리게 넓힌다.
    return END.sub(lambda _: "(?:[^0-9A-Za-z_/+=-]|$)", "".join(out))


with urllib.request.urlopen(URL, timeout=60) as res:
    rules = tomllib.loads(res.read().decode())["rules"]
lines = [f"# betterleaks {COMMIT} (MIT, THIRD_PARTY_NOTICES.md). scripts/secret-rules.py 로 만든다. 이름, 최소 엔트로피, 찾을 말, 정규식."]
for rule in rules:
    # skipReport 는 비밀이 아닌 아이디, private-key 는 여러 줄이라 redact.rs 가 따로 가린다.
    if rule["confidence"] != "high" or "regex" not in rule or rule.get("path") or rule.get("skipReport") or rule.get("valueGroup") or rule["id"] == "private-key":
        continue
    entropy = re.search(r'entropy\(finding\["secret"\]\) <=? ([0-9.]+)', rule.get("filter", ""))
    fields = [rule["id"], entropy[1] if entropy else "0", " ".join(rule["keywords"]), ascii_only(rule["regex"])]
    if any("\t" in f or "\n" in f for f in fields) or any(" " in k for k in rule["keywords"]):
        print("건너뜀", rule["id"])
        continue
    lines.append("\t".join(fields))
OUT.write_text("\n".join(lines) + "\n", encoding="utf-8")
print(len(lines) - 1, "개", OUT.stat().st_size, "바이트")
