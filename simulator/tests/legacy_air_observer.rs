use lasercraft_simulator::toolpath::{LaserBlockKind, Preview};
fn corpus() -> serde_json::Value {
    serde_json::from_str(include_str!(
        "../../tests/fixtures/evidence/legacy-air-blocks-20261025/corpus.json"
    ))
    .unwrap()
}
#[test]
fn independent_observer_accepts_source_derived_legacy_air_blocks() {
    for case in corpus()["cases"].as_array().unwrap() {
        let code = format!(
            "{}G90\nM4 S400\nG1 X10 Y10 F600\n",
            case["head"].as_str().unwrap()
        );
        let preview = Preview::from_transfer(code.as_bytes()).unwrap();
        assert_eq!(preview.air_assist_blocks.len(), 1);
        assert_eq!(preview.segments.len(), 1);
        let expected = case["level"].as_u64().map(|v| v as u8);
        assert_eq!(
            preview.air_assist_blocks[0].requested_legacy_level,
            expected
        );
        assert_eq!(
            preview.air_assist_blocks[0].kind,
            if case["kind"] == "bitmapHead" {
                LaserBlockKind::Bitmap
            } else {
                LaserBlockKind::Vector
            }
        );
        assert!(
            preview
                .segments
                .iter()
                .all(|s| s.block_index == Some(0) && s.requested_legacy_air_level == expected)
        );
        assert_eq!(
            preview.rebased([1., 1.]).unwrap().air_assist_blocks,
            preview.air_assist_blocks
        );
    }
}
#[test]
fn consecutive_blocks_record_four_one_zero_and_omission_without_inheritance() {
    let corpus = corpus();
    let mut code = String::new();
    for (index, (kind, level)) in [
        ("laserVectorHead", Some(4)),
        ("bitmapHead", Some(1)),
        ("bitmapHead", Some(0)),
        ("laserVectorHead", None),
    ]
    .into_iter()
    .enumerate()
    {
        let case = corpus["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["kind"] == kind && c["level"].as_u64() == level)
            .unwrap();
        code.push_str(case["head"].as_str().unwrap());
        code.push_str(&format!("G90\nM4 S400\nG1 X{} Y10 F600\n", 10 + index));
        code.push_str(if kind == "bitmapHead" {
            "# M1 LITE BITMAP END\n"
        } else {
            "# M1 LITE LASER VECTOR END\n"
        });
    }
    let preview = Preview::from_transfer(code.as_bytes()).unwrap();
    let expected = [Some(4), Some(1), Some(0), None];
    assert_eq!(
        preview
            .air_assist_blocks
            .iter()
            .map(|b| b.requested_legacy_level)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(preview.segments.len(), 4);
    for (index, segment) in preview.segments.iter().enumerate() {
        assert_eq!(segment.block_index, Some(index));
        assert_eq!(segment.requested_legacy_air_level, expected[index]);
    }
}
#[test]
fn malformed_air_and_frame_air_requests_are_refused() {
    for request in [
        "M15",
        "M15 S-1",
        "M15 S5",
        "M15 S1.5",
        "M15 SNaN",
        "M15 S1 X1",
        "M15 S1 S2",
        "M15 S1\nM15 S2",
        "M4010 S1\nM15 S1",
        "M204 V0\nM15 S0",
        "M204 V0\nM15 S3901",
        "M204 V0\nM15 S500\nM15 S500",
        "M204 V0\nG0 X1\nM15 S500",
    ] {
        let code = format!("# M1 LITE BITMAP START\n{request}\nG90\nG1 X1 F60\n");
        assert!(
            Preview::from_transfer(code.as_bytes()).is_err(),
            "{request}"
        );
    }
    assert!(Preview::from_transfer(b"M15 S1\nG1 X1 F60\n").is_err());
    assert!(
        Preview::from_frame_transfer_at(
            b"# M1 LITE LASER VECTOR START\nM15 S1\nG1 X1 F60\n",
            [0.; 2]
        )
        .is_err()
    );
}

#[test]
fn the_later_slot_is_the_v2_pump_flow() {
    for (request, flow) in [("M204 V0\nM15 S1950", 1950), ("M204 V0\nM15 S1", 1)] {
        let code = format!("# M1 LITE BITMAP START\n{request}\nG90\nG1 X1 F60\n");
        let preview = Preview::from_transfer(code.as_bytes()).unwrap();
        assert_eq!(preview.air_assist_blocks[0].requested_v2_flow, Some(flow));
        assert_eq!(preview.air_assist_blocks[0].requested_legacy_level, None);
    }
}
