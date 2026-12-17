// SPDX-License-Identifier: AGPL-3.0-only
//! Optional Model Context Protocol control (`open-synthesia --mcp`).
//!
//! Stdio transport of MCP 2024-11-05: one JSON-RPC 2.0 message per line on
//! stdin/stdout. The reader thread answers `initialize`, `ping` and
//! `tools/list` itself and forwards `tools/call` to the GTK main loop, which
//! executes it on the real application state (same input paths as the
//! keyboard and mouse controllers). A separate bounded writer sends replies;
//! screenshot encoding and file publication use one in-flight worker.
//! This interface supports local automation, inspection and regression tests.
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

const MAX_REQUEST_BYTES: usize = 64 * 1024;
const CALL_CAPACITY: usize = 16;
const OUTPUT_CAPACITY: usize = 32;
const MAX_OUTPUT_BYTES: usize = 128 * 1024 * 1024;
const MAX_WAITS: usize = 16;
const OUTPUT_DEADLINE: Duration = Duration::from_secs(15);

pub const PROTOCOL_VERSION: &str = "2024-11-05";

/// A `tools/call` request waiting for the main loop.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: Value,
    pub name: String,
    pub arguments: Value,
}

/// Command-line switch enabling the server; removed before GTK sees argv.
pub fn take_flag(args: &mut Vec<String>) -> bool {
    let before = args.len();
    args.retain(|arg| arg != "--mcp");
    args.len() != before
}

pub fn tools() -> Value {
    let point = json!({
        "type": "object",
        "properties": {
            "x": {"type": "number", "description": "Scene x (0..scene width, 1024-wide UI)"},
            "y": {"type": "number", "description": "Scene y (0..scene height)"}
        },
        "required": ["x", "y"]
    });
    json!([
        {
            "name": "screenshot",
            "description": "Render the current window content off-screen to PNG (no X11 capture). Optional 'path' also writes the file.",
            "inputSchema": {"type": "object", "properties": {
                "path": {"type": "string"},
                "width": {"type": "integer", "minimum": 320, "maximum": 4096},
                "height": {"type": "integer", "minimum": 240, "maximum": 4096}
            }}
        },
        {
            "name": "state",
            "description": "Current screen, message, song, position and open overlays.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "present_parity",
            "description": "Compare, at the current instant, the legacy full-frame Cairo texture with the layered GSK presentation (tiles + native nodes) rendered by the live GSK renderer. Pause playback first. Optional 'path_prefix' writes <prefix>-legacy.png and <prefix>-layered.png.",
            "inputSchema": {"type": "object", "properties": {"path_prefix": {"type": "string"}}}
        },
        {
            "name": "parts_native_markup",
            "description": "Read the native Parts metadata for the loaded SMF's explicit assignments. No file writes. Fails for unresolved or port-only roles; anchored defaults to true; catalog_compatible emits explicit nonempty all-background markup.",
            "inputSchema": {"type":"object","properties":{"anchored":{"type":"boolean"},"catalog_compatible":{"type":"boolean"}}}
        },
        {"name":"parts_prepared","description":"List verified normalized melodic tracks (zero-based indices); role_counts order: unassigned, left, right, both, background, discard.","inputSchema":{"type":"object","properties":{}}},
        {"name":"parts_set_prepared_role","description":"Persist one prepared track's role outside an exercise. Other source attacks are preserved.","inputSchema":{"type":"object","properties":{"prepared_track":{"type":"integer","minimum":0,"maximum":65535},"role":{"enum":["unassigned","left","right","both","background","discard"]}},"required":["prepared_track","role"]}},
        {"name":"parts_set_prepared_audible","description":"Persist independent prepared-track mute outside an exercise; source mute remains the master switch.","inputSchema":{"type":"object","properties":{"prepared_track":{"type":"integer","minimum":0,"maximum":65535},"audible":{"type":"boolean"}},"required":["prepared_track","audible"]}},
        {"name":"parts_set_prepared_hand_color","description":"Set prepared track hand palette slot (1=left, 2=right), 0..6 or null to inherit.","inputSchema":{"type":"object","properties":{"prepared_track":{"type":"integer","minimum":0,"maximum":65535},"hand":{"type":"integer","minimum":1,"maximum":2},"value":{"type":["integer","null"],"minimum":0,"maximum":6}},"required":["prepared_track","hand","value"]}},
        {"name":"parts_set_prepared_color","description":"Set independent prepared track color 0..6, or null to inherit source color.","inputSchema":{"type":"object","properties":{"prepared_track":{"type":"integer","minimum":0,"maximum":65535},"value":{"type":["integer","null"],"minimum":0,"maximum":6}},"required":["prepared_track","value"]}},
        {"name":"parts_set_prepared_program","description":"Set independent GM program 0..127, or null to restore source program; fails atomically if no safe MIDI channel is available.","inputSchema":{"type":"object","properties":{"prepared_track":{"type":"integer","minimum":0,"maximum":65535},"value":{"type":["integer","null"],"minimum":0,"maximum":127}},"required":["prepared_track","value"]}},
        {"name":"melody_concurrent","description":"Persist optional simultaneous-chord mode (outside an exercise).","inputSchema":{"type":"object","properties":{"enabled":{"type":"boolean"}},"required":["enabled"]}},
        {
            "name": "notation_user_notes",
            "description": "Persist the notation user-note overlay preference (native default true).",
            "inputSchema": {"type":"object","properties":{"show":{"type":"boolean"}},"required":["show"]}
        },
        {
            "name": "key",
            "description": "Press and release a key through the window key handler. 'key' is a GDK key name (e.g. F10, Escape, Return, Left, a).",
            "inputSchema": {"type": "object", "properties": {
                "key": {"type": "string"},
                "modifiers": {"type": "array", "items": {"enum": ["ctrl", "shift", "alt"]}}
            }, "required": ["key"]}
        },
        {
            "name": "click",
            "description": "Primary click (press + release) at scene coordinates, through the same handler as the mouse.",
            "inputSchema": point
        },
        {
            "name": "move",
            "description": "Move the pointer to scene coordinates (hover).",
            "inputSchema": point
        },
        {
            "name": "scroll",
            "description": "Vertical scroll by 'dy' steps.",
            "inputSchema": {"type": "object", "properties": {"dy": {"type": "number"}}, "required": ["dy"]}
        },
        {
            "name": "open",
            "description": "Load a local song file (MIDI, MusicXML or supported retro formats). Retro files may select a one-based subsong and duration cap; omit subsong to select interactively.",
            "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}, "subsong": {"type": "integer", "minimum": 1, "maximum": 255}, "seconds": {"type": "integer", "minimum": 1, "maximum": 300}}, "required": ["path"]}
        },
        {
            "name": "compose",
            "description": "Write a piece with the built-in melody network and add it to the library as a MIDI file; the same settings and seed always give the same file. Takes a few seconds; the answer arrives when the file is written. With open=true the piece is also loaded.",
            "inputSchema": {"type": "object", "properties": {
                "style": {"type": "integer", "minimum": 0, "maximum": 15, "description": "0 Chiptune, 1 Blues, 2 Classical, 3 Folk, 4 Game, 5 Phonk, 6 Hip-Hop, 7 Jazz, 8 Synthwave, 9 Techno, 10 Reggae, 11 Bossa, 12 Funk, 13 Lo-fi, 14 Rock, 15 Celtic"},
                "length": {"enum": ["short", "medium", "long", "very_long", "epic"]},
                "key": {"type": "integer", "minimum": 0, "maximum": 11, "description": "0 = C ... 11 = B; omit for a random key"},
                "boldness": {"type": "integer", "minimum": 0, "maximum": 4},
                "second": {"type": "integer", "minimum": 0, "maximum": 15, "description": "A second style to mix in"},
                "share": {"type": "integer", "minimum": 10, "maximum": 90, "description": "Percent of the second style, in tens"},
                "band": {"type": "boolean"},
                "seed": {"type": "integer", "minimum": 0},
                "open": {"type": "boolean"}
            }}
        },
        {
            "name": "goto",
            "description": "Debug shortcut: switch directly to a screen by name (see 'state'); 'tab' selects a Settings tab (0-6).",
            "inputSchema": {"type": "object", "properties": {"screen": {"type": "string"}, "tab": {"type": "integer", "minimum": 0, "maximum": crate::State::SETTINGS_TABS.len() - 1}}, "required": ["screen"]}
        },
        {
            "name": "wait",
            "description": "Let the main loop run for 'ms' milliseconds (animations, playback).",
            "inputSchema": {"type": "object", "properties": {"ms": {"type": "integer", "minimum": 0, "maximum": 60000}}, "required": ["ms"]}
        }
    ])
}

pub fn result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

pub fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Tool result with text content.
pub fn text(id: &Value, text: impl Into<String>, is_error: bool) -> Value {
    result(
        id,
        json!({"content": [{"type": "text", "text": text.into()}], "isError": is_error}),
    )
}

/// Tool result with a PNG image and a short caption.
pub fn image(id: &Value, png: &[u8], caption: &str) -> Value {
    use base64::Engine as _;
    result(
        id,
        json!({"content": [
            {"type": "image", "data": base64::engine::general_purpose::STANDARD.encode(png), "mimeType": "image/png"},
            {"type": "text", "text": caption}
        ]}),
    )
}

/// Handle one incoming line. Returns an immediate reply, or forwards a tool
/// call to the main loop. Notifications get no reply.
#[derive(Default, PartialEq, Eq)]
pub(crate) enum Session {
    #[default]
    New,
    AwaitInitialized,
    Ready,
}

pub(crate) fn dispatch(
    session: &mut Session,
    line: &str,
    calls: &mpsc::SyncSender<Call>,
) -> Option<Value> {
    if line.len() > MAX_REQUEST_BYTES {
        return Some(error(&Value::Null, -32001, "request exceeds 64 KiB"));
    }
    let message: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(err) => return Some(error(&Value::Null, -32700, &format!("parse error: {err}"))),
    };
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str);
    if !message.is_object()
        || message.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || method.is_none_or(str::is_empty)
        || id
            .as_ref()
            .is_some_and(|id| !id.is_null() && !id.is_number() && !id.is_string())
    {
        return Some(error(&Value::Null, -32600, "invalid request"));
    }
    let Some(id) = id else {
        if method == Some("notifications/initialized")
            && *session == Session::AwaitInitialized
            && message.get("params").is_none_or(Value::is_object)
        {
            *session = Session::Ready;
        }
        return None; // notifications never receive responses
    };
    if message
        .get("params")
        .is_some_and(|p| !p.is_object() && !p.is_array())
    {
        return Some(error(&id, -32602, "invalid params"));
    }
    let method = method.unwrap_or_default();
    match method {
        "initialize" => {
            if *session != Session::New {
                return Some(error(&id, -32600, "session already initialized"));
            }
            let p = &message["params"];
            let valid_string = |v: &Value| v.as_str().is_some_and(|s| !s.is_empty());
            if !p.is_object()
                || !valid_string(&p["protocolVersion"])
                || !p["capabilities"].is_object()
                || !p["clientInfo"].is_object()
                || !valid_string(&p["clientInfo"]["name"])
                || !valid_string(&p["clientInfo"]["version"])
            {
                return Some(error(
                    &id,
                    -32602,
                    "initialize requires protocolVersion, capabilities and clientInfo",
                ));
            }
            *session = Session::AwaitInitialized;
            // The sole supported version is returned even when the
            // client requests a different version (MCP negotiation).
            Some(result(
                &id,
                json!({"protocolVersion":PROTOCOL_VERSION,"capabilities":{"tools":{}},"serverInfo":{"name":"open-synthesia","version":env!("CARGO_PKG_VERSION")}}),
            ))
        }
        "ping" => Some(result(&id, json!({}))),
        "tools/list" | "tools/call" if *session != Session::Ready => {
            Some(error(&id, -32002, "session not initialized"))
        }
        "tools/list" => Some(result(&id, json!({"tools": tools()}))),
        "tools/call" => {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(&id, -32602, "missing tool name"));
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if let Err(reason) = validate_arguments(name, &arguments) {
                return Some(error(&id, -32602, &reason));
            }
            let call = Call {
                id: id.clone(),
                name: name.to_string(),
                arguments,
            };
            match calls.try_send(call) {
                Ok(()) => None,
                Err(mpsc::TrySendError::Full(_)) => Some(error(
                    &id,
                    -32000,
                    "application call queue full; retry later",
                )),
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    Some(error(&id, -32603, "application main loop unavailable"))
                }
            }
        }
        _ => Some(error(&id, -32601, &format!("method not found: {method}"))),
    }
}

/// Validate the declared tool contract before anything reaches GTK.
fn validate_arguments(name: &str, args: &Value) -> Result<(), String> {
    if !args.is_object() {
        return Err("arguments must be an object".into());
    }
    let integer = |key: &str, min: u64, max: u64, required: bool| match args.get(key) {
        None if !required => Ok(()),
        Some(v) if v.as_u64().is_some_and(|n| (min..=max).contains(&n)) => Ok(()),
        _ => Err(format!("'{key}' must be an integer from {min} to {max}")),
    };
    match name {
        "screenshot" => {
            integer("width", 320, 4096, false)?;
            integer("height", 240, 4096, false)?;
            if args.get("path").is_some() {
                let path = string(args, "path")?;
                if path.is_empty() || path.len() > 4096 || path.contains('\0') {
                    return Err("invalid screenshot path".into());
                }
            }
        }
        "state" => {}
        "present_parity" => {
            if args.get("path_prefix").is_some() {
                let path = string(args, "path_prefix")?;
                if path.is_empty() || path.len() > 4000 || path.contains('\0') {
                    return Err("invalid path_prefix".into());
                }
            }
        }
        "parts_native_markup" => {
            if args.get("anchored").is_some_and(|v| !v.is_boolean()) {
                return Err("anchored must be boolean".into());
            }
            if args
                .get("catalog_compatible")
                .is_some_and(|v| !v.is_boolean())
            {
                return Err("catalog_compatible must be boolean".into());
            }
        }
        "parts_prepared" => {}
        "parts_set_prepared_role" => {
            integer("prepared_track", 0, 65535, true)?;
            if !matches!(
                args["role"].as_str(),
                Some("unassigned" | "left" | "right" | "both" | "background" | "discard")
            ) {
                return Err("invalid prepared role".into());
            }
        }
        "parts_set_prepared_audible" => {
            integer("prepared_track", 0, 65535, true)?;
            if !args["audible"].is_boolean() {
                return Err("audible must be boolean".into());
            }
        }
        "parts_set_prepared_color"
        | "parts_set_prepared_program"
        | "parts_set_prepared_hand_color" => {
            if name == "parts_set_prepared_hand_color" {
                integer("hand", 1, 2, true)?;
            }
            integer("prepared_track", 0, 65535, true)?;
            if args.get("value").is_none() {
                return Err("value required".into());
            }
            if !args["value"].is_null() {
                integer(
                    "value",
                    0,
                    if name == "parts_set_prepared_program" {
                        127
                    } else {
                        6
                    },
                    true,
                )?;
            }
        }
        "melody_concurrent" => {
            if args.get("enabled").and_then(Value::as_bool).is_none() {
                return Err("enabled must be boolean".into());
            }
        }
        "notation_user_notes" => {
            if args.get("show").and_then(Value::as_bool).is_none() {
                return Err("show must be boolean".into());
            }
        }
        "compose" => {
            integer("style", 0, 15, false)?;
            integer("key", 0, 11, false)?;
            integer("boldness", 0, 4, false)?;
            integer("second", 0, 15, false)?;
            integer("share", 10, 90, false)?;
            if args
                .get("share")
                .is_some_and(|v| v.as_u64().unwrap_or(1) % 10 != 0)
            {
                return Err("'share' must be a multiple of 10".into());
            }
            if args.get("length").is_some_and(|v| {
                !v.as_str()
                    .is_some_and(|n| crate::compose_ui::FORM_NAMES.contains(&n))
            }) {
                return Err("'length' must be short, medium, long, very_long or epic".into());
            }
            if args.get("seed").is_some_and(|v| v.as_u64().is_none()) {
                return Err("'seed' must be a non-negative integer".into());
            }
            for flag in ["band", "open"] {
                if args.get(flag).is_some_and(|v| !v.is_boolean()) {
                    return Err(format!("'{flag}' must be boolean"));
                }
            }
            if args.get("second").and_then(Value::as_u64)
                == args.get("style").and_then(Value::as_u64)
                && args.get("second").is_some()
            {
                return Err("'second' must differ from 'style'".into());
            }
        }
        "key" => {
            string(args, "key")?;
            modifier_names(args)?;
        }
        "click" | "move" => {
            number(args, "x")?;
            number(args, "y")?;
        }
        "scroll" => {
            number(args, "dy")?;
        }
        "open" => {
            string(args, "path")?;
            integer("subsong", 1, 255, false)?;
            integer("seconds", 1, 300, false)?;
        }
        "goto" => {
            string(args, "screen")?;
            integer(
                "tab",
                0,
                (crate::State::SETTINGS_TABS.len() - 1) as u64,
                false,
            )?;
        }
        "wait" => integer("ms", 0, 60_000, true)?,
        _ => return Err(format!("unknown tool {name}")),
    }
    Ok(())
}

/// Private copy of the original stdout, reserved for JSON-RPC.
static CHANNEL: std::sync::Mutex<Option<std::fs::File>> = std::sync::Mutex::new(None);

/// Reserve stdout for the protocol: keep a duplicate of fd 1 for JSON-RPC
/// and point fd 1 at stderr, so that libraries printing to stdout
/// (FluidSynth logs "fluidsynth: ...") cannot corrupt the stream. Call
/// before any audio initialisation.
pub fn reserve_stdout() -> std::io::Result<()> {
    use std::os::fd::FromRawFd;
    // SAFETY: plain descriptor duplication on the process's own fds 1 and 2;
    // the duplicate is owned by the returned File exactly once.
    let channel = unsafe { libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 3) };
    if channel < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `channel` is a fresh descriptor not owned elsewhere. Own it
    // before dup2 so a redirection failure cannot leak the descriptor.
    let file = unsafe { std::fs::File::from_raw_fd(channel) };
    // SAFETY: as above.
    if unsafe { libc::dup2(2, 1) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    use std::os::fd::AsRawFd;
    // The writer must not block indefinitely on an undrained client pipe.
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if flags < 0
        || unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    *CHANNEL.lock().unwrap_or_else(|e| e.into_inner()) = Some(file);
    Ok(())
}

struct Outbound {
    message: Value,
    bytes: usize,
}
impl Drop for Outbound {
    fn drop(&mut self) {
        PENDING_OUTPUT.fetch_sub(1, Ordering::AcqRel);
        PENDING_BYTES.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}
static OUTPUT: Mutex<Option<mpsc::SyncSender<Outbound>>> = Mutex::new(None);
static FAILED: AtomicBool = AtomicBool::new(false);
static CLOSED: AtomicBool = AtomicBool::new(false);
static PENDING_OUTPUT: AtomicUsize = AtomicUsize::new(0);
static PENDING_BYTES: AtomicUsize = AtomicUsize::new(0);
static PENDING_WAITS: AtomicUsize = AtomicUsize::new(0);
static CAPTURE_BUSY: AtomicBool = AtomicBool::new(false);
pub struct CapturePermit;
impl Drop for CapturePermit {
    fn drop(&mut self) {
        CAPTURE_BUSY.store(false, Ordering::Release);
    }
}
pub fn begin_capture() -> Option<CapturePermit> {
    if transport_closed() {
        return None;
    }
    CAPTURE_BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .ok()
        .map(|_| CapturePermit)
}
pub fn capture_pending() -> bool {
    CAPTURE_BUSY.load(Ordering::Acquire)
}

// A regular destination or a missing final component only. Never open a
// user-selected destination for writing: FIFO/device/symlink targets must
// not block, redirect, or truncate existing bytes. Anchor operations to the
// opened parent directory on Linux; publish a private temporary atomically.
fn capture_destination(
    path: &std::path::Path,
) -> io::Result<Option<crate::persistence::FileStamp>> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => crate::persistence::FileStamp::from_metadata(&m)
            .map(Some)
            .ok_or_else(|| io::Error::other("screenshot destination is not a regular file")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn save_capture(
    path: &std::path::Path,
    png: &[u8],
    cancelled: impl Fn() -> bool,
) -> io::Result<()> {
    use std::fs::{self, OpenOptions};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("missing screenshot filename"))?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NONBLOCK)
        .open(parent)?;
    let pinned = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
    let destination = pinned.join(name);
    let previous = capture_destination(&destination)?;
    if cancelled() {
        return Err(io::Error::other("capture cancelled"));
    }
    let (mut file, temporary) = loop {
        let name = format!(
            ".osyn-capture-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let temporary = pinned.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
        {
            Ok(file) => break (file, temporary),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        file.write_all(png)?;
        file.sync_all()?;
        if cancelled() {
            return Err(io::Error::other("capture cancelled"));
        }
        if capture_destination(&destination)? != previous {
            return Err(io::Error::other("screenshot destination changed"));
        }
        if previous.is_none() {
            // Atomic no-replace publication for a newly created destination.
            fs::hard_link(&temporary, &destination)
        } else {
            // Never follow a final symlink; replacement of a regular file
            // is atomic. A non-cooperating concurrent rename in the tiny
            // check/publish interval is not a compare-and-swap.
            fs::rename(&temporary, &destination)
        }
    })();
    let _ = fs::remove_file(&temporary);
    result
}
pub fn submit_capture(
    permit: CapturePermit,
    id: Value,
    width: i32,
    height: i32,
    stride: usize,
    pixels: Vec<u8>,
    path: Option<String>,
) -> io::Result<()> {
    std::thread::Builder::new()
        .name("mcp-capture".into())
        .spawn(move || {
            let result = (|| -> Result<Value, String> {
                if transport_closed() {
                    return Err("capture cancelled".into());
                }
                let mut rgba = pixels;
                // Cairo ARGB32 uses native-endian premultiplied pixels.
                for row in rgba.chunks_exact_mut(stride).take(height as usize) {
                    for px in row[..width as usize * 4].as_chunks_mut::<4>().0 {
                        let value = u32::from_ne_bytes([px[0], px[1], px[2], px[3]]);
                        let a = (value >> 24) as u8;
                        let unpremultiply = |c: u8| {
                            if a == 0 {
                                0
                            } else {
                                ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255)
                                    as u8
                            }
                        };
                        px.copy_from_slice(&[
                            unpremultiply((value >> 16) as u8),
                            unpremultiply((value >> 8) as u8),
                            unpremultiply(value as u8),
                            a,
                        ]);
                    }
                }
                // GdkPixbuf is used entirely on this worker, not a GTK object
                // shared with the live application.
                let pixbuf = gdk_pixbuf::Pixbuf::from_bytes(
                    &gtk4::glib::Bytes::from_owned(rgba),
                    gdk_pixbuf::Colorspace::Rgb,
                    true,
                    8,
                    width,
                    height,
                    stride as i32,
                );
                let png = pixbuf
                    .save_to_bufferv("png", &[])
                    .map_err(|e| e.to_string())?;
                if transport_closed() {
                    return Err("capture cancelled".into());
                }
                let note = if let Some(path) = path {
                    save_capture(std::path::Path::new(&path), &png, transport_closed)
                        .map_err(|e| format!("not saved: {e}"))?;
                    format!(" saved to {path}")
                } else {
                    String::new()
                };
                Ok(image(&id, &png, &format!("{width}x{height}{note}")))
            })();
            send_with_release(
                result.unwrap_or_else(|error| text(&id, error, true)),
                || drop(permit),
            );
        })
        .map(|_| ())
}

pub fn transport_failed() -> bool {
    FAILED.load(Ordering::Acquire)
}
pub fn has_pending_output() -> bool {
    PENDING_OUTPUT.load(Ordering::Acquire) != 0
}
pub fn close_transport() {
    CLOSED.store(true, Ordering::Release);
    OUTPUT.lock().unwrap_or_else(|e| e.into_inner()).take();
}
fn transport_closed() -> bool {
    transport_failed() || CLOSED.load(Ordering::Acquire)
}
fn fail_transport(reason: &str) {
    if !FAILED.swap(true, Ordering::AcqRel) {
        eprintln!("MCP: {reason}");
    }
}

// compare_exchange_weak is stable on the project's Rust 1.83 MSRV.
fn reserve(counter: &AtomicUsize, amount: usize, maximum: usize) -> bool {
    let mut current = counter.load(Ordering::Acquire);
    loop {
        let Some(next) = current.checked_add(amount).filter(|&n| n <= maximum) else {
            return false;
        };
        match counter.compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}
pub fn begin_wait() -> bool {
    reserve(&PENDING_WAITS, 1, MAX_WAITS)
}
pub fn finish_wait() {
    PENDING_WAITS.fetch_sub(1, Ordering::AcqRel);
}

/// Never wait for the client's stdout consumption on the GTK thread.
/// A saturated output queue terminates the transport rather than silently
/// discarding a response and leaving the client waiting forever.
pub fn send(message: Value) {
    send_with_release(message, || {});
}
fn send_with_release(message: Value, release: impl FnOnce()) {
    if transport_closed() {
        return;
    }
    // Account for payload and structural storage without serializing a
    // potentially large PNG a second time on GTK's thread.
    fn estimated_bytes(value: &Value) -> usize {
        match value {
            Value::String(s) => 64usize.saturating_add(s.capacity()),
            Value::Array(a) => a
                .iter()
                .fold(64usize, |n, v| n.saturating_add(estimated_bytes(v))),
            Value::Object(o) => o.iter().fold(64usize, |n, (k, v)| {
                n.saturating_add(k.capacity())
                    .saturating_add(estimated_bytes(v))
                    .saturating_add(64)
            }),
            _ => 64,
        }
    }
    let bytes = estimated_bytes(&message);
    if !reserve(&PENDING_BYTES, bytes, MAX_OUTPUT_BYTES) {
        fail_transport("output memory budget exhausted; closing session");
        return;
    }
    PENDING_OUTPUT.fetch_add(1, Ordering::AcqRel);
    let outbound = Outbound { message, bytes };
    // Transfer ownership from the capture slot to the pending output
    // before a client could observe its reply and request another capture.
    release();
    let queued = OUTPUT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|tx| tx.try_send(outbound).is_ok());
    if !queued && !transport_closed() {
        fail_transport("output queue full or writer unavailable; closing session");
    }
}

struct DeadlineWriter<'a> {
    file: &'a mut std::fs::File,
    deadline: Instant,
}
impl Write for DeadlineWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        use std::os::fd::AsRawFd;
        loop {
            if transport_closed() {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "MCP transport closed",
                ));
            }
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "MCP output deadline",
                ));
            }
            match self.file.write(bytes) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let mut fd = libc::pollfd {
                        fd: self.file.as_raw_fd(),
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    // SAFETY: the live file owns the descriptor and poll
                    // borrows the one initialized pollfd for this call only.
                    let ready = unsafe {
                        libc::poll(&mut fd, 1, remaining.as_millis().clamp(1, 100) as i32)
                    };
                    if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
                    {
                        return Err(io::Error::last_os_error());
                    }
                }
                result => return result,
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[derive(Debug, PartialEq, Eq)]
enum FrameError {
    TooLarge,
    InvalidUtf8,
}

/// Bound allocation even when the peer sends an arbitrarily long line.
/// Drain that line to its delimiter and resume parsing the next frame.
fn read_frame(
    reader: &mut impl BufRead,
    limit: usize,
) -> io::Result<Option<Result<String, FrameError>>> {
    let mut bytes = Vec::new();
    let mut oversized = false;
    let mut seen = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if !seen {
                return Ok(None);
            }
            break;
        }
        seen = true;
        let newline = available.iter().position(|&b| b == b'\n');
        let count = newline.unwrap_or(available.len());
        if !oversized && bytes.len().saturating_add(count) <= limit {
            bytes.extend_from_slice(&available[..count]);
        } else {
            oversized = true;
            bytes.clear();
        }
        reader.consume(count + usize::from(newline.is_some()));
        if newline.is_some() {
            break;
        }
    }
    Ok(Some(if oversized {
        Err(FrameError::TooLarge)
    } else {
        String::from_utf8(bytes).map_err(|_| FrameError::InvalidUtf8)
    }))
}

/// Read stdin through an owned nonblocking descriptor, waking periodically
/// so closing the MCP window stops the reader even if other windows remain.
struct InterruptibleReader(std::fs::File);
impl Read for InterruptibleReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        use std::os::fd::AsRawFd;
        loop {
            if transport_closed() {
                return Ok(0);
            }
            match self.0.read(bytes) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let mut fd = libc::pollfd {
                        fd: self.0.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    // SAFETY: valid owned descriptor and initialized pollfd.
                    let ready = unsafe { libc::poll(&mut fd, 1, 100) };
                    if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
                    {
                        return Err(io::Error::last_os_error());
                    }
                }
                result => return result,
            }
        }
    }
}
fn open_input() -> io::Result<InterruptibleReader> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: duplicate the process's stdin; File owns the new fd.
    let fd = unsafe { libc::fcntl(0, libc::F_DUPFD_CLOEXEC, 3) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if flags < 0
        || unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(InterruptibleReader(file))
}

/// Start independent bounded input and output queues. GTK never writes
/// directly to the potentially stalled protocol pipe.
pub fn spawn() -> mpsc::Receiver<Call> {
    let (tx, rx) = mpsc::sync_channel(CALL_CAPACITY);
    let (out_tx, out_rx) = mpsc::sync_channel::<Outbound>(OUTPUT_CAPACITY);
    let file = CHANNEL.lock().unwrap_or_else(|e| e.into_inner()).take();
    let (Some(mut file), Ok(input)) = (file, open_input()) else {
        fail_transport("unable to initialize protocol descriptors");
        return rx;
    };
    *OUTPUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(out_tx);
    std::thread::Builder::new()
        .name("mcp-output".into())
        .spawn(move || {
            loop {
                let outbound = match out_rx.recv() {
                    Ok(outbound) => outbound,
                    Err(_) => break,
                };
                if transport_closed() {
                    break;
                }
                let deadline = Instant::now() + OUTPUT_DEADLINE;
                let mut writer = BufWriter::with_capacity(
                    65536,
                    DeadlineWriter {
                        file: &mut file,
                        deadline,
                    },
                );
                let result = (|| -> io::Result<()> {
                    serde_json::to_writer(&mut writer, &outbound.message)?;
                    writer.write_all(b"\n")?;
                    writer.flush()
                })();
                drop(outbound);
                if let Err(e) = result {
                    fail_transport(&format!("output failure: {e}"));
                    break;
                }
            }
        })
        .expect("MCP output thread");
    std::thread::Builder::new()
        .name("mcp-stdio".into())
        .spawn(move || {
            let mut input = BufReader::new(input);
            let mut session = Session::default();
            while !transport_closed() {
                match read_frame(&mut input, MAX_REQUEST_BYTES) {
                    Ok(Some(Ok(line))) if !line.trim().is_empty() => {
                        if let Some(reply) = dispatch(&mut session, &line, &tx) {
                            send(reply);
                        }
                    }
                    Ok(Some(Ok(_))) => {}
                    Ok(Some(Err(FrameError::TooLarge))) => {
                        send(error(&Value::Null, -32001, "request exceeds 64 KiB"))
                    }
                    Ok(Some(Err(FrameError::InvalidUtf8))) => {
                        send(error(&Value::Null, -32700, "invalid UTF-8"))
                    }
                    Ok(None) => break,
                    Err(e) => {
                        fail_transport(&format!("input failure: {e}"));
                        break;
                    }
                }
            }
        })
        .expect("MCP stdin thread");
    rx
}

/// GDK modifier names accepted by the `key` tool.
pub fn modifier_names(arguments: &Value) -> Result<Vec<String>, String> {
    let Some(list) = arguments.get("modifiers") else {
        return Ok(Vec::new());
    };
    let list = list.as_array().ok_or("modifiers must be an array")?;
    list.iter()
        .map(|item| match item.as_str() {
            Some(name @ ("ctrl" | "shift" | "alt")) => Ok(name.to_string()),
            _ => Err(format!("unknown modifier {item}")),
        })
        .collect()
}

pub fn number(arguments: &Value, name: &str) -> Result<f64, String> {
    arguments
        .get(name)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("missing numeric argument '{name}'"))
}

pub fn string<'a>(arguments: &'a Value, name: &str) -> Result<&'a str, String> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string argument '{name}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_regression_capture_publication_preserves_special_files() {
        use std::fs;
        use std::os::unix::{ffi::OsStrExt, fs::symlink};
        let root = std::env::temp_dir().join(format!("osyn-capture-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("capture.png");
        save_capture(&path, b"first", || false).unwrap();
        let hard = root.join("hard.png");
        fs::hard_link(&path, &hard).unwrap();
        save_capture(&path, b"second", || false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::read(&hard).unwrap(), b"first");
        let symlink_path = root.join("link.png");
        symlink(&path, &symlink_path).unwrap();
        assert!(save_capture(&symlink_path, b"bad", || false).is_err());
        let fifo = root.join("fifo");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: a terminated pathname inside our test directory.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(save_capture(&fifo, b"bad", || false).is_err());
        assert!(save_capture(&root, b"bad", || false).is_err());
        let cancelled = std::cell::Cell::new(0);
        assert!(
            save_capture(&path, b"cancel", || {
                cancelled.set(cancelled.get() + 1);
                cancelled.get() >= 2
            })
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"second");
        let changed = std::cell::Cell::new(false);
        assert!(
            save_capture(&path, b"bad", || {
                if changed.replace(true) {
                    fs::write(&path, b"other writer").unwrap();
                }
                false
            })
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"other writer");
        assert!(fs::read_dir(&root).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".osyn-capture-")
        }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn audit_regression_capture_and_outbound_guards_release_on_drop() {
        let permit = begin_capture().expect("single capture");
        assert!(capture_pending());
        assert!(begin_capture().is_none());
        drop(permit);
        assert!(!capture_pending());
        let initial_count = PENDING_OUTPUT.load(Ordering::Acquire);
        let initial_bytes = PENDING_BYTES.load(Ordering::Acquire);
        let (tx, rx) = mpsc::sync_channel(2);
        for _ in 0..2 {
            assert!(reserve(&PENDING_BYTES, 64, MAX_OUTPUT_BYTES));
            PENDING_OUTPUT.fetch_add(1, Ordering::AcqRel);
            tx.try_send(Outbound {
                message: Value::Null,
                bytes: 64,
            })
            .ok()
            .unwrap();
        }
        drop(rx);
        assert_eq!(PENDING_OUTPUT.load(Ordering::Acquire), initial_count);
        assert_eq!(PENDING_BYTES.load(Ordering::Acquire), initial_bytes);
    }

    #[test]
    fn audit_regression_bounded_frames_and_call_queue() {
        let mut reader = BufReader::with_capacity(5, &b"123456789\n12345678\n\xff\nlast"[..]);
        assert_eq!(
            read_frame(&mut reader, 8).unwrap(),
            Some(Err(FrameError::TooLarge))
        );
        assert_eq!(
            read_frame(&mut reader, 8).unwrap(),
            Some(Ok("12345678".into()))
        );
        assert_eq!(
            read_frame(&mut reader, 8).unwrap(),
            Some(Err(FrameError::InvalidUtf8))
        );
        assert_eq!(read_frame(&mut reader, 8).unwrap(), Some(Ok("last".into())));
        assert_eq!(read_frame(&mut reader, 8).unwrap(), None);
        let (tx, rx) = mpsc::sync_channel(1);
        let mut session = Session::Ready;
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"state"}}"#;
        assert!(dispatch(&mut session, req, &tx).is_none());
        assert_eq!(
            dispatch(&mut session, req, &tx).unwrap()["error"]["code"],
            -32000
        );
        assert!(rx.try_recv().is_ok());
        assert!(dispatch(&mut session, req, &tx).is_none());
        assert_eq!(
            dispatch(&mut session, &"x".repeat(MAX_REQUEST_BYTES + 1), &tx).unwrap()["error"]["code"],
            -32001
        );
        let counter = AtomicUsize::new(0);
        assert!(reserve(&counter, 2, 3));
        assert!(!reserve(&counter, 2, 3));
        assert!(reserve(&counter, 1, 3));
        assert_eq!(counter.load(Ordering::Acquire), 3);
    }

    #[test]
    fn flag_is_removed_before_gtk_parses_arguments() {
        let mut args = vec!["open-synthesia".into(), "--mcp".into(), "song.mid".into()];
        assert!(take_flag(&mut args));
        assert_eq!(args, ["open-synthesia", "song.mid"]);
        assert!(!take_flag(&mut args));
    }

    #[test]
    fn handshake_listing_and_tool_calls() {
        let (tx, rx) = mpsc::sync_channel(16);
        let mut session = Session::default();
        let early = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        assert_eq!(
            dispatch(&mut session, early, &tx).unwrap()["error"]["code"],
            -32002
        );
        assert_eq!(
            dispatch(
                &mut session,
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
                &tx
            )
            .unwrap()["error"]["code"],
            -32602
        );
        let init = dispatch(&mut session,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#,
            &tx,
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert!(init["result"]["capabilities"]["tools"].is_object());
        assert_eq!(
            dispatch(&mut session, early, &tx).unwrap()["error"]["code"],
            -32002
        );
        assert_eq!(
            dispatch(
                &mut session,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                &tx
            ),
            None
        );
        let list = dispatch(
            &mut session,
            r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#,
            &tx,
        )
        .unwrap();
        let names = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "screenshot",
                "state",
                "present_parity",
                "parts_native_markup",
                "parts_prepared",
                "parts_set_prepared_role",
                "parts_set_prepared_audible",
                "parts_set_prepared_hand_color",
                "parts_set_prepared_color",
                "parts_set_prepared_program",
                "melody_concurrent",
                "notation_user_notes",
                "key",
                "click",
                "move",
                "scroll",
                "open",
                "compose",
                "goto",
                "wait"
            ]
        );
        assert_eq!(
            dispatch(
                &mut session,
                r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"key","arguments":{"key":"F10"}}}"#,
                &tx
            ),
            None
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            Call {
                id: json!(7),
                name: "key".into(),
                arguments: json!({"key": "F10"})
            }
        );
        let unknown = dispatch(
            &mut session,
            r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#,
            &tx,
        )
        .unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
        let bad = dispatch(&mut session, "{", &tx).unwrap();
        assert_eq!(bad["error"]["code"], -32700);
    }

    #[test]
    fn compose_arguments_are_validated_before_reaching_the_application() {
        let ok = |args: Value| validate_arguments("compose", &args);
        assert!(ok(json!({})).is_ok());
        assert!(ok(json!({"style": 7, "length": "epic", "key": 11, "boldness": 4, "second": 0, "share": 30,
            "band": false, "seed": 18446744073709551615u64, "open": true}))
        .is_ok());
        for bad in [
            json!({"style": 16}),
            json!({"key": 12}),
            json!({"boldness": 5}),
            json!({"share": 35}),
            json!({"share": 5}),
            json!({"length": "huge"}),
            json!({"seed": -1}),
            json!({"seed": "1"}),
            json!({"band": 1}),
            json!({"open": "yes"}),
            json!({"style": 3, "second": 3}),
        ] {
            assert!(ok(bad.clone()).is_err(), "{bad}");
        }
        let settings = crate::compose_ui::settings_from_json(
            &json!({"style": 9, "length": "long", "key": 2, "second": 5, "share": 40, "band": false}),
        );
        assert_eq!(
            (settings.style, settings.second, settings.share),
            (9, Some(5), 40)
        );
        assert_eq!((settings.key, settings.band), (Some(2), false));
        assert_eq!(settings.form, composer::music::Form::Long);
    }

    #[test]
    fn argument_helpers_validate_types() {
        let args = json!({"x": 3.5, "key": "a", "modifiers": ["ctrl", "shift"]});
        assert_eq!(number(&args, "x"), Ok(3.5));
        assert!(number(&args, "y").is_err());
        assert_eq!(string(&args, "key"), Ok("a"));
        assert_eq!(modifier_names(&args).unwrap(), ["ctrl", "shift"]);
        assert!(modifier_names(&json!({"modifiers": ["meta"]})).is_err());
        let png = image(&json!(1), b"\x89PNG", "ok");
        assert_eq!(png["result"]["content"][0]["mimeType"], "image/png");
        assert_eq!(text(&json!(1), "x", true)["result"]["isError"], true);
    }
}
