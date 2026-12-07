//! Offline controller/export fixture. It never connects to a device.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    curves::{CurveGeometry, CurveSegment, CurveTransform},
    model::{Document, Point, Shape},
    score::ScoreSettings,
};
use std::{error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let output = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("provide an exclusive output directory")?,
    );
    lasercraft_verification::evidence::ensure_evidence_path(&output)?;
    fs::create_dir(&output)?;
    let mut initial = Document::default();
    initial.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: CurveGeometry {
            start: Point {
                x: 100_000.0,
                y: 50.257,
            },
            segments: vec![
                CurveSegment::Line {
                    to: Point {
                        x: 100_040.0,
                        y: 50.257,
                    },
                },
                CurveSegment::Cubic {
                    control1: Point {
                        x: 100_040.003,
                        y: 183.591,
                    },
                    control2: Point {
                        x: 100_200.003,
                        y: 50.343,
                    },
                    to: Point {
                        x: 100_200.003,
                        y: 183.591,
                    },
                },
            ],
        },
        transform: CurveTransform {
            scale_x: 0.5001,
            skew_y: 0.00003,
            skew_x: 0.125,
            scale_y: 0.75,
            translate_x: -49_960.0,
            translate_y: 9.5,
        },
    });
    initial.initialize_vector_bindings();
    initial.validate()?;
    fs::write(output.join("initial-document.json"), initial.to_json()?)?;
    let mut controller = Controller::default();
    controller.load_json(&initial.to_json()?)?;
    controller.translate_target(SelectionTarget::Shape { id: 1 }, 3.125, -0.375)?;
    controller.set_score_settings(
        1,
        ScoreSettings {
            power_percent: 1.0,
            speed_mm_s: 20.0,
        },
    )?;
    fs::write(output.join("document.json"), controller.json()?)?;
    fs::write(output.join("vector.svg"), controller.svg()?)?;
    println!("{}", output.display());
    Ok(())
}
