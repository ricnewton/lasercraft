//! Complete, bounded acquisition from xTool's public material service.
//! Run off the UI thread. A failed/cancelled refresh returns no partial catalogue;
//! the caller retains its previous cache and owns atomic installation of success.
use crate::material_catalogue::{Catalogue, MaterialRecord, SourceProvenance};
use crate::material_provider::{MaterialCancellation, MaterialProvider, MaterialRequest};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const LIST_URL: &str = "https://xcs-api.xtool.com/easy-set/v4/studio/material/search";
const DETAIL_URL: &str = "https://xcs-api.xtool.com/easy-set/v2/studio/material-para/{id}";
const PAGE_SIZE: usize = 100;
const MAX_MATERIALS: usize = 10_000;
const MAX_RESPONSE_BYTES: u64 = 2_000_000;
const MAX_TOTAL_BYTES: usize = 150_000_000;
const DEADLINE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadPhase {
    Listing,
    Details,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadProgress {
    pub phase: DownloadPhase,
    pub completed: usize,
    pub total: Option<usize>,
}

fn query() -> Value {
    json!({"device":"ZH009", "powers":["20"], "category":"all", "current":1,
        "pageSize":PAGE_SIZE, "processingModes":["LASER_PLANE"], "filter":false,
        "filterProcessingMode":false})
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn timestamp() -> Result<String, String> {
    // Explicit UTC Unix timestamps avoid attributing the reference Studio's old
    // capture date to fresh online data; no host timezone is involved.
    Ok(format!(
        "unix:{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs()
    ))
}

/// Fetch all public materials for the supported M1 Ultra 20 W planar query.
/// `progress` runs on the calling background thread; return false to cancel.
/// At most four public requests run concurrently. Cancellation stops new work;
/// an already running request can take up to 30 seconds to finish.
pub fn fetch(progress: impl FnMut(DownloadProgress) -> bool) -> Result<Catalogue, String> {
    let started = Instant::now();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    acquire(
        |url, body| {
            if started.elapsed() >= DEADLINE {
                return Err("Material download timed out".into());
            }
            let body = serde_json::to_vec(body).map_err(|e| e.to_string())?;
            let mut response = agent
                .post(url)
                .header("Content-Type", "application/json")
                .send(body.as_slice())
                .map_err(|e| format!("Material request failed: {e}"))?;
            if !response.status().is_success() {
                return Err("Material service returned an unsuccessful response".into());
            }
            response
                .body_mut()
                .with_config()
                .limit(MAX_RESPONSE_BYTES)
                .read_to_vec()
                .map_err(|e| format!("Material response failed: {e}"))
        },
        progress,
    )
}

/// Browse a single online page. Only list metadata and taxonomy are fetched.
pub fn fetch_page(
    search: &str,
    category: Option<&str>,
    subcategory: Option<&str>,
    offset: usize,
    limit: usize,
) -> Result<Value, String> {
    fetch_page_with_provider(
        &HttpMaterialProvider,
        &MaterialCancellation::default(),
        search,
        category,
        subcategory,
        offset,
        limit,
    )
}

pub(crate) fn fetch_page_with_provider(
    provider: &dyn MaterialProvider,
    cancel: &MaterialCancellation,
    search: &str,
    category: Option<&str>,
    subcategory: Option<&str>,
    offset: usize,
    limit: usize,
) -> Result<Value, String> {
    if search.len() > 200
        || !(1..=50).contains(&limit)
        || offset > 10_000
        || !offset.is_multiple_of(limit)
        || [category, subcategory]
            .into_iter()
            .flatten()
            .any(|s| s.is_empty() || s.len() > 128)
    {
        return Err("Invalid online material page".into());
    }
    let request = MaterialRequest::Page {
        search: search.into(),
        category: category.map(str::to_owned),
        subcategory: subcategory.map(str::to_owned),
        offset,
        limit,
    };
    let bytes = provider_response(provider, &request, cancel)?;
    let taxonomy = provider_response(provider, &MaterialRequest::Taxonomy, cancel)?;
    page_response(&bytes, &taxonomy, offset, limit)
}

fn provider_response(
    provider: &dyn MaterialProvider,
    request: &MaterialRequest,
    cancel: &MaterialCancellation,
) -> Result<Vec<u8>, String> {
    cancel.check()?;
    let bytes = provider.request(request, cancel)?;
    cancel.check()?;
    if bytes.len() as u64 > MAX_RESPONSE_BYTES {
        return Err("Material response exceeds size limit".into());
    }
    Ok(bytes)
}

/// Default public HTTPS adapter. Each request retains its existing 15s I/O
/// timeout; page + taxonomy can take two requests. Cancellation is checked
/// between requests, not represented as aborting an in-flight ureq call.
pub(crate) struct HttpMaterialProvider;
impl MaterialProvider for HttpMaterialProvider {
    fn request(
        &self,
        request: &MaterialRequest,
        cancel: &MaterialCancellation,
    ) -> Result<Vec<u8>, String> {
        cancel.check()?;
        match request {
            MaterialRequest::Page {
                search,
                category,
                subcategory,
                offset,
                limit,
            } => {
                let mut body = query();
                body["current"] = json!(offset / limit + 1);
                body["pageSize"] = json!(limit);
                body["category"] = json!(category.as_deref().unwrap_or("all"));
                if let Some(code) = subcategory {
                    body["secondCategory"] = json!(code);
                }
                if !search.trim().is_empty() {
                    body["q"] = json!(search.trim());
                }
                online_request(&online_agent(), LIST_URL, Some(&body))
            }
            MaterialRequest::Taxonomy => online_request(
                &online_agent(),
                "https://xcs-api.xtool.com/easy-set/v1/studio/material-category/options?device=ZH009",
                None,
            ),
            MaterialRequest::Detail { material_id } => online_request(
                &online_agent(),
                &DETAIL_URL.replace("{id}", &material_id.to_string()),
                Some(&json!({"device":"ZH009","powers":["20"]})),
            ),
        }
    }
}

fn online_agent() -> ureq::Agent {
    online_agent_builder().build().into()
}

// Shared configuration keeps local TLS deadline qualification on the production
// path. Tests change only the trusted fixture certificate, never the I/O budget.
fn online_agent_builder() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(15)))
}

fn online_request(agent: &ureq::Agent, url: &str, body: Option<&Value>) -> Result<Vec<u8>, String> {
    let mut response = if let Some(body) = body {
        let bytes = serde_json::to_vec(body).map_err(|e| e.to_string())?;
        agent
            .post(url)
            .header("Content-Type", "application/json")
            .send(bytes.as_slice())
    } else {
        agent.get(url).call()
    }
    .map_err(|e| format!("Material request failed: {e}"))?;
    response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE_BYTES)
        .read_to_vec()
        .map_err(|e| format!("Material response failed: {e}"))
}

fn page_response(
    bytes: &[u8],
    taxonomy: &[u8],
    offset: usize,
    limit: usize,
) -> Result<Value, String> {
    let response = parse(bytes)?;
    let paging = &response["data"]["pagination"];
    let total = paging["total"]
        .as_u64()
        .filter(|n| *n <= MAX_MATERIALS as u64)
        .ok_or("Invalid online material total")? as usize;
    if paging["current"] != offset / limit + 1 || paging["pageSize"] != limit {
        return Err("Online material pagination mismatch".into());
    }
    let rows = response["data"]["materials"]
        .as_array()
        .ok_or("Missing online materials")?;
    if rows.len() != total.saturating_sub(offset).min(limit) {
        return Err("Incomplete online material page".into());
    }
    let mut ids = std::collections::BTreeSet::new();
    let materials = rows
        .iter()
        .map(|row| {
            let id = material_id(row)?;
            if row["channel"] != "xtool" || !ids.insert(id) {
                return Err("Unexpected online material identity".to_string());
            }
            let names = row["name"]
                .as_object()
                .ok_or("Missing online material names")?;
            let names: serde_json::Map<String, Value> = names
                .iter()
                .filter_map(|(language, name)| {
                    name.as_str().map(|name| {
                        (
                            language.chars().take(16).collect(),
                            json!(name.chars().take(160).collect::<String>()),
                        )
                    })
                })
                .take(32)
                .collect();
            let record = MaterialRecord {
                id,
                raw_list: row.clone(),
                raw_detail: Value::Null,
                source_list_sha256: hash(bytes),
                source_detail_sha256: String::new(),
            };
            Ok(json!({"id":id,"names":names,"category":row["categoryCode"],
            "thumbnail_url":record.thumbnail_url(),
            "thickness":crate::material_catalogue::Thickness::from_source(&row["thickness"]).ok()}))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let tree = parse(taxonomy)?;
    let roots = tree["data"]
        .as_array()
        .filter(|v| v.len() <= 100)
        .ok_or("Invalid material categories")?;
    let label = |node: &Value| -> Result<Value, String> {
        let code = node["code"]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 128)
            .ok_or("Invalid material category code")?;
        let name = node["name"]["en"].as_str().unwrap_or(code);
        Ok(json!({"code":code,"label":name.chars().take(128).collect::<String>()}))
    };
    let categories = roots
        .iter()
        .map(|node| {
            let mut result = label(node)?;
            let children = node["children"].as_array().cloned().unwrap_or_default();
            if children.len() > 100 {
                return Err("Too many material subcategories".into());
            }
            result["subcategories"] =
                json!(children.iter().map(&label).collect::<Result<Vec<_>, _>>()?);
            Ok(result)
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(
        json!({"snapshot_sha256":hash(bytes),"total":total,"offset":offset,"limit":limit,
        "materials":materials,"categories":categories,"source":"online"}),
    )
}

/// Fetch exactly one selected material; never hydrate the rest of the library.
pub fn fetch_material(id: i64) -> Result<Catalogue, String> {
    fetch_material_with_provider(&HttpMaterialProvider, &MaterialCancellation::default(), id)
}
pub(crate) fn fetch_material_with_provider(
    provider: &dyn MaterialProvider,
    cancel: &MaterialCancellation,
    id: i64,
) -> Result<Catalogue, String> {
    if id < 0 {
        return Err("Invalid material identity".into());
    }
    let started_at_utc = timestamp()?;
    let bytes = provider_response(
        provider,
        &MaterialRequest::Detail { material_id: id },
        cancel,
    )?;
    let response = parse(&bytes)?;
    let detail = &response["data"];
    if material_id(detail)? != id || detail["channel"] != "xtool" {
        return Err("Material detail identity mismatch".into());
    }
    let recipe_count = match detail.get("machineParas") {
        None | Some(Value::Null) => 0,
        Some(Value::Array(rows)) if rows.len() <= 10_000 => rows.len(),
        _ => return Err("Invalid material recipes".into()),
    };
    let digest = hash(&bytes);
    let catalogue = Catalogue {
        provenance: SourceProvenance {
            app_version: format!("Lasercraft {}", env!("CARGO_PKG_VERSION")),
            extension_version: "public xTool selected material API v2".into(),
            started_at_utc,
            finished_at_utc: timestamp()?,
            list_url: LIST_URL.into(),
            detail_url_template: DETAIL_URL.into(),
            request: json!({"material_id":id,"device":"ZH009","powers":["20"]}),
            source_manifest_sha256: digest.clone(),
            material_count: 1,
            recipe_count,
            complete_for_query: false,
        },
        // A standalone detail is the metadata source; both hashes truthfully
        // identify the same response rather than inventing a captured list.
        materials: vec![MaterialRecord {
            id,
            raw_list: detail.clone(),
            raw_detail: detail.clone(),
            source_list_sha256: digest.clone(),
            source_detail_sha256: digest,
        }],
    };
    catalogue.validate().map_err(|e| e.to_string())?;
    Ok(catalogue)
}

fn parse(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() as u64 > MAX_RESPONSE_BYTES {
        return Err("Material response exceeds size limit".into());
    }
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid material response: {e}"))?;
    if value["code"] != 0 {
        return Err("Material service refused the request".into());
    }
    Ok(value)
}
fn material_id(value: &Value) -> Result<i64, String> {
    value["id"]
        .as_i64()
        .filter(|id| *id >= 0)
        .ok_or("Invalid material identity".into())
}
fn add_budget(budget: &mut usize, bytes: usize) -> Result<(), String> {
    *budget = budget
        .checked_add(bytes)
        .ok_or("Material download size overflow")?;
    if *budget > MAX_TOTAL_BYTES {
        return Err("Material download exceeds total size limit".into());
    }
    Ok(())
}
fn acquire(
    request: impl Fn(&str, &Value) -> Result<Vec<u8>, String> + Sync,
    mut progress: impl FnMut(DownloadProgress) -> bool,
) -> Result<Catalogue, String> {
    let started_at_utc = timestamp()?;
    let started = Instant::now();
    let mut budget = 0;
    let mut materials = BTreeMap::new();
    let mut total = None;
    let mut page = 1;
    let mut page_hashes = Vec::new();
    loop {
        if started.elapsed() >= DEADLINE {
            return Err("Material download timed out".into());
        }
        if !progress(DownloadProgress {
            phase: DownloadPhase::Listing,
            completed: materials.len(),
            total,
        }) {
            return Err("Material download cancelled".into());
        }
        let mut body = query();
        body["current"] = json!(page);
        let bytes = request(LIST_URL, &body)?;
        add_budget(&mut budget, bytes.len())?;
        let response = parse(&bytes)?;
        let paging = &response["data"]["pagination"];
        let reported = paging["total"]
            .as_u64()
            .filter(|n| (1..=MAX_MATERIALS as u64).contains(n))
            .ok_or("Material count outside download bounds")? as usize;
        if total.is_some_and(|previous| previous != reported)
            || paging["current"] != page
            || paging["pageSize"] != PAGE_SIZE
        {
            return Err("Material catalogue changed during download; refresh again".into());
        }
        total = Some(reported);
        let rows = response["data"]["materials"]
            .as_array()
            .ok_or("Missing material list")?;
        let expected = (reported - materials.len()).min(PAGE_SIZE);
        if rows.len() != expected {
            return Err("Incomplete material list page".into());
        }
        let page_hash = hash(&bytes);
        page_hashes.push(json!({"page":page,"count":rows.len(),"sha256":page_hash}));
        for row in rows {
            let id = material_id(row)?;
            if row["channel"] != "xtool"
                || materials
                    .insert(
                        id,
                        MaterialRecord {
                            id,
                            raw_list: row.clone(),
                            raw_detail: Value::Null,
                            source_list_sha256: page_hash.clone(),
                            source_detail_sha256: String::new(),
                        },
                    )
                    .is_some()
            {
                return Err("Unexpected or duplicate material identity".into());
            }
        }
        if materials.len() == reported {
            break;
        }
        page += 1;
    }
    let mut materials: Vec<_> = materials.into_values().collect();
    let count = materials.len();
    let ids: Vec<_> = materials.iter().map(|m| m.id).collect();
    let next = AtomicUsize::new(0);
    let cancelled = AtomicBool::new(false);
    let mut details = BTreeMap::new();
    let mut recipe_count = 0;
    std::thread::scope(|scope| -> Result<(), String> {
        let (tx, rx) = mpsc::sync_channel(4);
        for _ in 0..4.min(count) {
            let (tx, request, ids, next, cancelled) =
                (tx.clone(), &request, &ids, &next, &cancelled);
            scope.spawn(move || {
                while !cancelled.load(Ordering::Relaxed) && started.elapsed() < DEADLINE {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(id) = ids.get(index) else {
                        break;
                    };
                    let result = request(
                        &DETAIL_URL.replace("{id}", &id.to_string()),
                        &json!({"device":"ZH009", "powers":["20"]}),
                    );
                    if tx.send((index, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let result = (|| {
            let mut completed = 0;
            while completed < count {
                if started.elapsed() >= DEADLINE {
                    return Err("Material download timed out".into());
                }
                if !progress(DownloadProgress {
                    phase: DownloadPhase::Details,
                    completed,
                    total: Some(count),
                }) {
                    return Err("Material download cancelled".into());
                }
                let (index, bytes) = match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(value) => value,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => {
                        return Err("Material download ended before all details arrived".into());
                    }
                };
                let bytes = bytes?;
                add_budget(&mut budget, bytes.len())?;
                let response = parse(&bytes)?;
                let detail = &response["data"];
                let record = &mut materials[index];
                if material_id(detail)? != record.id || detail["channel"] != "xtool" {
                    return Err("Material detail identity mismatch".into());
                }
                let rows = match detail.get("machineParas") {
                    None | Some(Value::Null) => 0,
                    Some(Value::Array(rows)) => rows.len(),
                    _ => return Err("Invalid material recipes".into()),
                };
                recipe_count += rows;
                if recipe_count > 100_000 {
                    return Err("Too many material recipes".into());
                }
                record.raw_detail = detail.clone();
                record.source_detail_sha256 = hash(&bytes);
                details.insert(
                    record.id.to_string(),
                    json!({"sha256":record.source_detail_sha256,
                    "machine_paras":rows,"channel":"xtool"}),
                );
                completed += 1;
            }
            if !progress(DownloadProgress {
                phase: DownloadPhase::Details,
                completed: count,
                total: Some(count),
            }) {
                return Err("Material download cancelled".into());
            }
            Ok(())
        })();
        cancelled.store(true, Ordering::Relaxed);
        drop(rx); // Unblock senders before joining scoped workers on failure.
        result
    })?;
    let finished_at_utc = timestamp()?;
    let manifest = json!({"request":query(),"pages":page_hashes,"details":details,
        "started_at_utc":started_at_utc,"finished_at_utc":finished_at_utc});
    let catalogue = Catalogue {
        provenance: SourceProvenance {
            app_version: format!("Lasercraft {}", env!("CARGO_PKG_VERSION")),
            extension_version: "public xTool material API v4/v2".into(),
            started_at_utc,
            finished_at_utc,
            list_url: LIST_URL.into(),
            detail_url_template: DETAIL_URL.into(),
            request: query(),
            source_manifest_sha256: hash(
                &serde_json::to_vec(&manifest).map_err(|e| e.to_string())?,
            ),
            material_count: count,
            recipe_count,
            complete_for_query: true,
        },
        materials,
    };
    catalogue.validate().map_err(|e| e.to_string())?;
    Ok(catalogue)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn online_page_preserves_filters_pagination_names_and_full_categories() {
        let page = json!({"code":0,"data":{"pagination":{"current":2,"pageSize":1,"total":2},
            "materials":[{"id":1137,"channel":"xtool","name":{"en":"Birch Plywood"},"categoryCode":"Wood","thickness":3}]}});
        let categories = json!({"code":0,"data":[{"code":"Wood","name":{"en":"Wood"},"children":[{"code":"PLYWOOD","name":{"en":"Plywood"}}]},{"code":"Metal","name":{"en":"Metal"}}]});
        let bytes = serde_json::to_vec(&page).unwrap();
        let tree = serde_json::to_vec(&categories).unwrap();
        let result = page_response(&bytes, &tree, 1, 1).unwrap();
        assert_eq!(result["materials"][0]["names"]["en"], "Birch Plywood");
        assert_eq!(result["categories"].as_array().unwrap().len(), 2);
        assert_eq!(
            result["categories"][0]["subcategories"][0]["label"],
            "Plywood"
        );
        assert!(page_response(&bytes, &tree, 0, 1).is_err());
        let mut wrong = page.clone();
        wrong["data"]["materials"][0]["channel"] = json!("user");
        assert!(page_response(&serde_json::to_vec(&wrong).unwrap(), &tree, 1, 1).is_err());
        wrong = page;
        wrong["data"]["materials"] = json!([]);
        assert!(page_response(&serde_json::to_vec(&wrong).unwrap(), &tree, 1, 1).is_err());
    }

    #[test]
    fn online_empty_search_is_a_valid_page() {
        let page = json!({"code":0,"data":{"pagination":{"current":1,"pageSize":20,"total":0},"materials":[]}});
        let tree = json!({"code":0,"data":[]});
        let result = page_response(
            &serde_json::to_vec(&page).unwrap(),
            &serde_json::to_vec(&tree).unwrap(),
            0,
            20,
        )
        .unwrap();
        assert_eq!(result["total"], 0);
        assert_eq!(result["materials"], json!([]));
    }

    fn response(url: &str, body: &Value) -> Result<Vec<u8>, String> {
        let value = if url == LIST_URL {
            json!({"code":0,"data":{"pagination":{"total":2,"current":body["current"],"pageSize":100},
                "materials":[{"id":2,"channel":"xtool"},{"id":1,"channel":"xtool"}]}})
        } else {
            let id: i64 = url.rsplit('/').next().unwrap().parse().unwrap();
            json!({"code":0,"data":{"id":id,"channel":"xtool","thickness":3,"machineParas":[]}})
        };
        Ok(serde_json::to_vec(&value).unwrap())
    }
    #[test]
    fn complete_catalogue_preserves_identity_hashes_and_progress() {
        let mut last = None;
        let catalogue = acquire(response, |p| {
            last = Some(p);
            true
        })
        .unwrap();
        assert_eq!(
            catalogue.materials.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(catalogue.provenance.material_count, 2);
        assert_eq!(last.unwrap().completed, 2);
        assert_eq!(catalogue.materials[0].source_detail_sha256.len(), 64);
    }
    #[test]
    fn follows_all_pages_and_rejects_changing_totals() {
        for changed in [false, true] {
            let result = acquire(
                |url, body| {
                    if url != LIST_URL {
                        return response(url, body);
                    }
                    let page = body["current"].as_u64().unwrap();
                    let rows: Vec<_> = if page == 1 {
                        (1..=100).collect()
                    } else {
                        vec![101]
                    };
                    Ok(serde_json::to_vec(&json!({"code":0,"data":{
                        "pagination":{"current":page,"pageSize":100,"total":if changed && page == 2 {102} else {101}},
                        "materials":rows.iter().map(|id| json!({"id":id,"channel":"xtool"})).collect::<Vec<_>>()
                    }})).unwrap())
                },
                |_| true,
            );
            if changed {
                assert!(result.unwrap_err().contains("changed"));
            } else {
                assert_eq!(result.unwrap().materials.len(), 101);
            }
        }
    }

    #[test]
    fn cancellation_and_invalid_detail_return_no_partial_catalogue() {
        assert!(
            acquire(response, |p| p.phase != DownloadPhase::Details)
                .unwrap_err()
                .contains("cancelled")
        );
        assert!(
            acquire(
                |url, body| {
                    let bytes = response(url, body)?;
                    if url == LIST_URL {
                        Ok(bytes)
                    } else {
                        Ok(b"{\"code\":0,\"data\":{\"id\":999,\"channel\":\"xtool\"}}".to_vec())
                    }
                },
                |_| true
            )
            .unwrap_err()
            .contains("identity")
        );
    }
    #[test]
    fn duplicate_and_incomplete_pages_are_rejected() {
        for duplicate in [true, false] {
            let result = acquire(
                |url, body| {
                    let mut value: Value = serde_json::from_slice(&response(url, body)?).unwrap();
                    if duplicate {
                        value["data"]["materials"][1]["id"] = json!(2);
                    } else {
                        value["data"]["pagination"]["total"] = json!(3);
                    }
                    Ok(serde_json::to_vec(&value).unwrap())
                },
                |_| true,
            );
            assert!(result.is_err());
        }
        assert!(parse(&vec![b' '; MAX_RESPONSE_BYTES as usize + 1]).is_err());
        let mut budget = MAX_TOTAL_BYTES;
        assert!(add_budget(&mut budget, 1).is_err());
    }
}

#[cfg(test)]
#[path = "material_download/http_timeout_tests.rs"]
mod http_timeout_tests;
