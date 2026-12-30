use serde_json::{json, Value};

const VERSIONS: [&str; 5] = ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub struct Resource {
    pub uri: &'static str,
    pub name: &'static str,
    pub mime: &'static str,
    pub text: &'static str,
    pub meta: Value,
}

pub struct CallResult {
    pub ok: bool,
    pub text: String,
    pub images: Vec<String>,
    pub structured: Option<Value>,
}

pub fn answer(
    m: &Value,
    instructions: &str,
    tools: impl FnOnce() -> Vec<Value>,
    call: impl FnOnce(&str, &Value) -> (bool, String, Vec<String>),
) -> Option<Value> {
    answer_with_apps(m, instructions, tools, &[], |n, a| {
        let (ok, text, images) = call(n, a);
        CallResult { ok, text, images, structured: None }
    })
}

pub fn answer_with_apps(
    m: &Value,
    instructions: &str,
    tools: impl FnOnce() -> Vec<Value>,
    resources: &[Resource],
    call: impl FnOnce(&str, &Value) -> CallResult,
) -> Option<Value> {
    let id = m.get("id").cloned()?;
    let ok = |mut r: Value| {
        r["resultType"] = json!("complete");
        // The 2026-07-28 protocol requires cache hints even for uncached discovery.
        if matches!(m["method"].as_str(), Some("server/discover" | "tools/list" | "resources/list" | "resources/templates/list" | "resources/read")) {
            r["ttlMs"] = json!(0);
            r["cacheScope"] = json!("private");
        }
        Some(json!({"jsonrpc":"2.0","id":id,"result":r}))
    };
    let err = |code: i64, msg: String, data: Value| {
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg,"data":data}}))
    };
    if let Some(v) = m["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"].as_str() {
        if !VERSIONS.contains(&v) {
            return err(-32022, "Unsupported protocol version".into(), json!({"supported":VERSIONS,"requested":v}));
        }
    }
    let info = json!({"name":"hive","version":crate::VERSION,"websiteUrl":"https://github.com/agenticaiuw/hive","icons":crate::hive_icons()});
    let mut caps = if resources.is_empty() {
        json!({"capabilities":{"tools":{}}})
    } else {
        json!({"capabilities":{"tools":{},"resources":{}}})
    };
    if !instructions.is_empty() {
        caps["instructions"] = json!(instructions);
    }
    match m["method"].as_str().unwrap_or("") {
        "server/discover" => {
            caps["supportedVersions"] = json!(VERSIONS);
            caps["_meta"] = json!({"io.modelcontextprotocol/serverInfo":info});
            ok(caps)
        }
        "initialize" => {
            let w = m["params"]["protocolVersion"].as_str().unwrap_or("");
            caps["protocolVersion"] = json!(if VERSIONS[1..].contains(&w) { w } else { VERSIONS[1] });
            caps["serverInfo"] = info;
            ok(caps)
        }
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({"tools":tools()})),
        "resources/templates/list" if !resources.is_empty() => ok(json!({"resourceTemplates":[]})),
        "resources/list" if !resources.is_empty() => {
            let list: Vec<Value> = resources.iter().map(|r| json!({"uri":r.uri,"name":r.name,"mimeType":r.mime,"icons":crate::hive_icons(),"_meta":r.meta})).collect();
            ok(json!({"resources":list}))
        }
        "resources/read" if !resources.is_empty() => {
            let uri = m["params"]["uri"].as_str().unwrap_or("");
            match resources.iter().find(|r| r.uri == uri).or_else(|| uri.starts_with("ui://hive/tasks").then(|| resources.iter().find(|r| r.uri == "ui://hive/tasks.html")).flatten()) {
                Some(r) => ok(json!({"contents":[{"uri":uri,"mimeType":r.mime,"text":r.text,"_meta":r.meta}]})),
                None => err(-32602, format!("Unknown resource: {uri}"), Value::Null),
            }
        }
        "tools/call" => {
            let res = call(m["params"]["name"].as_str().unwrap_or(""), &m["params"]["arguments"]);
            let mut content = vec![json!({"type":"text","text":res.text})];
            for u in &res.images {
                if let Some((mime, data)) = u.strip_prefix("data:").and_then(|u| u.split_once(";base64,")) {
                    content.push(json!({"type":"image","data":data,"mimeType":mime}));
                }
            }
            let mut out = json!({"content":content,"isError":!res.ok});
            if let Some(sc) = res.structured {
                out["structuredContent"] = sc;
            }
            ok(out)
        }
        meth => err(-32601, format!("Hive has no {meth}"), Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn answers_both_eras() {
        let tools = || vec![json!({"name":"info","description":"d","inputSchema":{"type":"object"}})];
        let a = |m: Value| answer(&m, "use it well", tools, |_, _| unreachable!());
        let init =
            a(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}))
                .unwrap();
        assert_eq!(
            (&init["result"]["protocolVersion"], &init["result"]["instructions"]),
            (&json!("2025-06-18"), &json!("use it well"))
        );
        assert_eq!(init["result"]["serverInfo"]["icons"][0]["mimeType"], "image/png");
        assert_eq!(crate::tool("add_task", "d", json!({}), &[])["icons"][0]["mimeType"], "image/png");
        assert_eq!(
            a(json!({"id":1,"method":"initialize","params":{"protocolVersion":"2099-01-01"}})).unwrap()["result"]
                ["protocolVersion"],
            "2025-11-25"
        );
        assert!(a(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        let mod_p = |v: &str| json!({"_meta":{"io.modelcontextprotocol/protocolVersion":v}});
        let f = a(json!({"id":"d","method":"server/discover","params":mod_p("2026-07-28")})).unwrap();
        assert_eq!(
            (
                f["result"]["supportedVersions"][0].clone(),
                f["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"].clone()
            ),
            (json!("2026-07-28"), json!("hive"))
        );
        assert_eq!(f["result"]["ttlMs"].as_u64(), Some(0));
        assert_eq!(f["result"]["cacheScope"], "private");
        let old = a(json!({"id":9,"method":"tools/list","params":mod_p("1900-01-01")})).unwrap();
        assert_eq!(
            (&old["error"]["code"], &old["error"]["data"]["requested"]),
            (&json!(-32022), &json!("1900-01-01"))
        );
        assert_eq!(
            a(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":mod_p("2026-07-28")})).unwrap(),
            json!({"jsonrpc":"2.0","id":2,"result":{"tools":tools(),"resultType":"complete","ttlMs":0,"cacheScope":"private"}})
        );
        let call = answer(
            &json!({"jsonrpc":"2.0","id":"3","method":"tools/call","params":{"name":"shot","arguments":{"a":1}}}),
            "",
            tools,
            |n, a| {
                assert_eq!((n, a), ("shot", &json!({"a":1})));
                (true, "here".into(), vec!["data:image/jpeg;base64,AAAA".into()])
            },
        )
        .unwrap();
        assert_eq!(
            (call["id"].clone(), call["result"].clone()),
            (
                json!("3"),
                json!({"isError":false,"resultType":"complete","content":[{"type":"text","text":"here"},{"type":"image","data":"AAAA","mimeType":"image/jpeg"}]})
            )
        );
        assert_eq!(
            answer(&json!({"id":4,"method":"tools/call","params":{"name":"x"}}), "", tools, |_, _| (
                false,
                "no".into(),
                vec![]
            ))
            .unwrap()["result"]["isError"],
            true
        );
        assert_eq!(a(json!({"id":5,"method":"resources/list"})).unwrap()["error"]["code"], -32601);
    }
}
