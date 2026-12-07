//! Snapshot safety net for the planner, SVG import/export and the MCP tool list.
//!
//! Review changes with `cargo insta review`, or accept them with
//! `INSTA_UPDATE=always cargo test -p lasercraft --test it snapshots::`.

use lasercraft::Controller;
use lasercraft::automation::run_action;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
/// Jobs longer than this keep only their head and tail; the summary's
/// `gcode_sha256` still pins every byte.
const GCODE_HEAD_LINES: usize = 80;
const GCODE_TAIL_LINES: usize = 20;
const LINE_WIDTH: usize = 100;

fn files(dirs: &[&str], extensions: &[&str]) -> Vec<String> {
    fn walk(dir: &Path, extensions: &[&str], out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            // Archived evidence copies and spec and protocol fixtures are
            // pinned inputs for their own tests, not part of the snapshot corpus.
            if ["evidence", "specs", "protocol"]
                .iter()
                .any(|name| path.ends_with(Path::new("tests/fixtures").join(name)))
            {
                continue;
            }
            if path.is_dir() {
                walk(&path, extensions, out);
            } else if path
                .extension()
                .is_some_and(|ext| extensions.iter().any(|wanted| ext == *wanted))
            {
                out.push(path);
            }
        }
    }
    let mut paths = Vec::new();
    for dir in dirs {
        walk(&Path::new(ROOT).join(dir), extensions, &mut paths);
    }
    let mut names: Vec<String> = paths
        .iter()
        .map(|path| {
            path.strip_prefix(ROOT)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/")
        })
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no fixtures under {dirs:?}");
    names
}

/// Snapshot name derived from the repository-relative fixture path.
fn snapshot_name(prefix: &str, relative: &str) -> String {
    let stem = relative.rsplit_once('.').map_or(relative, |(stem, _)| stem);
    format!("{prefix}__{}", stem.replace(['/', '.'], "_"))
}

/// Indented JSON that keeps any value fitting in [`LINE_WIDTH`] on one line,
/// so coordinate pairs and small records stay readable in diffs.
fn pretty(value: &impl serde::Serialize) -> String {
    fn write(value: &Value, indent: usize, out: &mut String) {
        let compact = value.to_string();
        let (open, close, items): (char, char, Vec<(Option<&String>, &Value)>) = match value {
            Value::Array(items) => ('[', ']', items.iter().map(|item| (None, item)).collect()),
            Value::Object(map) => ('{', '}', map.iter().map(|(k, v)| (Some(k), v)).collect()),
            _ => return out.push_str(&compact),
        };
        if indent + compact.len() <= LINE_WIDTH || items.is_empty() {
            return out.push_str(&compact);
        }
        out.push(open);
        for (index, (key, item)) in items.iter().enumerate() {
            out.push('\n');
            out.push_str(&" ".repeat(indent + 2));
            if let Some(key) = key {
                out.push_str(&format!("{}: ", Value::from(key.as_str())));
            }
            write(item, indent + 2, out);
            if index + 1 < items.len() {
                out.push(',');
            }
        }
        out.push('\n');
        out.push_str(&" ".repeat(indent));
        out.push(close);
    }
    let mut out = String::new();
    write(&serde_json::to_value(value).unwrap(), 0, &mut out);
    out
}

fn gcode_excerpt(gcode: &str) -> String {
    let lines: Vec<&str> = gcode.lines().collect();
    if lines.len() <= GCODE_HEAD_LINES + GCODE_TAIL_LINES {
        return lines.join("\n");
    }
    let omitted = lines.len() - GCODE_HEAD_LINES - GCODE_TAIL_LINES;
    format!(
        "{}\n... {omitted} lines omitted ...\n{}",
        lines[..GCODE_HEAD_LINES].join("\n"),
        lines[lines.len() - GCODE_TAIL_LINES..].join("\n")
    )
}

#[test]
fn example_projects_plan_to_stable_jobs() {
    let context = json!({
        "profile": "m1_ultra20_w_neutral_offline",
        "material_category": "wood",
        "translation": {"provenance": "document_coordinates", "x_offset_mm": 0, "y_offset_mm": 0},
        "manual_distance_mm": 10.0
    });
    for relative in files(&["examples"], &["lcraft"]) {
        let mut controller = Controller::new();
        let bytes = std::fs::read(Path::new(ROOT).join(&relative)).unwrap();
        controller
            .load_project_bytes(&bytes)
            .unwrap_or_else(|error| panic!("{relative}: {error}"));
        let snapshot = match run_action(
            &mut controller,
            "prepare_job",
            json!({"context": context.clone()}),
        ) {
            Ok(summary) => {
                let job = lasercraft::job::prepare_planar_job(
                    controller.document(),
                    serde_json::from_value(context.clone()).unwrap(),
                )
                .unwrap();
                format!(
                    "# Summary\n{}\n\n# G-code ({} lines)\n{}\n",
                    pretty(&summary["summary"]),
                    job.gcode.lines().count(),
                    gcode_excerpt(&job.gcode)
                )
            }
            Err(error) => format!("# Planning refused\n{}: {}\n", error.code, error.message),
        };
        insta::assert_snapshot!(snapshot_name("job", &relative), snapshot);
    }
}

#[test]
fn svg_fixtures_import_and_export_stably() {
    for relative in files(&["tests", "examples"], &["svg"]) {
        let svg = std::fs::read_to_string(Path::new(ROOT).join(&relative)).unwrap();
        let mut controller = Controller::new();
        let imported = run_action(
            &mut controller,
            "import_svg_design",
            json!({"svg": svg, "unit_profile": "studio72"}),
        );
        let snapshot = match imported {
            Ok(result) => format!(
                "# Import result\n{}\n\n# Document\n{}\n\n# Exported SVG\n{}\n",
                pretty(&result),
                pretty(controller.document()),
                controller.svg().unwrap()
            ),
            Err(error) => format!("# Import refused\n{}: {}\n", error.code, error.message),
        };
        insta::assert_snapshot!(snapshot_name("svg", &relative), snapshot);
    }
}

fn sha256(value: &Value) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(value.to_string())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn mcp_tools(arguments: &[&str]) -> Value {
    let input = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"snapshot","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    ]
    .iter()
    .map(|message| format!("{message}\n"))
    .collect::<String>();
    let mut child = Command::new(env!("CARGO_BIN_EXE_lasercraft-mcp"))
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start MCP adapter");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reply = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|reply| reply["id"] == 2)
        .expect("tools/list reply");
    reply["result"]["tools"].clone()
}

#[test]
fn mcp_tools_list_is_stable() {
    let tools = mcp_tools(&[]);
    let mut snapshot = format!(
        "{} tools (* marks a required argument), full list sha256 {}\n",
        tools.as_array().unwrap().len(),
        sha256(&tools)
    );
    for tool in tools.as_array().unwrap() {
        let schema = &tool["inputSchema"];
        let required = schema["required"].as_array().cloned().unwrap_or_default();
        let arguments: Vec<String> = schema["properties"]
            .as_object()
            .map(|properties| {
                properties
                    .keys()
                    .map(|key| {
                        let mark = if required.contains(&Value::from(key.as_str())) {
                            "*"
                        } else {
                            ""
                        };
                        format!("{key}{mark}")
                    })
                    .collect()
            })
            .unwrap_or_default();
        snapshot.push_str(&format!(
            "\n## {}\n{}\narguments: {}\nannotations: {}\nschema sha256: {}\n",
            tool["name"].as_str().unwrap(),
            tool["description"].as_str().unwrap(),
            arguments.join(", "),
            tool.get("annotations")
                .map_or("none".into(), Value::to_string),
            &sha256(schema)[..16],
        ));
    }
    insta::assert_snapshot!("mcp_tools_list", snapshot);
}
