//! iPhone node driver (hosted inside hive-server): WebSocket relay, WDA tools, pairing identity store, OTA updates.
pub mod bootstrap;
mod link;
mod tools;
mod ui_tree;
mod updater;
mod wda;
mod ws_frame;

use hive_protocol::{n, s, tool};
pub use link::{accept, connected, device, device_bridge, on_change, set_on_change};
use serde_json::{json, Value};
use std::path::PathBuf;
pub use updater::{listing, save_passcode, seen, status, update, REGISTER, SITE, SITE_FALLBACK};

fn phone_tools() -> Vec<Value> {
    let mut t = vec![
        tool("phone_unlock", "Unlock iPhone with saved passcode (blind-typed).", json!({}), &[]),
        tool("phone_screenshot", "See the iPhone screen (x/y pixels).", json!({}), &[]),
        tool(
            "phone_input",
            "Interact with iPhone: read(query?,bundle_id?) for fast UI tree, tap(index|x,y|taps), swipe(x,y,to_x,to_y), type(index?,text,bundle_id?), or home. Always use type (or taps batch) instead of tapping keyboard keys one by one.",
            json!({"action":s("read|tap|swipe|type|home"),"query":s("filter (read)"),"bundle_id":s("optional foreground app bundle id for read/type"),"index":n("element index"),"x":n("x"),"y":n("y"),"taps":{"type":"array","items":{"type":"object","properties":{"x":n("x"),"y":n("y")}}},"to_x":n("end x"),"to_y":n("end y"),"text":s("text"),"screenshot":{"type":"boolean"}}),
            &["action"],
        ),
        tool("phone_open_app", "Open iPhone app by bundle_id.", json!({"bundle_id":s("bundle id"),"screenshot":{"type":"boolean"}}), &["bundle_id"]),
    ];
    for x in &mut t {
        x["lock"] = json!("touch");
        x["timeout"] = json!(180);
    }
    t
}

pub fn start(state: PathBuf, conf: hive_protocol::Conf) {
    std::thread::spawn(move || {
        let p = tools::Phone::new(state);
        hive_protocol::run(
            conf,
            hive_protocol::Node {
                kind: "phone",
                name: "iPhone".into(),
                package: "",
                tools: phone_tools(),
                notes: "The owner's iPhone: phone_* tools.".into(),
            },
            move |t, a| p.call(t, a),
        )
    });
}
