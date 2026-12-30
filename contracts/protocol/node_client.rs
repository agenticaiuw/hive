use crate::config::{call, conf_path, load, Conf, Node, DEVICES, VERSION};
use crate::updater::{can_self_update, download, latest_release_update, restart_self, should_update};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

static UPDATING: AtomicBool = AtomicBool::new(false);

pub(crate) fn build_hello_payload(c: &Conf, node: &Node, vitals: Option<fn() -> Value>) -> Value {
    let mut hello = json!({"id":c.id,"kind":node.kind,"name":node.name,"version":DEVICES,"notes":node.notes,"tools":node.tools});
    if let Some(v) = vitals.map(|f| f()).filter(|v| !v.is_null()) { hello["vitals"] = v; }
    hello
}

pub fn run(c: Conf, node: Node, handle: impl Fn(&str, &Value) -> Result<Value, String> + Send + Sync + 'static) -> ! {
    run_with_vitals(c, node, None, handle)
}

pub fn run_with_vitals(
    c: Conf,
    node: Node,
    vitals: Option<fn() -> Value>,
    handle: impl Fn(&str, &Value) -> Result<Value, String> + Send + Sync + 'static,
) -> ! {
    let (c, handle) = (Arc::new(c), Arc::new(handle));
    let (mut last_hello, mut tried, mut last_rel, mut err_streak) = (
        Instant::now() - Duration::from_secs(3600),
        (String::new(), Instant::now()),
        Instant::now(),
        0u32,
    );
    loop {
        if last_hello.elapsed() > Duration::from_secs(60) {
            let hello = build_hello_payload(&c, &node, vitals);
            match call(&c, "POST", "/api/node/hello", Some(&hello), 20) {
                Ok((200, v)) => {
                    last_hello = Instant::now();
                    err_streak = 0;
                    let can_upd = can_self_update(node.package);
                    let srv_diff = can_upd && should_update(DEVICES, v["version"].as_str().unwrap_or(""));
                    let want = if can_upd && ((srv_diff && last_rel.elapsed() > Duration::from_secs(300)) || last_rel.elapsed() > Duration::from_secs(1800)) {
                        last_rel = Instant::now();
                        latest_release_update().unwrap_or_default()
                    } else { String::new() };
                    let again = tried.0 != want || tried.1.elapsed() > Duration::from_secs(600);
                    if can_upd && should_update(VERSION, &want) && again && !UPDATING.swap(true, SeqCst) {
                        tried = (want.clone(), Instant::now());
                        let pkg = node.package;
                        std::thread::spawn(move || {
                            if let Err(e) = download(pkg, &want) {
                                eprintln!("update to {want}: {e}");
                            }
                            UPDATING.store(false, SeqCst);
                        });
                    }
                }
                Ok((410, v)) => follow_move(&c, v["moved_to"].as_str()),
                Ok((st, v)) => {
                    eprintln!("hello: {st} {v}");
                    check_moved_conf(&c);
                    err_streak = err_streak.saturating_add(1);
                    std::thread::sleep(Duration::from_secs((1u64 << err_streak.min(2)).min(5)));
                    continue;
                }
                Err(e) => {
                    eprintln!("hello: {e}");
                    check_moved_conf(&c);
                    err_streak = err_streak.saturating_add(1);
                    std::thread::sleep(Duration::from_secs((1u64 << err_streak.min(2)).min(5)));
                    continue;
                }
            }
        }
        match call(&c, "GET", &format!("/api/node/next?id={}", c.id), None, 40) {
            Ok((200, job)) => {
                err_streak = 0;
                let (c, handle) = (c.clone(), handle.clone());
                std::thread::spawn(move || {
                    let result = match handle(job["tool"].as_str().unwrap_or(""), &job["args"]) {
                        Ok(v) => v,
                        Err(e) => json!({"error":e}),
                    };
                    for _ in 0..3 {
                        if call(&c, "POST", "/api/node/result", Some(&json!({"id":job["id"],"result":result})), 120)
                            .is_ok()
                        {
                            break;
                        }
                        std::thread::sleep(Duration::from_secs(2));
                    }
                });
            }
            Ok((204, _)) => { err_streak = 0; }
            Ok((410, v)) => follow_move(&c, v["moved_to"].as_str()),
            Ok((st, v)) => {
                eprintln!("next: {st} {v}");
                check_moved_conf(&c);
                err_streak = err_streak.saturating_add(1);
                last_hello = Instant::now() - Duration::from_secs(61);
                std::thread::sleep(Duration::from_secs((1u64 << err_streak.min(2)).min(5)));
            }
            Err(e) => {
                eprintln!("next: {e}");
                check_moved_conf(&c);
                err_streak = err_streak.saturating_add(1);
                last_hello = Instant::now() - Duration::from_secs(61);
                std::thread::sleep(Duration::from_secs((1u64 << err_streak.min(2)).min(5)));
            }
        }
    }
}

fn follow_move(c: &Conf, moved_to: Option<&str>) {
    let next = moved_to.map(|s| s.trim().trim_end_matches('/')).filter(|s| !s.is_empty()).unwrap_or("auto");
    let p = conf_path("node");
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).ok();
    }
    std::fs::write(&p, json!({"server":next,"token":c.token,"id":c.id}).to_string()).ok();
    restart_self();
}

fn check_moved_conf(c: &Conf) {
    if c.server.trim_end_matches('/') == "http://127.0.0.1:8790"
        && load("node").is_some_and(|s| s.server.trim_end_matches('/') != "http://127.0.0.1:8790")
    {
        restart_self();
    }
}
