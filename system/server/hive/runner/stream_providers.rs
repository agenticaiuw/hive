use super::stream::{file_change_summary, subagent_status, text_of, Ev, StreamParser};
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

impl StreamParser {
    pub(super) fn parse_codex_item(&mut self, it: &Value, is_done: bool, out: &mut Vec<Ev>) {
        match it["type"].as_str().unwrap_or("") {
            "agent_message" | "agentMessage" if is_done => {
                let t = text_of(&it["text"]);
                if !t.is_empty() {
                    out.push(Ev::Text(t));
                }
            }
            "reasoning" if is_done => {
                let mut t = text_of(&it["text"]);
                if t.trim().is_empty() {
                    t = text_of(&it["summary"]);
                }
                if !t.trim().is_empty() {
                    out.push(Ev::Log("thinking", t));
                }
            }
            "command_execution" | "commandExecution" if is_done => {
                let failed = it["exit_code"].as_i64().or(it["exitCode"].as_i64()).is_some_and(|c| c != 0)
                    || s(&it["status"]) == "failed";
                let agg = {
                    let a = s(&it["aggregated_output"]);
                    if a.is_empty() { s(&it["aggregatedOutput"]) } else { a }
                };
                out.push(Ev::Command {
                    text: format!("$ {}\n{}", s(&it["command"]), short(&agg, 3000)),
                    failed,
                });
            }
            "file_change" | "fileChange" if is_done => {
                let summary = file_change_summary(it);
                let p = it["changes"].as_array().and_then(|c| c.first()).map(|c| s(&c["path"])).filter(|x| !x.is_empty()).unwrap_or_else(|| hive_protocol::edit_diff::extract_edit_path(it));
                let (d, a, r) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&p, it, false, "");
                let has_rich = !d.is_empty() || a > 0 || r > 0 || it["changes"].as_array().is_some_and(|arr| arr.iter().any(|c| !s(&c["diff"]).is_empty() || !s(&c["patch"]).is_empty() || c["added"].as_u64().is_some() || c["removed"].as_u64().is_some()));
                if has_rich {
                    out.push(Ev::Log("files", json!({"path": p, "file_path": p, "kind": "edit", "label": summary, "added": a, "removed": r, "diff": d, "changes": it["changes"]}).to_string()));
                } else if !summary.is_empty() {
                    out.push(Ev::Log("files", summary));
                }
            }
            "collab_agent_tool_call" | "collabToolCall" | "collab_tool_call" => {
                let (tool, prompt, iid) = (s(&it["tool"]), short(s(&it["prompt"]).trim(), 320), s(&it["id"]));
                let mut label = |tid: &str, nick: &str| {
                    let cur = self.subagents.entry(tid.into()).or_insert_with(|| {
                        let p = prompt.lines().next().unwrap_or("").trim();
                        if !nick.is_empty() { nick.into() } else if !p.is_empty() { short(p, 72) } else { format!("Subagent {}", short(tid, 12)) }
                    });
                    if !nick.is_empty() && cur.starts_with("Subagent ") { *cur = nick.into(); }
                    cur.clone()
                };
                if let Some(states) = it["agents_states"].as_object().or_else(|| it["agentsStates"].as_object()).filter(|m| !m.is_empty()) {
                    for (tid, st) in states {
                        let nick = ["nickname", "agent_nickname", "name"].iter().map(|k| s(&st[*k])).find(|v| !v.is_empty()).unwrap_or_default();
                        let name = label(tid, &nick);
                        let msg = s(&st["message"]).trim().to_string();
                        out.push(Ev::Log("subagent", json!({"id":tid,"tool":tool,"name":name,"status":subagent_status(&s(&st["status"])),"prompt":prompt,"summary":short(&msg, 360)}).to_string()));
                    }
                } else if !(it["receiver_thread_ids"].as_array().or_else(|| it["receiverThreadIds"].as_array()).is_none_or(|a| a.is_empty()) && (tool == "wait" || iid.starts_with("item_"))) {
                    let ids: Vec<String> = it["receiver_thread_ids"].as_array().or_else(|| it["receiverThreadIds"].as_array()).into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
                    let st = if tool == "close_agent" { "done" } else if is_done && !matches!(tool.as_str(), "spawn_agent" | "send_input" | "send_message") { subagent_status(&s(&it["status"])) } else { "working" };
                    let nick = ["nickname", "agent_nickname", "receiver_agent_nickname"].iter().map(|k| s(&it[*k])).find(|v| !v.is_empty()).unwrap_or_default();
                    for tid in if ids.is_empty() { vec![if iid.is_empty() { "subagent".into() } else { iid }] } else { ids } {
                        out.push(Ev::Log("subagent", json!({"id":tid,"tool":tool,"name":label(&tid, &nick),"status":st,"prompt":prompt,"summary":""}).to_string()));
                    }
                }
            }
            "sub_agent_activity" | "subAgentActivity" => {
                let tid = ["thread_id", "threadId", "agent_id", "agentId", "id"].iter().map(|k| s(&it[*k])).find(|v| !v.is_empty()).unwrap_or_else(|| "subagent".into());
                let summary = ["summary", "message", "text", "activity", "output_preview"].iter().map(|k| s(&it[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                let name = self.subagents.get(&tid).cloned().unwrap_or_else(|| { let t = s(&it["task_name"]); if !t.is_empty() { short(&t, 72) } else { format!("Subagent {}", short(&tid, 12)) } });
                out.push(Ev::Log("subagent", json!({"id":tid,"tool":"activity","name":name,"status":subagent_status(&s(&it["status"])),"summary":short(summary.trim(), 360)}).to_string()));
            }
            "function_call" | "custom_tool_call" | "mcp_tool_call" if is_done => {
                let raw_name = ["name", "tool"].iter().map(|k| s(&it[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                let low = raw_name.trim().to_ascii_lowercase();
                let leaf_a = low.rsplit([':', '/', '.']).next().unwrap_or(&low);
                let tool = leaf_a.rsplit("__").next().unwrap_or(leaf_a);
                let raw_args = if !it["arguments"].is_null() { &it["arguments"] } else if !it["args"].is_null() { &it["args"] } else { &it["input"] };
                let args = hive_protocol::edit_diff::decode_json_args(raw_args);
                let failed = it["exit_code"].as_i64().or(it["exitCode"].as_i64()).is_some_and(|c| c != 0)
                    || s(&it["status"]) == "failed"
                    || it["result"]["isError"] == true
                    || it["error"].is_object()
                    || (!it["error"].is_null() && !s(&it["error"]).trim().is_empty());
                let out_txt = [
                    text_of(&it["output"]), text_of(&it["result"]["content"]), text_of(&it["result"]["output"]),
                    text_of(&it["result"]["text"]), it["result"].as_str().map(String::from).unwrap_or_default(),
                    s(&it["aggregated_output"]), s(&it["aggregatedOutput"]), s(&it["error"]["message"]),
                ].into_iter().find(|v| !v.trim().is_empty()).unwrap_or_default();
                if matches!(tool, "exec_command" | "shell" | "vm_shell" | "mac_shell" | "windows_shell") {
                    let cmd = ["cmd", "command", "CommandLine", "script"].iter().find_map(|k| match &args[*k] {
                        Value::String(x) if !x.trim().is_empty() => Some(x.clone()),
                        Value::Array(a) => {
                            let parts: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                            (!parts.is_empty()).then(|| parts.join(" "))
                        }
                        _ => None,
                    }).or_else(|| it["command"].as_str().filter(|x| !x.trim().is_empty()).map(String::from))
                        .or_else(|| it["input"].as_str().filter(|x| !x.trim().is_empty()).map(String::from))
                        .unwrap_or_default();
                    if !cmd.trim().is_empty() {
                        let text = if out_txt.trim().is_empty() { format!("$ {cmd}") } else { format!("$ {cmd}\n{}", short(&out_txt, 3000)) };
                        out.push(Ev::Command { text, failed });
                    }
                } else if hive_protocol::edit_diff::is_edit_tool(tool) {
                    let mut p = hive_protocol::edit_diff::extract_edit_path(&args);
                    if p.is_empty() { p = hive_protocol::edit_diff::extract_edit_path(it); }
                    let kind = if tool.starts_with("write") || tool.ends_with("_put_file") || tool == "create_file" { "create" } else { "edit" };
                    let (mut d, mut a, mut r) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&p, &args, kind == "create", &out_txt);
                    if d.is_empty() || (a == 0 && r == 0) {
                        let (fd, fa, fr) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&p, it, kind == "create", &out_txt);
                        if d.is_empty() && !fd.is_empty() { d = fd; }
                        if a == 0 && r == 0 && (fa > 0 || fr > 0) { a = fa; r = fr; }
                    }
                    if !p.is_empty() || !d.is_empty() || a > 0 || r > 0 {
                        out.push(Ev::Log("files", json!({"path": p, "file_path": p, "kind": kind, "added": a, "removed": r, "diff": d, "tool": raw_name}).to_string()));
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn parse_claude_message(&mut self, m: &Value, out: &mut Vec<Ev>) {
        match m["type"].as_str().unwrap_or("") {
            "assistant" if m["parent_tool_use_id"].is_null() => {
                for b in m["message"]["content"].as_array().into_iter().flatten() {
                    let i = &b["input"];
                    match (b["type"].as_str().unwrap_or(""), b["name"].as_str().unwrap_or("")) {
                        ("text", _) => {
                            let t = text_of(&b["text"]);
                            if !t.trim().is_empty() {
                                out.push(Ev::Text(t));
                            }
                        }
                        ("thinking", _) => {
                            let t = text_of(&b["thinking"]);
                            if !t.trim().is_empty() {
                                out.push(Ev::Log("thinking", t));
                            }
                        }
                        ("tool_use", "Bash") => {
                            self.bash.insert(text_of(&b["id"]), text_of(&i["command"]));
                        }
                        ("tool_use", "Edit" | "Write" | "MultiEdit" | "NotebookEdit") => {
                            let path = ["file_path", "notebook_path", "path", "Path"].iter().map(|k| text_of(&i[*k])).find(|v| !v.is_empty()).unwrap_or_default();
                            let kind = if b["name"] == "Write" { "create" } else { "edit" };
                            let (diff, add, rem) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&path, i, kind == "create", "");
                            out.push(Ev::Log("files", json!({"path": path, "file_path": path, "kind": kind, "added": add, "removed": rem, "diff": diff}).to_string()));
                        }
                        ("tool_use", "Read" | "Grep" | "Glob") => {
                            let target = ["file_path", "pattern", "path"].iter().map(|k| s(&i[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                            let mut a = serde_json::Map::new();
                            if !target.is_empty() { a.insert("path".into(), json!(short(&target, 160))); }
                            out.push(Ev::Log("tool-item", json!({"id": text_of(&b["id"]), "tool": s(&b["name"]).to_ascii_lowercase(), "arguments": Value::Object(a), "status": "completed"}).to_string()));
                        }
                        ("tool_use", "WebSearch") => out.push(Ev::Log("search", text_of(&i["query"]))),
                        ("tool_use", "Agent" | "Task") => {
                            let sid = text_of(&b["id"]);
                            let desc = text_of(&i["description"]);
                            let prompt = short(text_of(&i["prompt"]).trim(), 320);
                            let name = if !desc.trim().is_empty() { short(desc.trim(), 72) } else if !prompt.is_empty() { short(prompt.lines().next().unwrap_or(&prompt), 72) } else { "Subagent".into() };
                            if !sid.is_empty() { self.subagents.insert(sid.clone(), name.clone()); }
                            out.push(Ev::Log("subagent", json!({"id":sid,"tool":"spawn_agent","name":name,"status":"working","prompt":prompt,"summary":text_of(&i["subagent_type"])}).to_string()));
                        }
                        _ => {}
                    }
                }
            }
            "assistant" => {
                let pid = s(&m["parent_tool_use_id"]);
                if !pid.is_empty() {
                    let name = self.subagents.get(&pid).cloned().unwrap_or_else(|| format!("Subagent {}", short(&pid, 12)));
                    for b in m["message"]["content"].as_array().into_iter().flatten() {
                        let summary = match b["type"].as_str().unwrap_or("") {
                            "text" => short(text_of(&b["text"]).trim(), 320),
                            "tool_use" => format!("Running {}", s(&b["name"])),
                            _ => String::new(),
                        };
                        if !summary.is_empty() {
                            out.push(Ev::Log("subagent", json!({"id":pid,"tool":"activity","name":name,"status":"working","summary":summary}).to_string()));
                        }
                    }
                }
            }
            "user" if m["parent_tool_use_id"].is_null() => {
                for b in m["message"]["content"].as_array().into_iter().flatten() {
                    if b["type"] == "tool_result" {
                        let tuid = text_of(&b["tool_use_id"]);
                        if let Some(cmd) = self.bash.remove(&tuid) {
                            out.push(Ev::Command {
                                text: format!("$ {cmd}\n{}", short(&text_of(&b["content"]), 3000)),
                                failed: b["is_error"] == true,
                            });
                        } else if let Some(name) = self.subagents.get(&tuid).cloned() {
                            let status = if b["is_error"] == true { "error" } else { "done" };
                            out.push(Ev::Log("subagent", json!({"id":tuid,"tool":"result","name":name,"status":status,"summary":short(text_of(&b["content"]).trim(), 360)}).to_string()));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
