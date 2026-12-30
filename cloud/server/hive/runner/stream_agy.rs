use super::stream::{subagent_status, text_of, usage_obj, Ev, StreamParser};
use crate::hive::ended;
use hive_protocol::{short, str_val as s};
use serde_json::{json, Value};

impl StreamParser {
    pub(super) fn parse_agy_event(&mut self, m: &Value, out: &mut Vec<Ev>) {
        match m["event"].as_str().unwrap_or("") {
            "init" => self.session(m["conversation_id"].as_str(), out),
            "step_update" => {
                let su = &m["step_update"];
                let state = s(&su["state"]);
                let stype_raw = s(&su["step_type"]);
                let stype = stype_raw.to_ascii_lowercase();
                let tinfo = if su["tool_info"].is_object() { &su["tool_info"] } else { &Value::Null };
                let tname = ["tool_name", "tool", "name"].iter().map(|k| s(&su[*k]))
                    .chain(["name", "tool_name"].iter().map(|k| s(&tinfo[*k])))
                    .find(|v| !v.is_empty()).unwrap_or_default();
                let raw_args = if !tinfo["parameters"].is_null() { &tinfo["parameters"] }
                    else if !tinfo["arguments"].is_null() { &tinfo["arguments"] }
                    else if !su["arguments"].is_null() { &su["arguments"] }
                    else if !su["args"].is_null() { &su["args"] }
                    else { su };
                let decoded_args = hive_protocol::edit_diff::decode_json_args(raw_args);
                let args = if decoded_args.is_object() { &decoded_args } else { su };
                let res = if tinfo.is_object() { tinfo }
                    else if su["result"].is_object() { &su["result"] }
                    else { su };
                let is_agy_sub = matches!(stype.as_str(), "invoke_subagent" | "subagent" | "sub_agent" | "send_message")
                    || matches!(tname.as_str(), "invoke_subagent" | "send_message" | "manage_subagents");
                if is_agy_sub {
                    let parent_id = self.session.trim();
                    let res_text = ["output", "response", "text", "content"].iter().map(|k| text_of(&res[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                    let parsed_cid = serde_json::from_str::<Value>(&res_text).ok().and_then(|v| {
                        ["conversationId", "conversation_id", "subagent_conversation_id"].iter().map(|k| s(&v[*k])).find(|x| !x.is_empty() && x != parent_id)
                    }).unwrap_or_default();
                    let cid = ["subagent_conversation_id", "conversationId", "conversation_id", "recipient", "Recipient", "id"]
                        .iter().map(|k| s(&res[*k])).chain(["Recipient", "recipient", "conversationId", "conversation_id"].iter().map(|k| s(&args[*k])))
                        .chain(std::iter::once(parsed_cid))
                        .find(|v| !v.trim().is_empty() && v.trim() != parent_id)
                        .unwrap_or_default();
                    if !cid.is_empty() {
                        let role = ["Role", "role", "TypeName", "type_name", "name"].iter().map(|k| s(&args[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                        let prompt = short(["Prompt", "prompt", "Message", "message"].iter().map(|k| s(&args[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default().trim(), 320);
                        let name = self.subagents.entry(cid.clone()).or_insert_with(|| {
                            if !role.is_empty() { short(&role, 72) }
                            else if !prompt.is_empty() { short(prompt.lines().next().unwrap_or(&prompt), 72) }
                            else { format!("Subagent {}", short(&cid, 10)) }
                        }).clone();
                        let st = if state == "DONE" { subagent_status(&s(&res["status"])) } else { "working" };
                        let sum = ["summary", "output", "response", "text", "message"].iter().map(|k| text_of(&res[*k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                        out.push(Ev::Log("subagent", json!({"id":cid,"tool":if tname.is_empty() { stype_raw } else { tname },"name":name,"status":st,"prompt":prompt,"summary":short(sum.trim(), 360)}).to_string()));
                    }
                } else if !matches!(state.as_str(), "DONE" | "ERROR") {
                    let tool_key = if !tname.is_empty() { tname.as_str() } else { stype_raw.as_str() };
                    if tool_key == "run_command" {
                        let cmd = ["CommandLine", "command", "toolSummary"].iter().map(|k| s(&args[*k])).chain(["command", "CommandLine", "summary", "title"].iter().map(|k| s(&su[*k]))).find(|v| !v.trim().is_empty()).unwrap_or_default();
                        if !cmd.is_empty() {
                            let cmd_key = short(&cmd, 600);
                            let explicit = ["step_id", "id", "call_id"].iter().map(|k| s(&su[*k])).chain(["id", "call_id"].iter().map(|k| s(&tinfo[*k]))).find(|v| !v.is_empty()).or_else(|| su["step_index"].as_i64().map(|n| format!("run_command-{n}")));
                            let step_id = if let Some(id) = explicit { id } else if let Some(existing) = self.started_cmds.get(&cmd_key) { existing.clone() } else { self.step_seq += 1; let id = format!("run_command-{}", self.step_seq); self.started_cmds.insert(cmd_key.clone(), id.clone()); id };
                            if self.started_steps.insert(step_id.clone()) {
                                out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":"run_command","arguments":{"command":cmd_key},"status":"inProgress"}).to_string()));
                            }
                        }
                    }
                } else {
                    let tool_key = if !tname.is_empty() { tname.as_str() } else { stype_raw.as_str() };
                    let cmd_hint = if tool_key == "run_command" { ["CommandLine", "command", "toolSummary"].iter().map(|k| s(&args[*k])).chain(["command", "CommandLine", "summary", "title"].iter().map(|k| s(&su[*k]))).find(|v| !v.trim().is_empty()).unwrap_or_default() } else { String::new() };
                    let cmd_key = if cmd_hint.is_empty() { String::new() } else { short(&cmd_hint, 600) };
                    let explicit = ["step_id", "id", "call_id"].iter().map(|k| s(&su[*k])).chain(["id", "call_id"].iter().map(|k| s(&tinfo[*k]))).find(|v| !v.is_empty()).or_else(|| su["step_index"].as_i64().map(|n| format!("{tool_key}-{n}")));
                    let step_id = explicit.or_else(|| (!cmd_key.is_empty()).then(|| self.started_cmds.remove(&cmd_key)).flatten()).unwrap_or_else(|| { self.step_seq += 1; format!("{tool_key}-{}", self.step_seq) });
                    self.started_steps.remove(&step_id);
                    let is_err = state == "ERROR" || su["exit_code"].as_i64().is_some_and(|c| c != 0) || res["error"].is_object();
                    let raw_out = ["output", "stdout", "result", "text"].iter().map(|k| text_of(&res[*k])).chain(std::iter::once(s(&res["error"]["message"]))).find(|v| !v.trim().is_empty()).unwrap_or_default();
                    match tool_key {
                        "run_command" => {
                            let is_bg = raw_out.contains("Tool is running as a background task");
                            let cmd_args = if !cmd_key.is_empty() { json!({"command":cmd_key}) } else { args.clone() };
                            let st = if is_err { "failed" } else if is_bg { "inProgress" } else { "completed" };
                            out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":"run_command","arguments":cmd_args,"output":short(&raw_out, if is_bg { 2000 } else { 6000 }),"status":st}).to_string()));
                        }
                        tk if hive_protocol::edit_diff::is_edit_tool(tk) => {
                            let path = ["Path", "path", "TargetFile", "AbsolutePath", "file_path", "notebook_path"].iter().map(|k| s(&args[*k])).chain(["path", "Path", "TargetFile", "AbsolutePath", "summary", "title"].iter().map(|k| s(&su[*k]))).find(|v| !v.trim().is_empty()).unwrap_or_else(|| { let p = hive_protocol::edit_diff::extract_edit_path(args); if !p.is_empty() { p } else { hive_protocol::edit_diff::extract_edit_path(su) } });
                            let low_tk = tk.to_ascii_lowercase();
                            let kind = if low_tk.starts_with("write") || low_tk.ends_with("_put_file") || low_tk == "create_file" { "create" } else { "edit" };
                            let (mut diff, mut add, mut rem) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&path, args, kind == "create", &raw_out);
                            if diff.is_empty() || (add == 0 && rem == 0) {
                                for fb in [res, su] {
                                    let (fd, fa, fr) = hive_protocol::edit_diff::extract_edit_diff_and_counts(&path, fb, kind == "create", &raw_out);
                                    if diff.is_empty() && !fd.is_empty() { diff = fd; }
                                    if add == 0 && rem == 0 && (fa > 0 || fr > 0) { add = fa; rem = fr; }
                                }
                            }
                            if !path.is_empty() { out.push(Ev::Log("files", json!({"path": path, "file_path": path, "kind": kind, "added": add, "removed": rem, "diff": diff, "output": short(&raw_out, 2000)}).to_string())); }
                            else { out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":tk,"arguments":{"added":add,"removed":rem,"diff":diff},"added":add,"removed":rem,"diff":diff,"output":short(&raw_out, 2000),"status":if is_err { "failed" } else { "completed" }}).to_string())); }
                        }
                        "read_file" | "view_file" | "search_web" | "grep_search" | "find_by_name" | "list_dir" => {
                            let target = ["Path", "path", "file_path", "query", "Query", "Pattern", "SearchPath", "DirectoryPath", "summary", "title"].iter().map(|k| s(&args[*k])).chain(["path", "query", "summary", "title"].iter().map(|k| s(&su[*k]))).find(|v| !v.trim().is_empty()).unwrap_or_default();
                            let mut arg_obj = serde_json::Map::new();
                            if !target.is_empty() { arg_obj.insert("path".into(), json!(short(&target, 240))); }
                            if let Some(sl) = args["StartLine"].as_i64() { arg_obj.insert("start_line".into(), json!(sl)); }
                            if let Some(el) = args["EndLine"].as_i64() { arg_obj.insert("end_line".into(), json!(el)); }
                            out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":tool_key,"arguments":Value::Object(arg_obj),"output":short(&raw_out, 6000),"status":if is_err { "failed" } else { "completed" }}).to_string()));
                        }
                        "thinking" | "thought" => {
                            let t = ["thinking", "thought", "text", "message"].into_iter().map(|k| text_of(&su[k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                            if !t.is_empty() { out.push(Ev::Log("thinking", t)); }
                        }
                        _ => {
                            let thought = ["thinking", "thought"].into_iter().map(|k| text_of(&su[k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                            if !thought.is_empty() { out.push(Ev::Log("thinking", thought)); }
                            if stype == "tool" && !tname.is_empty() && !matches!(tname.as_str(), "call_mcp_tool" | "finish" | "update_steps" | "update_focus") {
                                out.push(Ev::Log("tool-item", json!({"id":step_id,"tool":tname,"arguments":args,"output":short(&raw_out, 6000),"status":if is_err { "failed" } else { "completed" }}).to_string()));
                            } else if !stype.contains("tool") && !stype.contains("command") && !stype.contains("file") {
                                let resp = ["response", "assistant_response", "message", "text"].into_iter().map(|k| text_of(&su[k])).find(|v| !v.trim().is_empty()).unwrap_or_default();
                                if !resp.is_empty() && ended(&resp).is_none() { out.push(Ev::Text(resp)); }
                            }
                        }
                    }
                }
            }
            "result" => {
                let r = &m["result"];
                if self.session.is_empty() {
                    self.session(r["conversation_id"].as_str(), out);
                }
                if !self.session.is_empty() {
                    if let Some(u) = usage_obj(&r["usage"]) {
                        out.push(Ev::Usage(self.session.clone(), u));
                    }
                }
                let st = s(&r["status"]);
                if !st.is_empty() && st != "SUCCESS" {
                    let err = s(&r["error"]);
                    out.push(Ev::Error(if err.is_empty() { st } else { err }));
                } else {
                    let resp = text_of(&r["response"]);
                    if !resp.trim().is_empty() && ended(&resp).is_none() { out.push(Ev::Text(resp)); }
                    if r["structured_output"].is_object() { out.push(Ev::Text(r["structured_output"].to_string())); }
                    else if !text_of(&r["response"]).trim().is_empty() && ended(&text_of(&r["response"])).is_some() { out.push(Ev::Text(text_of(&r["response"]))); }
                }
            }
            _ => {}
        }
    }
}
