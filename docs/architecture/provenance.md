# Provenance and scope

This directory is a fresh, original offline implementation. The authoring agent did not inspect parent repository research, lab, baseline, vendor code, or device protocol materials while writing it. It did not contact a cutter or VM. The only UI reference was a high level visual description supplied by the parent agent: dark top bar, narrow left tool rail, gridded page with rulers, and right settings sidebar. No vendor graphics, icons, names, or source were copied.

The implementation uses public Rust crates: eframe/egui 0.36.2, serde, and serde_json. Current API signatures were checked against the upstream [eframe `App` trait](https://docs.rs/eframe/0.36.2/eframe/trait.App.html), [`run_native`](https://docs.rs/eframe/0.36.2/eframe/fn.run_native.html), and [egui `Painter`](https://docs.rs/egui/0.36.2/egui/struct.Painter.html) documentation. Crate versions are recorded in `Cargo.lock`.

The JSON schema, geometry rules, SVG output, abstract preview, and automation commands are original application choices. The 300 × 200 mm page and all numerical limits describe this editor only. The app has no network, device discovery, serial, USB, or cutter-control code. The simulated preview does not encode motion, speed, power, material behavior, or expected machine output.

The screenshot verification establishes only that this original shell launches and its limited editor flow works under Xvfb. Visual fidelity and complete interaction parity with an external studio remain unverified.
