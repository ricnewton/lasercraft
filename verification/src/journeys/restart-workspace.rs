//! Ordinary startup restores saved projects while reconnecting a private guest.
//! Run with --discoverable-simulator --restart-between-stages (no injected capability).
use lasercraft::Controller;
use lasercraft_verification::support::native_journey;
use native_journey::{Journey, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, thread, time::Duration};

fn digest(path: &std::path::Path) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(fs::read(path)?)))
}
fn active(tabs: &Value, path: &std::path::Path) -> bool {
    tabs.as_array().is_some_and(|tabs| {
        tabs.iter().any(|t| {
            t["path"] == path.to_string_lossy().as_ref()
                && t["active"] == true
                && t["dirty"] == false
        })
    })
}
fn save(j: &mut Journey, state: &Value, single: bool) -> Result<Value> {
    // This is fixture connection setup, not GUI connection acceptance. The
    // normal application persists its successful trust and reconnects on launch.
    let profile = state["simulator"]["ready"]["guest_profile"]
        .as_str()
        .ok_or("profile")?;
    let mut profile: Value = serde_json::from_slice(&fs::read(profile)?)?;
    profile["expected_connection_epoch"] = j.call("device_connection", json!({}))?["epoch"].clone();
    j.call("configure_guest_device", profile)?;
    j.call("connect_device", json!({}))?;
    let connection = j.wait("device_connection", "private guest connected", |v| {
        v["state"] == "connected"
    })?;
    // Four rectangles, written by the current engine.
    let mut fixture = Controller::new();
    for x in [20., 60., 100., 140.] {
        fixture.add_rectangle(x, 40., 30., 20.)?;
    }
    let fixture = fixture.project_bytes()?;
    let mut expected = Vec::new();
    for name in if single {
        vec!["First.lcraft"]
    } else {
        vec!["First.lcraft", "Second.lcraft"]
    } {
        let path = j.out.join(name);
        fs::write(&path, &fixture)?;
        j.key("ctrl+o")?;
        j.choose_file(&path)?;
        j.wait("list_projects", "project opened", |v| active(v, &path))?;
        let document = j.call("document", json!({}))?["document"].clone();
        if document["shapes"].as_array().map(Vec::len) != Some(4) {
            return Err("fixture artwork missing".into());
        }
        expected.push(json!({"path":path,"document":document,"sha256":digest(&path)?}));
        if expected.len() == 1 {
            // Remove the ordinary initial empty tab through actual keyboard UI.
            // The app can miss a key pressed while it regains focus from the
            // chooser; press again only after seeing the first did nothing.
            let untitled = |v: &Value| {
                v.as_array().is_some_and(|tabs| {
                    tabs.iter()
                        .any(|t| t["active"] == true && t["path"].is_null())
                })
            };
            for attempt in 1..=3 {
                j.key("ctrl+shift+Tab")?;
                thread::sleep(Duration::from_secs(2));
                if untitled(&j.call("list_projects", json!({}))?) || attempt == 3 {
                    break;
                }
            }
            j.wait("list_projects", "initial Untitled selected", untitled)?;
            j.key("ctrl+w")?;
            j.wait("list_projects", "only saved project remains", |v| {
                v.as_array().map(Vec::len) == Some(1) && active(v, &path)
            })?;
        }
    }
    if !single {
        j.key("ctrl+shift+Tab")?;
    }
    let first = PathBuf::from(expected[0]["path"].as_str().ok_or("first path")?);
    let tabs = j.wait(
        "list_projects",
        "first project active before app close",
        |v| v.as_array().map(Vec::len) == Some(expected.len()) && active(v, &first),
    )?;
    j.capture("workspace-before-close")?;
    Ok(
        json!({"expected":expected,"tabs":tabs,"socket":state["socket"],"binary":state["binary_sha256"],"connection":connection,"ordinary_startup":true}),
    )
}
fn reopen(j: &mut Journey, state: &Value) -> Result<Value> {
    let before: Value = serde_json::from_slice(&fs::read(j.out.join("workspace-baseline.json"))?)?;
    if before["socket"] == state["socket"] || before["binary"] != state["binary_sha256"] {
        return Err("restart did not replace process with identical binary".into());
    }
    let expected = before["expected"].as_array().ok_or("expected projects")?;
    let tabs = j.wait(
        "list_projects",
        "ordinary automatic workspace restoration",
        |v| {
            v.as_array().is_some_and(|tabs| {
                tabs.len() == expected.len()
                    && tabs
                        .iter()
                        .zip(expected)
                        .enumerate()
                        .all(|(i, (tab, old))| {
                            tab["path"] == old["path"]
                                && tab["dirty"] == false
                                && tab["active"] == json!(i == 0)
                        })
            })
        },
    )?;
    // No configure/connect command is sent in this new process.
    let connection = j.wait("device_connection", "automatic reconnect", |v| {
        v["state"] == "connected"
    })?;
    j.capture("workspace-automatically-restored")?;
    for (i, old) in expected.iter().enumerate() {
        if i > 0 {
            j.key("ctrl+Tab")?;
        }
        let path = PathBuf::from(old["path"].as_str().ok_or("path")?);
        j.wait("list_projects", "restored tab selected", |v| {
            active(v, &path)
        })?;
        if j.call("document", json!({}))?["document"] != old["document"] {
            return Err(format!("restored artwork changed: {}", path.display()).into());
        }
        if digest(&path)? != old["sha256"].as_str().ok_or("sha256")? {
            return Err("saved file changed during restart".into());
        }
    }
    if expected.len() > 1 {
        j.key("ctrl+shift+Tab")?;
    }
    j.capture("workspace-all-documents-verified")?;
    Ok(
        json!({"tabs":tabs,"connection":connection,"automatic_restore":true,"no_extra_untitled":true,"files_unchanged":true}),
    )
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let path = PathBuf::from(args.get(1).ok_or("state path")?);
    let phase = args.get(2).ok_or("save/reopen stage")?;
    let state: Value = serde_json::from_slice(&fs::read(&path)?)?;
    if state["simulator"]["profile_injected"] == true {
        return Err("ordinary startup required: use --discoverable-simulator; injected profile skips remembered-device restore".into());
    }
    let mut j = Journey {
        out: path.parent().ok_or("output")?.into(),
        window: state["window"].as_str().ok_or("window")?.into(),
        socket: state["socket"].as_str().ok_or("socket")?.into(),
        port: state["simulator"]["ready"]["operator_port"]
            .as_u64()
            .ok_or("operator port")? as u16,
        actions: vec![],
    };
    let result = match phase.as_str() {
        "save" => save(&mut j, &state, args.iter().any(|a| a == "--single")),
        "reopen" => reopen(&mut j, &state),
        _ => Err("unknown stage".into()),
    };
    if let Ok(baseline) = &result
        && phase == "save"
    {
        fs::write(
            j.out.join("workspace-baseline.json"),
            serde_json::to_vec_pretty(baseline)?,
        )?;
    }
    if result.is_err() {
        let _ = j.call("list_projects", json!({}));
        let _ = j.call("device_connection", json!({}));
        let _ = j.capture("workspace-failure");
    }
    fs::write(
        j.out.join(format!("workspace-{phase}.json")),
        serde_json::to_vec_pretty(
            &json!({"passed":result.is_ok(),"result":result.as_ref().ok(),"error":result.as_ref().err().map(|e|e.to_string()),"actions":j.actions,"scope":"Native Open and tab selection, ordinary application close/relaunch by runner, automatic saved workspace restore with first project active, full artwork/file equality and automatic remembered guest reconnect. Initial configure/connect is isolated simulator fixture setup. No injected synthetic startup capability, no physical device access. Normal startup timing only; no forced delayed reconnect."}),
        )?,
    )?;
    result.map(|_| ())
}
