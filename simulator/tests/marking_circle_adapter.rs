//! Circle marking protocol cases against the standalone simulator process.
//! Expected event and geometry values come from the pinned third corpus.

use crate::support::framing_client;

use framing_client::{ROOT, Simulator, code, unpack, wire};
use futures_util::{SinkExt, StreamExt};
use md5::Digest;
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

const ROUTE: &str = "/simulator/marking/v2";
const SCHEMA: &str = "lasercraft.simulator.marking.v2";

struct Circle {
    sim: Simulator,
    cases: Value,
    receive_deadline: Instant,
}

impl Circle {
    async fn new() -> Self {
        let mut sim = Simulator::spawn().await;
        sim.admitted().await;
        let corpus: Value = serde_json::from_slice(
            &std::fs::read(
                Path::new(ROOT).join("tests/fixtures/protocol/marking-circle-corpus.json"),
            )
            .unwrap(),
        )
        .unwrap();
        Self {
            sim,
            cases: corpus["cases"].clone(),
            receive_deadline: Instant::now(),
        }
    }

    fn case(&self, id: &str) -> &Value {
        self.cases
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == id)
            .unwrap()
    }

    async fn receive(&mut self) -> Value {
        let remaining = self
            .receive_deadline
            .saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "Circle response/event deadline");
        let message = timeout(remaining, self.sim.ws.as_mut().unwrap().next())
            .await
            .unwrap()
            .expect("instruction role closed")
            .unwrap();
        let data = message.into_data();
        let (kind, body) = unpack(&data);
        assert_eq!(kind, 4);
        serde_json::from_slice(body).unwrap()
    }

    async fn send(&mut self, method: &str, route: &str, params: Value, data: Value) -> u64 {
        self.receive_deadline = Instant::now() + Duration::from_secs(5);
        let id = self.sim.next_id;
        self.sim.next_id += 1;
        let request = json!({"method":method,"url":route,"params":params,"data":data,
            "timestamp":1700000000123_u64,"transactionId":id});
        self.sim
            .ws
            .as_mut()
            .unwrap()
            .send(Message::Binary(
                wire(4, &serde_json::to_vec(&request).unwrap()).into(),
            ))
            .await
            .unwrap();
        id
    }

    async fn request(&mut self, method: &str, route: &str, params: Value, data: Value) -> Value {
        let id = self.send(method, route, params, data).await;
        loop {
            let reply = self.receive().await;
            if reply["type"] == "response" {
                assert_eq!(reply["transactionId"], id);
                return reply;
            }
            assert_ne!(reply["url"], ROUTE, "unexpected Circle event before reply");
        }
    }

    async fn uncorrelated_request(
        &mut self,
        method: &str,
        route: &str,
        params: Value,
        data: Value,
    ) -> (u64, Value) {
        let id = self.send(method, route, params, data).await;
        loop {
            let reply = self.receive().await;
            if reply["transactionId"] == id
                || reply["type"] == "response"
                || (reply["type"] == "event" && reply["url"] == ROUTE)
            {
                return (id, reply);
            }
        }
    }

    async fn event_before_reply(
        &mut self,
        method: &str,
        route: &str,
        params: Value,
        data: Value,
    ) -> (Value, Value) {
        let id = self.send(method, route, params, data).await;
        let event = loop {
            let next = self.receive().await;
            assert_ne!(
                next["type"], "response",
                "expected Circle event before End reply"
            );
            if next["url"] == ROUTE {
                break next;
            }
        };
        let reply = loop {
            let next = self.receive().await;
            if next["type"] == "response" {
                break next;
            }
        };
        assert_eq!(reply["transactionId"], id);
        (event, reply)
    }

    async fn circle_event(&mut self) -> Value {
        self.receive_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let event = self.receive().await;
            if event["url"] == ROUTE || event["url"] == "/simulator/marking/v1" {
                return event;
            }
            assert_ne!(event["type"], "response");
        }
    }

    async fn begin(&mut self, id: &str) -> Value {
        self.request(
            "PUT",
            ROUTE,
            json!({"action":"begin"}),
            json!({"schema":SCHEMA,"marking_id":id,"shape":"circle"}),
        )
        .await
    }

    async fn action(&mut self, action: &str, id: &str) -> Value {
        self.request(
            "PUT",
            ROUTE,
            json!({"action":action}),
            json!({"schema":SCHEMA,"marking_id":id}),
        )
        .await
    }

    async fn point(&mut self, x: f64, y: f64) -> Value {
        assert_eq!(
            self.sim
                .operator("move", json!({"x":x,"y":y,"units":"mm"}))
                .await["ok"],
            true
        );
        assert_eq!(self.sim.operator("mark_point", json!({})).await["ok"], true);
        let event = self.circle_event().await;
        assert_eq!(event["type"], "event");
        assert_eq!(event["url"], ROUTE);
        event
    }

    async fn close(&mut self) {
        self.sim.close().await;
    }
}

#[tokio::test]
async fn operator_circle_three_fourth_duplicate_and_end() {
    let mut t = Circle::new().await;
    assert_eq!(
        t.begin("fixture-circle-01").await["data"],
        json!({"schema":SCHEMA,"marking_id":"fixture-circle-01","state":"collecting"})
    );
    let position = t
        .request(
            "GET",
            "/v1/peripheral/param",
            json!({"type":"position"}),
            json!({"aix":"all","datatype":"absolute"}),
        )
        .await;
    assert_eq!(position["data"], json!({"X":10.0,"Y":20.0}));
    let deadline = Instant::now() + Duration::from_millis(150);
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        match timeout(remaining, t.sim.ws.as_mut().unwrap().next()).await {
            Err(_) => break,
            Ok(Some(Ok(message))) => {
                let data = message.into_data();
                let (_, body) = unpack(&data);
                assert_ne!(serde_json::from_slice::<Value>(body).unwrap()["url"], ROUTE);
            }
            other => panic!("instruction role closed during no-point window: {other:?}"),
        }
    }
    for (index, (x, y)) in [
        (100.04, 110.04),
        (100.03, 110.03),
        (110.0, 100.0),
        (120.0, 110.0),
        (120.06, 110.04),
    ]
    .into_iter()
    .enumerate()
    {
        let event = t.point(x, y).await;
        assert_eq!(event["data"]["sequence"], index + 1);
        assert_eq!(event["data"]["schema"], SCHEMA);
        assert_eq!(event["data"]["marking_id"], "fixture-circle-01");
        if index == 3 {
            let observed = t.sim.status().await["marking"]["model_capture_points"].clone();
            let expected = t.case("CC08");
            assert_eq!(observed, expected["initial_points"]);
            // The simulator publishes points, not Circle geometry. Derive the
            // geometry independently from those observed points and check the
            // third corpus; this is no claim of a geometry wire response.
            let geometry = source_geometry(observed.as_array().unwrap()).unwrap();
            assert_eq!(geometry["center_mm"], expected["end"]["expect_center_mm"]);
            assert_eq!(geometry["radius_mm"], expected["end"]["expect_radius_mm"]);
            assert_eq!(geometry["bounds_mm"], expected["end"]["expect_bounds_mm"]);
        }
    }
    assert_eq!(
        t.sim.status().await["marking"]["model_capture_points"],
        t.case("CC02")["steps"][0]["expect_temporary"]
    );
    let position = t
        .request(
            "GET",
            "/v1/peripheral/param",
            json!({"type":"position"}),
            json!({"aix":"all","datatype":"absolute"}),
        )
        .await;
    assert_eq!(position["data"], json!({"X":120.06,"Y":110.04}));
    assert_eq!(
        t.action("end", "fixture-circle-01").await["data"],
        json!({"schema":SCHEMA,"marking_id":"fixture-circle-01","state":"review"})
    );
    assert!(t.sim.status().await["marking"].is_null());
    assert_eq!(t.sim.operator("mark_point", json!({})).await["ok"], false);
    t.close().await;
}

#[tokio::test]
async fn route_shape_guards_cancel_and_owner_retirement() {
    let mut t = Circle::new().await;
    for (route, schema, shape) in [
        (
            "/simulator/marking/v1",
            "lasercraft.simulator.marking.v1",
            "circle",
        ),
        (ROUTE, SCHEMA, "rectangle"),
        (ROUTE, "lasercraft.simulator.marking.v1", "circle"),
    ] {
        assert_ne!(
            code(
                &t.request(
                    "PUT",
                    route,
                    json!({"action":"begin"}),
                    json!({"schema":schema,"marking_id":"bad","shape":shape})
                )
                .await
            ),
            0
        );
        assert!(t.sim.status().await["marking"].is_null());
    }
    assert_eq!(code(&t.begin("fixture-circle-01").await), 0);
    assert_ne!(code(&t.action("end", "stale").await), 0);
    assert_eq!(t.sim.status().await["marking"]["state"], "collecting");
    assert_eq!(
        t.action("cancel", "fixture-circle-01").await["data"]["state"],
        "cancelled"
    );
    assert_eq!(code(&t.begin("another").await), 0);
    t.sim.ws.take().unwrap().close(None).await.unwrap();
    // Sending Close does not acknowledge that the server retired this owner.
    // Observe its teardown before testing operator admission on the retired state.
    timeout(Duration::from_secs(2), async {
        while !t.sim.status().await["marking"].is_null() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("closed marking owner must retire");
    assert_eq!(t.sim.operator("mark_point", json!({})).await["ok"], false);
    t.sim.admitted().await;
    assert_ne!(code(&t.action("end", "another").await), 0);
    assert_eq!(code(&t.begin("next-owner").await), 0);
    assert_eq!(
        t.action("cancel", "next-owner").await["data"]["state"],
        "cancelled"
    );
    t.close().await;
}

#[tokio::test]
async fn pre_ack_collinear_replacement_and_terminal_end() {
    let mut t = Circle::new().await;
    assert_eq!(code(&t.begin("fixture-circle-01").await), 0);
    t.point(100.0, 110.0).await;
    t.point(110.0, 100.0).await;
    let trace = std::fs::read_to_string(t.sim.out.join("trace.jsonl")).unwrap();
    assert!(
        !trace
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .any(|row| row["route"] == ROUTE && row["action"] == "end")
    );
    t.point(120.0, 110.0).await;
    assert_eq!(
        t.sim
            .operator("fault", json!({"kind":"mark-late-collinear"}))
            .await["ok"],
        true
    );
    let (event, ack) = t
        .event_before_reply(
            "PUT",
            ROUTE,
            json!({"action":"end"}),
            json!({"schema":SCHEMA,"marking_id":"fixture-circle-01"}),
        )
        .await;
    assert_eq!(event["data"]["sequence"], 4);
    assert_eq!(
        (
            event["data"]["x_mm"].as_f64(),
            event["data"]["y_mm"].as_f64()
        ),
        (Some(120.0), Some(90.0))
    );
    assert_eq!(ack["data"]["state"], "review");
    assert!(t.sim.status().await["marking"].is_null());
    assert_eq!(t.sim.operator("mark_point", json!({})).await["ok"], false);
    let rows: Vec<Value> = std::fs::read_to_string(t.sim.out.join("trace.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let late: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r["kind"] == "mark_late_before_end_reply")
        .collect();
    let ended: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            r["kind"] == "request" && r["route"] == ROUTE && r["action"] == "end" && r["code"] == 0
        })
        .collect();
    assert_eq!(late.len(), 1);
    assert_eq!(ended.len(), 1);
    assert!(late[0].0 < ended[0].0);
    t.close().await;
}

#[tokio::test]
async fn bad_axes_sequence_and_bed_refusal() {
    let mut t = Circle::new().await;
    assert_eq!(code(&t.begin("fixture-circle-01").await), 0);
    for x in [json!(-1), json!(300.01), json!("NaN")] {
        assert_eq!(
            t.sim
                .operator("move", json!({"x":x,"y":10,"units":"mm"}))
                .await["ok"],
            false
        );
    }
    assert_eq!(
        t.sim
            .operator("fault", json!({"kind":"mark-replay-sequence"}))
            .await["ok"],
        true
    );
    assert_eq!(
        t.sim
            .operator("move", json!({"x":100,"y":110,"units":"mm"}))
            .await["ok"],
        true
    );
    assert_eq!(t.sim.operator("mark_point", json!({})).await["ok"], true);
    assert_eq!(t.circle_event().await["data"]["sequence"], 0);
    assert_eq!(
        t.sim
            .operator("fault", json!({"kind":"mark-invalid-axes"}))
            .await["ok"],
        true
    );
    assert_eq!(t.sim.operator("mark_point", json!({})).await["ok"], true);
    assert_eq!(t.circle_event().await["data"]["x_mm"], "NaN");
    t.close().await;
}

#[tokio::test]
async fn event_envelope_mutations_and_mixed_route_refusal() {
    let mut t = Circle::new().await;
    for (index, fault) in [
        "mark-wrong-id",
        "mark-wrong-schema",
        "mark-wrong-route",
        "mark-replay-sequence",
        "mark-invalid-axes",
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("mutation-{}", index + 1);
        assert_eq!(code(&t.begin(&id).await), 0);
        assert_ne!(
            code(
                &t.request(
                    "PUT",
                    "/simulator/marking/v1",
                    json!({"action":"cancel"}),
                    json!({"schema":"lasercraft.simulator.marking.v1","marking_id":id})
                )
                .await
            ),
            0
        );
        assert_eq!(
            t.sim
                .operator("move", json!({"x":100,"y":110,"units":"mm"}))
                .await["ok"],
            true
        );
        assert_eq!(
            t.sim.operator("fault", json!({"kind":fault})).await["ok"],
            true
        );
        assert_eq!(t.sim.operator("mark_point", json!({})).await["ok"], true);
        let event = t.circle_event().await;
        assert_eq!(event["type"], "event");
        assert!(
            event["url"] != ROUTE
                || event["data"]["schema"] != SCHEMA
                || event["data"]["marking_id"] != id
                || event["data"]["sequence"] != 1
                || !event["data"]["x_mm"].is_number(),
            "{fault}"
        );
        assert_eq!(t.action("cancel", &id).await["data"]["state"], "cancelled");
    }
    t.close().await;
}

#[tokio::test]
async fn reply_mutations_do_not_confer_correlated_ack() {
    let mut t = Circle::new().await;
    for (index, fault) in [
        "wrong-id",
        "mark-reply-wrong-id",
        "mark-reply-wrong-schema",
        "mark-reply-wrong-type",
        "mark-reply-wrong-phase",
        "mark-reply-refuse",
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("reply-{}", index + 1);
        assert_eq!(
            t.sim.operator("fault", json!({"kind":fault})).await["ok"],
            true
        );
        let (request_id, reply) = t
            .uncorrelated_request(
                "PUT",
                ROUTE,
                json!({"action":"begin"}),
                json!({"schema":SCHEMA,"marking_id":id,"shape":"circle"}),
            )
            .await;
        let valid = reply["type"] == "response"
            && reply["transactionId"] == request_id
            && reply["code"] == 0
            && reply["data"] == json!({"schema":SCHEMA,"marking_id":id,"state":"collecting"});
        assert!(!valid, "{fault}");
        assert_eq!(t.sim.status().await["marking"]["marking_id"], id);
        assert_eq!(t.action("cancel", &id).await["data"]["state"], "cancelled");
    }
    t.close().await;
}

#[tokio::test]
async fn peer_end_does_not_infer_client_local_undo_from_capture_history() {
    let mut t = Circle::new().await;
    let id = "undo-is-local";
    assert_eq!(code(&t.begin(id).await), 0);
    for (x, y) in [
        (100.0, 110.0),
        (110.0, 100.0),
        (120.0, 110.0),
        (200.0, 210.0),
        (210.0, 200.0),
        (120.0, 90.0),
    ] {
        t.point(x, y).await;
    }
    assert_eq!(
        t.sim.status().await["marking"]["model_capture_points"],
        json!([{"x":100.0,"y":110.0},{"x":110.0,"y":100.0},{"x":120.0,"y":90.0}])
    );
    assert_eq!(t.action("end", id).await["data"]["state"], "review");
    assert!(t.sim.status().await["marking"].is_null());
    t.close().await;
}

#[tokio::test]
async fn active_rectangle_or_circle_blocks_valid_file_transfer() {
    let mut t = Circle::new().await;
    let raw = b"G1 X1 Y1\n";
    for (filename, route, schema, shape) in [
        ("tmp.gcode", ROUTE, SCHEMA, "circle"),
        (
            "tmpFrame.gcode",
            "/simulator/marking/v1",
            "lasercraft.simulator.marking.v1",
            "rectangle",
        ),
    ] {
        let id = format!("exclusive-{shape}");
        assert_eq!(
            code(
                &t.request(
                    "PUT",
                    route,
                    json!({"action":"begin"}),
                    json!({"schema":schema,"marking_id":id,"shape":shape})
                )
                .await
            ),
            0
        );
        let before = t.sim.status().await["marking"].clone();
        let descriptor = json!({"filetype":1,"filename":filename,"filesize":raw.len(),"digesttype":1,
            "digestdata":format!("{:x}",md5::Md5::digest(raw)),"channel":1,"packetsize":1024});
        assert_ne!(
            code(
                &t.request("PUT", "/v1/filetransfer/upload", json!({}), descriptor)
                    .await
            ),
            0
        );
        let state = t.sim.status().await;
        assert_eq!(state["marking"], before);
        assert!(state["transfer_phase"].is_null());
        assert_eq!(state["status"], "IDLE");
        assert_ne!(
            code(
                &t.request(
                    "PUT",
                    "/v1/processing/upload/config",
                    json!({"gcodeType":"combine","fileType":"normal","operate":"normal"}),
                    json!({})
                )
                .await
            ),
            0
        );
        assert_eq!(t.sim.status().await["status"], "IDLE");
        assert_eq!(
            t.request(
                "PUT",
                route,
                json!({"action":"cancel"}),
                json!({"schema":schema,"marking_id":id})
            )
            .await["data"]["state"],
            "cancelled"
        );
    }
    let descriptor = json!({"filetype":1,"filename":"tmpFrame.gcode","filesize":raw.len(),"digesttype":1,
        "digestdata":format!("{:x}",md5::Md5::digest(raw)),"channel":1,"packetsize":1024});
    assert_eq!(
        code(
            &t.request("PUT", "/v1/filetransfer/upload", json!({}), descriptor)
                .await
        ),
        0
    );
    assert_eq!(t.sim.status().await["transfer_phase"], "negotiated");
    t.close().await;
}

// These three tests replace the Python reference-model checks. They are an
// independent test-local reading of the pinned Circle corpus/source formula;
// simulator/src/model.rs is intentionally never imported as the oracle.
fn corpus_case<'a>(cases: &'a Value, id: &str) -> &'a Value {
    cases["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["id"] == id)
        .unwrap()
}

fn circle_corpus() -> Value {
    serde_json::from_slice(
        &std::fs::read(Path::new(ROOT).join("tests/fixtures/protocol/marking-circle-corpus.json"))
            .unwrap(),
    )
    .unwrap()
}

fn source_normalize(x: f64) -> Result<f64, &'static str> {
    if !x.is_finite() || !(0.0..=300.0).contains(&x) {
        return Err("marking coordinate range");
    }
    // Equivalent to Decimal(str(x)).scaleb(1), floor(+0.5), then `e-1`.
    // Work on the shortest decimal spelling so a binary multiply cannot turn
    // 3.3499999999999996 into the 3.35 tie it is not.
    let spelling = x.to_string();
    let unsigned = spelling.trim_start_matches('-');
    let (mantissa, exponent) = unsigned
        .split_once(['e', 'E'])
        .map_or((unsigned, 0_i32), |(m, e)| (m, e.parse::<i32>().unwrap()));
    let fractional = mantissa
        .split_once('.')
        .map_or(0_i32, |(_, f)| f.len() as i32);
    let digits: u128 = mantissa
        .chars()
        .filter(|ch| *ch != '.')
        .collect::<String>()
        .parse()
        .unwrap();
    let shift = exponent - fractional + 1;
    let tenths = if shift >= 0 {
        digits
            .checked_mul(10_u128.pow(shift as u32))
            .ok_or("marking coordinate range")?
    } else if shift < -38 {
        0
    } else {
        let denominator = 10_u128.pow((-shift) as u32);
        let quotient = digits / denominator;
        quotient + u128::from((digits % denominator) * 2 >= denominator)
    };
    Ok(tenths as f64 / 10.0)
}

fn source_normalize_value(value: &Value) -> Result<f64, &'static str> {
    source_normalize(value.as_f64().ok_or("marking coordinate range")?)
}

fn source_capture(points: &[Value], x: &Value, y: &Value) -> Result<Vec<Value>, &'static str> {
    let mut result = points.to_vec();
    let point = json!({"x":source_normalize_value(x)?,"y":source_normalize_value(y)?});
    if result.last() == Some(&point) {
        return Ok(result);
    }
    if result.len() == 3 {
        result[2] = point;
    } else {
        result.push(point);
    }
    Ok(result)
}

fn source_geometry(points: &[Value]) -> Result<Value, &'static str> {
    if points.len() != 3 {
        return Err("not_enough_points");
    }
    let coords: Vec<(f64, f64)> = points
        .iter()
        .map(|p| (p["x"].as_f64().unwrap(), p["y"].as_f64().unwrap()))
        .collect();
    let [(ax, ay), (bx, by), (cx, cy)] = coords.as_slice() else {
        unreachable!()
    };
    if ax == bx && bx == cx || ay == by && by == cy {
        return Err("same_line_points3");
    }
    let determinant = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if !determinant.is_finite() || determinant.abs() < 1e-9 {
        return Err("degenerate_circle");
    }
    let (a2, b2, c2) = (ax * ax + ay * ay, bx * bx + by * by, cx * cx + cy * cy);
    let center_x = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / determinant;
    let center_y = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / determinant;
    let radius = (center_x - ax).hypot(center_y - ay);
    if !center_x.is_finite() || !center_y.is_finite() || !radius.is_finite() || radius <= 0.0 {
        return Err("degenerate_circle");
    }
    Ok(
        json!({"center_mm":{"x":center_x,"y":center_y},"radius_mm":radius,
        "bounds_mm":{"x":center_x-radius,"y":center_y-radius,"width":2.0*radius,"height":2.0*radius}}),
    )
}

#[test]
fn corpus_round_duplicate_replace_and_finite_circle() {
    let corpus = circle_corpus();
    let mut points = Vec::new();
    for step in corpus_case(&corpus, "CC01")["steps"].as_array().unwrap() {
        points = source_capture(&points, &step["receive"]["x"], &step["receive"]["y"]).unwrap();
        if !step["expect_temporary"].is_null() {
            assert_eq!(points, step["expect_temporary"].as_array().unwrap().clone());
        }
        if let Some(count) = step["expect_count"].as_u64() {
            assert_eq!(points.len() as u64, count);
        }
    }
    for step in corpus_case(&corpus, "CC02")["steps"].as_array().unwrap() {
        points = source_capture(&points, &step["receive"]["x"], &step["receive"]["y"]).unwrap();
        assert_eq!(points.len() as u64, step["expect_count"].as_u64().unwrap());
        if !step["expect_temporary"].is_null() {
            assert_eq!(points, step["expect_temporary"].as_array().unwrap().clone());
        }
        if !step["expect_last"].is_null() {
            assert_eq!(points.last().unwrap(), &step["expect_last"]);
        }
    }
    // CC03 Undo is client-local and has no simulator wire action.
    for id in ["CC04", "CC05", "CC06", "CC09"] {
        assert!(
            source_geometry(
                corpus_case(&corpus, id)["initial_points"]
                    .as_array()
                    .unwrap()
            )
            .is_err(),
            "{id}"
        );
    }
    let boundary = source_geometry(
        corpus_case(&corpus, "CC07")["initial_points"]
            .as_array()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        boundary["bounds_mm"],
        corpus_case(&corpus, "CC07")["end"]["expect_bounds"]
    );
    let inside = source_geometry(
        corpus_case(&corpus, "CC08")["initial_points"]
            .as_array()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        inside["center_mm"],
        corpus_case(&corpus, "CC08")["end"]["expect_center_mm"]
    );
    assert_eq!(
        inside["radius_mm"],
        corpus_case(&corpus, "CC08")["end"]["expect_radius_mm"]
    );
}

#[test]
fn local_model_bed_and_finite_rejection() {
    for value in [-1.0, 300.01, f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        assert!(source_normalize(value).is_err());
    }
    assert!(source_normalize_value(&json!(true)).is_err());
    assert!(source_normalize_value(&json!("1")).is_err());
    assert_eq!(source_normalize(3.3499999999999996).unwrap(), 3.3);
    for value in [1e-7, 1e-5, 0.0, -0.0] {
        assert_eq!(source_normalize(value).unwrap(), 0.0);
    }
}

#[test]
fn fractional_collinear_and_near_collinear_are_distinct() {
    let collinear = json!([{"x":100.1,"y":110.1},{"x":110.2,"y":100.0},{"x":120.3,"y":89.9}]);
    assert_eq!(
        source_geometry(collinear.as_array().unwrap()),
        Err("degenerate_circle")
    );
    let mut near = collinear;
    near[2]["y"] = json!(90.0);
    let result = source_geometry(near.as_array().unwrap()).unwrap();
    assert!(result["radius_mm"].as_f64().unwrap().is_finite());
    assert!(result["radius_mm"].as_f64().unwrap() > 0.0);
}
