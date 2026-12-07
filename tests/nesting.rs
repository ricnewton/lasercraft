use crate::support::adapters::invoke;
use lasercraft::{
    Controller,
    automation::run_action,
    composition::{SelectionTarget as T, TargetBounds},
    nesting::{NestDirection, NestMode, NestOptions},
};
use serde_json::{Value, json};

fn near((x, y): (f64, f64), (ex, ey): (f64, f64)) -> bool {
    (x - ex).abs() < 1e-5 && (y - ey).abs() < 1e-5
}

fn shape(id: u64) -> Value {
    json!({"kind":"shape","id":id})
}

/// Rectangles 1 (40 × 20), 2 and 3 (10 × 10, grouped as 1) and 4 (60 × 60),
/// scattered over the bed.
fn fixture() -> Controller {
    let mut c = Controller::new();
    for (action, arguments) in [
        (
            "add_rectangle",
            json!({"x":200,"y":150,"width":40,"height":20}),
        ),
        (
            "add_rectangle",
            json!({"x":250,"y":40,"width":10,"height":10}),
        ),
        (
            "add_rectangle",
            json!({"x":280,"y":40,"width":10,"height":10}),
        ),
        (
            "add_rectangle",
            json!({"x":20,"y":200,"width":60,"height":60}),
        ),
        ("group_targets", json!({"targets":[shape(2),shape(3)]})),
    ] {
        run_action(&mut c, action, arguments).unwrap();
    }
    c
}

const AREA: TargetBounds = TargetBounds {
    x: 100.,
    y: 100.,
    width: 100.,
    height: 50.,
};

#[test]
fn nesting_packs_in_one_undo_step_keeps_groups_whole_and_leaves_misfits() {
    let mut c = fixture();
    let before = c.document().clone();
    let group = T::Group { id: 1 };
    let targets = [T::Shape { id: 1 }, group, T::Shape { id: 4 }];
    let gap = c.targets_bounds(&[T::Shape { id: 3 }]).unwrap().x
        - c.targets_bounds(&[T::Shape { id: 2 }]).unwrap().x;
    let steps = c.undo_history().steps.len();
    let options = NestOptions {
        area: Some(AREA),
        spacing_mm: 2.,
        ..NestOptions::default()
    };
    let result = c.nest_targets(&targets, options).unwrap();
    assert!(result.changed);
    // The 60 × 60 square is taller than the area: reported, not moved.
    assert_eq!(result.unplaced, [T::Shape { id: 4 }]);
    assert_eq!(result.placed.len(), 2);
    assert_eq!(
        c.targets_bounds(&[T::Shape { id: 4 }]).unwrap(),
        lasercraft::composition::targets_bounds(&before, &[T::Shape { id: 4 }]).unwrap()
    );
    let rect = c.targets_bounds(&[T::Shape { id: 1 }]).unwrap();
    assert!(near((rect.x, rect.y), (101., 101.)), "{rect:?}");
    let nested = c.targets_bounds(&[group]).unwrap();
    assert!(near((nested.x, nested.y), (143., 101.)), "{nested:?}");
    // The group moved whole.
    let moved_gap = c.targets_bounds(&[T::Shape { id: 3 }]).unwrap().x
        - c.targets_bounds(&[T::Shape { id: 2 }]).unwrap().x;
    assert!((moved_gap - gap).abs() < 1e-9);
    assert!((result.utilisation_percent - 100. * (800. + 400.) / 5000.).abs() < 1e-6);
    let history = c.undo_history();
    assert_eq!(history.steps.len(), steps + 1);
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}

#[test]
fn nesting_turns_parts_with_auto_rotate_and_defaults_to_the_bed() {
    let mut c = fixture();
    // A 100 × 30 strip fits a 30 × 100 area only turned.
    let area = TargetBounds {
        x: 0.,
        y: 0.,
        width: 30.,
        height: 100.,
    };
    run_action(
        &mut c,
        "add_rectangle",
        json!({"x":100,"y":250,"width":100,"height":30}),
    )
    .unwrap();
    let strip = [T::Shape { id: 5 }];
    let plain = NestOptions {
        area: Some(area),
        spacing_mm: 0.,
        ..NestOptions::default()
    };
    let result = c.nest_targets(&strip, plain).unwrap();
    assert!(!result.changed);
    assert_eq!(result.unplaced, strip);
    let turned = NestOptions {
        rotate: true,
        ..plain
    };
    assert!(c.nest_targets(&strip, turned).unwrap().changed);
    let b = c.targets_bounds(&strip).unwrap();
    assert!(near((b.x, b.y), (0., 0.)), "{b:?}");
    assert!(near((b.width, b.height), (30., 100.)), "{b:?}");
    // No area: the whole bed, filled down columns.
    let all = [T::Shape { id: 1 }, T::Group { id: 1 }, T::Shape { id: 4 }];
    let options = NestOptions {
        direction: NestDirection::Vertical,
        ..NestOptions::default()
    };
    let result = c.nest_targets(&all, options).unwrap();
    assert!(result.unplaced.is_empty());
    let square = c.targets_bounds(&[T::Shape { id: 4 }]).unwrap();
    assert!(near((square.x, square.y), (0.5, 0.5)), "{square:?}");
    let rect = c.targets_bounds(&[T::Shape { id: 1 }]).unwrap();
    assert!(near((rect.x, rect.y), (0.5, 61.5)), "{rect:?}");
}

fn triangle(x: f64, y: f64) -> Value {
    json!({"points":[{"x":x,"y":y},{"x":x + 40.,"y":y},{"x":x,"y":y + 40.},{"x":x,"y":y}]})
}

#[test]
fn compact_nesting_interlocks_outlines_that_standard_cannot_fit() {
    let mut c = Controller::new();
    for x in [100., 200.] {
        run_action(&mut c, "add_path", triangle(x, 100.)).unwrap();
    }
    let parts = [T::Shape { id: 1 }, T::Shape { id: 2 }];
    let area = TargetBounds {
        x: 10.,
        y: 10.,
        width: 50.,
        height: 50.,
    };
    let options = NestOptions {
        area: Some(area),
        rotate: true,
        ..NestOptions::default()
    };
    assert_eq!(c.nest_targets(&parts, options).unwrap().unplaced.len(), 1);
    assert!(c.undo());
    let compact = NestOptions {
        mode: NestMode::Compact,
        ..options
    };
    let result = c.nest_targets(&parts, compact).unwrap();
    assert!(result.unplaced.is_empty(), "{result:?}");
    for part in parts {
        let b = c.targets_bounds(&[part]).unwrap();
        assert!(b.x >= 10.5 - 1e-6 && b.y >= 10.5 - 1e-6, "{b:?}");
        assert!(
            b.x + b.width <= 59.5 + 1e-6 && b.y + b.height <= 59.5 + 1e-6,
            "{b:?}"
        );
    }
    // Matrix lines the same two up in 40 mm cells, in selection order.
    assert!(c.undo());
    let matrix = NestOptions {
        mode: NestMode::Matrix,
        area: Some(TargetBounds {
            width: 100.,
            ..area
        }),
        ..options
    };
    assert!(c.nest_targets(&parts, matrix).unwrap().unplaced.is_empty());
    let a = c.targets_bounds(&[parts[0]]).unwrap();
    let b = c.targets_bounds(&[parts[1]]).unwrap();
    assert!(
        near((a.x, a.y), (10.5, 10.5)) && near((b.x, b.y), (51.5, 10.5)),
        "{a:?} {b:?}"
    );
}

#[test]
fn cli_and_mcp_nest_through_the_shared_command() {
    let steps = [
        json!({"action":"add_rectangle","arguments":{"x":200,"y":150,"width":40,"height":20}}),
        json!({"action":"add_rectangle","arguments":{"x":20,"y":200,"width":60,"height":60}}),
        json!({"action":"nest_targets","arguments":{"targets":[shape(1),shape(2)],"area":{"x":100,"y":100,"width":100,"height":50},"spacing_mm":2,"rotate":true,"direction":"horizontal"}}),
        json!({"action":"nest_targets","arguments":{"targets":[shape(1),shape(2)],"area":{"x":0,"y":0,"width":130,"height":70},"mode":"matrix"}}),
        json!({"action":"nest_targets","arguments":{"targets":[shape(1),shape(2)],"mode":"compact","direction":"vertical"}}),
    ];
    let mut messages = steps.to_vec();
    messages.extend([
        json!({"action":"nest_targets","arguments":{"targets":[shape(1)],"spacing_mm":-1}}),
        json!({"action":"undo"}),
        json!({"action":"document"}),
    ]);
    let r = invoke(env!("CARGO_BIN_EXE_lasercraft-cli"), &["stream"], &messages);
    assert!(r[..5].iter().all(|r| r["ok"] == true), "{r:?}");
    assert_eq!(r[2]["result"]["placed"], json!([shape(1)]));
    assert_eq!(r[2]["result"]["unplaced"], json!([shape(2)]));
    assert_eq!(r[2]["result"]["changed"], true);
    // Matrix: two 60 mm cells side by side, the rectangle centred in the first.
    let at = |reply: &Value, index: usize| {
        let shape = &reply["result"]["document"]["shapes"][index];
        (shape["x"].as_f64().unwrap(), shape["y"].as_f64().unwrap())
    };
    assert_eq!(r[3]["result"]["unplaced"], json!([]));
    assert!(near(at(&r[3], 0), (10.5, 20.5)), "{:?}", at(&r[3], 0));
    assert!(near(at(&r[3], 1), (61.5, 0.5)), "{:?}", at(&r[3], 1));
    // Compact down the first column of the bed: the square first, as the
    // larger, and the rectangle under it.
    assert_eq!(r[4]["result"]["unplaced"], json!([]));
    assert!(near(at(&r[4], 1), (0.5, 0.5)), "{:?}", at(&r[4], 1));
    let (x, y) = at(&r[4], 0);
    assert!(
        (x - 0.5).abs() < 1e-5 && (61.5..63.).contains(&y),
        "{x} {y}"
    );
    assert_eq!(r[5]["ok"], false);
    assert_eq!(r[5]["code"], "validation_error");
    // Undo steps back from Compact to Matrix.
    assert!(near(at(&r[7], 0), (10.5, 20.5)), "{:?}", at(&r[7], 0));

    let mut messages = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"nesting-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    ];
    for (id, step) in (3..).zip(steps) {
        messages.push(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":step["action"],"arguments":step["arguments"]}}));
    }
    let r = invoke(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &messages);
    let tools = r[1]["result"]["tools"].as_array().unwrap();
    let schema =
        tools.iter().find(|t| t["name"] == "nest_targets").unwrap()["inputSchema"].to_string();
    for word in [
        "spacing_mm",
        "rotate",
        "vertical",
        "area",
        "compact",
        "matrix",
    ] {
        assert!(schema.contains(word), "{word}: {schema}");
    }
    for reply in &r[2..] {
        assert_eq!(reply["result"]["isError"], false, "{reply:?}");
    }
    let nested = &r[4]["result"]["structuredContent"];
    assert_eq!(nested["unplaced"], json!([shape(2)]));
    assert!(nested["utilisation_percent"].as_f64().unwrap() > 15.);
}

#[test]
fn nesting_parts_that_exactly_fill_the_bed_stay_on_it() {
    let mut c = Controller::new();
    let bed = c.document().width_mm;
    for y in [100, 200] {
        run_action(
            &mut c,
            "add_rectangle",
            json!({"x":10,"y":y,"width":bed / 2.,"height":20}),
        )
        .unwrap();
    }
    let parts = [T::Shape { id: 1 }, T::Shape { id: 2 }];
    let options = NestOptions {
        spacing_mm: 0.,
        ..NestOptions::default()
    };
    // The controller validates the edited document, so an edge past the bed
    // would fail the whole edit.
    let result = c.nest_targets(&parts, options).unwrap();
    assert!(result.changed);
    assert!(result.unplaced.is_empty());
    let a = c.targets_bounds(&[parts[0]]).unwrap();
    let b = c.targets_bounds(&[parts[1]]).unwrap();
    assert!(near((a.x, a.y), (0., 0.)), "{a:?}");
    assert!(near((b.x, b.y), (bed / 2., 0.)), "{b:?}");
    assert!(a.x >= 0. && b.x + b.width <= bed, "{a:?} {b:?}");
}
