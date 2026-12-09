//! Reusable private native Journey mechanics for isolated GPUI acceptance.
use super::capture;
use image::DynamicImage;
use lasercraft::session::{LiveRequest, SessionClient};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub struct Journey {
    pub out: PathBuf,
    pub window: String,
    pub socket: PathBuf,
    pub port: u16,
    pub actions: Vec<Value>,
}
impl Journey {
    pub fn command(&self, name: &str, args: &[&str]) -> Result<String> {
        let output = Command::new(name).args(args).output()?;
        if !output.status.success() {
            return Err(format!("{name}: {}", String::from_utf8_lossy(&output.stderr)).into());
        }
        Ok(String::from_utf8(output.stdout)?.trim().into())
    }
    pub fn xdo(&self, args: &[&str]) -> Result<String> {
        self.command("xdotool", args)
    }
    pub fn focus(&self) -> Result<()> {
        self.xdo(&["windowraise", &self.window])?;
        self.xdo(&["windowfocus", "--sync", &self.window])?;
        if self.xdo(&["getwindowfocus"])? != self.window {
            return Err("focus mismatch".into());
        }
        Ok(())
    }
    pub fn click(&mut self, x: f64, y: f64, label: &str) -> Result<()> {
        self.focus()?;
        self.xdo(&[
            "mousemove",
            "--window",
            &self.window,
            &x.round().to_string(),
            &y.round().to_string(),
        ])?;
        thread::sleep(Duration::from_millis(100));
        self.xdo(&["click", "1"])?;
        self.actions.push(json!({"click":[x,y],"label":label}));
        thread::sleep(Duration::from_millis(250));
        Ok(())
    }
    pub fn key(&mut self, key: &str) -> Result<()> {
        self.focus()?;
        self.xdo(&["key", key])?;
        self.actions.push(json!({"key":key}));
        thread::sleep(Duration::from_millis(200));
        Ok(())
    }
    pub fn call(&mut self, action: &str, args: Value) -> Result<Value> {
        let mut client = SessionClient::connect(&self.socket)?;
        let reply = client.request(LiveRequest {
            action: action.into(),
            arguments: args,
            expected_document_id: None,
            expected_revision: None,
            discard_document_id: None,
        })?;
        if !reply.ok {
            return Err(format!("{action}: {:?}", reply.error).into());
        }
        let result = reply.result.unwrap_or(Value::Null);
        self.actions
            .push(json!({"observe_or_setup":action,"result":result}));
        Ok(result)
    }
    pub fn wait(
        &mut self,
        action: &str,
        label: &str,
        check: impl Fn(&Value) -> bool,
    ) -> Result<Value> {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            let value = self.call(action, json!({}))?;
            if check(&value) {
                return Ok(value);
            }
            if Instant::now() > end {
                return Err(format!("{label} timed out: {value}").into());
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    pub fn operator(&self, value: Value) -> Result<Value> {
        let mut s = TcpStream::connect(("127.0.0.1", self.port))?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        writeln!(s, "{value}")?;
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line)?;
        let reply: Value = serde_json::from_str(&line)?;
        if reply["ok"] != true {
            return Err(format!("operator: {reply}").into());
        }
        Ok(reply)
    }
    pub fn capture(&self, name: &str) -> Result<DynamicImage> {
        self.focus()?;
        self.xdo(&["mousemove", "--window", &self.window, "700", "35"])?;
        self.capture_pixels(name)
    }
    /// Observe keyboard focus without switching GPUI back to pointer modality.
    pub fn capture_preserving_pointer(&self, name: &str) -> Result<DynamicImage> {
        self.focus()?;
        self.capture_pixels(name)
    }
    fn capture_pixels(&self, name: &str) -> Result<DynamicImage> {
        thread::sleep(Duration::from_millis(150));
        capture::capture_window(
            &std::env::var("DISPLAY")?,
            &self.window,
            &self.out.join(format!("{name}.png")),
        )
    }
    pub fn choose_file(&mut self, path: &Path) -> Result<()> {
        let chooser = self.chooser()?;
        self.xdo(&["windowfocus", "--sync", &chooser])?;
        self.xdo(&["key", "--clearmodifiers", "ctrl+l"])?;
        self.answer_chooser(&chooser, path.to_str().unwrap())
    }
    /// The visible portal file chooser, recorded with its title.
    pub fn chooser(&mut self) -> Result<String> {
        let deadline = Instant::now() + Duration::from_secs(15);
        let chooser = loop {
            // `search` exits non-zero while no window matches.
            let found = self
                .xdo(&[
                    "search",
                    "--onlyvisible",
                    "--class",
                    "xdg-desktop-portal-gtk",
                ])
                .ok()
                .and_then(|ids| ids.lines().next().map(str::to_owned));
            if let Some(window) = found {
                break window;
            }
            if Instant::now() > deadline {
                return Err("native import chooser did not appear".into());
            }
            thread::sleep(Duration::from_millis(100));
        };
        self.actions
            .push(json!({"native_chooser":chooser,"title":self.xdo(&["getwindowname",&chooser])?}));
        Ok(chooser)
    }
    /// Replaces the chooser's focused name or location field and accepts it.
    pub fn answer_chooser(&mut self, chooser: &str, text: &str) -> Result<()> {
        self.xdo(&["windowfocus", "--sync", chooser])?;
        // Save choosers can select only the suggested basename, leaving its
        // suffix outside the selection. Replace the whole destination field.
        self.xdo(&["key", "--clearmodifiers", "ctrl+a"])?;
        self.xdo(&["type", "--clearmodifiers", "--delay", "10", text])?;
        self.xdo(&["key", "Return"])?;
        thread::sleep(Duration::from_millis(600));
        let visible = self.xdo(&["search", "--onlyvisible", "--name", ".*"])?;
        if visible.lines().any(|window| window == chooser) {
            self.xdo(&["windowfocus", "--sync", chooser])?;
            if self.xdo(&["getwindowfocus"])? != chooser {
                return Err("chooser focus changed".into());
            }
            self.xdo(&["key", "Return"])?;
        }
        // Keys sent while the chooser is still closing can reach it instead
        // of the app, so return only once it has gone.
        let deadline = Instant::now() + Duration::from_secs(15);
        while self
            .xdo(&["search", "--onlyvisible", "--name", ".*"])?
            .lines()
            .any(|window| window == chooser)
        {
            if Instant::now() > deadline {
                return Err("chooser did not close".into());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
}
