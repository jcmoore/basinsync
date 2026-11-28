// PR #5 kit excerpt; run in the kit codec crate, not standalone.
/// The leading-`0` rule (docs round 5): spelling any literal, by the codec's
/// own core, and reading it back yields the same text, so "0" becomes "00"
/// and a lone "0" never appears. Strings up to 4 bytes.
#[kani::proof]
#[kani::unwind(6)]
fn json0_literal_round_trip() {
    let (t, len) = any_bytes::<4>();
    let text = &t[..len];
    let mut w = [0u8; 5];
    let mut n = 0;
    if json0::literal_needs_zero(text) {
        w[0] = b'0';
        n = 1;
    }
    let mut i = 0;
    while i < len {
        w[n + i] = text[i];
        i += 1;
    }
    match json0::literal_offset(&w[..n + len]) {
        Ok(Some(k)) => assert!(&w[k..n + len] == text),
        _ => panic!("a literal's spelling must read back as that literal"),
    }
}

