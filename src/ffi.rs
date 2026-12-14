//! C ABI over the in-process store, loaded by omp with Bun FFI.
//!
//! A single worker thread owns [`Memory`] (and therefore the rusqlite
//! connection) for the process lifetime. The exported functions send work to
//! that thread and return heap-allocated JSON strings; the caller must pass
//! them back to [`holo_free`].

use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{mpsc, LazyLock, Mutex};
use std::thread;

use serde_json::{json, Value};

use crate::{rpc, Config, EmbedConfig, Memory};

enum Message {
    Open {
        config: String,
    },
    Request {
        json: String,
        reply: mpsc::Sender<String>,
    },
    Close,
}

static SENDER: LazyLock<Mutex<Option<mpsc::Sender<Message>>>> = LazyLock::new(|| Mutex::new(None));

fn state() -> &'static Mutex<Option<mpsc::Sender<Message>>> {
    &SENDER
}

fn sender() -> Result<mpsc::Sender<Message>, String> {
    let mut guard = state().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(tx) = guard.as_ref() {
        return Ok(tx.clone());
    }
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("holo-ffi".into())
        .spawn(move || worker(rx))
        .map_err(|e| format!("cannot start holo worker: {e}"))?;
    *guard = Some(tx.clone());
    Ok(tx)
}

fn drop_sender() {
    let mut guard = state().lock().unwrap_or_else(|p| p.into_inner());
    *guard = None;
}

fn send(message: Message) -> Result<(), String> {
    let tx = sender()?;
    if tx.send(message).is_err() {
        drop_sender();
        return Err("holo worker stopped".into());
    }
    Ok(())
}

fn worker(rx: mpsc::Receiver<Message>) {
    let mut store: Option<(Memory, PathBuf)> = None;
    let mut open_error: Option<String> = None;
    while let Ok(message) = rx.recv() {
        match message {
            Message::Open { config } => {
                store = None;
                open_error = None;
                match catch_unwind(AssertUnwindSafe(|| open_store(&config))) {
                    Ok(Ok((memory, path))) => store = Some((memory, path)),
                    Ok(Err(error)) => open_error = Some(error),
                    Err(_) => open_error = Some("panic while opening the store".into()),
                }
            }
            Message::Request { json, reply } => {
                let response = match (&store, &open_error) {
                    (Some((memory, path)), _) => {
                        match catch_unwind(AssertUnwindSafe(|| {
                            rpc::handle_line(&json, memory, path)
                        })) {
                            Ok(response) => response,
                            Err(_) => error_json("panic while handling request"),
                        }
                    }
                    (None, Some(error)) => error_json(&format!("open failed: {error}")),
                    (None, None) => error_json("not open"),
                };
                let _ = reply.send(response);
            }
            Message::Close => {
                store = None;
                open_error = None;
            }
        }
    }
}

fn open_store(config: &str) -> Result<(Memory, PathBuf), String> {
    let value: Value =
        serde_json::from_str(config).map_err(|e| format!("invalid open config: {e}"))?;
    let db = value
        .get("db")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "open config is missing db".to_string())?;
    if let Some(dir) = value
        .get("fastembedDir")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
    {
        std::env::set_var("FASTEMBED_CACHE_DIR", dir);
    }
    let mut cfg = Config::from_env(db);
    if value
        .get("noEmbed")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        cfg.embed = EmbedConfig::Disabled;
    }
    let memory = Memory::open(cfg).map_err(|e| e.to_string())?;
    Ok((memory, PathBuf::from(db)))
}

fn error_json(message: &str) -> String {
    json!({ "id": null, "ok": false, "error": message }).to_string()
}

fn to_c_string(value: String) -> *mut c_char {
    CString::new(value)
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

fn read_input(ptr: *const c_char) -> Result<String, String> {
    if ptr.is_null() {
        return Err("null input".into());
    }
    let value = unsafe { CStr::from_ptr(ptr) };
    value
        .to_str()
        .map(str::to_owned)
        .map_err(|e| format!("input is not UTF-8: {e}"))
}

fn validate_open_config(config: &str) -> Result<(), String> {
    let value: Value =
        serde_json::from_str(config).map_err(|e| format!("invalid open config: {e}"))?;
    let db = value
        .get("db")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "open config is missing db".to_string())?;
    if let Some(parent) = std::path::Path::new(db).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    Ok(())
}

/// Queue a store open and return immediately. The first [`holo_request`]
/// blocks until the worker has finished opening.
#[no_mangle]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "C" fn holo_open(config_json: *const c_char) -> *mut c_char {
    let config = match read_input(config_json) {
        Ok(config) => config,
        Err(error) => return to_c_string(error_json(&error)),
    };
    if let Err(error) = validate_open_config(&config) {
        return to_c_string(error_json(&error));
    }
    if let Err(error) = send(Message::Open { config }) {
        return to_c_string(error_json(&error));
    }
    to_c_string(json!({ "ok": true, "opening": true }).to_string())
}

/// Dispatch one request through the worker and wait for the response.
#[no_mangle]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "C" fn holo_request(request_json: *const c_char) -> *mut c_char {
    let json = match read_input(request_json) {
        Ok(json) => json,
        Err(error) => return to_c_string(error_json(&error)),
    };
    let (reply_tx, reply_rx) = mpsc::channel();
    if let Err(error) = send(Message::Request {
        json,
        reply: reply_tx,
    }) {
        return to_c_string(error_json(&error));
    }
    match reply_rx.recv() {
        Ok(response) => to_c_string(response),
        Err(_) => {
            drop_sender();
            to_c_string(error_json("holo worker stopped"))
        }
    }
}

/// Drop the open store. The worker stays alive for a later [`holo_open`].
#[no_mangle]
pub extern "C" fn holo_close() -> *mut c_char {
    match send(Message::Close) {
        Ok(()) => to_c_string(json!({ "ok": true }).to_string()),
        Err(error) => to_c_string(error_json(&error)),
    }
}

/// Release a string returned by this module.
#[no_mangle]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "C" fn holo_free(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    unsafe {
        drop(CString::from_raw(ptr));
    }
}

#[no_mangle]
pub extern "C" fn holo_version() -> *mut c_char {
    to_c_string(json!({ "version": env!("CARGO_PKG_VERSION") }).to_string())
}
