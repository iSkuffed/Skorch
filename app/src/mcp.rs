//! Local MCP bridge. Socket traffic is private to this module, not MCP.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::{
    fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    net::{UnixListener, UnixStream},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};

const LIMIT: usize = 32 * 1024 * 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const IO_TIMEOUT: Duration = Duration::from_secs(35);
const VERSION: &str = "2025-11-25";

pub struct Call {
    pub tool: String,
    pub args: Value,
    pub reply: mpsc::Sender<Reply>,
}
#[derive(Debug)]
pub enum Content {
    Text(String),
    Png(Vec<u8>),
}
pub type Reply = Result<Vec<Content>, String>;

#[cfg(unix)]
fn runtime_dir() -> io::Result<PathBuf> {
    let root = std::env::var_os("XDG_RUNTIME_DIR")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set"))?;
    let root = PathBuf::from(root);
    let meta = fs::symlink_metadata(&root)?;
    let uid = fs::metadata("/proc/self")?.uid();
    if !root.is_absolute() || !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "XDG_RUNTIME_DIR must be a private directory owned by the current user",
        ));
    }
    let dir = root.join("skorch");
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Skorch runtime directory is not private",
        ));
    }
    Ok(dir)
}
/// What is under %LOCALAPPDATA% is private to its user by the default access list.
#[cfg(windows)]
fn runtime_dir() -> io::Result<PathBuf> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))?;
    let dir = root.join("skorch");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}
fn socket_path() -> io::Result<PathBuf> {
    Ok(runtime_dir()?.join("window.sock"))
}

pub struct Server {
    stop: Arc<AtomicBool>,
    clients: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
    path: PathBuf,
    _lock: File,
}
impl Server {
    pub fn start(wake: Arc<dyn Fn() + Send + Sync>) -> io::Result<(Self, mpsc::Receiver<Call>)> {
        Self::start_at(socket_path()?, wake)
    }
    fn start_at(
        path: PathBuf,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<(Self, mpsc::Receiver<Call>)> {
        let lock_path = path.with_extension("lock");
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        let lock = options.open(lock_path)?;
        // The lock serializes stale-socket recovery and remains held until the listener is gone.
        if lock.try_lock().is_err() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "another Skorch window owns the socket",
            ));
        }
        // not `exists`: on Windows the socket is a reparse point that cannot be followed
        if !matches!(fs::symlink_metadata(&path), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            match UnixStream::connect(&path) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        "another Skorch window owns the socket",
                    ));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    match fs::remove_file(&path) {
                        Ok(()) => (),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                        Err(e) => return Err(e),
                    }
                }
                Err(e) => return Err(e),
            }
        }
        let listener = UnixListener::bind(&path)?;
        #[cfg(unix)]
        let private = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        #[cfg(windows)]
        let private = Ok::<_, io::Error>(());
        if let Err(e) = private.and_then(|_| listener.set_nonblocking(true)) {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let clients = Arc::new(AtomicUsize::new(0));
        let (s, c) = (stop.clone(), clients.clone());
        let thread = thread::spawn(move || {
            while !s.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (tx, wake, s, c) = (tx.clone(), wake.clone(), s.clone(), c.clone());
                        c.fetch_add(1, Ordering::AcqRel);
                        thread::spawn(move || {
                            window_client(stream, tx, wake, &s);
                            c.fetch_sub(1, Ordering::AcqRel);
                        });
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(30))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok((
            Self {
                stop,
                clients,
                thread: Some(thread),
                path,
                _lock: lock,
            },
            rx,
        ))
    }
    pub fn clients(&self) -> usize {
        self.clients.load(Ordering::Acquire)
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

fn read_line_limited<R: BufRead>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut buf = Vec::new();
    let n = reader
        .take((LIMIT + 1) as u64)
        .read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > LIMIT || !buf.ends_with(b"\n") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large or incomplete",
        ));
    }
    Ok(Some(buf))
}
fn send_json<W: Write>(out: &mut W, v: &Value) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(v)?;
    if bytes.len() >= LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    bytes.push(b'\n');
    out.write_all(&bytes)?;
    out.flush()
}
fn window_client(
    mut stream: UnixStream,
    tx: mpsc::Sender<Call>,
    wake: Arc<dyn Fn() + Send + Sync>,
    stop: &AtomicBool,
) {
    // Windows hands the listener's non-blocking mode down to what it accepts
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let Ok(input) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(input);
    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let line = match read_line_limited(&mut reader) {
            Ok(Some(x)) => x,
            Ok(None) => break,
            Err(_) => break,
        };
        let v: Value = match serde_json::from_slice(&line) {
            Ok(v) => v,
            Err(_) => break,
        };
        let Some(tool) = v.get("tool").and_then(Value::as_str) else {
            break;
        };
        let (reply, rx) = mpsc::channel();
        if tx
            .send(Call {
                tool: tool.to_owned(),
                args: v.get("args").cloned().unwrap_or(json!({})),
                reply,
            })
            .is_err()
        {
            break;
        }
        wake();
        let until = Instant::now() + CALL_TIMEOUT;
        let result = loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(r) => break r,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err("Skorch could not complete the call".into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    if Instant::now() >= until {
                        break Err("Skorch timed out".into());
                    }
                    // A closed peer is detected without waiting for the UI to respond.
                    let _ = stream.set_nonblocking(true);
                    let mut byte = [0];
                    let disconnected = stream.read(&mut byte).is_ok();
                    let _ = stream.set_nonblocking(false);
                    if disconnected {
                        return;
                    }
                }
            }
        };
        let wire = match result {
            Ok(content) => {
                json!({"content": content.into_iter().map(|c| match c { Content::Text(s) => json!({"type":"text","text":s}), Content::Png(b) => json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(b)}) }).collect::<Vec<_>>() })
            }
            Err(e) => json!({"error":e}),
        };
        if send_json(&mut stream, &wire).is_err() {
            break;
        }
    }
}

fn call_window(path: &Path, name: &str, args: Value) -> Reply {
    let mut stream = UnixStream::connect(path).map_err(|_| "Skorch isn't open".to_owned())?;
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(|e| e.to_string())?;
    send_json(&mut stream, &json!({"tool":name,"args":args})).map_err(|e| e.to_string())?;
    let line = read_line_limited(&mut BufReader::new(stream))
        .map_err(|e| format!("Skorch connection failed: {e}"))?
        .ok_or("Skorch disconnected")?;
    let response: Value = serde_json::from_slice(&line).map_err(|e| e.to_string())?;
    if let Some(e) = response.get("error").and_then(Value::as_str) {
        return Err(e.into());
    }
    let items = response
        .get("content")
        .and_then(Value::as_array)
        .ok_or("Invalid response from Skorch")?;
    items
        .iter()
        .map(|c| match c.get("type").and_then(Value::as_str) {
            Some("text") => Ok(Content::Text(
                c.get("text")
                    .and_then(Value::as_str)
                    .ok_or("Invalid text")?
                    .into(),
            )),
            Some("image") if c.get("mimeType").and_then(Value::as_str) == Some("image/png") => {
                Ok(Content::Png(
                    STANDARD
                        .decode(
                            c.get("data")
                                .and_then(Value::as_str)
                                .ok_or("Invalid image")?,
                        )
                        .map_err(|e| e.to_string())?,
                ))
            }
            _ => Err("Invalid content from Skorch".into()),
        })
        .collect()
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({"name":name,"description":description,"inputSchema":object(properties,required)})
}
/// MCP tool definitions, available even when the window is closed.
pub fn tools() -> Vec<Value> {
    let number = json!({"type":"number"});
    let boolean = json!({"type":"boolean"});
    let string = json!({"type":"string"});
    let id = json!({"type":"integer","minimum":0});
    let mask = json!({"type":["integer","null"],"minimum":0,"description":"Mask ID, or null for the whole picture."});
    let unit = json!({"type":"number","minimum":0,"maximum":1});
    let filter = json!({"type":["object","null"],"description":"Limit the effect to a color, or null to clear the filter.","properties":{"color":{"type":"array","items":{"type":"integer","minimum":0,"maximum":255},"minItems":3,"maxItems":3},"tolerance":{"type":"number","minimum":0,"maximum":1},"exclude":{"type":"boolean"}},"additionalProperties":false});
    let settings = json!({"type":"object","description":"Effect-specific settings. Use describe_effects to discover names and ranges."});
    vec![
        tool(
            "get_state",
            "Get the open picture, masks, effects, playback and project state.",
            json!({}),
            &[],
        ),
        tool(
            "describe_effects",
            "List effect kinds, settings, ranges and presets.",
            json!({}),
            &[],
        ),
        tool(
            "open",
            "Open an image or Skorch project from a local path. Unsaved work is kept unless discard_unsaved is true.",
            json!({"path":string,"discard_unsaved":boolean}),
            &["path"],
        ),
        tool(
            "save",
            "Save the project; provide a path for a new project.",
            json!({"path":string,"overwrite":boolean}),
            &[],
        ),
        tool(
            "view",
            "Render PNG previews at the given times in seconds. View before and after edits.",
            json!({"times":{"type":"array","items":number},"max_side":{"type":"integer","minimum":1},"show_selection":boolean,"original":boolean}),
            &[],
        ),
        tool(
            "select",
            "Create or modify a mask. Points are [x,y], each 0 to 1 from the top left; rectangle and ellipse use two corners, lasso a polygon, brush a stroke, wand a starting point. Brush size is a fraction of the shorter side. Mode new makes a new mask (or replaces the given one); add, subtract and intersect change the given or selected mask.",
            json!({"shape":{"enum":["all","rectangle","ellipse","lasso","brush","wand"]},"points":{"type":"array","items":{"type":"array","prefixItems":[unit,unit],"items":false,"minItems":2,"maxItems":2}},"mode":{"enum":["new","add","subtract","intersect"]},"mask":mask,"tolerance":unit,"connected":boolean,"size":number,"hardness":unit,"opacity":unit}),
            &["shape"],
        ),
        tool(
            "set_mask",
            "Change a mask's name, feather in mask pixels, or inversion.",
            json!({"id":id,"name":string,"feather":{"type":"number","minimum":0,"maximum":128},"inverted":boolean}),
            &["id"],
        ),
        tool(
            "remove_mask",
            "Remove a mask by ID.",
            json!({"id":id}),
            &["id"],
        ),
        tool(
            "add_effect",
            "Add an effect. Without mask it takes the selected area; a null mask covers the whole picture; beat controls music response from 0 to 1.",
            json!({"kind":{"enum":["Bloom","Glow","Particles","Rain","Snow","Embers","Dust","Fog","Sway"]},"settings":settings,"mask":mask,"beat":unit,"filter":filter}),
            &["kind"],
        ),
        tool(
            "set_effect",
            "Update an effect by its zero-based index; omitted fields stay unchanged.",
            json!({"index":id,"on":boolean,"settings":settings,"mask":mask,"beat":unit,"filter":filter}),
            &["index"],
        ),
        tool(
            "remove_effect",
            "Remove an effect by zero-based index.",
            json!({"index":id}),
            &["index"],
        ),
        tool(
            "move_effect",
            "Move an effect between zero-based indices; draw order matters.",
            json!({"from":id,"to":id}),
            &["from", "to"],
        ),
        tool(
            "apply_preset",
            "Add the effects in a named preset, optionally restricted to a mask.",
            json!({"name":string,"mask":mask}),
            &["name"],
        ),
        tool(
            "set_loop",
            "Set the loop length in seconds, from 1 to 60.",
            json!({"seconds":{"type":"number","minimum":1,"maximum":60}}),
            &["seconds"],
        ),
        tool(
            "set_song",
            "Set a local song path, or null to remove the song.",
            json!({"path":{"type":["string","null"]}}),
            &["path"],
        ),
        tool(
            "play",
            "Start or pause playback, optionally seeking to a time in seconds.",
            json!({"playing":boolean,"time":number}),
            &["playing"],
        ),
        tool("undo", "Undo the last edit.", json!({}), &[]),
        tool("redo", "Redo an undone edit.", json!({}), &[]),
        tool(
            "export",
            "Start exporting an animation to a local path.",
            json!({"path":string,"format":{"enum":["mp4","webm","gif"]},"size":{"type":"array","items":{"type":"integer","minimum":1},"minItems":2,"maxItems":2},"fps":{"type":"integer","minimum":1},"seconds":{"type":"number","exclusiveMinimum":0},"overwrite":boolean}),
            &["path", "format"],
        ),
        tool(
            "export_status",
            "Get export progress and any error.",
            json!({}),
            &[],
        ),
        tool("cancel_export", "Cancel the active export.", json!({}), &[]),
    ]
}
fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn dispatch(v: Value, path: Option<&Path>) -> Option<Value> {
    let id = v.get("id").cloned();
    let invalid_id = id
        .as_ref()
        .is_some_and(|x| !(x.is_string() || x.is_i64() || x.is_u64() || x.is_null()));
    if v.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || v.get("method").and_then(Value::as_str).is_none()
        || invalid_id
    {
        return Some(rpc_error(Value::Null, -32600, "Invalid Request"));
    }
    let method = v["method"].as_str().unwrap();
    let id = id?;
    let params = v.get("params").cloned().unwrap_or(json!({}));
    let result = match method {
        "initialize" => {
            let Some(requested) = params.get("protocolVersion").and_then(Value::as_str) else {
                return Some(rpc_error(id, -32602, "Missing protocolVersion"));
            };
            let version =
                if ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"].contains(&requested) {
                    requested
                } else {
                    VERSION
                };
            json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"skorch","version":env!("CARGO_PKG_VERSION")},"instructions":"View the picture before and after changes. Everything can be undone. Coordinates are 0 to 1 from the top left."})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(rpc_error(id, -32602, "Missing tool name"));
            };
            if !tools().iter().any(|t| t["name"] == name) {
                return Some(rpc_error(id, -32602, "Unknown tool"));
            }
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            if !args.is_object() {
                return Some(rpc_error(id, -32602, "Tool arguments must be an object"));
            }
            let reply = path
                .ok_or_else(|| "Skorch isn't open".to_owned())
                .and_then(|p| call_window(p, name, args));
            match reply {
                Ok(items) => {
                    json!({"content":items.into_iter().map(|c| match c { Content::Text(s) => json!({"type":"text","text":s}), Content::Png(b) => json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(b)}) }).collect::<Vec<_>>(),"isError":false})
                }
                Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
            }
        }
        _ => return Some(rpc_error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn serve<R: BufRead, W: Write>(mut input: R, mut output: W, path: Option<&Path>) -> io::Result<()> {
    loop {
        let line = match read_line_limited(&mut input) {
            Ok(Some(line)) => line,
            Ok(None) => return Ok(()),
            Err(e) => {
                let _ = send_json(
                    &mut output,
                    &rpc_error(Value::Null, -32700, "Message too large or incomplete"),
                );
                return Err(e);
            }
        };
        let response = match serde_json::from_slice(&line) {
            Ok(v) => dispatch(v, path),
            Err(_) => Some(rpc_error(Value::Null, -32700, "Parse error")),
        };
        if let Some(v) = response {
            send_json(&mut output, &v)?;
        }
    }
}
/// Run the stdio MCP server. Each tool call reconnects, so a later-opened window is found.
pub fn serve_stdio() {
    let path = socket_path().ok();
    let _ = serve(io::stdin().lock(), io::stdout().lock(), path.as_deref());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "skorch-mcp-test-{}-{:?}",
            std::process::id(),
            thread::current().id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn run(path: &Path, messages: &[Value]) -> Vec<Value> {
        let input = messages
            .iter()
            .map(|v| format!("{v}\n"))
            .collect::<String>();
        let mut out = Vec::new();
        serve(Cursor::new(input), &mut out, Some(path)).unwrap();
        out.split(|b| *b == b'\n')
            .filter(|s| !s.is_empty())
            .map(|s| serde_json::from_slice(s).unwrap())
            .collect()
    }
    fn request(id: u32, method: &str, params: Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
    }
    #[test]
    fn end_to_end_reconnect_and_content() {
        let dir = temp();
        let path = dir.join("window.sock");
        let msgs = [
            request(1, "initialize", json!({"protocolVersion":"1999-01-01"})),
            request(2, "tools/list", json!({})),
            request(3, "tools/call", json!({"name":"view"})),
        ];
        let no_window = run(&path, &msgs);
        assert_eq!(no_window[0]["result"]["protocolVersion"], VERSION);
        assert_eq!(
            no_window[1]["result"]["tools"].as_array().unwrap().len(),
            21
        );
        assert_eq!(no_window[2]["result"]["isError"], true);
        let (server, rx) = Server::start_at(path.clone(), Arc::new(|| {})).unwrap();
        let ui = thread::spawn(move || {
            let call = rx.recv().unwrap();
            assert_eq!(call.tool, "view");
            assert_eq!(call.args, json!({"times":[1]}));
            call.reply
                .send(Ok(vec![
                    Content::Text("preview".into()),
                    Content::Png(vec![137, 80, 78, 71]),
                ]))
                .unwrap();
            let call = rx.recv().unwrap();
            call.reply.send(Err("bad selection".into())).unwrap();
        });
        let responses = run(
            &path,
            &[
                request(
                    4,
                    "tools/call",
                    json!({"name":"view","arguments":{"times":[1]}}),
                ),
                request(
                    5,
                    "tools/call",
                    json!({"name":"select","arguments":{"shape":"all"}}),
                ),
            ],
        );
        assert_eq!(
            responses[0]["result"]["content"][1],
            json!({"type":"image","mimeType":"image/png","data":"iVBORw=="})
        );
        assert_eq!(responses[1]["result"]["isError"], true);
        assert_eq!(
            responses[1]["result"]["content"][0]["text"],
            "bad selection"
        );
        ui.join().unwrap();
        drop(server);
        assert!(!path.exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn live_socket_cannot_be_stolen_and_stale_recovers() {
        let dir = temp();
        let path = dir.join("window.sock");
        {
            let listener = UnixListener::bind(&path).unwrap();
            drop(listener);
        }
        let (server, _) = Server::start_at(path.clone(), Arc::new(|| {})).unwrap();
        #[cfg(unix)]
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(Server::start_at(path.clone(), Arc::new(|| {})).is_err());
        assert!(UnixStream::connect(&path).is_ok());
        drop(server);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn vanished_client_drops_reply_receiver() {
        let dir = temp();
        let path = dir.join("window.sock");
        let (server, rx) = Server::start_at(path.clone(), Arc::new(|| {})).unwrap();
        let mut stream = UnixStream::connect(&path).unwrap();
        send_json(&mut stream, &json!({"tool":"get_state","args":{}})).unwrap();
        let call = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(stream);
        let deadline = Instant::now() + Duration::from_secs(3);
        while server.clients() != 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(server.clients(), 0);
        assert!(call.reply.send(Ok(vec![])).is_err());
        drop(server);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn malformed_unknown_and_notifications() {
        let dir = temp();
        let path = dir.join("none");
        let output = run(
            &path,
            &[
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                request(1, "missing", json!({})),
                request(2, "tools/call", json!({"name":"missing"})),
                json!({"method":"ping","id":3}),
            ],
        );
        assert_eq!(output.len(), 3);
        assert_eq!(output[0]["error"]["code"], -32601);
        assert_eq!(output[1]["error"]["code"], -32602);
        assert_eq!(output[2]["error"]["code"], -32600);
        fs::remove_dir_all(dir).unwrap();
    }
}
