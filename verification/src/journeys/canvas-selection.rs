//! Native offcut selection: every edit uses pointer/keyboard input; API is read-only.
use image::GenericImageView;
use lasercraft::{Controller, composition::SelectionTarget, model::Point as Mm};
use lasercraft_verification::support::native_journey;
use native_journey::{Journey, Result};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

type Point = (f64, f64);
fn move_to(j: &Journey, p: Point) -> Result<()> {
    j.xdo(&[
        "mousemove",
        "--window",
        &j.window,
        &p.0.round().to_string(),
        &p.1.round().to_string(),
    ])?;
    Ok(())
}
fn drag(
    j: &mut Journey,
    from: Point,
    to: Point,
    modifier: Option<&str>,
    cancel: bool,
    label: &str,
) -> Result<()> {
    j.focus()?;
    move_to(j, from)?;
    if let Some(key) = modifier {
        j.xdo(&["keydown", key])?;
    }
    j.xdo(&["mousedown", "1"])?;
    for step in 1..=8 {
        let t = f64::from(step) / 8.;
        move_to(
            j,
            (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t),
        )?;
        thread::sleep(Duration::from_millis(35));
    }
    j.capture_preserving_pointer(&format!("{label}-draft"))?;
    if cancel {
        j.key("Escape")?;
    }
    j.xdo(&["mouseup", "1"])?;
    if let Some(key) = modifier {
        j.xdo(&["keyup", key])?;
    }
    j.actions
        .push(json!({"drag":label,"from":from,"to":to,"modifier":modifier,"escape":cancel}));
    thread::sleep(Duration::from_millis(350));
    Ok(())
}
fn select(j: &mut Journey, expected: Value, label: &str) -> Result<()> {
    j.wait("vector_state", label, |v| {
        v["vector_state"]["selection_targets"] == expected
    })?;
    Ok(())
}
fn shapes(ids: &[u64]) -> Value {
    Value::Array(
        ids.iter()
            .map(|id| json!({"kind":"shape","id":id}))
            .collect(),
    )
}
fn modified_click(j: &mut Journey, p: Point, modifier: &str, label: &str) -> Result<()> {
    j.xdo(&["keydown", modifier])?;
    let result = j.click(p.0, p.1, label);
    j.xdo(&["keyup", modifier])?;
    result
}
fn artwork_transform(im: &image::DynamicImage) -> Result<(Point, f64, [u32; 4])> {
    // Measure the artwork envelope, whose fixture extremes are (30,30)..(170,130),
    // inside the canvas: right of the left ruler's labels and below the top
    // ruler. Layer 1 draws dark grey strokes; the bed grid is light grey and
    // the "Project opened" notice is tinted, so only dark neutral pixels count.
    let mut pixels = Vec::new();
    for y in 150..im.height() - 80 {
        for x in 300..im.width() - 285 {
            let p = im.get_pixel(x, y).0;
            let (low, high) = (p[..3].iter().min(), p[..3].iter().max());
            if high < Some(&90) && high.zip(low).is_some_and(|(h, l)| h - l < 24) {
                pixels.push((x, y));
            }
        }
    }
    let left = pixels
        .iter()
        .map(|p| p.0)
        .min()
        .ok_or("artwork not rendered")?;
    let right = pixels.iter().map(|p| p.0).max().ok_or("right")?;
    let top = pixels.iter().map(|p| p.1).min().ok_or("top")?;
    let bottom = pixels.iter().map(|p| p.1).max().ok_or("bottom")?;
    let scale = f64::from(right - left) / 140.;
    if (f64::from(bottom - top) / 100. - scale).abs() > 0.03 {
        return Err(
            format!("artwork envelope {left},{top}..{right},{bottom} is not 140×100").into(),
        );
    }
    let origin = (f64::from(left) - 30. * scale, f64::from(top) - 30. * scale);
    Ok((origin, scale, [left, top, right, bottom]))
}
/// Offcuts: four paths with a cut-off corner, the top two grouped. Written by
/// the current engine so the fixture always matches the project format.
fn offcuts(path: &Path) -> Result<u64> {
    let mut fixture = Controller::new();
    let mut ids = Vec::new();
    for (x, y, w, h) in [
        (30., 30., 40., 40.),
        (90., 30., 40., 40.),
        (30., 100., 40., 30.),
        (150., 100., 20., 30.),
    ] {
        let corners = [
            (x, y),
            (x + w, y),
            (x + w, y + h),
            (x + 5., y + h),
            (x, y + h - 5.),
            (x, y),
        ];
        ids.push(fixture.add_path(corners.map(|(x, y)| Mm { x, y }).to_vec())?);
    }
    if ids != [1, 2, 3, 4] {
        return Err(format!("fixture shape IDs {ids:?}").into());
    }
    let group = fixture.group_targets(&[
        SelectionTarget::Shape { id: 1 },
        SelectionTarget::Shape { id: 2 },
    ])?;
    fs::write(path, fixture.project_bytes()?)?;
    Ok(group.group_id)
}
fn run(j: &mut Journey) -> Result<()> {
    let fixture = j.out.join("Offcuts.lcraft");
    let original_group = offcuts(&fixture)?;
    if std::env::args().any(|a| a == "--large") {
        j.xdo(&["windowsize", "--sync", &j.window, "1400", "900"])?;
        thread::sleep(Duration::from_millis(350));
    }
    j.key("ctrl+o")?;
    j.choose_file(&fixture)?;
    j.wait("document", "offcut fixture loaded", |v| {
        v["document"]["shapes"].as_array().map(Vec::len) == Some(4)
    })?;
    let im = j
        .capture("01-open")
        .map_err(|e| format!("initial screenshot: {e}"))?;
    let (origin, scale, [left, top, right, bottom]) = artwork_transform(&im)?;
    let at = |x: f64, y: f64| (origin.0 + x * scale, origin.1 + y * scale);
    j.actions.push(json!({"observed_artwork_transform":{"origin":origin,"scale":scale,"envelope":[left,top,right,bottom]}}));
    let hit = at(30., 42.);
    j.click(hit.0, hit.1, "select original group")?;
    select(
        j,
        json!([{"kind":"group","id":original_group}]),
        "group selected",
    )?;
    j.key("ctrl+shift+g")?;
    j.wait("document", "ungrouped", |v| {
        v["document"]["groups"] == json!([])
    })?;
    let baseline = j.call("document", json!({}))?["document"].clone();
    let blank = at(15., 15.);
    j.click(blank.0, blank.1, "empty canvas clears")?;
    select(j, json!([]), "cleared")?;
    drag(j, hit, at(40., 52.), None, false, "00-select-and-drag")?;
    j.wait("document", "unselected path moved in one gesture", |v| {
        v["document"] != baseline
    })?;
    select(j, shapes(&[1]), "drag selected path")?;
    j.key("ctrl+z")?;
    j.wait("document", "first drag undone", |v| {
        v["document"] == baseline
    })?;
    j.click(hit.0, hit.1, "select first path")?;
    select(j, shapes(&[1]), "first path")?;
    // Six pixels below the side handle is ordinary contour, outside its visible square.
    // The previous invisible 16px hit box incorrectly resized this exact gesture.
    let near_handle = at(30., 50. + 6. / scale);
    drag(
        j,
        near_handle,
        (near_handle.0 + 10. * scale, near_handle.1 + 10. * scale),
        None,
        false,
        "01-path-near-handle",
    )?;
    let moved_path = j.wait("document", "individual path moved", |v| {
        v["document"] != baseline
    })?["document"]
        .clone();
    let old = &baseline["shapes"][0];
    let new = &moved_path["shapes"][0];
    if old["points"] != new["points"]
        || old["transform"]["scale_x"].as_f64().unwrap_or(1.)
            != new["transform"]["scale_x"].as_f64().unwrap_or(1.)
        || old["transform"]["scale_y"].as_f64().unwrap_or(1.)
            != new["transform"]["scale_y"].as_f64().unwrap_or(1.)
    {
        return Err("near-handle contour drag resized the individual path".into());
    }
    j.key("ctrl+z")?;
    j.wait("document", "individual move undone", |v| {
        v["document"] == baseline
    })?;
    modified_click(j, at(90., 42.), "ctrl", "Ctrl adds second path")?;
    select(j, shapes(&[1, 2]), "Ctrl add")?;
    modified_click(j, hit, "ctrl", "Ctrl removes first path")?;
    select(j, shapes(&[2]), "Ctrl toggle off")?;
    drag(
        j,
        at(25., 25.),
        at(135., 110.),
        None,
        false,
        "02-enclose-forward",
    )?;
    select(j, shapes(&[1, 2]), "only fully enclosed paths")?;
    drag(
        j,
        at(135., 75.),
        at(25., 25.),
        None,
        false,
        "03-enclose-backward",
    )?;
    select(j, shapes(&[1, 2]), "reverse enclosure")?;
    drag(
        j,
        at(25., 95.),
        at(75., 135.),
        Some("shift"),
        false,
        "04-additive-enclosure",
    )?;
    select(j, shapes(&[1, 2, 3]), "Shift enclosure adds")?;
    drag(
        j,
        at(145., 95.),
        at(175., 135.),
        Some("shift"),
        true,
        "05-cancel-enclosure",
    )?;
    select(j, shapes(&[1, 2, 3]), "Escape preserves selection")?;
    if j.call("document", json!({}))?["document"] != baseline {
        return Err("selection changed geometry".into());
    }
    drag(
        j,
        at(25., 25.),
        at(135., 75.),
        None,
        false,
        "06-group-subset",
    )?;
    select(j, shapes(&[1, 2]), "subset selected")?;
    j.key("ctrl+g")?;
    let grouped = j.wait("document", "regrouped", |v| {
        v["document"]["groups"].as_array().map(Vec::len) == Some(1)
    })?["document"]
        .clone();
    let group_id = grouped["groups"][0]["id"].as_u64().ok_or("group ID")?;
    select(
        j,
        json!([{"kind":"group","id":group_id}]),
        "new group selected",
    )?;
    // This is empty space between the two paths, inside the selected group box.
    drag(
        j,
        at(80., 60.),
        at(90., 70.),
        None,
        false,
        "07-drag-group-gap",
    )?;
    let moved =
        j.wait("document", "group moved", |v| v["document"] != grouped)?["document"].clone();
    for index in 0..4 {
        let before = &grouped["shapes"][index];
        let after = &moved["shapes"][index];
        if index >= 2 {
            if before != after {
                return Err("unselected path moved".into());
            }
            continue;
        }
        if before["points"] != after["points"]
            || before["transform"]["scale_x"].as_f64().unwrap_or(1.)
                != after["transform"]["scale_x"].as_f64().unwrap_or(1.)
            || before["transform"]["scale_y"].as_f64().unwrap_or(1.)
                != after["transform"]["scale_y"].as_f64().unwrap_or(1.)
        {
            return Err("drag resized or rewrote path".into());
        }
        for field in ["translate_x", "translate_y"] {
            let delta = after["transform"][field].as_f64().unwrap_or(0.)
                - before["transform"][field].as_f64().unwrap_or(0.);
            if (delta - 10.).abs() > 1.5 / scale {
                return Err(format!("unexpected {field} delta: {delta}").into());
            }
        }
    }
    j.capture("08-moved")?;
    j.key("ctrl+z")?;
    j.wait("document", "move undone", |v| v["document"] == grouped)?;
    // Explicit corner handle is usable, while ordinary contour drag above was translation.
    drag(
        j,
        at(130., 70.),
        at(140., 80.),
        Some("shift"),
        false,
        "09-explicit-resize",
    )?;
    let resized = j.wait("document", "resized", |v| v["document"] != grouped)?["document"].clone();
    if resized["shapes"][0]["transform"]["scale_x"] == grouped["shapes"][0]["transform"]["scale_x"]
    {
        return Err("explicit handle did not resize".into());
    }
    j.key("ctrl+z")?;
    j.wait("document", "resize undone", |v| v["document"] == grouped)?;
    modified_click(j, hit, "alt", "Alt selects inside group")?;
    select(j, shapes(&[1]), "deep member selected")?;
    j.capture("10-deep-selection")?;
    Ok(())
}
fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--check-envelope") {
        let path = std::env::args().nth(2).ok_or("image path")?;
        println!("{:?}", artwork_transform(&image::open(path)?)?);
        return Ok(());
    }
    let path = PathBuf::from(std::env::args().nth(1).ok_or("state path")?);
    let state: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let mut j = Journey {
        out: path.parent().ok_or("state parent")?.into(),
        window: state["window"].as_str().ok_or("window")?.into(),
        socket: state["socket"].as_str().ok_or("socket")?.into(),
        port: state["simulator"]["ready"]["operator_port"]
            .as_u64()
            .ok_or("port")? as u16,
        actions: vec![],
    };
    let result = run(&mut j);
    if result.is_err() {
        let _ = j.capture("failure");
    }
    fs::write(
        j.out.join("canvas-selection-journey.json"),
        serde_json::to_vec_pretty(
            &json!({"passed":result.is_ok(),"error":result.as_ref().err().map(|e|e.to_string()),"actions":j.actions,"scope":"Native fixture Open, Ungroup, Ctrl toggle, enclosed-only rectangle selection in both directions, Shift additive rectangle, Escape cancellation, Group, drag, Undo, explicit resize, Alt member selection. Read-only session observations; no physical device operations."}),
        )?,
    )?;
    result
}
