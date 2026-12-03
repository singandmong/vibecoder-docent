//! `data/number-to-string.txt`: Node 로 만든 `<비트 16진> <String(x)>` 고정 벡터(무작위 비트 패턴과 반올림 동률 근처 값).
use docent_core::js::number_to_string;

#[test]
fn number_to_string_matches_node_vectors() {
    let text = include_str!("data/number-to-string.txt");
    let mut count = 0;
    for line in text.lines() {
        let (bits, expected) = line.split_once(' ').expect("`<bits> <string>` line");
        let x = f64::from_bits(u64::from_str_radix(bits, 16).unwrap());
        assert_eq!(number_to_string(x), expected, "bits {bits}");
        count += 1;
    }
    assert!(count >= 5000, "vector count {count}");
}
