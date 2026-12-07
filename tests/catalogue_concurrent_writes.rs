use lasercraft::material_catalogue::CatalogueCache;
use std::{path::PathBuf, sync::Barrier};

struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn concurrent_catalogue_replacements_own_their_stages_and_preserve_other_files() {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/catalogue-concurrent");
    std::fs::create_dir_all(&parent).unwrap();
    let directory = Directory(parent.join(format!("{:032x}", rand::random::<u128>())));
    std::fs::create_dir(&directory.0).unwrap();
    let sentinel = directory.0.join("unrelated-stage.tmp");
    std::fs::write(&sentinel, b"another writer owns this").unwrap();
    let catalogue = CatalogueCache::new(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/material-context/birch1137.json"),
    )
    .load()
    .unwrap();
    let catalogues: Vec<_> = (0..8)
        .map(|writer| {
            let mut value = catalogue.clone();
            value.materials[0].raw_detail["concurrent_writer"] = serde_json::json!(writer);
            CatalogueCache::new(directory.0.join(format!("catalogue-{writer}.json")))
                .replace(&value)
                .unwrap();
            value
        })
        .collect();
    let start = Barrier::new(catalogues.len());
    for shared in [false, true] {
        let results = std::thread::scope(|scope| {
            let workers: Vec<_> = catalogues
                .iter()
                .enumerate()
                .map(|(writer, catalogue)| {
                    let path = directory.0.join(if shared {
                        "shared.json".to_owned()
                    } else {
                        format!("catalogue-{writer}.json")
                    });
                    let start = &start;
                    scope.spawn(move || {
                        let cache = CatalogueCache::new(path);
                        let mut results = Vec::new();
                        // Keep reaching every barrier even if one write fails, so a
                        // failing assertion cannot strand another writer.
                        for _ in 0..8 {
                            start.wait();
                            results.push(cache.replace(catalogue));
                        }
                        (results, cache.load())
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join())
                .collect::<Vec<_>>()
        });
        for (writer, result) in results.into_iter().enumerate() {
            let (writes, loaded) = result.unwrap();
            for write in writes {
                write.unwrap();
            }
            let loaded = loaded.unwrap();
            let digest = loaded.snapshot_sha256().unwrap();
            if shared {
                assert!(
                    catalogues
                        .iter()
                        .any(|value| value.snapshot_sha256().unwrap() == digest)
                );
            } else {
                assert_eq!(loaded.materials[0].raw_detail["concurrent_writer"], writer);
                assert_eq!(digest, catalogues[writer].snapshot_sha256().unwrap());
            }
        }
    }
    assert_eq!(
        std::fs::read(&sentinel).unwrap(),
        b"another writer owns this"
    );
    assert_eq!(std::fs::read_dir(&directory.0).unwrap().count(), 10);
    // A later replacement remains usable on a destination used by the race.
    let cache = CatalogueCache::new(directory.0.join("shared.json"));
    cache.replace(&catalogues[7]).unwrap();
    assert_eq!(
        cache.load().unwrap().snapshot_sha256().unwrap(),
        catalogues[7].snapshot_sha256().unwrap()
    );
}
