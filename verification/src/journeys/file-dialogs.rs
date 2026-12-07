//! Native Save and Open choosers start in Documents and use `.lcraft`.
use lasercraft_verification::support::native_journey;
use native_journey::{Journey, Result};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, thread, time::Duration};

fn title(j: &Journey, chooser: &str) -> Result<String> {
    j.xdo(&["getwindowname", chooser])
}

fn run(j: &mut Journey) -> Result<Value> {
    let home = PathBuf::from(std::env::var("HOME")?);
    let config = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home.join(".config"));
    let documents = home.join("Documents");
    fs::create_dir_all(&documents)?;
    fs::create_dir_all(&config)?;
    fs::write(
        config.join("user-dirs.dirs"),
        "XDG_DOCUMENTS_DIR=\"$HOME/Documents\"\n",
    )?;
    let saved = documents.join("Coasters.lcraft");

    // A new project: Ctrl+S, type a bare name and accept.
    j.key("ctrl+s")?;
    let chooser = j.chooser()?;
    let save_title = title(j, &chooser)?;
    if save_title != "Save project" {
        return Err(format!("save chooser title: {save_title}").into());
    }
    j.capture("save-chooser")?;
    j.answer_chooser(&chooser, "Coasters")?;
    j.wait("list_projects", "saved into Documents with .lcraft", |v| {
        v.as_array().is_some_and(|tabs| {
            tabs.iter().any(|t| {
                t["active"] == true && t["dirty"] == false && t["path"] == saved.to_str().unwrap()
            })
        })
    })?;
    if !saved.is_file() {
        return Err(format!("{} was not written", saved.display()).into());
    }

    // Open starts in Documents too: a bare file name resolves there.
    j.key("ctrl+n")?;
    thread::sleep(Duration::from_millis(500));
    j.key("ctrl+o")?;
    let chooser = j.chooser()?;
    let open_title = title(j, &chooser)?;
    if open_title != "Open project" {
        return Err(format!("open chooser title: {open_title}").into());
    }
    j.capture("open-chooser")?;
    j.xdo(&["windowfocus", "--sync", &chooser])?;
    j.xdo(&["key", "--clearmodifiers", "ctrl+l"])?;
    j.answer_chooser(&chooser, "Coasters.lcraft")?;
    j.wait("list_projects", "reopened from Documents", |v| {
        v.as_array().is_some_and(|tabs| {
            tabs.iter()
                .any(|t| t["active"] == true && t["path"] == saved.to_str().unwrap())
        })
    })?;
    Ok(json!({"saved":saved,"save_title":save_title,"open_title":open_title}))
}

fn main() -> Result<()> {
    let path = PathBuf::from(std::env::args().nth(1).ok_or("state path")?);
    let state: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let mut journey = Journey {
        out: path.parent().ok_or("output")?.into(),
        window: state["window"].as_str().ok_or("window")?.into(),
        socket: state["socket"].as_str().ok_or("socket")?.into(),
        port: state["simulator"]["ready"]["operator_port"]
            .as_u64()
            .unwrap_or(0) as u16,
        actions: vec![],
    };
    let result = run(&mut journey);
    if result.is_err() {
        let _ = journey.capture("file-dialogs-failure");
    }
    fs::write(
        journey.out.join("file-dialogs.json"),
        serde_json::to_vec_pretty(&json!({
            "passed":result.is_ok(),"result":result.as_ref().ok(),
            "error":result.as_ref().err().map(|e|e.to_string()),"actions":journey.actions,
            "scope":"Private GPUI native Save and Open through the real GTK portal: start folder from XDG Documents, .lcraft appended to a bare name, chooser titles. No device traffic."
        }))?,
    )?;
    result.map(|_| ())
}
