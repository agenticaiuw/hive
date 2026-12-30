use super::deploy::is_production_deploy_shell_in;
use super::shell::is_hive_restart_shell;
use super::shell_parse::{has_word, is_readonly_inspect_seg, seg_head, shell_segments};
use std::collections::HashSet;

pub fn classify_ui_publish_action(label: &str, role: &str, context: &str) -> Option<String> {
    let clean = label.split_whitespace().collect::<Vec<_>>().join(" ");
    let low = clean.to_ascii_lowercase();
    if low.is_empty() || low.len() > 80 {
        return None;
    }
    let role_low = role.trim().to_ascii_lowercase();
    if matches!(role_low.as_str(), "tab" | "menuitemradio" | "checkbox" | "radio" | "switch" | "combobox" | "option" | "treeitem") {
        return None;
    }
    const IGNORE_EXACT: &[&str] = &[
        "published", "draft", "drafts", "save", "save draft", "save as draft", "saved",
        "sent", "posts", "messages", "inbox", "next", "back", "continue", "cancel",
        "close", "done", "ok", "preview", "edit", "settings", "search", "filter",
        "download", "upload", "reload", "refresh", "send feedback", "publish settings",
        "publish date", "publish options", "post settings",
    ];
    if IGNORE_EXACT.contains(&low.as_str())
        || low.starts_with("save draft")
        || low.starts_with("save as draft")
        || low.contains("send feedback")
        || low.contains("resend code")
        || low.contains("send code")
        || low.contains("send verification")
    {
        return None;
    }
    let is_link = matches!(role_low.as_str(), "a" | "link");
    let matched_action: Option<&str> = if matches!(
        low.as_str(),
        "publish" | "publish now" | "publish all" | "publish episode" | "publish post" | "publish article"
            | "publish video" | "publish changes" | "publish site" | "publish release"
            | "publish & notify" | "schedule & publish" | "go live"
    ) || (!is_link && low.starts_with("publish ") && !low.contains("setting") && !low.contains("date") && !low.contains("filter")) {
        Some("Publish")
    } else if !is_link && (matches!(
        low.as_str(),
        "post" | "post now" | "post all" | "post reply" | "post comment" | "post update" | "tweet" | "repost"
            | "send announcement" | "send" | "send now" | "send all" | "send to all" | "send to everyone"
            | "send to members" | "send email" | "send message" | "send newsletter" | "send broadcast"
            | "send campaign" | "send blast" | "send reply" | "send invite" | "reply all" | "broadcast"
            | "notify all" | "notify everyone" | "notify members" | "confirm & send" | "confirm and send"
            | "send & notify" | "send message to all" | "email everyone" | "email all" | "email members"
            | "email club" | "email subscribers" | "announce" | "announce event" | "announce to all"
            | "announce to everyone"
    ) || ((low.starts_with("send ") || low.starts_with("post ") || low.starts_with("email ") || low.starts_with("announce "))
        && !low.contains("setting") && !low.contains("option") && !low.contains("history")
        && !low.contains("draft") && !low.contains("preview") && !low.contains("filter")
        && !low.contains("test") && !low.contains("template") && !low.contains("address")
        && !low.contains("preference") && !low.contains("inbox"))) {
        Some("Send or post")
    } else if matches!(
        low.as_str(),
        "place order" | "pay now" | "complete purchase" | "confirm purchase" | "confirm & pay" | "buy now"
    ) {
        Some("Complete purchase")
    } else if matches!(
        low.as_str(),
        "delete permanently" | "delete account" | "delete episode" | "delete channel"
            | "delete repository" | "remove permanently" | "unpublish"
    ) {
        Some("Delete or unpublish")
    } else {
        None
    };
    let verb = matched_action?;
    Some(crate::rules::outbound::title_for_ui_action(verb, &clean, context))
}

pub fn classify_browser_js_publish(code: &str, context: &str) -> Option<String> {
    let low = code.to_ascii_lowercase();
    let outbound_endpoint = [
        "publishepisode", "/publish", "publish_episode", "/announce", "?/announce", "/announcement",
        "/send-announcement", "/newsletter", "/broadcast", "/mail/send", "/emails", "?/send",
        "?/notify", "?/email", "?/publish", "?/broadcast", "?/blast",
        "sendmessage", "createtweet", "posttweet", "sendemail", "submitorder",
        "resend.com", "sendgrid.com", "mailgun.net", "postmarkapp.com",
        "discord.com/api/webhooks", "slack.com/api/chat.postmessage",
    ].iter().any(|k| low.contains(k));
    let has_mutation_verb = [
        "'post'", "\"post\"", "`post`", "'put'", "\"put\"", "`put`", "'delete'", "\"delete\"", "`delete`",
        "axios.post", "sendbeacon(", ".submit(", ".requestsubmit(",
    ].iter().any(|k| low.contains(k));
    let has_mutation_fetch = (low.contains("fetch(") || low.contains("fetch (") || low.contains("xmlhttprequest")
        || low.contains("axios.post") || low.contains("sendbeacon(") || low.contains(".submit(") || low.contains(".requestsubmit("))
        && has_mutation_verb
        && outbound_endpoint;
    let has_publish_click = low.contains(".click()")
        && [
            "'publish'", "\"publish\"", "'publish now'", "\"publish now\"", "'post all'", "\"post all\"",
            "'send'", "\"send\"", "'send now'", "\"send now\"", "'send email'", "\"send email\"",
            "'send announcement'", "\"send announcement\"", "'send newsletter'", "\"send newsletter\"",
            "'send to all'", "\"send to all\"", "'broadcast'", "\"broadcast\"", "'notify all'", "\"notify all\"",
            "'announce'", "\"announce\"", "'confirm & send'", "\"confirm & send\"",
            "'email everyone'", "\"email everyone\"", "'email all'", "\"email all\"",
        ]
            .iter()
            .any(|k| low.contains(k));
    if has_mutation_fetch || has_publish_click {
        return Some(crate::rules::outbound::title_for_js_action(code, context));
    }
    None
}

// One-way-door shell gate (production deploys, paid cloud VM provisioning, app restarts, outbound sends).
pub fn is_one_way_shell_in(cmd: &str, cwd: Option<&str>) -> Option<&'static str> {
    if let Some(why) = is_production_deploy_shell_in(cmd, cwd) { return Some(why); }
    if let Some(why) = is_hive_restart_shell(cmd) {
        return Some(why);
    }
    const OUTBOUND_ENDPOINTS: &[&str] = &[
        "smtp://", "smtps://", "api.resend.com/emails", "api.sendgrid.com/v3/mail/send",
        "api.mailgun.net/", "api.postmarkapp.com/email", "gmail.googleapis.com/gmail/v1/users/me/messages/send",
        "slack.com/api/chat.postmessage", "discord.com/api/webhooks/", "?/announce",
        "/send-announcement", "/api/announce", "/api/broadcast", "/api/announcements",
        "/announce", "/newsletter/send",
    ];
    let mut temp_vars = HashSet::new();
    for seg in shell_segments(cmd) {
        let Some((head_low, rest)) = seg_head(&seg, &mut temp_vars) else { continue };
        let base = head_low.trim_start_matches('(').rsplit('/').next().unwrap_or(head_low.as_str());
        if is_readonly_inspect_seg(base, rest) { continue; }
        let seg_norm = std::iter::once(head_low.as_str())
            .chain(rest.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let is_runner = matches!(base, "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" | "python" | "python3" | "node" | "bun" | "deno" | "perl" | "ruby" | "xargs")
            || base.starts_with("python3.");
        if (matches!(base, "oci" | "aws" | "gcloud") || is_runner)
            && ["oci compute instance launch", "aws ec2 run-instances", "gcloud compute instances create"].iter().any(|k| seg_norm.contains(k))
        {
            return Some("paid cloud VM creation (requires explicit owner approval)");
        }
        if (matches!(base, "cp" | "mv" | "ditto" | "rsync") || is_runner)
            && seg_norm.contains("/applications/hive.app")
            && ["cp ", "mv ", "ditto ", "rsync "].iter().any(|k| seg_norm.contains(k))
            && !seg_norm.contains("package.sh mac-install")
        {
            return Some("raw overwrite of /Applications/Hive.app (use `sh automation/desktop/package.sh mac-install` so notarization & Safari extension stay intact)");
        }
        let osa_send = (base == "osascript" || (is_runner && seg_norm.contains("osascript")))
            && (seg_norm.contains("messages") || seg_norm.contains("mail"))
            && (has_word(&seg_norm, "send") || seg_norm.contains("make new outgoing message"));
        let is_http_call = matches!(base, "curl" | "wget" | "http")
            || (is_runner && ["curl ", "wget ", "http ", "fetch(", "fetch (", "urllib", "requests."].iter().any(|k| seg_norm.contains(k)));
        let api_send = is_http_call && OUTBOUND_ENDPOINTS.iter().any(|h| seg_norm.contains(h));
        let mailer_send = matches!(base, "sendmail" | "msmtp" | "mailx")
            || (is_runner && (has_word(&seg_norm, "sendmail") || has_word(&seg_norm, "msmtp") || has_word(&seg_norm, "mailx")));
        if osa_send || api_send || mailer_send {
            return Some("outbound email/message send (requires explicit owner approval; never send any email or message as the owner without approval)");
        }
    }
    None
}

pub fn is_one_way_shell(cmd: &str) -> Option<&'static str> { is_one_way_shell_in(cmd, None) }
