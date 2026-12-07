//! Verify a fresh application's online materials acquisition and cached restart.
//! Run with XDG_DATA_HOME set externally to the explicit new scratch directory.
use lasercraft::{
    application_storage,
    session::{LiveRequest, SessionHandle},
};
use serde_json::{Value, json};
use std::path::PathBuf;
fn request(session: &SessionHandle, action: &str, arguments: Value) -> Result<Value, String> {
    let reply = session.request(LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    });
    if !reply.ok {
        return Err(format!("{reply:?}"));
    }
    reply.result.ok_or("Missing result".into())
}

fn main() -> Result<(), String> {
    let scratch = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("Usage: XDG_DATA_HOME=ABSOLUTE_SCRATCH material_startup_check ABSOLUTE_SCRATCH")?;
    if !scratch.is_absolute()
        || std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .as_ref()
            != Some(&scratch)
    {
        return Err("Scratch must be absolute and equal the externally set XDG_DATA_HOME".into());
    }
    if scratch.exists()
        && std::fs::read_dir(&scratch)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
    {
        return Err("Scratch directory must be new or empty".into());
    }
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let database = application_storage::application_path().ok_or("No application database path")?;
    if database.exists() {
        return Err("Refusing an existing application database".into());
    }
    let session_owner =
        lasercraft::session::SessionOwner::new_application().map_err(|e| e.to_string())?;
    let session = session_owner.client();
    if session.editor().catalogue_digest.is_some() {
        return Err("Clean startup unexpectedly loaded a catalogue".into());
    }
    let page = request(
        &session,
        "search_materials",
        json!({"query":"Birch","category_code":"Wood","subcategory_code":"PLYWOOD","offset":0,"limit":20}),
    )?;
    if page["source"] != "online"
        || !page["materials"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| r["id"] == 1137))
    {
        return Err(format!("Expected live Birch search: {page}"));
    }
    if session.editor().catalogue_digest.is_some() {
        return Err("Browsing hydrated unselected materials".into());
    }
    let recipes = request(
        &session,
        "material_recipes",
        json!({"material_id":1137,"offset":0,"limit":20}),
    )?;
    let digest = session
        .editor()
        .catalogue_digest
        .clone()
        .ok_or("Selected detail not cached")?;
    let recent = request(
        &session,
        "search_materials",
        json!({"recent":true,"limit":20}),
    )?;
    if recent["total"] != 1 || recent["materials"][0]["id"] != 1137 {
        return Err("Recent cache must contain only selected Birch".into());
    }
    if application_storage::load_catalogue(&database)
        .map_err(|e| e.to_string())?
        .is_some()
    {
        return Err("Online browsing unexpectedly populated full catalogue tables".into());
    }
    std::fs::write(
        scratch.join("online-proof.json"),
        serde_json::to_vec_pretty(&json!({"page":page,"recipes":recipes,"recent":recent})).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    drop(session);
    drop(session_owner);
    let restarted_owner =
        lasercraft::session::SessionOwner::new_application().map_err(|e| e.to_string())?;
    let restarted = restarted_owner.client();
    if restarted.editor().catalogue_digest != Some(digest.clone()) {
        return Err("Recent cache not restored".into());
    }
    let restored = request(
        &restarted,
        "search_materials",
        json!({"recent":true,"limit":20}),
    )?;
    if restored["total"] != 1 {
        return Err("Restart lost recent material".into());
    }
    println!(
        "Online search, selected detail only, empty full-catalogue tables and cached restart passed. Recent: 1 material; digest {digest}"
    );
    println!("Database: {}", database.display());
    Ok(())
}
