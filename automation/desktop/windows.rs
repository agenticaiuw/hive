//! Windows screen, SendInput mouse/keyboard, and UI Automation reader/actuator.
use crate::common::pause;
use crate::ui::{self, UiElem, MAX_ITEMS};
use hive_protocol::b64;
use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Mutex, Once};

pub const KIND: &str = "windows";
pub const NAME: &str = "PC";
pub const SHELL: &str = "PowerShell";
pub const KEYS: &str = "win+r, ctrl+c, alt+tab, enter, escape, down";

pub fn host() -> String {
    std::env::var("COMPUTERNAME").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "PC".into())
}
fn powershell(script: &str) -> Command {
    let mut c = Command::new("powershell.exe");
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(0x0800_0000);
    c
}
pub fn tcc_status() -> (bool, bool) { (true, true) }
pub fn full_disk_access() -> bool { true }
pub fn developer_mode() -> bool { false }
pub fn blocks_automation_popup(_cmd: &str) -> bool { false }
pub fn close_app(app: &str) -> Result<String, String> {
    let name = app.trim();
    if name.is_empty() { return Err("Give an app name to close.".into()); }
    let _ = powershell("Get-Process -Name $env:HIVE_APP -ErrorAction SilentlyContinue | Stop-Process").env("HIVE_APP", name).output();
    Ok(format!("Closed {name}."))
}
pub fn shell(cmd: &str) -> Command {
    powershell(cmd)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MouseInput {
    dx: i32,
    dy: i32,
    data: u32,
    flags: u32,
    time: u32,
    extra: usize,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct KeyInput {
    vk: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}
#[repr(C)]
#[derive(Clone, Copy)]
union InputData {
    mi: MouseInput,
    ki: KeyInput,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Input {
    kind: u32,
    data: InputData,
}
#[repr(C)]
struct Pt {
    x: i32,
    y: i32,
}

#[link(name = "user32")]
extern "system" {
    fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn GetCursorPos(p: *mut Pt) -> i32;
    fn SetProcessDPIAware() -> i32;
    fn VkKeyScanW(ch: u16) -> i16;
}

const MOVE: u32 = 1;
const LDOWN: u32 = 2;
const LUP: u32 = 4;
const RDOWN: u32 = 8;
const RUP: u32 = 16;
const WHEEL: u32 = 0x800;
const HWHEEL: u32 = 0x1000;
const ABS: u32 = 0x8000;
const KUP: u32 = 2;
const UNI: u32 = 4;
const EXT: u32 = 1;

fn mouse(dx: i32, dy: i32, data: i32, flags: u32) -> Input {
    Input { kind: 0, data: InputData { mi: MouseInput { dx, dy, data: data as u32, flags, time: 0, extra: 0 } } }
}
fn keyboard(vk: u16, scan: u16, flags: u32) -> Input {
    Input { kind: 1, data: InputData { ki: KeyInput { vk, scan, flags, time: 0, extra: 0 } } }
}
fn send(inputs: &[Input]) -> Result<(), String> {
    if unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<Input>() as i32) } as usize
        == inputs.len()
    {
        Ok(())
    } else {
        Err("Windows blocked the input (an elevated window may be in front).".into())
    }
}

fn screen() -> (f64, f64) {
    static AWARE: Once = Once::new();
    AWARE.call_once(|| unsafe {
        SetProcessDPIAware();
    });
    unsafe { (GetSystemMetrics(0) as f64, GetSystemMetrics(1) as f64) }
}
static SHOT: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));
fn shot_size() -> (f64, f64) {
    let s = *SHOT.lock().unwrap();
    if s.0 > 0.0 {
        s
    } else {
        screen()
    }
}

fn absolute(x: f64, y: f64) -> Result<(i32, i32), String> {
    let (w, h) = shot_size();
    if x < 0.0 || y < 0.0 || x >= w || y >= h {
        return Err(format!("({x:.0}, {y:.0}) is off screen ({w:.0}x{h:.0})"));
    }
    Ok((((x + 0.5) * 65536.0 / w) as i32, ((y + 0.5) * 65536.0 / h) as i32))
}
fn move_to(x: f64, y: f64) -> Result<(), String> {
    let (dx, dy) = absolute(x, y)?;
    send(&[mouse(dx, dy, 0, MOVE | ABS)])
}

pub fn screenshot(_app: &str) -> Result<Value, String> {
    screen();
    let file = std::env::temp_dir().join(format!("hive-shot-{}.jpg", std::process::id()));
    let script = format!("Add-Type -AssemblyName System.Windows.Forms,System.Drawing;Add-Type -Name D -Namespace W -MemberDefinition '[DllImport(\"user32.dll\")] public static extern bool SetProcessDPIAware();';[void][W.D]::SetProcessDPIAware();$b=[System.Windows.Forms.Screen]::PrimaryScreen.Bounds;$f=New-Object System.Drawing.Bitmap $b.Width,$b.Height;[System.Drawing.Graphics]::FromImage($f).CopyFromScreen($b.Left,$b.Top,0,0,$f.Size);$w=[Math]::Min($b.Width,1600);$h=[int]($b.Height*$w/$b.Width);(New-Object System.Drawing.Bitmap $f,$w,$h).Save('{}',[System.Drawing.Imaging.ImageFormat]::Jpeg);\"$w $h\"", file.display());
    let out = powershell(&script).output().map_err(|e| e.to_string())?;
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut sz = txt.split_whitespace().filter_map(|v| v.parse::<f64>().ok());
    let (Some(w), Some(h)) = (sz.next(), sz.next()) else {
        return Err(format!("screenshot failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    };
    *SHOT.lock().unwrap() = (w, h);
    let data = std::fs::read(&file).map_err(|e| e.to_string())?;
    std::fs::remove_file(&file).ok();
    let mut p = Pt { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut p);
    }
    let (sw, sh) = screen();
    Ok(
        json!({ "text": format!("The PC's screen; pointer at ({:.0}, {:.0}).", p.x as f64 * w / sw, p.y as f64 * h / sh), "images": [format!("data:image/jpeg;base64,{}", b64::encode(&data))] }),
    )
}

pub fn click(x: f64, y: f64, right: bool, count: i64) -> Result<(), String> {
    let (down, up) = if right { (RDOWN, RUP) } else { (LDOWN, LUP) };
    move_to(x, y)?;
    pause(60);
    for i in 0..count {
        send(&[mouse(0, 0, 0, down)])?;
        pause(50);
        send(&[mouse(0, 0, 0, up)])?;
        if i + 1 < count {
            pause(90);
        }
    }
    Ok(())
}
pub fn drag(x: f64, y: f64, to_x: f64, to_y: f64) -> Result<(), String> {
    absolute(to_x, to_y)?;
    move_to(x, y)?;
    pause(80);
    send(&[mouse(0, 0, 0, LDOWN)])?;
    pause(100);
    for i in 1..=12 {
        let t = i as f64 / 12.0;
        move_to(x + (to_x - x) * t, y + (to_y - y) * t)?;
        pause(15);
    }
    pause(80);
    send(&[mouse(0, 0, 0, LUP)])
}
pub fn scroll(x: f64, y: f64, dx: i64, dy: i64) -> Result<(), String> {
    move_to(x, y)?;
    for _ in 0..dy.abs() {
        send(&[mouse(0, 0, -120 * dy.signum() as i32, WHEEL)])?;
        pause(30);
    }
    for _ in 0..dx.abs() {
        send(&[mouse(0, 0, 120 * dx.signum() as i32, HWHEEL)])?;
        pause(30);
    }
    Ok(())
}
pub fn type_text(text: &str, _app: &str) -> Result<(), String> {
    for c in text.chars() {
        if c == '\n' {
            tap(0x0D, &[])?;
            continue;
        }
        let mut u = [0u16; 2];
        for &mut ch in c.encode_utf16(&mut u) {
            send(&[keyboard(0, ch, UNI), keyboard(0, ch, UNI | KUP)])?;
        }
        pause(8);
    }
    Ok(())
}
pub fn type_password(secret: &str, app: &str, index: Option<usize>, enter: bool) -> Result<String, String> {
    if secret.is_empty() { return Err("Saved credential is empty.".into()); }
    if let Some(i) = index { set_value_ui(i, secret)?; } else { type_text(secret, app)?; }
    if enter { key("enter", app)?; }
    Ok(if enter { "Entered password and pressed Enter.".into() } else { "Typed password.".into() })
}

fn modifier(n: &str) -> Option<u16> {
    Some(match n {
        "ctrl" | "control" => 0x11,
        "shift" => 0x10,
        "alt" | "opt" | "option" => 0x12,
        "win" | "cmd" | "command" | "meta" => 0x5B,
        _ => return None,
    })
}
fn named(n: &str) -> Option<u16> {
    Some(match n {
        "return" | "enter" => 0x0D,
        "esc" | "escape" => 0x1B,
        "backspace" => 0x08,
        "tab" => 0x09,
        "space" => 0x20,
        "delete" | "forwarddelete" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "printscreen" => 0x2C,
        _ => match n.strip_prefix('f')?.parse::<u16>().ok()? {
            k @ 1..=24 => 0x70 + k - 1,
            _ => return None,
        },
    })
}
fn flags(vk: u16) -> u32 {
    if matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x5B) {
        EXT
    } else {
        0
    }
}
fn tap(vk: u16, mods: &[u16]) -> Result<(), String> {
    let mut seq: Vec<Input> = mods.iter().map(|&m| keyboard(m, 0, flags(m))).collect();
    seq.extend([keyboard(vk, 0, flags(vk)), keyboard(vk, 0, flags(vk) | KUP)]);
    seq.extend(mods.iter().rev().map(|&m| keyboard(m, 0, flags(m) | KUP)));
    send(&seq)
}
pub fn key(combo: &str, _app: &str) -> Result<(), String> {
    let parts: Vec<String> = combo.replace(' ', "").split('+').filter(|p| !p.is_empty()).map(String::from).collect();
    let (mut mods, mut vk) = (Vec::new(), None);
    for (i, p) in parts.iter().enumerate() {
        let low = p.to_lowercase();
        if let Some(m) = modifier(&low) {
            if !mods.contains(&m) {
                mods.push(m);
            }
            continue;
        }
        if i + 1 != parts.len() {
            return Err(format!("unknown modifier {p} in {combo}"));
        }
        if let Some(v) = named(&low) {
            vk = Some(v);
            continue;
        }
        let mut cs = p.chars();
        let (Some(c), None) = (cs.next(), cs.next()) else {
            return Err(format!("unknown key {p} in {combo}"));
        };
        let scan = unsafe { VkKeyScanW(c as u16) };
        if scan == -1 {
            return Err(format!("no key for {c}"));
        }
        vk = Some((scan & 0xFF) as u16);
        for (bit, m) in [(1, 0x10), (2, 0x11), (4, 0x12)] {
            if (scan >> 8) & bit != 0 && !mods.contains(&m) {
                mods.push(m);
            }
        }
    }
    match vk {
        Some(v) => tap(v, &mods),
        None if !mods.is_empty() => tap(mods[mods.len() - 1], &mods[..mods.len() - 1]),
        None => Err("say which keys".into()),
    }
}

// ---- UI Automation ----

struct WinCachedElem {
    runtime_id: String,
    elem: UiElem,
}
struct WinUiCache {
    hwnd: i64,
    elems: Vec<WinCachedElem>,
}
static UI_CACHE: Mutex<WinUiCache> = Mutex::new(WinUiCache { hwnd: 0, elems: Vec::new() });

const UIA_READ_PS: &str = r#"[Console]::OutputEncoding=[Text.Encoding]::UTF8;Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
Add-Type -Name U -Namespace HiveUia -MemberDefinition '[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][HiveUia.U]::SetProcessDPIAware();$want=($env:HIVE_APP+'').Trim().ToLower();$root=$null
if($want -ne ''){foreach($w in [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children,[Windows.Automation.Condition]::TrueCondition)){$pn='';try{$pn=(Get-Process -Id $w.Current.ProcessId -ErrorAction Stop).ProcessName.ToLower()}catch{};$ti=($w.Current.Name+'').ToLower();if($pn -eq $want){$root=$w;break};if($null -eq $root -and ($pn.Contains($want) -or $ti.Contains($want))){$root=$w}};if($null -eq $root){Write-Error "No window matching $env:HIVE_APP";exit 1}}
else{$fg=[HiveUia.U]::GetForegroundWindow();if($fg -ne [IntPtr]::Zero){try{$root=[Windows.Automation.AutomationElement]::FromHandle($fg)}catch{}};if($null -eq $root){$root=[Windows.Automation.AutomationElement]::FocusedElement};if($null -eq $root){Write-Error 'No foreground window';exit 1}}
$w=[Windows.Automation.TreeWalker]::ControlViewWalker;$items=New-Object Collections.ArrayList;$v=0;$st=New-Object Collections.Stack;$st.Push(@($root,0));$cs=@('window','pane','group','document','list','table','tree','custom','toolbar','menubar','titlebar','scrollbar')
while($st.Count -gt 0 -and $v -lt 1500 -and $items.Count -lt 200){$pair=$st.Pop();$el=$pair[0];$d=$pair[1];if($d -gt 14){continue};$v++
try{$c=$el.Current;$r=$c.BoundingRectangle;if(-not $c.IsOffscreen -and -not [double]::IsInfinity($r.X) -and -not [double]::IsNaN($r.Width) -and $r.Width -ge 1 -and $r.Height -ge 1){$role=($c.ControlType.ProgrammaticName -replace '^ControlType\.','').ToLower();$lbl=($c.Name+'').Trim();$val='';$acts=@();$inv=$false;$hv=$false;foreach($p in $el.GetSupportedPatterns()){if($p.Id -in @([Windows.Automation.InvokePattern]::Pattern.Id,[Windows.Automation.TogglePattern]::Pattern.Id,[Windows.Automation.SelectionItemPattern]::Pattern.Id)){$inv=$true};if($p.Id -eq [Windows.Automation.ValuePattern]::Pattern.Id){$hv=$true}};if($inv){$acts+='press'};if($hv -and -not $c.IsPassword){$vp=$null;if($el.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$vp)){if(-not $vp.Current.IsReadOnly){$acts+='set_value'};$val=($vp.Current.Value+'').Trim()}};if((if($cs -contains $role){$inv -and ($lbl -ne '' -or $val -ne '')}else{$inv -or $hv -or $lbl -ne '' -or $val -ne ''})){[void]$items.Add([pscustomobject]@{rid=($el.GetRuntimeId()-join',');role=$role;label=$lbl;value=$val;pwd=[bool]$c.IsPassword;x=[math]::Round($r.X);y=[math]::Round($r.Y);w=[math]::Round($r.Width);h=[math]::Round($r.Height);enabled=[bool]$c.IsEnabled;actions=$acts})}}
$ch=$w.GetFirstChild($el);$arr=New-Object Collections.ArrayList;while($null -ne $ch){[void]$arr.Add($ch);$ch=$w.GetNextSibling($ch)};for($i=$arr.Count-1;$i -ge 0;$i--){$st.Push(@($arr[$i],$d+1))}}catch{}}
[pscustomobject]@{title=($root.Current.Name+'');pid=$root.Current.ProcessId;hwnd=[int64]$root.Current.NativeWindowHandle;items=$items}|ConvertTo-Json -Compress -Depth 4"#;

const UIA_ACT_PS: &str = r#"[Console]::OutputEncoding=[Text.Encoding]::UTF8;Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$h=[IntPtr]([int64]$env:HIVE_HWND);$root=if($h -ne [IntPtr]::Zero){[Windows.Automation.AutomationElement]::FromHandle($h)}else{[Windows.Automation.AutomationElement]::RootElement}
$rid=[int[]]($env:HIVE_RID.Split(',')|ForEach-Object{[int]$_});$el=$root.FindFirst([Windows.Automation.TreeScope]::Subtree,(New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::RuntimeIdProperty,$rid)))
if($null -eq $el){exit 2};$p=$null
if($env:HIVE_OP -eq 'press'){if($el.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$p)){$p.Invoke();'invoke';exit 0};if($el.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern,[ref]$p)){$p.Toggle();'toggle';exit 0};if($el.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern,[ref]$p)){$p.Select();'select';exit 0};exit 3}
if($env:HIVE_OP -eq 'set_value'){try{$el.SetFocus()}catch{};if($el.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$p) -and -not $p.Current.IsReadOnly){$p.SetValue($env:HIVE_TEXT);'value';exit 0};exit 3}"#;

fn parse_uia_items(raw: &str, sx: f64, sy: f64) -> Result<(String, i64, Vec<WinCachedElem>), String> {
    let v: Value = serde_json::from_str(raw.trim()).map_err(|e| format!("couldn't parse UIA output: {e}"))?;
    let (title, pid, hwnd) =
        (v["title"].as_str().unwrap_or("Window"), v["pid"].as_i64().unwrap_or(0), v["hwnd"].as_i64().unwrap_or(0));
    let header = if title.is_empty() { format!("App (pid {pid})") } else { format!("App: {title} (pid {pid})") };
    let arr = match &v["items"] {
        Value::Array(a) => a.clone(),
        Value::Object(_) => vec![v["items"].clone()],
        _ => vec![],
    };
    let elems = arr
        .into_iter()
        .take(MAX_ITEMS)
        .map(|it| {
            let role = it["role"].as_str().unwrap_or("element").to_string();
            let pwd = it["pwd"].as_bool().unwrap_or(false) || ui::is_sensitive_role(&role, "");
            let actions = match &it["actions"] {
                Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
                Value::String(s) => vec![s.clone()],
                _ => vec![],
            };
            WinCachedElem {
                runtime_id: it["rid"].as_str().unwrap_or("").into(),
                elem: UiElem {
                    role,
                    label: ui::clean_text(it["label"].as_str().unwrap_or(""), 80),
                    value: if pwd { String::new() } else { ui::clean_text(it["value"].as_str().unwrap_or(""), 80) },
                    x: it["x"].as_f64().unwrap_or(0.0) * sx,
                    y: it["y"].as_f64().unwrap_or(0.0) * sy,
                    w: it["w"].as_f64().unwrap_or(0.0) * sx,
                    h: it["h"].as_f64().unwrap_or(0.0) * sy,
                    enabled: it["enabled"].as_bool().unwrap_or(true),
                    actions,
                },
            }
        })
        .collect();
    Ok((header, hwnd, elems))
}

fn cached_win(index: usize) -> Result<(i64, String, UiElem), String> {
    let c = UI_CACHE.lock().unwrap();
    let e = c.elems.get(index).ok_or_else(|| {
        format!("No cached UI element [{index}] ({} cached). Call windows_input(action=\"read\") first.", c.elems.len())
    })?;
    Ok((c.hwnd, e.runtime_id.clone(), e.elem.clone()))
}

pub fn read_ui(app: &str, query: &str) -> Result<String, String> {
    let ((sw, sh), (dw, dh)) = (screen(), shot_size());
    let out = powershell(UIA_READ_PS).env("HIVE_APP", app).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let (header, hwnd, elems) = parse_uia_items(
        &String::from_utf8_lossy(&out.stdout),
        if sw > 0.0 { dw / sw } else { 1.0 },
        if sh > 0.0 { dh / sh } else { 1.0 },
    )?;
    let summary: Vec<UiElem> = elems.iter().map(|c| c.elem.clone()).collect();
    let text = ui::format_tree(&header, &summary, query);
    *UI_CACHE.lock().unwrap() = WinUiCache { hwnd, elems };
    Ok(text)
}

pub fn press_ui(index: usize) -> Result<String, String> {
    let (hwnd, rid, elem) = cached_win(index)?;
    if !rid.is_empty() {
        if let Ok(out) = powershell(UIA_ACT_PS)
            .env("HIVE_HWND", hwnd.to_string())
            .env("HIVE_RID", &rid)
            .env("HIVE_OP", "press")
            .output()
        {
            if out.status.success() {
                return Ok(format!(
                    "Pressed [{index}] {} {:?} via {}.",
                    elem.role,
                    elem.label,
                    String::from_utf8_lossy(&out.stdout).trim()
                ));
            }
        }
    }
    let (cx, cy) = elem.center();
    click(cx, cy, false, 1)?;
    Ok(format!("Clicked [{index}] {} {:?} at ({cx:.0}, {cy:.0}).", elem.role, elem.label))
}

pub fn list_apps() -> String {
    let out = powershell("Get-Process | Where-Object { $_.MainWindowTitle } | Select-Object -ExpandProperty ProcessName -Unique | Sort-Object")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    format!("Open windows: {}", if out.is_empty() { "(none)".into() } else { out })
}

pub fn open_app(app: &str) -> Result<String, String> {
    let name = app.trim();
    if name.is_empty() {
        return Err("Give an app name or executable to open.".into());
    }
    let out = powershell("Start-Process -FilePath $env:HIVE_APP")
        .env("HIVE_APP", name)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(format!("Opened {name}."))
}

pub fn set_value_ui(index: usize, text: &str) -> Result<String, String> {
    let (hwnd, rid, elem) = cached_win(index)?;
    if !rid.is_empty() {
        if let Ok(out) = powershell(UIA_ACT_PS)
            .env("HIVE_HWND", hwnd.to_string())
            .env("HIVE_RID", &rid)
            .env("HIVE_OP", "set_value")
            .env("HIVE_TEXT", text)
            .output()
        {
            if out.status.success() {
                return Ok(format!("Set value on [{index}] {} {:?}.", elem.role, elem.label));
            }
        }
    }
    let (cx, cy) = elem.center();
    click(cx, cy, false, 1)?;
    pause(60);
    type_text(text, "")?;
    Ok(format!("Focused and typed into [{index}] {} {:?}.", elem.role, elem.label))
}

#[cfg(test)]
mod tests {
    #[test]
    fn keys_and_layout() {
        assert_eq!(std::mem::size_of::<super::Input>(), if cfg!(target_pointer_width = "64") { 40 } else { 28 });
        assert_eq!(super::named("f12"), Some(0x7B));
        assert_eq!(super::modifier("cmd"), Some(0x5B));
    }
    #[test]
    fn parses_uia_json_and_redacts_passwords() {
        let sample = r#"{"title":"Notepad","pid":42,"hwnd":99,"items":[
            {"rid":"42,1","role":"edit","label":"Password","value":"supersecret","pwd":true,"x":10,"y":20,"w":100,"h":30,"enabled":true,"actions":["set_value"]},
            {"rid":"42,2","role":"button","label":"Save","value":"","pwd":false,"x":200,"y":40,"w":60,"h":24,"enabled":true,"actions":["press"]}
        ]}"#;
        let (header, hwnd, elems) = super::parse_uia_items(sample, 0.5, 0.5).unwrap();
        assert_eq!(header, "App: Notepad (pid 42)");
        assert_eq!(hwnd, 99);
        assert_eq!(elems.len(), 2);
        assert_eq!(elems[0].elem.value, "");
        assert_eq!(elems[1].elem.center(), (115.0, 26.0));
    }
}
