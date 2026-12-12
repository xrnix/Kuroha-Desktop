//! Hybrid source bridge: in-process pure-Rust `kuroha-sources` + optional on-demand JVM host process.

use crate::services::rust_sources::{RustSourceEngine, is_rust_source_id};
use crate::store::SourceEngineMode;
use futures::channel::{mpsc, oneshot};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone)]
pub enum BridgeError {
    Challenge { url: String, user_agent: String },
    Failed(String),
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Challenge { url, .. } => write!(f, "Cloudflare gate encountered at {url}"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

type ReplyOutcome = Result<Value, BridgeError>;
type PendingReplies = Arc<Mutex<HashMap<u64, oneshot::Sender<ReplyOutcome>>>>;

struct JvmProcess {
    stdin: ChildStdin,
    pending: PendingReplies,
    child: Child,
}

impl Drop for JvmProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_jvm_process(
    bin: &Path,
    data_dir: &Path,
    heap_mb: u32,
    wv_tx: mpsc::UnboundedSender<Value>,
) -> std::io::Result<JvmProcess> {
    let mut proc_cmd = Command::new(bin);
    if let Some(jre_dir) = bin
        .parent()
        .and_then(Path::parent)
        .map(|dir| dir.join("jre"))
        .filter(|dir| dir.exists())
    {
        proc_cmd.env("JAVA_HOME", jre_dir);
    }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut proc_cmd, 0x0800_0000);

    let heap_flags = format!(
        "-Xms4m -Xmx{heap_mb}m -XX:+UseSerialGC -XX:MaxHeapFreeRatio=15 -XX:MinHeapFreeRatio=5 -XX:-ShrinkHeapInSteps -XX:MaxMetaspaceSize=40m -XX:CompressedClassSpaceSize=16m -XX:ReservedCodeCacheSize=16m -Xss256k"
    );
    let mut child_proc = proc_cmd
        .arg(data_dir)
        .env("KUROHA_BRIDGE_OPTS", heap_flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stderr = child_proc.stderr.take().expect("stderr pipe");
    let stdout = child_proc.stdout.take().expect("stdout pipe");
    let stdin = child_proc.stdin.take().expect("stdin pipe");

    forward_stderr(stderr);
    let pending: PendingReplies = Arc::default();
    route_stdout(stdout, pending.clone(), wv_tx);

    Ok(JvmProcess {
        stdin,
        pending,
        child: child_proc,
    })
}

pub struct JvmBridge {
    bin: PathBuf,
    host_data_dir: PathBuf,
    app_data_dir: PathBuf,
    heap_mb: u32,
    wv_tx: mpsc::UnboundedSender<Value>,
    wv_rx: Mutex<Option<mpsc::UnboundedReceiver<Value>>>,
    jvm: Mutex<Option<JvmProcess>>,
    next_id: AtomicU64,
    rust: Mutex<Option<Arc<RustSourceEngine>>>,
    mode: Mutex<SourceEngineMode>,
}

impl JvmBridge {
    pub fn new(
        bin: &Path,
        host_data_dir: &Path,
        app_data_dir: &Path,
        heap_mb: u32,
        initial_mode: SourceEngineMode,
    ) -> std::io::Result<Arc<Self>> {
        let (wv_tx, wv_rx) = mpsc::unbounded();
        let jvm = if initial_mode.uses_jvm() {
            Some(spawn_jvm_process(bin, host_data_dir, heap_mb, wv_tx.clone())?)
        } else {
            None
        };
        let rust = if initial_mode.uses_rust() {
            Some(Arc::new(RustSourceEngine::new(app_data_dir.to_path_buf())))
        } else {
            None
        };
        Ok(Arc::new(Self {
            bin: bin.to_path_buf(),
            host_data_dir: host_data_dir.to_path_buf(),
            app_data_dir: app_data_dir.to_path_buf(),
            heap_mb,
            wv_tx,
            wv_rx: Mutex::new(Some(wv_rx)),
            jvm: Mutex::new(jvm),
            next_id: AtomicU64::new(1),
            rust: Mutex::new(rust),
            mode: Mutex::new(initial_mode),
        }))
    }

    pub fn spawn(bin: &Path, data_dir: &Path, heap_mb: u32) -> std::io::Result<Arc<Self>> {
        Self::new(bin, data_dir, data_dir, heap_mb, SourceEngineMode::Both)
    }

    pub fn rust_engine(&self) -> Option<Arc<RustSourceEngine>> {
        self.rust.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn mode(&self) -> SourceEngineMode {
        *self.mode.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_jvm_running(&self) -> bool {
        self.jvm.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    pub fn set_mode(&self, next: SourceEngineMode) -> Result<(), String> {
        *self.mode.lock().unwrap_or_else(|e| e.into_inner()) = next;

        // Lazily spin up or completely tear down RustSourceEngine to free 100% of its RAM in JvmOnly mode.
        {
            let mut rguard = self.rust.lock().unwrap_or_else(|e| e.into_inner());
            if !next.uses_rust() {
                if let Some(old_engine) = rguard.take() {
                    old_engine.clear();
                    std::thread::spawn(move || drop(old_engine));
                }
            } else if rguard.is_none() {
                *rguard = Some(Arc::new(RustSourceEngine::new(self.app_data_dir.clone())));
            }
        }

        let mut guard = self.jvm.lock().unwrap_or_else(|e| e.into_inner());
        if !next.uses_jvm() {
            // Immediately terminate JVM process so it consumes 0 MB RAM.
            if let Some(proc_handle) = guard.take() {
                drop(proc_handle);
            }
            return Ok(());
        }
        if guard.is_none() {
            let spawned = spawn_jvm_process(
                &self.bin,
                &self.host_data_dir,
                self.heap_mb,
                self.wv_tx.clone(),
            )
            .map_err(|e| format!("failed to start JVM bridge: {e}"))?;
            *guard = Some(spawned);
        }
        Ok(())
    }

    pub async fn call(&self, op: &str, mut params: Value) -> ReplyOutcome {
        if op == "setCookies" {
            if let Some(url) = params["url"].as_str() {
                let cookies: Vec<String> = params["cookies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect();
                if let Some(rust) = self.rust_engine() {
                    rust.set_domain_clearance(url, &cookies);
                }
            }
            if !self.is_jvm_running() {
                return Ok(json!(true));
            }
        } else if op == "setUserAgent" {
            if let (Some(url), Some(ua)) = (params["url"].as_str(), params["userAgent"].as_str()) {
                if let Some(rust) = self.rust_engine() {
                    rust.set_user_agent(url, ua.to_string());
                }
            }
            if !self.is_jvm_running() {
                return Ok(json!(true));
            }
        } else if op == "browserOnly" && !self.is_jvm_running() {
            return Ok(json!(true));
        }

        if params["source"].as_str().is_some_and(is_rust_source_id) {
            let Some(rust) = self.rust_engine() else {
                return Err(BridgeError::Failed(
                    "Kuroha Rust source engine is disabled (switch Source Engine in Settings)".into(),
                ));
            };
            return rust.call(op, params).await;
        }

        let req_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        params["id"] = req_id.into();
        params["op"] = op.into();

        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.jvm.lock().unwrap_or_else(|e| e.into_inner());
            let Some(proc_handle) = guard.as_mut() else {
                return Err(BridgeError::Failed(
                    "Android JVM extension engine is disabled (switch Source Engine in Settings)".into(),
                ));
            };
            proc_handle
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(req_id, tx);
            let send_res = writeln!(proc_handle.stdin, "{params}").and_then(|_| proc_handle.stdin.flush());
            if let Err(err) = send_res {
                proc_handle
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&req_id);
                return Err(BridgeError::Failed(format!("extension host is not running: {err}")));
            }
        }

        rx.await
            .unwrap_or_else(|_| Err(BridgeError::Failed("Extension engine disconnected".into())))
    }

    pub fn drain_webview_queue(&self) -> Option<mpsc::UnboundedReceiver<Value>> {
        self.wv_rx.lock().unwrap().take()
    }

    pub fn queue_webview_cmd(&self, cmd: Value) {
        let _ = self.wv_tx.unbounded_send(cmd);
    }

    pub fn notify(&self, event: &Value) {
        if let Ok(mut guard) = self.jvm.lock()
            && let Some(proc_handle) = guard.as_mut()
        {
            let _ = writeln!(proc_handle.stdin, "{event}").and_then(|_| proc_handle.stdin.flush());
        }
    }

    pub async fn push_host_cookies(&self, url: &str, cookies: Vec<String>) -> ReplyOutcome {
        self.call("setCookies", json!({ "url": url, "cookies": cookies })).await
    }
}

impl Drop for JvmBridge {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.jvm.lock() {
            let _ = guard.take();
        }
    }
}

fn forward_stderr(stream: ChildStderr) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut line_buf = Vec::new();
        while reader.read_until(b'\n', &mut line_buf).is_ok_and(|n| n > 0) {
            eprint!("{}", String::from_utf8_lossy(&line_buf));
            line_buf.clear();
        }
    });
}

fn route_stdout(stream: ChildStdout, pending: PendingReplies, wv_tx: mpsc::UnboundedSender<Value>) {
    std::thread::spawn(move || {
        for raw_line in BufReader::new(stream).lines() {
            let Ok(text) = raw_line else { break };
            let Ok(envelope) = serde_json::from_str::<Value>(&text) else { continue };
            if envelope.get("wv").is_some() {
                let _ = wv_tx.unbounded_send(envelope);
                continue;
            }
            let Some(req_id) = envelope["id"].as_u64() else { continue };
            if let Some(tx) = pending.lock().unwrap().remove(&req_id) {
                let _ = tx.send(decode_rpc_reply(envelope));
            }
        }
        eprintln!("Extension engine stopped unexpectedly.");
        for (_, tx) in pending.lock().unwrap().drain() {
            let _ = tx.send(Err(BridgeError::Failed("Extension engine stopped".into())));
        }
    });
}

fn decode_rpc_reply(envelope: Value) -> ReplyOutcome {
    if let Some(gate) = envelope.get("challenge") {
        return Err(BridgeError::Challenge {
            url: gate["url"].as_str().unwrap_or_default().into(),
            user_agent: gate["userAgent"].as_str().unwrap_or_default().into(),
        });
    }
    match envelope.get("error") {
        Some(err) => Err(BridgeError::Failed(err.as_str().unwrap_or("unrecognized bridge error").into())),
        None => Ok(envelope["result"].clone()),
    }
}

pub static ACTIVE_HEAP_MB: OnceLock<u32> = OnceLock::new();
pub const HEAP_PRESETS_MB: [u32; 4] = [64, 128, 256, 512];

pub fn detect_heap_mb() -> u32 {
    static DETECTED: OnceLock<u32> = OnceLock::new();
    *DETECTED.get_or_init(|| {
        let mut info = sysinfo::System::new();
        info.refresh_memory();
        compute_heap_mb(info.total_memory())
    })
}

fn compute_heap_mb(ram_bytes: u64) -> u32 {
    ((ram_bytes >> 28) as u32).clamp(32, 48)
}

pub fn launcher_path() -> PathBuf {
    let launcher = if cfg!(windows) { "kuroha-bridge.bat" } else { "kuroha-bridge" };
    if let Some(custom) = std::env::var_os("KUROHA_HOST") {
        return custom.into();
    }
    let packaged = std::env::current_exe().ok().and_then(|exe| {
        let dir = exe.parent()?;
        let direct = dir.join("host/bin").join(launcher);
        if direct.exists() {
            return Some(direct);
        }
        let sibling = dir.parent()?.join("host/bin").join(launcher);
        sibling.exists().then_some(sibling)
    });
    packaged.unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../jvm-bridge/build/install/kuroha-bridge/bin")
            .join(launcher)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_heap_budget_scaling() {
        let gib = 1024 * 1024 * 1024;
        assert_eq!(compute_heap_mb(4 * gib), 64);
        assert_eq!(compute_heap_mb(16 * gib), 96);
        assert_eq!(compute_heap_mb(64 * gib), 96);
    }

    #[test]
    fn test_rpc_reply_decoding() {
        assert_eq!(decode_rpc_reply(json!({"id":1,"result":[1,2]})).unwrap(), json!([1, 2]));
        assert!(matches!(decode_rpc_reply(json!({"id":1,"error":"boom"})), Err(BridgeError::Failed(msg)) if msg == "boom"));
        assert!(matches!(
            decode_rpc_reply(json!({"id":1,"error":"x","challenge":{"url":"https://a/","userAgent":"UA"}})),
            Err(BridgeError::Challenge { url, user_agent }) if url == "https://a/" && user_agent == "UA"
        ));
    }

    #[test]
    fn test_live_host_roundtrip() {
        let bin_path = launcher_path();
        if !bin_path.exists() {
            eprintln!("skipping: {} not built", bin_path.display());
            return;
        }
        let sandbox = std::env::temp_dir().join(format!("kuroha-bridge-test-{}", std::process::id()));
        let bridge = JvmBridge::spawn(&bin_path, &sandbox, 64).unwrap();
        let cookie_res = futures::executor::block_on(bridge.push_host_cookies("https://example.com/", vec!["a=1; Path=/".into()]));
        assert_eq!(cookie_res.unwrap(), json!(true));
        let bad_res = futures::executor::block_on(bridge.call("nope", json!({})));
        assert!(matches!(bad_res, Err(BridgeError::Failed(msg)) if msg.contains("unknown op")));
        let _ = std::fs::remove_dir_all(sandbox);
    }
}
