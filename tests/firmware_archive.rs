//! Local acquisition evidence is deliberately not redistributed in Git.
use lasercraft::firmware::{parse_latest, verify_reader};
use std::{fs::File, path::Path};

#[test]
#[ignore = "requires the locally archived official M1 Ultra package"]
fn verifies_archived_official_package() {
    let package = parse_latest(include_bytes!(
        "../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"
    ))
    .unwrap()
    .unwrap();
    let archive = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("firmware-archive/m1-ultra/xTool_M1Lite_40.41.018.2020.01.ht4.zip");
    let mut previous = 0;
    let image = verify_reader(&package, File::open(archive).unwrap(), |done, total| {
        assert!(done >= previous && done <= total);
        previous = done;
        true
    })
    .unwrap();
    assert_eq!(previous, 69_037_625);
    assert_eq!(image.bytes().len(), 69_037_625);
    assert_eq!(
        image.sha256(),
        "ba98ba22d85605e2a8da79088acf64bdf5ce2b231bcf2189303f94f9335f999f"
    );
    let request = lasercraft::file_transfer::RangeRequest {
        channel: 1,
        offset: image.bytes().len() as u64 - 3001,
        window_size: 3001,
    };
    let packet = lasercraft::file_transfer::PacketSize::new(1024).unwrap();
    assert!(lasercraft::file_transfer::range_chunks(image.bytes(), request, packet).is_err());
    let chunks: Vec<_> = lasercraft::file_transfer::firmware_range_chunks(&image, request, packet)
        .unwrap()
        .collect();
    assert_eq!(chunks.len(), 3);
    assert_eq!(chunks.iter().map(|p| p.data.len()).sum::<usize>(), 3001);
    let mut next = request.offset;
    for chunk in chunks {
        assert_eq!(chunk.offset, next);
        assert_eq!(
            chunk.data,
            &image.bytes()[next as usize..next as usize + chunk.data.len()]
        );
        next += chunk.data.len() as u64;
    }
    assert_eq!(next, image.bytes().len() as u64);
}
