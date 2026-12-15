//! 휴대폰 중계(relay). PC 신원과 기기 장부, 종단 암호화, 중계로 들어온 요청의 허용 경로.
pub mod allowlist;
pub mod crypto;
pub mod identity;

/// 중계 규격의 바이트 필드는 모두 패딩 없는 base64url 이다. 패딩이나 남는 비트가 있으면 받지 않는다.
pub(crate) const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;
