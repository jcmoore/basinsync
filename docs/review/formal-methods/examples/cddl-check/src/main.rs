use ciborium::value::Value as V;
fn t(s: &str) -> V {
    V::Text(s.into())
}
fn map(v: Vec<(&str, V)>) -> V {
    V::Map(v.into_iter().map(|(k, v)| (t(k), v)).collect())
}
fn main() {
    let schema = std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap();
    cddl::cddl_from_str(&schema, true).unwrap();
    let values = vec![
        (
            true,
            map(vec![
                ("viewpoint", t("0")),
                ("blob", V::Bytes(b"DATA".to_vec())),
            ]),
        ),
        (false, map(vec![("viewpoint", t("0"))])),
        (false, map(vec![("viewpoint", t("0")), ("blob", t("DATA"))])),
        (
            false,
            map(vec![
                ("viewpoint", t("0")),
                ("blob", V::Bytes(vec![])),
                ("token", t("extra")),
            ]),
        ),
        (
            false,
            map(vec![
                ("viewpoint", t("0")),
                ("blob", V::Bytes(vec![])),
                ("context", V::Null),
            ]),
        ),
        (
            true,
            map(vec![
                ("viewpoint", t("0")),
                ("blob", V::Bytes(vec![])),
                ("context", map(vec![("color", t("blue"))])),
            ]),
        ),
    ];
    for (ok, v) in values {
        let mut b = vec![];
        ciborium::ser::into_writer(&v, &mut b).unwrap();
        assert_eq!(
            cddl::validate_cbor_from_slice(&schema, &b, None).is_ok(),
            ok
        )
    }
    println!("CDDL parsed; 6 valid/invalid teaching examples checked");
}
