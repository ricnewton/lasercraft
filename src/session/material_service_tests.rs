//! Independent raw provider fixtures exercise public Session requests, never HTTP.
use super::*;
use crate::material_provider::{MaterialCancellation, MaterialProvider, MaterialRequest};
use std::sync::mpsc;
struct Cooperative {
    entered: mpsc::SyncSender<MaterialCancellation>,
}
impl MaterialProvider for Cooperative {
    fn request(
        &self,
        request: &MaterialRequest,
        cancel: &MaterialCancellation,
    ) -> Result<Vec<u8>, String> {
        assert_eq!(request, &MaterialRequest::Detail { material_id: 7 });
        self.entered.send(cancel.clone()).unwrap();
        cancel.wait_cancelled();
        Ok(br#"{"code":0,"data":{"id":7,"channel":"xtool","name":{"en":"Independent material"},"thickness":3,"machineParas":[]}}"#.to_vec())
    }
}
fn dependencies() -> SessionDependencies {
    SessionDependencies {
        device: crate::device::DeviceOwner::new(None),
        fonts: Arc::new(
            crate::text::FontRegistry::from_faces(vec![crate::text::FontFaceInput {
                bytes: include_bytes!("../../crates/model/assets/fonts/Lato-Regular.ttf").to_vec(),
                face_index: 0,
            }])
            .unwrap(),
        ),
        network_services: NetworkServices::Disabled,
    }
}
#[test]
fn material_shutdown_cancels_admitted_provider_before_return_and_refuses_next_call() {
    let (entered, arrived) = mpsc::sync_channel(1);
    let handle_owner = crate::session::SessionOwner::new_with_dependencies_and_material_provider(
        dependencies(),
        Arc::new(Cooperative { entered }),
    )
    .unwrap();
    let handle = handle_owner.client();
    let caller = handle.clone();
    let task = std::thread::spawn(move || {
        caller.request(request(
            "material_recipes",
            json!({"material_id":7,"limit":1}),
        ))
    });
    let cancel = arrived.recv_timeout(Duration::from_secs(2)).unwrap();
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
    let cancelled_by_shutdown = cancel.is_cancelled();
    // Clean up the intentionally unfenced pre-fix caller before asserting red.
    cancel.cancel();
    let reply = task.join().unwrap();
    assert!(
        cancelled_by_shutdown,
        "shutdown returned while provider remained admitted and uncancelled"
    );
    assert!(!reply.ok);
    assert_eq!(handle.editor().catalogue_digest, None);
    let next = handle.request(request(
        "material_recipes",
        json!({"material_id":7,"limit":1}),
    ));
    assert_eq!(next.code.as_deref(), Some("session_work_closed"));
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}

fn request(action: &str, arguments: Value) -> CommandRequest {
    CommandRequest {
        command: crate::command::Command::parse(action, arguments).unwrap(),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    }
}
struct Never;
impl MaterialProvider for Never {
    fn request(&self, _: &MaterialRequest, _: &MaterialCancellation) -> Result<Vec<u8>, String> {
        panic!("invalid page must refuse before provider call")
    }
}
#[test]
fn material_online_unaligned_page_is_invalid_not_offline_fallback() {
    let handle_owner = crate::session::SessionOwner::new_with_dependencies_and_material_provider(
        dependencies(),
        Arc::new(Never),
    )
    .unwrap();
    let handle = handle_owner.client();
    let reply = handle.request(request("search_materials", json!({"offset":30,"limit":50})));
    assert_eq!(
        reply.code.as_deref(),
        Some("invalid_arguments"),
        "{reply:?}"
    );
    assert!(
        handle
            .request(request(
                "search_materials",
                json!({"recent":true,"offset":30,"limit":50})
            ))
            .ok
    );
    handle_owner
        .shutdown(crate::session::SHUTDOWN_LIMIT)
        .unwrap();
}

fn raw(request: &MaterialRequest) -> Vec<u8> {
    serde_json::to_vec(&match request {
        MaterialRequest::Detail { material_id } => json!({"code":0,"data":{"id":material_id,"channel":"xtool","name":{"en":"Independent material"},"thickness":3,"machineParas":[]}}),
        MaterialRequest::Page { offset, limit, .. } => json!({"code":0,"data":{"pagination":{"total":1,"current":offset/limit+1,"pageSize":limit},"materials":[{"id":7,"channel":"xtool","name":{"en":"Independent material"},"thickness":3}]}}),
        MaterialRequest::Taxonomy => json!({"code":0,"data":[{"code":"Wood","name":{"en":"Wood"},"children":[]}]}),
    }).unwrap()
}
type ProviderCall =
    dyn Fn(&MaterialRequest, &MaterialCancellation) -> Result<Vec<u8>, String> + Send + Sync;
struct Scripted {
    calls: Mutex<Vec<MaterialRequest>>,
    run: Box<ProviderCall>,
}
impl MaterialProvider for Scripted {
    fn request(
        &self,
        request: &MaterialRequest,
        cancel: &MaterialCancellation,
    ) -> Result<Vec<u8>, String> {
        self.calls.lock().push(request.clone());
        (self.run)(request, cancel)
    }
}
fn scripted(
    run: impl Fn(&MaterialRequest, &MaterialCancellation) -> Result<Vec<u8>, String>
    + Send
    + Sync
    + 'static,
) -> Arc<Scripted> {
    Arc::new(Scripted {
        calls: Mutex::new(Vec::new()),
        run: Box::new(run),
    })
}
fn supplied(provider: Arc<dyn MaterialProvider>) -> SessionOwner {
    SessionOwner::new_with_dependencies_and_material_provider(dependencies(), provider).unwrap()
}
fn detail(handle: &SessionHandle, id: i64) -> LiveReply {
    handle.request(request(
        "material_recipes",
        json!({"material_id":id,"limit":1}),
    ))
}
fn stop(owner: &SessionOwner) {
    owner.shutdown(crate::session::SHUTDOWN_LIMIT).unwrap();
}
fn wait(mut ready: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(2);
    while !ready() {
        assert!(
            std::time::Instant::now() < end,
            "fixture infrastructure watchdog"
        );
        std::thread::yield_now();
    }
}
#[test]
fn material_cancel_is_per_session_and_next_valid_request_recovers() {
    let (entered, arrived) = mpsc::sync_channel(1);
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = count.clone();
    let provider = scripted(move |request, cancel| {
        if n.fetch_add(1, Ordering::SeqCst) == 0 {
            entered.send(()).unwrap();
            cancel.wait_cancelled();
        }
        Ok(raw(request))
    });
    let h_owner = supplied(provider.clone());
    let h = h_owner.client();
    let caller = h.clone();
    let task = std::thread::spawn(move || detail(&caller, 7));
    arrived.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(h.job().material_download.running);
    assert_eq!(detail(&h, 8).code.as_deref(), Some("material_browser_busy"));
    assert_eq!(provider.calls.lock().len(), 1);
    let independent = scripted(|request, _| Ok(raw(request)));
    let other_owner = supplied(independent.clone());
    let other = other_owner.client();
    let page = other.request(request(
        "search_materials",
        json!({"query":"Independent","limit":1}),
    ));
    assert!(page.ok, "{page:?}");
    assert_eq!(page.result.unwrap()["materials"][0]["id"], 7);
    assert_eq!(
        *independent.calls.lock(),
        vec![
            MaterialRequest::Page {
                search: "Independent".into(),
                category: None,
                subcategory: None,
                offset: 0,
                limit: 1
            },
            MaterialRequest::Taxonomy
        ]
    );
    assert!(h.cancel_material_browse());
    assert_eq!(
        task.join().unwrap().code.as_deref(),
        Some("material_request_cancelled")
    );
    assert!(!h.job().material_download.running);
    assert!(
        h.state
            .lock()
            .document
            .controller
            .material_catalogue()
            .is_none()
    );
    assert!(detail(&h, 8).ok);
    assert_eq!(
        *provider.calls.lock(),
        vec![
            MaterialRequest::Detail { material_id: 7 },
            MaterialRequest::Detail { material_id: 8 }
        ]
    );
    assert!(!h.cancel_material_browse());
    stop(&h_owner);
    stop(&other_owner);
}
#[test]
fn material_shutdown_drains_ignoring_provider_and_suppresses_late_success() {
    let (entered, arrived) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    let released = Mutex::new(released);
    let provider = scripted(move |request, cancel| {
        entered.send(cancel.clone()).unwrap();
        released
            .lock()
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        Ok(raw(request)) // deliberately ignores cancellation; engine must fence this
    });
    let h_owner = supplied(provider.clone());
    let h = h_owner.client();
    let caller = h.clone();
    let task = std::thread::spawn(move || detail(&caller, 7));
    let cancel = arrived.recv_timeout(Duration::from_secs(2)).unwrap();
    // Shutdown runs here; the observer releases the provider only after
    // seeing cancellation, so shutdown must drain the caller still inside it.
    let observer = h.clone();
    let releasing = std::thread::spawn(move || {
        wait(|| cancel.is_cancelled());
        assert!(
            observer
                .state
                .lock()
                .document
                .controller
                .material_catalogue()
                .is_none()
        );
        release.send(()).unwrap();
    });
    h_owner.shutdown(crate::session::SHUTDOWN_LIMIT).unwrap();
    releasing.join().unwrap();
    assert_eq!(
        task.join().unwrap().code.as_deref(),
        Some("session_work_closed")
    );
    assert!(
        h.state
            .lock()
            .document
            .controller
            .material_catalogue()
            .is_none()
    );
    assert_eq!(detail(&h, 8).code.as_deref(), Some("session_work_closed"));
    assert_eq!(provider.calls.lock().len(), 1);
    h_owner.shutdown(crate::session::SHUTDOWN_LIMIT).unwrap();
    let fresh_owner = supplied(scripted(|request, _| Ok(raw(request))));
    let fresh = fresh_owner.client();
    assert!(detail(&fresh, 8).ok);
    stop(&fresh_owner);
}
#[test]
fn material_held_detail_allows_document_edit_but_refuses_catalogue_replacement() {
    for replace in [false, true] {
        let (entered, arrived) = mpsc::sync_channel(1);
        let (release, released) = mpsc::sync_channel(1);
        let released = Mutex::new(released);
        let first = std::sync::atomic::AtomicBool::new(true);
        let provider = scripted(move |request, _| {
            if first.swap(false, Ordering::SeqCst) {
                entered.send(()).unwrap();
                released
                    .lock()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
            }
            Ok(raw(request))
        });
        let h_owner = supplied(provider);
        let h = h_owner.client();
        let caller = h.clone();
        let task = std::thread::spawn(move || detail(&caller, 7));
        arrived.recv_timeout(Duration::from_secs(2)).unwrap();
        h.add_rectangle(1., 2., 3., 4.).unwrap();
        let document = h.document();
        let mut cache = None;
        if replace {
            let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target/reliability/material-provider-cache")
                .join(format!("{:032x}.json", rand::random::<u128>()));
            let mut catalogue: crate::material_catalogue::Catalogue = serde_json::from_str(
                include_str!("../../tests/fixtures/material-context/birch1137.json"),
            )
            .unwrap();
            catalogue.provenance.material_count = catalogue.materials.len();
            catalogue.provenance.recipe_count = catalogue.variants(1137).unwrap().len();
            crate::material_catalogue::CatalogueCache::new(path.clone())
                .replace(&catalogue)
                .unwrap();
            assert!(
                h.request(request("load_material_catalogue", json!({"path":path})))
                    .ok
            );
            cache = Some(path);
        }
        let digest = h.editor().catalogue_digest.clone();
        release.send(()).unwrap();
        let reply = task.join().unwrap();
        if replace {
            assert_eq!(reply.code.as_deref(), Some("material_catalogue_changed"));
            assert_eq!(h.editor().catalogue_digest, digest);
            assert!(
                h.request(request(
                    "material_summary",
                    json!({"material_id":1137,"expected_snapshot_sha256":digest.clone().unwrap()})
                ))
                .ok
            );
        } else {
            assert!(reply.ok, "{reply:?}");
            assert_eq!(reply.result.unwrap()["material_id"], 7);
        }
        assert_eq!(h.document(), document);
        assert!(detail(&h, 8).ok, "next valid detail must recover");
        stop(&h_owner);
        if let Some(path) = cache {
            std::fs::remove_file(path).unwrap();
        }
    }
}
#[test]
fn material_provider_panic_fails_closed_and_unwinds_ticket() {
    let h_owner = supplied(scripted(|_, _| panic!("synthetic provider panic")));
    let h = h_owner.client();
    assert_eq!(
        detail(&h, 7).code.as_deref(),
        Some("material_provider_panicked")
    );
    assert!(!h.job().material_download.running);
    assert_eq!(detail(&h, 8).code.as_deref(), Some("session_work_closed"));
    assert_eq!(
        h_owner.shutdown(crate::session::SHUTDOWN_LIMIT),
        Err(crate::session::ShutdownIncomplete {
            session_work: Some(SessionWorkError::ProviderPanicked),
            device: None,
        })
    );
    let fresh_owner = supplied(scripted(|request, _| Ok(raw(request))));
    let fresh = fresh_owner.client();
    assert!(detail(&fresh, 7).ok);
    stop(&fresh_owner);
}
#[test]
fn material_raw_identity_failure_does_not_install_and_next_detail_recovers() {
    let first = std::sync::atomic::AtomicBool::new(true);
    let provider = scripted(move |request, _| {
        if first.swap(false, Ordering::SeqCst) {
            Ok(raw(&MaterialRequest::Detail { material_id: 99 }))
        } else {
            Ok(raw(request))
        }
    });
    let h_owner = supplied(provider);
    let h = h_owner.client();
    assert_eq!(detail(&h, 7).code.as_deref(), Some("material_unavailable"));
    assert!(
        h.state
            .lock()
            .document
            .controller
            .material_catalogue()
            .is_none()
    );
    assert!(detail(&h, 7).ok);
    stop(&h_owner);
}

#[test]
fn material_cancel_between_page_and_taxonomy_never_calls_second_provider() {
    let provider = scripted(|request, cancel| {
        assert!(matches!(request, MaterialRequest::Page { .. }));
        cancel.cancel();
        Ok(raw(request))
    });
    let h_owner = supplied(provider.clone());
    let h = h_owner.client();
    let reply = h.request(request("search_materials", json!({"limit":10})));
    assert_eq!(reply.code.as_deref(), Some("material_request_cancelled"));
    assert_eq!(provider.calls.lock().len(), 1);
    assert!(
        h.state
            .lock()
            .document
            .controller
            .material_catalogue()
            .is_none()
    );
    stop(&h_owner);
}

#[test]
fn material_invalid_bounded_raw_responses_leave_cache_empty_then_recover() {
    for oversized in [false, true] {
        let first = std::sync::atomic::AtomicBool::new(true);
        let provider = scripted(move |request, _| {
            if first.swap(false, Ordering::SeqCst) {
                Ok(if oversized {
                    vec![b' '; 2 * 1024 * 1024 + 1]
                } else {
                    b"{broken".to_vec()
                })
            } else {
                Ok(raw(request))
            }
        });
        let h_owner = supplied(provider.clone());
        let h = h_owner.client();
        assert_eq!(detail(&h, 7).code.as_deref(), Some("material_unavailable"));
        assert!(
            h.state
                .lock()
                .document
                .controller
                .material_catalogue()
                .is_none()
        );
        assert!(detail(&h, 7).ok);
        assert_eq!(
            *provider.calls.lock(),
            vec![MaterialRequest::Detail { material_id: 7 }; 2]
        );
        stop(&h_owner);
    }
}

#[test]
fn explicit_session_shutdown_times_out_held_provider_and_retry_drains() {
    let (entered, arrived) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    let released = Mutex::new(released);
    let provider = scripted(move |request, cancel| {
        entered.send(cancel.clone()).unwrap();
        released
            .lock()
            .recv_timeout(Duration::from_secs(20))
            .unwrap();
        Ok(raw(request))
    });
    let h_owner = supplied(provider.clone());
    let h = h_owner.client();
    let caller = h.clone();
    let task = std::thread::spawn(move || detail(&caller, 7));
    let cancel = arrived.recv_timeout(Duration::from_secs(2)).unwrap();
    let bounded = h_owner.shutdown(Duration::from_millis(200));
    // Always release and join before the assertion, including on the original failure.
    release.send(()).unwrap();
    let response = task.join().unwrap();
    let retry = h_owner.shutdown(crate::session::SHUTDOWN_LIMIT);
    assert_eq!(
        bounded.unwrap_err().session_work,
        Some(SessionWorkError::ShutdownTimeout)
    );
    assert_eq!(retry, Ok(()));
    assert!(cancel.is_cancelled());
    assert_eq!(response.code.as_deref(), Some("session_work_closed"));
    assert!(
        h.state
            .lock()
            .document
            .controller
            .material_catalogue()
            .is_none()
    );
    assert_eq!(detail(&h, 8).code.as_deref(), Some("session_work_closed"));
    assert_eq!(provider.calls.lock().len(), 1);
    let fresh_owner = supplied(scripted(|request, _| Ok(raw(request))));
    let fresh = fresh_owner.client();
    assert!(detail(&fresh, 8).ok);
    stop(&fresh_owner);
}

#[test]
fn bounded_session_shutdown_closes_admission_while_state_is_held_then_retries() {
    let h_owner = supplied(scripted(|request, _| Ok(raw(request))));
    let h = h_owner.client();
    let holder = h.clone();
    let (held, holding) = mpsc::sync_channel(0);
    let (release, released) = mpsc::sync_channel::<()>(0);
    let hold = std::thread::spawn(move || {
        let _state = holder.state.lock();
        held.send(()).unwrap();
        let _ = released.recv();
    });
    holding.recv().unwrap();
    let bounded = h_owner.shutdown(Duration::from_millis(30));
    assert!(h.work.all().iter().all(|service| service.is_closed()));
    release.send(()).unwrap();
    hold.join().unwrap();
    assert_eq!(
        bounded.unwrap_err().session_work,
        Some(SessionWorkError::ShutdownTimeout)
    );
    assert_eq!(h_owner.shutdown(crate::session::SHUTDOWN_LIMIT), Ok(()));
    assert_eq!(detail(&h, 7).code.as_deref(), Some("session_work_closed"));
}

#[test]
fn bounded_session_shutdown_retains_cancelled_candidate_when_receipt_mutex_is_held() {
    let h_owner = supplied(scripted(|request, _| Ok(raw(request))));
    let h = h_owner.client();
    let token = Arc::new(ProcessPreparationCancellation::default());
    token.cancelled.store(true, Ordering::Release);
    h.state.lock().job.upload_preparation_cancel = Some(("held-receipt".into(), token.clone()));
    let holder = token.clone();
    let (held, holding) = mpsc::sync_channel(0);
    let (release, released) = mpsc::sync_channel::<()>(0);
    let hold = std::thread::spawn(move || {
        let _receipt = holder.published_candidate.lock();
        held.send(()).unwrap();
        let _ = released.recv();
    });
    holding.recv().unwrap();
    let bounded = h_owner.shutdown(Duration::from_millis(30));
    release.send(()).unwrap();
    hold.join().unwrap();
    assert_eq!(
        bounded.unwrap_err().session_work,
        Some(SessionWorkError::ShutdownTimeout)
    );
    assert_eq!(h_owner.shutdown(crate::session::SHUTDOWN_LIMIT), Ok(()));
}

#[test]
fn fresh_install_offline_lists_and_opens_the_starter_materials() {
    let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/storage-tests")
        .join(format!("starter-offline-{:032x}", rand::random::<u128>()));
    let provider = scripted(|_, _| Err("network unreachable".into()));
    let owner = supplied(provider.clone());
    let handle = owner.client();
    handle
        .state
        .lock()
        .document
        .controller
        .use_application_storage(directory.join("library.sqlite3"))
        .unwrap();
    let page = handle.request(request("search_materials", json!({"limit":20})));
    assert!(page.ok, "{page:?}");
    let page = page.result.unwrap();
    assert_eq!(page["source"], "recent");
    assert_eq!(page["online_error"], "network unreachable");
    let ids: Vec<i64> = page["materials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [1137, 900001, 900002, 900003]);
    // Starter details are local: no provider call, Score/Fill/Cut at 20 W.
    let calls = provider.calls.lock().len();
    let recipes = handle.request(request(
        "material_recipes",
        json!({"material_id":900001,"limit":20}),
    ));
    assert!(recipes.ok, "{recipes:?}");
    let recipes = recipes.result.unwrap();
    assert_eq!(recipes["source"], "recent");
    assert_eq!(recipes["total"], 3);
    assert_eq!(provider.calls.lock().len(), calls);
    stop(&owner);
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn owner_shutdown_and_drop_are_bounded_while_a_provider_ignores_cancellation() {
    let (entered, arrived) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel::<()>(1);
    let released = Mutex::new(released);
    // Never observes its cancellation: only the deadline can end the wait.
    let provider = scripted(move |request, _| {
        entered.send(()).unwrap();
        let _ = released.lock().recv_timeout(Duration::from_secs(60));
        Ok(raw(request))
    });
    let owner = supplied(provider);
    let caller = owner.client();
    let task = std::thread::spawn(move || detail(&caller, 7));
    arrived.recv_timeout(Duration::from_secs(2)).unwrap();
    let started = Instant::now();
    let outcome = owner.shutdown(Duration::from_millis(200));
    let shutdown_took = started.elapsed();
    let dropped = Instant::now();
    drop(owner);
    let drop_took = dropped.elapsed();
    release.send(()).unwrap();
    let reply = task.join().unwrap();
    assert!(shutdown_took < Duration::from_secs(2), "{shutdown_took:?}");
    assert_eq!(
        outcome.unwrap_err().session_work,
        Some(SessionWorkError::ShutdownTimeout)
    );
    assert!(
        drop_took < SHUTDOWN_LIMIT + Duration::from_secs(2),
        "{drop_took:?}"
    );
    assert_eq!(reply.code.as_deref(), Some("session_work_closed"));
}
