//! Independently reviewed local-model boundary proposals; not firmware evidence.
use crate::support::framing_client;

#[test]
fn local_wire_mutations_are_reached_and_reject_exactly() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/reliability/local-wire-cases.json")).unwrap();
    let base = framing_client::wire(4, b"{}");
    assert_eq!(
        lasercraft_simulator::wire::decode(&base).unwrap(),
        (4, b"{}".as_slice())
    );
    let cases = corpus["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 3);
    for case in cases {
        let mut frame = base.clone();
        let value = usize::try_from(case["value"].as_u64().unwrap()).unwrap();
        match case["mutation"].as_str().unwrap() {
            "truncate" => frame.truncate(value),
            "append_zeros" => frame.resize(frame.len() + value, 0),
            "xor" => frame[value] ^= 1,
            mutation => panic!("unrecognized mutation {mutation}"),
        }
        assert_ne!(frame, base, "mutation did not fire: {}", case["id"]);
        assert_eq!(
            lasercraft_simulator::wire::decode(&frame).unwrap_err(),
            case["expected"].as_str().unwrap(),
            "{}",
            case["id"]
        );
    }
}
