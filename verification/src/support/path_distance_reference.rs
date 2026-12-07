//! Independent Float32 LINE reconstruction of the retained JOB-011 observation.
//! No application geometry or renderer execution is involved.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};

const LIMIT: u64 = 1024 * 1024;
const OBSERVATION_HASH: &str = "31c92cacbc3284ca6cbcaf7373400bb7c8295b24c84cf9abd9d9bc5a06834c1f";
const REFERENCE_HASH: &str = "ece4f34dfc54877fa25234adf5c478d885544df1a8b017b0e80829d7b3e47c6b";
const SOURCE_PINS: [(&str, &str); 3] = [
    (
        "source_sha256",
        "3a1ecd523023cd121b8a4e05817a91aa732a07bef200a3f8921eed4ba00fe291",
    ),
    (
        "fixture_sha256",
        "c80596a4860539d635387d22e4f32365dc02456bef91cb225cd696580f26b6e2",
    ),
    (
        "extracted_parser_sha256",
        "685e8b51bcc7e37a3b4b68e5c0aef41ced9afb77b3339c0cec469cf97bff81bc",
    ),
];

fn read(path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| e.to_string())?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("fixture exceeds 1 MiB".into());
    }
    Ok(bytes)
}

pub fn check(directory: &Path) -> Result<Value, String> {
    let observation = read(&directory.join("parser-observation.json"))?;
    let reference = read(&directory.join("render-distance-reference.json"))?;
    check_bytes(&observation, &reference)
}

fn check_bytes(observation: &[u8], reference: &[u8]) -> Result<Value, String> {
    let observed: Value = serde_json::from_slice(observation).map_err(|e| e.to_string())?;
    let expected: Value = serde_json::from_slice(reference).map_err(|e| e.to_string())?;
    let report = reconstruct(&observed, &expected)?;
    for (bytes, hash) in [(observation, OBSERVATION_HASH), (reference, REFERENCE_HASH)] {
        if format!("{:x}", Sha256::digest(bytes)) != hash {
            return Err("retained fixture byte pin mismatch".into());
        }
    }
    Ok(report)
}

fn point(value: &Value) -> Result<[f64; 3], String> {
    let coordinates = value.as_array().ok_or("point must be an array")?;
    if coordinates.len() != 3 {
        return Err("point must have three coordinates".into());
    }
    let mut result = [0.0; 3];
    for (out, input) in result.iter_mut().zip(coordinates) {
        *out = input
            .as_f64()
            .filter(|n| n.is_finite())
            .ok_or("coordinate must be finite numeric")?;
    }
    Ok(result)
}

fn reconstruct(observed: &Value, reference: &Value) -> Result<Value, String> {
    for (field, pin) in SOURCE_PINS {
        if observed[field].as_str() != Some(pin) {
            return Err(format!("source pin mismatch: {field}"));
        }
    }
    let rows = observed["rows"]
        .as_array()
        .ok_or("observation rows missing")?;
    let expected = reference["rows"]
        .as_array()
        .ok_or("reference rows missing")?;
    if rows.len() != 27 || expected.len() != 27 {
        return Err("both fixtures must contain exactly 27 points".into());
    }
    let mut points = Vec::with_capacity(27);
    for (row, reference_row) in rows.iter().zip(expected) {
        // The viewer stores coordinates in Float32Array before calculating LINE distances.
        let stored = point(&row["point"])?.map(|n| f64::from(n as f32));
        if !stored.iter().all(|n| n.is_finite()) {
            return Err("Float32 coordinate overflow".into());
        }
        if stored != point(&reference_row["storedPoint"])? {
            return Err("stored Float32 point mismatch".into());
        }
        points.push(stored);
    }
    let mut total = 0.0;
    let mut zero_length_increments = 1;
    for pair in points.windows(2) {
        let [dx, dy, dz] = std::array::from_fn::<_, 3, _>(|i| pair[1][i] - pair[0][i]);
        let increment = dx.hypot(dy).hypot(dz);
        if increment == 0.0 {
            zero_length_increments += 1;
        }
        total += increment;
    }
    let expected_total = reference["viewerTotalDistance"]
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or("viewerTotalDistance must be finite numeric")?;
    if (total - expected_total).abs() > 1e-10 {
        return Err("viewer distance mismatch".into());
    }
    Ok(
        json!({"method":"independent Float32 LINE reconstruction, not renderer execution",
        "points": points.len(), "zero_length_increments": zero_length_increments,
        "viewer_distance_mm":total, "reference_match":true}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const OBSERVED: &[u8] = include_bytes!(
        "../../../tests/fixtures/specs/draft/fixtures/JOB-011/parser-observation.json"
    );
    const REFERENCE: &[u8] = include_bytes!(
        "../../../tests/fixtures/specs/draft/fixtures/JOB-011/render-distance-reference.json"
    );
    fn fixtures() -> (Value, Value) {
        (
            serde_json::from_slice(OBSERVED).unwrap(),
            serde_json::from_slice(REFERENCE).unwrap(),
        )
    }

    #[test]
    fn retained_float32_report() {
        let report = check_bytes(OBSERVED, REFERENCE).unwrap();
        assert_eq!(report["points"], 27);
        assert_eq!(report["zero_length_increments"], 12);
        assert_eq!(report["viewer_distance_mm"], json!(792.4311244550873));
        assert_eq!(report["reference_match"], true);
    }

    #[test]
    fn rejects_geometry_counts_nonfinite_and_float32_overflow() {
        for replacement in [json!(null), json!("NaN"), json!(1e300), json!(42.0)] {
            let (mut observed, reference) = fixtures();
            observed["rows"][0]["point"][0] = replacement;
            assert!(reconstruct(&observed, &reference).is_err());
        }
        for field in ["point", "storedPoint"] {
            let (mut observed, mut reference) = fixtures();
            if field == "point" {
                observed["rows"][0][field] = json!([0, 0]);
            } else {
                reference["rows"][0][field] = json!([0, 0]);
            }
            assert!(reconstruct(&observed, &reference).is_err());
        }
        let (mut observed, mut reference) = fixtures();
        observed["rows"].as_array_mut().unwrap().pop();
        assert!(reconstruct(&observed, &reference).is_err());
        (observed, reference) = fixtures();
        reference["rows"].as_array_mut().unwrap().pop();
        assert!(reconstruct(&observed, &reference).is_err());
    }

    #[test]
    fn rejects_reference_total_and_all_source_pin_corruptions() {
        for (field, _) in SOURCE_PINS {
            let (mut observed, reference) = fixtures();
            observed[field] = json!("0".repeat(64));
            assert!(
                reconstruct(&observed, &reference)
                    .unwrap_err()
                    .contains("source pin")
            );
        }
        let (observed, mut reference) = fixtures();
        reference["viewerTotalDistance"] = json!(792.0);
        assert!(
            reconstruct(&observed, &reference)
                .unwrap_err()
                .contains("distance mismatch")
        );
        reference["viewerTotalDistance"] = Value::Null;
        assert!(reconstruct(&observed, &reference).is_err());
    }

    #[test]
    fn bounded_reader_refuses_oversize_and_missing_inputs() {
        let directory =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/path-distance-reference-tests");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("oversize-{}", std::process::id()));
        std::fs::write(&path, vec![b' '; LIMIT as usize + 1]).unwrap();
        assert_eq!(read(&path).unwrap_err(), "fixture exceeds 1 MiB");
        std::fs::remove_file(&path).unwrap();
        assert!(read(&path).is_err());
    }

    #[test]
    fn checks_exact_fixture_bytes_even_for_unconsumed_metadata() {
        let (mut observed, reference) = fixtures();
        observed["method"] = json!("corrupt provenance");
        assert!(reconstruct(&observed, &reference).is_ok());
        assert!(
            check_bytes(&serde_json::to_vec(&observed).unwrap(), REFERENCE)
                .unwrap_err()
                .contains("byte pin")
        );
        assert!(check_bytes(b"{", REFERENCE).is_err());
    }
}
