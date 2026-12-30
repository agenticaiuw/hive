//! Optional local in-process ONNX MiniLM-L6-v2 embedder via dynamic `libonnxruntime` C API (zero new Cargo deps).

use super::*;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::Mutex;

const RTLD_NOW: c_int = 2;
const ORT_API_VERSION: u32 = 17;
const ORT_LOGGING_LEVEL_ERROR: c_int = 3;
const ORT_ENABLE_ALL: c_int = 99;
const ORT_ARENA_ALLOCATOR: c_int = 1;
const ORT_MEM_TYPE_DEFAULT: c_int = 0;
const ONNX_TENSOR_ELEMENT_DATA_TYPE_INT64: c_int = 7;

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[repr(C)]
struct OrtApiBase {
    get_api: extern "C" fn(version: u32) -> *const *const c_void,
    get_version_string: extern "C" fn() -> *const c_char,
}

type FnGetErrorMessage = extern "C" fn(*const c_void) -> *const c_char;
type FnCreateEnv = extern "C" fn(c_int, *const c_char, *mut *mut c_void) -> *mut c_void;
type FnCreateSession = extern "C" fn(*mut c_void, *const c_char, *mut c_void, *mut *mut c_void) -> *mut c_void;
type FnRun = extern "C" fn(
    *mut c_void,
    *const c_void,
    *const *const c_char,
    *const *const c_void,
    usize,
    *const *const c_char,
    usize,
    *mut *mut c_void,
) -> *mut c_void;
type FnCreateSessionOptions = extern "C" fn(*mut *mut c_void) -> *mut c_void;
type FnSetGraphOpt = extern "C" fn(*mut c_void, c_int) -> *mut c_void;
type FnSetIntraOp = extern "C" fn(*mut c_void, c_int) -> *mut c_void;
type FnSetInterOp = extern "C" fn(*mut c_void, c_int) -> *mut c_void;
type FnCreateTensor = extern "C" fn(
    *const c_void,
    *mut c_void,
    usize,
    *const i64,
    usize,
    c_int,
    *mut *mut c_void,
) -> *mut c_void;
type FnGetTensorMutableData = extern "C" fn(*mut c_void, *mut *mut c_void) -> *mut c_void;
type FnCreateCpuMemInfo = extern "C" fn(c_int, c_int, *mut *mut c_void) -> *mut c_void;
type FnRelease = extern "C" fn(*mut c_void);

struct OrtFns {
    get_error_message: FnGetErrorMessage,
    create_env: FnCreateEnv,
    create_session: FnCreateSession,
    run: FnRun,
    create_session_options: FnCreateSessionOptions,
    set_graph_opt: FnSetGraphOpt,
    set_intra_op: FnSetIntraOp,
    set_inter_op: FnSetInterOp,
    create_tensor: FnCreateTensor,
    get_tensor_data: FnGetTensorMutableData,
    create_cpu_mem_info: FnCreateCpuMemInfo,
    release_env: FnRelease,
    release_status: FnRelease,
    release_mem_info: FnRelease,
    release_session: FnRelease,
    release_value: FnRelease,
    release_session_options: FnRelease,
}

struct OrtInner {
    _lib: *mut c_void,
    fns: OrtFns,
    env: *mut c_void,
    session: *mut c_void,
    mem_info: *mut c_void,
}

// SAFETY: Access to ORT session/env/mem_info is strictly serialized by `Mutex<OrtInner>`.
unsafe impl Send for OrtInner {}

impl Drop for OrtInner {
    fn drop(&mut self) {
        if !self.mem_info.is_null() {
            (self.fns.release_mem_info)(self.mem_info);
        }
        if !self.session.is_null() {
            (self.fns.release_session)(self.session);
        }
        if !self.env.is_null() {
            (self.fns.release_env)(self.env);
        }
    }
}

pub struct WordPieceTokenizer {
    vocab: HashMap<String, i64>,
    cls_id: i64,
    sep_id: i64,
    unk_id: i64,
    max_len: usize,
}

impl WordPieceTokenizer {
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut vocab = HashMap::with_capacity(32_000);
        for (idx, line) in raw.lines().enumerate() {
            let tok = line.trim_end_matches('\r');
            if !tok.is_empty() {
                vocab.insert(tok.to_string(), idx as i64);
            }
        }
        let cls_id = *vocab.get("[CLS]").unwrap_or(&101);
        let sep_id = *vocab.get("[SEP]").unwrap_or(&102);
        let unk_id = *vocab.get("[UNK]").unwrap_or(&100);
        if vocab.len() < 1000 {
            return Err("vocab.txt too small".into());
        }
        Ok(Self { vocab, cls_id, sep_id, unk_id, max_len: 128 })
    }

    pub fn encode(&self, text: &str) -> Vec<i64> {
        let mut ids = Vec::with_capacity(64);
        ids.push(self.cls_id);
        let mut basic = Vec::new();
        let mut cur = String::new();
        for ch in text.chars() {
            let lc = ch.to_ascii_lowercase();
            if lc.is_whitespace() {
                if !cur.is_empty() {
                    basic.push(std::mem::take(&mut cur));
                }
            } else if lc.is_ascii_punctuation() {
                if !cur.is_empty() {
                    basic.push(std::mem::take(&mut cur));
                }
                basic.push(lc.to_string());
            } else {
                cur.push(lc);
            }
        }
        if !cur.is_empty() {
            basic.push(cur);
        }
        for word in basic {
            if ids.len() + 1 >= self.max_len {
                break;
            }
            if let Some(&id) = self.vocab.get(&word) {
                ids.push(id);
                continue;
            }
            let chars: Vec<char> = word.chars().collect();
            let mut start = 0usize;
            let mut sub_ids = Vec::new();
            let mut unknown = false;
            while start < chars.len() {
                let mut end = chars.len();
                let mut found = None;
                while start < end {
                    let piece: String = chars[start..end].iter().collect();
                    let cand = if start == 0 { piece } else { format!("##{piece}") };
                    if let Some(&id) = self.vocab.get(&cand) {
                        found = Some((id, end));
                        break;
                    }
                    end -= 1;
                }
                if let Some((id, next_start)) = found {
                    sub_ids.push(id);
                    start = next_start;
                } else {
                    unknown = true;
                    break;
                }
            }
            if unknown || sub_ids.is_empty() {
                ids.push(self.unk_id);
            } else {
                for id in sub_ids {
                    if ids.len() + 1 >= self.max_len {
                        break;
                    }
                    ids.push(id);
                }
            }
        }
        ids.push(self.sep_id);
        ids
    }
}

pub struct OnnxMiniLmEmbedder {
    tokenizer: WordPieceTokenizer,
    ort: Mutex<OrtInner>,
}

fn find_model_dir(state_dir: &Path) -> Option<PathBuf> {
    let mut cands = Vec::new();
    if let Ok(env_dir) = std::env::var("HIVE_EMBED_MODEL_DIR") {
        if !env_dir.trim().is_empty() {
            cands.push(PathBuf::from(env_dir.trim()));
        }
    }
    if !state_dir.as_os_str().is_empty() {
        cands.push(state_dir.join("models/all-MiniLM-L6-v2"));
    }
    cands.push(PathBuf::from("/var/lib/hive/models/all-MiniLM-L6-v2"));
    cands.into_iter().find(|d| d.join("model_quantized.onnx").is_file() && d.join("vocab.txt").is_file())
}

fn find_onnx_lib(state_dir: &Path) -> Option<PathBuf> {
    let ext = if cfg!(target_os = "macos") { "dylib" } else { "so" };
    let lib_name = format!("libonnxruntime.{ext}");
    let mut cands = Vec::new();
    if let Ok(p) = std::env::var("HIVE_ONNX_LIB") {
        if !p.trim().is_empty() {
            cands.push(PathBuf::from(p.trim()));
        }
    }
    let mut roots = Vec::new();
    if !state_dir.as_os_str().is_empty() {
        roots.push(state_dir.to_path_buf());
    }
    roots.push(PathBuf::from("/var/lib/hive"));
    for root in roots {
        cands.push(root.join("models").join(&lib_name));
        let venv_lib = root.join("addons/parakeet-voice/.venv/lib");
        if let Ok(entries) = std::fs::read_dir(&venv_lib) {
            for ent in entries.flatten() {
                cands.push(ent.path().join("site-packages/sherpa_onnx/lib").join(&lib_name));
            }
        }
    }
    for sys in [
        format!("/usr/local/lib/{lib_name}"),
        format!("/usr/lib/{lib_name}"),
        format!("/opt/homebrew/lib/{lib_name}"),
    ] {
        cands.push(PathBuf::from(sys));
    }
    cands.into_iter().find(|p| p.is_file())
}

pub fn has_onnx_model_and_lib(state_dir: &Path) -> bool {
    find_model_dir(state_dir).is_some() && find_onnx_lib(state_dir).is_some()
}

impl OnnxMiniLmEmbedder {
    pub fn try_discover(state_dir: &Path) -> Option<Self> {
        let model_dir = find_model_dir(state_dir)?;
        let lib_path = find_onnx_lib(state_dir)?;
        Self::try_load(&lib_path, &model_dir.join("model_quantized.onnx"), &model_dir.join("vocab.txt")).ok()
    }

    pub fn try_load(lib_path: &Path, model_path: &Path, vocab_path: &Path) -> Result<Self, String> {
        let tokenizer = WordPieceTokenizer::from_file(vocab_path)?;
        let c_lib = CString::new(lib_path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let c_model = CString::new(model_path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let c_sym = CString::new("OrtGetApiBase").unwrap();
        let c_env_name = CString::new("hive-embed").unwrap();

        // SAFETY: Loads libonnxruntime dynamically and binds ABI-frozen ORT v17 C API table entries.
        unsafe {
            let handle = dlopen(c_lib.as_ptr(), RTLD_NOW);
            if handle.is_null() {
                return Err(format!("dlopen failed for {}", lib_path.display()));
            }
            let sym = dlsym(handle, c_sym.as_ptr());
            if sym.is_null() {
                return Err("OrtGetApiBase symbol missing".into());
            }
            let get_api_base: extern "C" fn() -> *const OrtApiBase = std::mem::transmute(sym);
            let base = get_api_base();
            if base.is_null() {
                return Err("OrtGetApiBase returned null".into());
            }
            let vt = ((*base).get_api)(ORT_API_VERSION);
            if vt.is_null() {
                return Err(format!("ORT API v{ORT_API_VERSION} unsupported"));
            }
            let fns = OrtFns {
                get_error_message: std::mem::transmute(*vt.add(2)),
                create_env: std::mem::transmute(*vt.add(3)),
                create_session: std::mem::transmute(*vt.add(7)),
                run: std::mem::transmute(*vt.add(9)),
                create_session_options: std::mem::transmute(*vt.add(10)),
                set_graph_opt: std::mem::transmute(*vt.add(23)),
                set_intra_op: std::mem::transmute(*vt.add(24)),
                set_inter_op: std::mem::transmute(*vt.add(25)),
                create_tensor: std::mem::transmute(*vt.add(49)),
                get_tensor_data: std::mem::transmute(*vt.add(51)),
                create_cpu_mem_info: std::mem::transmute(*vt.add(69)),
                release_env: std::mem::transmute(*vt.add(92)),
                release_status: std::mem::transmute(*vt.add(93)),
                release_mem_info: std::mem::transmute(*vt.add(94)),
                release_session: std::mem::transmute(*vt.add(95)),
                release_value: std::mem::transmute(*vt.add(96)),
                release_session_options: std::mem::transmute(*vt.add(100)),
            };
            let check = |st: *mut c_void| -> Result<(), String> {
                if st.is_null() {
                    return Ok(());
                }
                let msg = CStr::from_ptr((fns.get_error_message)(st)).to_string_lossy().into_owned();
                (fns.release_status)(st);
                Err(msg)
            };
            let mut env: *mut c_void = std::ptr::null_mut();
            check((fns.create_env)(ORT_LOGGING_LEVEL_ERROR, c_env_name.as_ptr(), &mut env))?;
            let mut opts: *mut c_void = std::ptr::null_mut();
            if let Err(e) = check((fns.create_session_options)(&mut opts)) {
                (fns.release_env)(env);
                return Err(e);
            }
            let _ = check((fns.set_intra_op)(opts, 2));
            let _ = check((fns.set_inter_op)(opts, 1));
            let _ = check((fns.set_graph_opt)(opts, ORT_ENABLE_ALL));
            let mut session: *mut c_void = std::ptr::null_mut();
            let s_res = check((fns.create_session)(env, c_model.as_ptr(), opts, &mut session));
            (fns.release_session_options)(opts);
            if let Err(e) = s_res {
                (fns.release_env)(env);
                return Err(e);
            }
            let mut mem_info: *mut c_void = std::ptr::null_mut();
            if let Err(e) = check((fns.create_cpu_mem_info)(ORT_ARENA_ALLOCATOR, ORT_MEM_TYPE_DEFAULT, &mut mem_info)) {
                (fns.release_session)(session);
                (fns.release_env)(env);
                return Err(e);
            }
            Ok(Self {
                tokenizer,
                ort: Mutex::new(OrtInner { _lib: handle, fns, env, session, mem_info }),
            })
        }
    }
}

impl Embedder for OnnxMiniLmEmbedder {
    fn model_id(&self) -> &str {
        MINILM_MODEL_ID
    }

    fn dims(&self) -> usize {
        MINILM_DIMS
    }

    fn backend_name(&self) -> &str {
        "onnx-minilm"
    }

    fn embed(&self, text: &str) -> Vec<f32> {
        let mut input_ids = self.tokenizer.encode(text);
        let seq_len = input_ids.len();
        if seq_len == 0 {
            return vec![0.0; MINILM_DIMS];
        }
        let mut attention_mask = vec![1i64; seq_len];
        let mut token_type_ids = vec![0i64; seq_len];
        let shape = [1i64, seq_len as i64];
        let byte_len = seq_len * std::mem::size_of::<i64>();
        let Ok(guard) = self.ort.lock() else {
            return vec![0.0; MINILM_DIMS];
        };
        let fns = &guard.fns;
        let in_names: [*const c_char; 3] = [
            c"input_ids".as_ptr(),
            c"attention_mask".as_ptr(),
            c"token_type_ids".as_ptr(),
        ];
        let out_names: [*const c_char; 1] = [c"last_hidden_state".as_ptr()];

        // SAFETY: Buffers remain pinned and alive across `Run`; ORT values are released before returning.
        unsafe {
            let mut t_ids: *mut c_void = std::ptr::null_mut();
            let mut t_mask: *mut c_void = std::ptr::null_mut();
            let mut t_type: *mut c_void = std::ptr::null_mut();
            let mut t_out: *mut c_void = std::ptr::null_mut();

            let st1 = (fns.create_tensor)(guard.mem_info, input_ids.as_mut_ptr().cast(), byte_len, shape.as_ptr(), 2, ONNX_TENSOR_ELEMENT_DATA_TYPE_INT64, &mut t_ids);
            let st2 = if st1.is_null() { (fns.create_tensor)(guard.mem_info, attention_mask.as_mut_ptr().cast(), byte_len, shape.as_ptr(), 2, ONNX_TENSOR_ELEMENT_DATA_TYPE_INT64, &mut t_mask) } else { st1 };
            let st3 = if st2.is_null() { (fns.create_tensor)(guard.mem_info, token_type_ids.as_mut_ptr().cast(), byte_len, shape.as_ptr(), 2, ONNX_TENSOR_ELEMENT_DATA_TYPE_INT64, &mut t_type) } else { st2 };

            let mut out_vec = vec![0.0f32; MINILM_DIMS];
            if st3.is_null() {
                let in_vals: [*const c_void; 3] = [t_ids, t_mask, t_type];
                let st_run = (fns.run)(guard.session, std::ptr::null(), in_names.as_ptr(), in_vals.as_ptr(), 3, out_names.as_ptr(), 1, &mut t_out);
                if st_run.is_null() && !t_out.is_null() {
                    let mut data_ptr: *mut c_void = std::ptr::null_mut();
                    let st_data = (fns.get_tensor_data)(t_out, &mut data_ptr);
                    if st_data.is_null() && !data_ptr.is_null() {
                        let slice = std::slice::from_raw_parts(data_ptr as *const f32, seq_len * MINILM_DIMS);
                        let inv = 1.0 / (seq_len as f32);
                        for t in 0..seq_len {
                            let row = &slice[t * MINILM_DIMS..(t + 1) * MINILM_DIMS];
                            for (dst, &val) in out_vec.iter_mut().zip(row.iter()) {
                                *dst += val;
                            }
                        }
                        for dst in out_vec.iter_mut() {
                            *dst *= inv;
                        }
                        l2_normalize(&mut out_vec);
                    } else if !st_data.is_null() {
                        (fns.release_status)(st_data);
                    }
                } else if !st_run.is_null() {
                    (fns.release_status)(st_run);
                }
            } else {
                (fns.release_status)(st3);
            }

            if !t_out.is_null() { (fns.release_value)(t_out); }
            if !t_type.is_null() { (fns.release_value)(t_type); }
            if !t_mask.is_null() { (fns.release_value)(t_mask); }
            if !t_ids.is_null() { (fns.release_value)(t_ids); }
            out_vec
        }
    }
}
