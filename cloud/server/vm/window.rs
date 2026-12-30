use super::setup::{dashboard, ready, run, Ui};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const PAGE: &str = include_str!("../../../product-design/web/setup.html");

pub struct Window {
    step: Mutex<Value>,
    engine: (Mutex<Option<String>>, Condvar),
    pasted: Mutex<Option<String>>,
    token: String,
    polled: Mutex<Instant>,
}

impl Ui for Window {
    fn show(&self, v: Value) { *self.step.lock().unwrap() = v; }
    fn engine(&self, found: &Value) -> String {
        self.show(json!({ "step": "choose", "found": found, "joinable": joinable() }));
        let mut g = self.engine.0.lock().unwrap();
        while g.is_none() { g = self.engine.1.wait(g).unwrap(); }
        g.take().unwrap()
    }
    fn pasted(&self) -> Option<String> { self.pasted.lock().unwrap().take() }
}

fn joinable() -> bool {
    std::env::var_os("HIVE_JOINABLE").is_some()
}

#[derive(Debug, PartialEq)]
pub enum Closed {
    Done,
    Elsewhere(String),
}

pub fn window(
    state: &Path,
    install: &'static (dyn Fn(&Path) -> Result<(), String> + Sync),
    opened: &dyn Fn(&str),
) -> Closed {
    let ui = Arc::new(Window {
        step: Mutex::new(json!({ "step": "checking" })),
        engine: (Mutex::new(None), Condvar::new()),
        pasted: Mutex::new(None),
        token: crate::util::random(16),
        polled: Mutex::new(Instant::now()),
    });
    let (quit_tx, quit_rx) = mpsc::channel::<Closed>();
    let flow = Arc::new({
        let (ui, state) = (ui.clone(), state.to_path_buf());
        move || {
            let done = if ready(&state) { Ok(dashboard()) } else { run(&state, &*ui, install) };
            ui.show(match done {
                Ok(link) => json!({ "step": "done", "dashboard": link, "os": std::env::consts::OS, "devices": crate::pairing::pair_ticket(link.trim_end_matches('/'), &state, false).ok().and_then(|v| v["ticket"].as_str().map(String::from)), "app": joinable() }),
                Err(e) => json!({ "step": "error", "message": e }),
            });
        }
    });
    {
        let f = flow.clone();
        std::thread::spawn(move || f());
    }
    let port =
        std::net::TcpListener::bind("127.0.0.1:0").expect("local port").local_addr().map(|a| a.port()).unwrap_or(0);
    let handler: Arc<dyn Fn(crate::http::Req) -> crate::http::Res + Send + Sync> = {
        let (ui, flow) = (ui.clone(), flow.clone());
        Arc::new(move |req| {
            use crate::http::Res;
            let ok = req.headers.get("x-hive-setup").is_some_and(|t| *t == ui.token)
                || req.query.contains_key(&ui.token);
            match (req.method.as_str(), req.path.as_str()) {
                ("GET", "/") => Res::new(200, "text/html; charset=utf-8", PAGE),
                ("GET", "/icon.png") => {
                    Res::new(200, "image/png", include_bytes!("../../../product-design/icon.png").as_slice())
                }
                ("GET", "/inter.woff2") => {
                    Res::new(200, "font/woff2", include_bytes!("../../../product-design/inter.woff2").as_slice())
                }
                (_, _) if !ok => Res::err(403, "Forbidden"),
                ("GET", "/step") => {
                    *ui.polled.lock().unwrap() = Instant::now();
                    Res::json(&ui.step.lock().unwrap())
                }
                ("POST", "/engine") => {
                    let e = req.json()["engine"].as_str().unwrap_or("codex").to_string();
                    *ui.engine.0.lock().unwrap() = Some(if e == "claude" { e } else { "codex".into() });
                    ui.engine.1.notify_all();
                    Res::json(&json!({ "ok": true }))
                }
                ("POST", "/paste") => {
                    *ui.pasted.lock().unwrap() = req.json()["code"].as_str().map(String::from);
                    Res::json(&json!({ "ok": true }))
                }
                ("POST", "/retry") => {
                    if ui.step.lock().unwrap()["step"] == "error" {
                        ui.show(json!({ "step": "checking" }));
                        let f = flow.clone();
                        std::thread::spawn(move || f());
                    }
                    Res::json(&json!({ "ok": true }))
                }
                ("POST", "/closed") => {
                    quit_tx.send(Closed::Done).ok();
                    Res::json(&json!({ "ok": true }))
                }
                ("POST", "/elsewhere") if joinable() && ui.step.lock().unwrap()["step"] == "choose" => {
                    let ticket = req.json()["ticket"].as_str().unwrap_or("").trim().to_string();
                    quit_tx.send(Closed::Elsewhere(ticket)).ok();
                    Res::json(&json!({ "ok": true }))
                }
                _ => Res::err(404, "not here"),
            }
        })
    };
    std::thread::spawn(move || crate::http::serve(&format!("127.0.0.1:{port}"), handler).ok());
    opened(&format!("http://127.0.0.1:{port}/#{}", ui.token));
    while let Ok(why) = quit_rx.recv() {
        if matches!(why, Closed::Elsewhere(_)) {
            return why;
        }
        let closed = Instant::now();
        std::thread::sleep(Duration::from_secs(4));
        if *ui.polled.lock().unwrap() < closed {
            return why;
        }
    }
    Closed::Done
}
