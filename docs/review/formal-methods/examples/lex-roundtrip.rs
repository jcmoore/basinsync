// Excerpt from the PR #5 codec kit. Run in that codec crate; not standalone.
/// decode(encode(v)) == v for every i64.
#[kani::proof]
#[kani::unwind(34)]
fn lex_roundtrip_i64() {
    let v: i64 = kani::any();
    let mut buf = [0u8; lexidecimal::MAX_I128_LEN];
    let n = lexidecimal::encode_i128(v as i128, &mut buf);
    assert!(lexidecimal::decode_i128(&buf[..n]) == Ok(v as i128));
}

