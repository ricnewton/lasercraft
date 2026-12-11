//! GUI benchmarks: startup to first frame and canvas frame time for the busy
//! design of the engine benchmarks. `Studio` lives in this binary, so they run
//! as an ignored test here rather than as a `benches/` target:
//!
//! ```sh
//! scripts/isolated.sh cargo test --release --bin lasercraft ui_bench -- --ignored --nocapture
//! ```
//!
//! `scripts/isolated.sh` gives startup a private, empty application library.
//! Frames are GPUI test-window frames: layout and paint into a test scene
//! without a GPU, so they measure our element tree, layout and paint work,
//! not rasterisation or presentation. Each frame benchmark times one change
//! and every frame it causes: a zoom step, selecting a shape (through the
//! engine, as a click does) and moving a shape (the engine edit included).
//! Results print in the bencher format the
//! nightly `bench` job compares with earlier nights, next to `benches/engine.rs`.
#[path = "../benches/fixtures/mod.rs"]
pub(super) mod fixtures;

use super::{SelectionTarget, Studio, init_app};
use gpui_kit::{self as gpui, Entity, TestAppContext, VisualTestContext, px, size};
use lasercraft::{session::SessionOwner, text::FontRegistry};
use serde_json::json;
use std::time::{Duration, Instant};

const SAMPLES: usize = 30;

/// Runs `run`, which returns the time it measured, a few times to warm up,
/// then prints the median of `SAMPLES` runs and the spread between the 10th
/// and 90th percentile.
fn bench<C>(name: &str, cx: &mut C, mut run: impl FnMut(&mut C) -> Duration) {
    (0..3).for_each(|_| _ = run(cx));
    let mut ns: Vec<u128> = (0..SAMPLES).map(|_| run(cx).as_nanos()).collect();
    ns.sort_unstable();
    let spread = ns[SAMPLES * 9 / 10] - ns[SAMPLES / 10];
    println!(
        "test {name} ... bench: {} ns/iter (+/- {spread})",
        ns[SAMPLES / 2]
    );
}

/// The real startup path (application session, preferences, library) to the
/// first drawn frame. System font discovery happens once per process and is
/// timed by `startup/font_discovery` in `benches/engine.rs`.
fn open(cx: &mut TestAppContext) -> (Entity<Studio>, &mut VisualTestContext) {
    let owner = SessionOwner::new_application().expect("application session");
    let studio =
        Studio::try_new_with_handle_mode(crate::Startup::Empty, owner, false).expect("studio");
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        studio.start_polling(cx);
        studio
    });
    cx.run_until_parked();
    (view, cx)
}

/// Lets engine replies arrive until `ready` holds.
fn settle(cx: &mut VisualTestContext, view: &Entity<Studio>, ready: impl Fn(&Studio) -> bool) {
    while !view.read_with(cx, |studio, _| ready(studio)) {
        cx.executor().advance_clock(Duration::from_millis(16));
        cx.run_until_parked();
    }
}

#[gpui::test]
#[ignore = "benchmark; run as the module docs say"]
fn ui_bench(cx: &mut TestAppContext) {
    assert!(
        std::env::var("XDG_DATA_HOME").is_ok_and(|path| path.contains("target/isolated")),
        "run through scripts/isolated.sh so startup never touches your library"
    );
    cx.executor().allow_parking();
    cx.update(init_app);
    bench("ui/startup_to_first_frame", cx, |cx| {
        let start = Instant::now();
        let (_, cx) = open(cx);
        let took = start.elapsed();
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        took
    });

    let (view, cx) = open(cx);
    cx.simulate_resize(size(px(1100.), px(740.)));
    let action = |cx: &mut VisualTestContext, name: &str, args: serde_json::Value| {
        let reply = view.read_with(cx, |studio, _| studio.handle.action(name, args, false));
        assert!(reply.ok, "{name}: {reply:?}");
    };
    let svg = String::from_utf8(fixtures::busy_svg(12)).unwrap();
    action(cx, "import_svg_design", json!({ "svg": svg }));
    for (spec, placement) in fixtures::busy_text(&FontRegistry::bundled()) {
        action(
            cx,
            "add_text",
            json!({ "spec": spec, "placement": placement }),
        );
    }
    settle(cx, &view, |studio| studio.document.shapes.len() > 20);
    let ids: Vec<u64> = view.read_with(cx, |studio, _| {
        studio.document.shapes.iter().map(|s| s.id()).collect()
    });

    let mut step = 0;
    bench("ui/frame_busy_zoom_step", cx, |cx| {
        let start = Instant::now();
        step += 1;
        view.update(cx, |studio, cx| {
            studio.zoom = if step % 2 == 0 { 100 } else { 110 };
            cx.notify();
        });
        cx.run_until_parked();
        start.elapsed()
    });
    bench("ui/frame_busy_select_shape", cx, |cx| {
        let start = Instant::now();
        step += 1;
        let target = SelectionTarget::Shape { id: ids[step % 2] };
        view.update(cx, |studio, _| studio.select_objects(vec![target]));
        settle(cx, &view, |studio| {
            studio.queued_selection.is_none() && studio.selection.observed.targets == [target]
        });
        start.elapsed()
    });
    bench("ui/frame_busy_move_shape", cx, |cx| {
        let start = Instant::now();
        step += 1;
        let value = if step % 2 == 0 { 0.0 } else { 5.0 };
        let target = json!([{ "kind": "shape", "id": ids[0] }]);
        let epoch = view.read_with(cx, |studio, _| studio.selection.observed.epoch);
        action(
            cx,
            "set_targets_position",
            json!({ "targets": target, "expected_selection_epoch": epoch, "axis": "x", "value": value }),
        );
        view.update(cx, |studio, cx| {
            studio.refresh();
            cx.notify();
        });
        cx.run_until_parked();
        start.elapsed()
    });
}

/// Canvas and panel frames for ever larger designs, until a frame takes
/// longer than `UI_STRESS_BUDGET_MS` (default 1000). Prints one table row per
/// size:
///
/// ```sh
/// scripts/isolated.sh cargo test --release --bin lasercraft ui_stress -- --ignored --nocapture
/// ```
#[gpui::test]
#[ignore = "stress run; run as the doc comment says"]
fn ui_stress(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init_app);
    let budget = Duration::from_millis(
        std::env::var("UI_STRESS_BUDGET_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(1000),
    );
    println!("| paths | import to frame | zoom frame | select one | move one | select all |");
    println!("|---|---|---|---|---|---|");
    let (view, cx) = open(cx);
    cx.simulate_resize(size(px(1100.), px(740.)));
    let action = |cx: &mut VisualTestContext, name: &str, args: serde_json::Value| {
        let reply = view.read_with(cx, |studio, _| studio.handle.action(name, args, false));
        assert!(reply.ok, "{name}: {reply:?}");
    };
    // UI_STRESS_N=16384 runs that one size, for a profiler.
    let only: Option<usize> = std::env::var("UI_STRESS_N")
        .ok()
        .and_then(|s| s.parse().ok());
    let mut n = only.unwrap_or(1024);
    while n <= 1 << 20 {
        let reply = view.read_with(cx, |studio, _| {
            studio.handle.action("clear", json!({}), true)
        });
        assert!(reply.ok, "clear: {reply:?}");
        settle(cx, &view, |studio| studio.document.shapes.is_empty());
        let rows = (n as f64).sqrt().round() as usize;
        let svg = String::from_utf8(fixtures::busy_svg(rows)).unwrap();
        let mut times = Vec::new();
        let start = Instant::now();
        action(cx, "import_svg_design", json!({ "svg": svg }));
        settle(cx, &view, |studio| {
            studio.document.shapes.len() >= rows * rows
        });
        times.push(start.elapsed());

        let start = Instant::now();
        view.update(cx, |studio, cx| {
            studio.zoom = 110;
            cx.notify();
        });
        cx.run_until_parked();
        times.push(start.elapsed());

        let ids: Vec<u64> = view.read_with(cx, |studio, _| {
            studio.document.shapes.iter().map(|s| s.id()).collect()
        });
        let start = Instant::now();
        let target = SelectionTarget::Shape { id: ids[0] };
        view.update(cx, |studio, _| studio.select_objects(vec![target]));
        settle(cx, &view, |studio| {
            studio.queued_selection.is_none() && studio.selection.observed.targets == [target]
        });
        times.push(start.elapsed());

        let start = Instant::now();
        let epoch = view.read_with(cx, |studio, _| studio.selection.observed.epoch);
        action(
            cx,
            "set_targets_position",
            json!({ "targets": [{ "kind": "shape", "id": ids[0] }], "expected_selection_epoch": epoch, "axis": "x", "value": 5.0 }),
        );
        view.update(cx, |studio, cx| {
            studio.refresh();
            cx.notify();
        });
        cx.run_until_parked();
        times.push(start.elapsed());

        let start = Instant::now();
        let all: Vec<SelectionTarget> = view.read_with(cx, |studio, _| {
            lasercraft::composition::normalize_targets(
                &studio.document,
                &studio
                    .document
                    .groups
                    .iter()
                    .map(|g| SelectionTarget::Group { id: g.id })
                    .chain(
                        studio
                            .document
                            .shapes
                            .iter()
                            .map(|s| SelectionTarget::Shape { id: s.id() }),
                    )
                    .collect::<Vec<_>>(),
            )
            .unwrap()
        });
        let count = all.len();
        view.update(cx, |studio, _| studio.select_objects(all));
        settle(cx, &view, |studio| {
            studio.queued_selection.is_none() && studio.selection.observed.targets.len() == count
        });
        times.push(start.elapsed());

        let cells: Vec<String> = times
            .iter()
            .map(|t| format!("{:.3}", t.as_secs_f64()))
            .collect();
        println!("| {} | {} |", rows * rows, cells.join(" | "));
        if only.is_some() || times.iter().any(|t| *t > budget) {
            break;
        }
        n *= 2;
    }
}
