// Allow unexpected_cfgs from the objc crate's msg_send! macro
#![allow(unexpected_cfgs)]

// Modules
#[macro_use]
mod daemon;
mod discovery;
mod local_proxy;
mod paths;
mod permissions;
mod process;
mod python;
mod reset;
mod update;
mod usb;
mod wifi;
mod window;

use daemon::{
    add_log, cleanup_system_daemons, kill_daemon, set_external_mode, spawn_and_monitor_sidecar,
    transition_and_emit, transition_status, DaemonState, DaemonStatus,
};

/// Cross-platform path for the crash marker file.
/// Uses the same data directory as the rest of the app (paths::get_data_dir).
fn crash_marker_path() -> Option<std::path::PathBuf> {
    paths::get_data_dir().ok().map(|d| d.join(".crash_marker"))
}
use discovery::DiscoveryState;
use local_proxy::LocalProxyState;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tauri::{Manager, State};
use tauri_plugin_log::{Target, TargetKind};
use tauri_plugin_opener::OpenerExt;

#[cfg(not(windows))]
use signal_hook::{consts::TERM_SIGNALS, iterator::Signals};

// ============================================================================
// TAURI COMMANDS
// ============================================================================

#[tauri::command]
fn start_daemon(
    app_handle: tauri::AppHandle,
    state: State<DaemonState>,
    sim_mode: Option<bool>,
    connection_mode: Option<String>,
) -> Result<String, String> {
    let sim_mode = sim_mode.unwrap_or(false);

    // Reset external mode flag (handles external → USB reconnect without app restart)
    set_external_mode(false);

    // Track which frontend connection mode initiated this daemon
    match state.connection_mode.lock() {
        Ok(mut mode) => *mode = connection_mode,
        Err(e) => log::warn!("[daemon] connection_mode mutex poisoned on start: {}", e),
    }

    if sim_mode {
        add_log(
            &state,
            "Starting simulation mode (mockup-sim)...".to_string(),
        );
    }

    add_log(&state, "Cleaning up existing daemons...".to_string());
    kill_daemon(&state);

    // A new daemon cannot bind a port that cleanup failed to free: it would
    // wake the robot, exit with code 3 and show a generic "Daemon crashed".
    if let Some(message) = daemon::port_holder_error() {
        add_log(&state, message.clone());
        return Err(message);
    }

    transition_and_emit(&state, DaemonStatus::Starting, &app_handle).map_err(|e| {
        add_log(&state, format!("Transition error: {}", e));
        e
    })?;

    if let Err(e) = spawn_and_monitor_sidecar(app_handle.clone(), &state, sim_mode) {
        if let Err(te) = transition_and_emit(&state, DaemonStatus::Crashed, &app_handle) {
            log::warn!(
                "[daemon] Failed to transition to Crashed after spawn failure: {}",
                te
            );
        }
        add_log(&state, format!("Spawn failed: {}", e));
        return Err(e);
    }

    if let Err(te) = transition_and_emit(&state, DaemonStatus::Running, &app_handle) {
        log::warn!(
            "[daemon] Failed to transition to Running after spawn: {}",
            te
        );
    }

    Ok("Daemon started successfully".to_string())
}

#[tauri::command]
fn stop_daemon(app_handle: tauri::AppHandle, state: State<DaemonState>) -> Result<String, String> {
    if let Err(e) = transition_and_emit(&state, DaemonStatus::Stopping, &app_handle) {
        log::warn!("[daemon] Failed to transition to Stopping: {}", e);
    }
    kill_daemon(&state);
    if let Err(e) = transition_and_emit(&state, DaemonStatus::Idle, &app_handle) {
        log::warn!("[daemon] Failed to transition to Idle after stop: {}", e);
    }

    match state.connection_mode.lock() {
        Ok(mut mode) => *mode = None,
        Err(e) => log::warn!("[daemon] connection_mode mutex poisoned on stop: {}", e),
    }

    add_log(&state, "Daemon stopped".to_string());
    Ok("Daemon stopped successfully".to_string())
}

#[tauri::command]
fn set_daemon_external_mode(external: bool) {
    set_external_mode(external);
}

#[tauri::command]
fn get_daemon_status(state: State<DaemonState>) -> Result<serde_json::Value, String> {
    let status = *state
        .status
        .lock()
        .map_err(|e| format!("Failed to read daemon status: {}", e))?;
    let mode = state
        .connection_mode
        .lock()
        .map_err(|e| format!("Failed to read connection mode: {}", e))?
        .clone();
    Ok(serde_json::json!({
        "status": format!("{:?}", status),
        "connectionMode": mode,
    }))
}

#[tauri::command]
fn get_logs(state: State<DaemonState>) -> Result<Vec<String>, String> {
    let logs = state
        .logs
        .lock()
        .map_err(|e| format!("Failed to read logs: {}", e))?;
    Ok(logs.iter().cloned().collect())
}

/// Set once the main window's close has gone through the go-to-sleep step,
/// so the follow-up close kills the daemon instead of looping.
static GRACEFUL_CLOSE_DONE: AtomicBool = AtomicBool::new(false);

static CAMERA_VIEWER_HTML: Mutex<String> = Mutex::new(String::new());
static CAMERA_VIEWER_PORT: Mutex<Option<u16>> = Mutex::new(None);

/// True when the header block has exactly one `Host` equal to `expected`.
fn camera_viewer_host_allowed(req: &[u8], expected: &str) -> bool {
    let Some(end) = req.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let Ok(text) = std::str::from_utf8(&req[..end]) else {
        return false;
    };
    let mut found: Option<&str> = None;
    for (i, line) in text.split("\r\n").enumerate() {
        if i == 0 {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("host") {
            continue;
        }
        if found.is_some() {
            return false;
        }
        found = Some(value.trim());
    }
    found == Some(expected)
}

fn camera_viewer_write(stream: &mut impl Write, response: &[u8]) {
    if let Err(e) = stream.write_all(response) {
        log::warn!("[camera] Viewer write failed: {e}");
    }
}

fn clear_camera_viewer_port_if_current(port: u16) {
    let mut guard = CAMERA_VIEWER_PORT.lock().unwrap_or_else(|e| e.into_inner());
    if *guard == Some(port) {
        *guard = None;
    }
}

/// Serve the camera viewer over loopback so Snap/Flatpak browsers can load it.
fn ensure_camera_viewer_server() -> Result<u16, String> {
    let mut port_guard = CAMERA_VIEWER_PORT
        .lock()
        .map_err(|e| format!("Camera viewer port mutex poisoned: {e}"))?;
    if let Some(port) = *port_guard {
        return Ok(port);
    }

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Failed to bind camera viewer: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read camera viewer address: {e}"))?
        .port();
    let expected_host = format!("127.0.0.1:{port}");

    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(s) => s,
                Err(e) => match e.kind() {
                    ErrorKind::Interrupted
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::ConnectionReset => {
                        log::warn!("[camera] Viewer accept failed: {e}");
                        continue;
                    }
                    _ => {
                        log::error!("[camera] Viewer accept failed: {e}");
                        clear_camera_viewer_port_if_current(port);
                        break;
                    }
                },
            };
            let timeout = Some(Duration::from_secs(2));
            let _ = stream.set_read_timeout(timeout);
            let _ = stream.set_write_timeout(timeout);
            let mut req = Vec::new();
            let mut tmp = [0u8; 512];
            let mut headers_complete = false;
            let mut peer_closed = false;
            loop {
                match stream.read(&mut tmp) {
                    Ok(0) => {
                        peer_closed = true;
                        break;
                    }
                    Err(_) => break,
                    Ok(n) => {
                        req.extend_from_slice(&tmp[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            headers_complete = true;
                            break;
                        }
                        if req.len() > 8192 {
                            break;
                        }
                    }
                }
            }
            if !peer_closed {
                if headers_complete && camera_viewer_host_allowed(&req, &expected_host) {
                    let html = CAMERA_VIEWER_HTML
                        .lock()
                        .ok()
                        .map(|guard| guard.clone())
                        .unwrap_or_default();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        html.len(),
                        html
                    );
                    camera_viewer_write(&mut stream, response.as_bytes());
                } else {
                    camera_viewer_write(
                        &mut stream,
                        b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        }
        clear_camera_viewer_port_if_current(port);
    });

    *port_guard = Some(port);
    log::info!("[camera] Viewer listening on http://127.0.0.1:{port}/");
    Ok(port)
}

#[tauri::command]
fn open_external_camera_viewer(
    app_handle: tauri::AppHandle,
    host: Option<String>,
) -> Result<String, String> {
    let host = host
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| "localhost".to_string());
    let signaling_url = format!("ws://{}:8443", host);
    let signaling_url_json = serde_json::to_string(&signaling_url)
        .map_err(|e| format!("Failed to serialize signaling URL: {}", e))?;
    let html = external_camera_viewer_html()
        .replace("__SIGNALING_URL__", &signaling_url_json)
        .replace("__GST_WEBRTC_API__", gstwebrtc_api_js());

    *CAMERA_VIEWER_HTML
        .lock()
        .map_err(|e| format!("Camera viewer html mutex poisoned: {e}"))? = html;

    let port = ensure_camera_viewer_server()?;
    let url = format!("http://127.0.0.1:{port}/");

    app_handle
        .opener()
        .open_url(url.clone(), None::<&str>)
        .map_err(|e| format!("Failed to open external camera viewer: {}", e))?;

    Ok(url)
}

fn external_camera_viewer_html() -> &'static str {
    r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Reachy Mini Camera</title>
  <style>
    :root { color-scheme: dark; }
    body {
      margin: 0;
      min-height: 100vh;
      display: grid;
      place-items: center;
      background: #0f1115;
      color: #f4f4f5;
      font-family: Inter, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
    }
    main {
      width: min(100vw, 1280px);
      height: min(100vh, 720px);
      position: relative;
      background: #050608;
      overflow: hidden;
    }
    video {
      width: 100%;
      height: 100%;
      object-fit: contain;
      background: #050608;
    }
    #status {
      position: absolute;
      left: 16px;
      bottom: 16px;
      max-width: calc(100% - 32px);
      padding: 10px 12px;
      border-radius: 10px;
      background: rgba(0, 0, 0, 0.65);
      color: #d4d4d8;
      font: 12px ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      white-space: pre-wrap;
      word-break: break-word;
    }
  </style>
</head>
<body>
  <main>
    <video id="video" autoplay playsinline controls muted></video>
    <div id="status">Connecting...</div>
  </main>
  <script>
    __GST_WEBRTC_API__
  </script>
  <script>
    const signalingUrl = __SIGNALING_URL__;
    const video = document.getElementById('video');
    const status = document.getElementById('status');
    let api = null;
    let session = null;

    function log(message) {
      console.log('[Reachy Camera]', message);
      status.textContent = message;
    }

    function closeSession() {
      if (session) {
        session.close();
        session = null;
      }
      if (api?._channel) {
        api._channel.close();
      }
      api = null;
      video.srcObject = null;
    }

    function connectToProducer(producer) {
      if (session || producer.meta?.name !== 'reachymini') return;

      log('Starting stream session...');
      session = api.createConsumerSession(producer.id);
      if (!session) {
        log('Failed to create stream session');
        return;
      }

      session.addEventListener('error', event => {
        console.error(event);
        log(`Stream error: ${event.message || event.error || 'Unknown error'}`);
      });
      session.addEventListener('closed', () => {
        log('Session closed');
        session = null;
        video.srcObject = null;
      });
      session.addEventListener('streamsChanged', () => {
        const [stream] = session.streams || [];
        if (!stream) return;

        video.srcObject = stream;
        video.play().catch(() => {});
        log('Stream connected');
      });
      session.connect();
    }

    try {
      if (!window.RTCPeerConnection) {
        throw new Error('This browser does not support WebRTC');
      }
      if (!window.GstWebRTCAPI) {
        throw new Error('GstWebRTCAPI not loaded');
      }

      api = new window.GstWebRTCAPI({
        signalingServerUrl: signalingUrl,
        reconnectionTimeout: 0,
        meta: { name: 'reachy-external-browser' },
        webrtcConfig: {
          iceServers: [
            { urls: 'stun:stun.l.google.com:19302' },
            { urls: 'stun:stun1.l.google.com:19302' },
          ],
        },
      });

      api.registerConnectionListener({
        connected: () => log(`Connected to ${signalingUrl}`),
        disconnected: () => log('Disconnected'),
      });
      api.registerProducersListener({
        producerAdded: connectToProducer,
        producerRemoved: () => {
          if (session) {
            session.close();
          }
        },
      });
      window.addEventListener('beforeunload', closeSession);
    } catch (error) {
      console.error(error);
      log(`Error: ${error.name || 'Error'}: ${error.message || error}`);
    }
  </script>
</body>
</html>
"#
}

fn gstwebrtc_api_js() -> &'static str {
    include_str!("../../src/lib/gstwebrtc-api.js")
}

// ============================================================================
// CRASH MARKER COMMANDS
// ============================================================================

/// Read and delete the crash marker left by the panic hook.
/// Returns `{ panic_info, log_tail }` if a marker was found, or null.
#[tauri::command]
fn check_crash_marker(app_handle: tauri::AppHandle) -> Option<serde_json::Value> {
    let marker_path = crash_marker_path()?;

    if !marker_path.exists() {
        return None;
    }

    let panic_info = std::fs::read_to_string(&marker_path).unwrap_or_default();
    let _ = std::fs::remove_file(&marker_path);

    // Try to read the last 100 lines of the most recent log file
    let log_tail = app_handle
        .path()
        .app_log_dir()
        .ok()
        .and_then(|log_dir| {
            let mut entries: Vec<_> = std::fs::read_dir(&log_dir)
                .ok()?
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.path()
                        .extension()
                        .map(|ext| ext == "log")
                        .unwrap_or(false)
                })
                .collect();
            entries.sort_by_key(|e| {
                std::cmp::Reverse(
                    e.metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::SystemTime::UNIX_EPOCH),
                )
            });
            entries.first().map(|e| e.path())
        })
        .and_then(|path| std::fs::read_to_string(&path).ok())
        .map(|content| {
            content
                .lines()
                .rev()
                .take(100)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();

    log::info!("Previous crash detected, reporting to telemetry");

    Some(serde_json::json!({
        "panic_info": panic_info,
        "log_tail": log_tail,
    }))
}

// ============================================================================
// LOCAL PROXY COMMANDS
// ============================================================================

#[tauri::command]
async fn set_local_proxy_target(
    state: State<'_, Arc<LocalProxyState>>,
    host: String,
) -> Result<(), String> {
    local_proxy::set_target_host(&state, host).await
}

#[tauri::command]
async fn clear_local_proxy_target(state: State<'_, Arc<LocalProxyState>>) -> Result<(), String> {
    local_proxy::clear_target_host(&state).await;
    Ok(())
}

/// Return the current proxy target host (or `None` if the proxy is idle).
/// Used by the frontend reconciliation to restore `remoteHost` after a webview
/// reload when the Rust process (and its proxy target) survived.
#[tauri::command]
async fn get_local_proxy_target(
    state: State<'_, Arc<LocalProxyState>>,
) -> Result<Option<String>, String> {
    Ok(local_proxy::get_target_host_public(&state).await)
}

// ============================================================================
// SIDECAR BUILD INFO
// ============================================================================

#[tauri::command]
fn get_sidecar_source() -> serde_json::Value {
    let marker_path = {
        #[cfg(target_os = "macos")]
        {
            std::env::var("HOME").ok().map(|h| {
                std::path::PathBuf::from(h).join(
                    "Library/Application Support/com.pollen-robotics.reachy-mini/.reachy_mini_spec",
                )
            })
        }
        #[cfg(target_os = "windows")]
        {
            std::env::var("LOCALAPPDATA")
                .ok()
                .map(|d| std::path::PathBuf::from(d).join("Reachy Mini Control\\.reachy_mini_spec"))
        }
        #[cfg(target_os = "linux")]
        {
            std::env::var("HOME").ok().map(|h| {
                std::path::PathBuf::from(h)
                    .join(".local/share/reachy-mini-control/.reachy_mini_spec")
            })
        }
    };

    let spec = marker_path
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default()
        .trim()
        .to_string();

    let branch = spec.split('@').nth(1).map(String::from);

    serde_json::json!({
        "source": branch.as_deref().unwrap_or("pypi"),
        "spec": spec,
    })
}

// ============================================================================
// ENTRY POINT
// ============================================================================

#[cfg(target_os = "linux")]
extern "C" {
    fn XInitThreads() -> std::ffi::c_int;
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // On Linux/X11, XInitThreads must be called before ANY other X11/GTK call
    // to prevent "[xcb] Unknown sequence number" crashes in multi-threaded apps.
    // This must happen before panic hooks, signal handlers, and Tauri builder.
    #[cfg(target_os = "linux")]
    {
        let result = unsafe { XInitThreads() };
        if result == 0 {
            eprintln!("Warning: XInitThreads() failed");
        }
    }

    // Custom panic hook: log the panic and write a crash marker for next-startup detection
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("PANIC: {}", info);
        if let Some(marker) = crash_marker_path() {
            if let Some(parent) = marker.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&marker, format!("{}", info));
        }
        default_hook(info);
    }));

    // Setup signal handler for brutal kill (SIGTERM, SIGINT, etc.) - Unix only
    #[cfg(not(windows))]
    {
        std::thread::spawn(|| match Signals::new(TERM_SIGNALS) {
            Ok(mut signals) => {
                if let Some(sig) = signals.forever().next() {
                    log::error!("Signal {:?} received - cleaning up daemon", sig);
                    cleanup_system_daemons();
                    std::process::exit(0);
                }
            }
            Err(e) => {
                log::warn!("Failed to register signal handlers: {} — daemon cleanup on SIGTERM will not work", e);
            }
        });
    }

    // PostHog Analytics (EU Cloud) - Project ID: 115674
    // Override with POSTHOG_KEY env var for self-hosted instances
    let posthog_key =
        option_env!("POSTHOG_KEY").unwrap_or("phc_oFlHvjvOT6aWXQ4Fot7A1VSAOHtGv9L2M9BZRZcyYQm");
    let posthog_host = option_env!("POSTHOG_HOST").unwrap_or("https://eu.i.posthog.com");

    let builder = tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .targets([
                    Target::new(TargetKind::Stdout),
                    Target::new(TargetKind::LogDir { file_name: None }),
                    Target::new(TargetKind::Webview),
                ])
                .max_file_size(5_000_000) // 5 MB per log file
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepOne)
                .level(log::LevelFilter::Info)
                .build(),
        )
        .plugin(tauri_plugin_posthog::init(
            tauri_plugin_posthog::PostHogConfig {
                api_key: posthog_key.to_string(),
                api_host: posthog_host.to_string(),
                ..Default::default()
            },
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_deep_link::init());

    // BLE plugin panics if Bluetooth is unavailable (CI runners, VMs, no adapter).
    // catch_unwind handles standard Rust panics as a safety net.
    //
    // On macOS (release builds), creating a CBCentralManager - which btleplug does
    // inside the plugin's `init()` - triggers the system Bluetooth permission dialog
    // when authorization is `notDetermined`. We don't want that dialog to appear at
    // app startup; it should only appear when the user explicitly clicks the
    // Bluetooth card on the permissions screen (handled by
    // `permissions::request_bluetooth_permission`).
    //
    // Strategy: only register the BLE plugin when Bluetooth authorization is already
    // `allowedAlways`. If not, we skip plugin registration and the user grants the
    // permission from the permissions screen. Once granted, the app auto-restarts
    // (see App.tsx) and the plugin is registered on the next launch without a
    // dialog. In debug builds and on non-macOS platforms we always register.
    let register_blec_plugin = {
        #[cfg(all(target_os = "macos", not(debug_assertions)))]
        {
            extern "C" {
                fn bluetooth_authorization_status() -> i32;
            }
            // CBManagerAuthorization: 0=notDetermined, 1=restricted, 2=denied, 3=allowedAlways
            let status = unsafe { bluetooth_authorization_status() };
            log::info!(
                "[blec] Bluetooth authorization status at startup: {} (3=allowed)",
                status
            );
            status == 3
        }
        #[cfg(not(all(target_os = "macos", not(debug_assertions))))]
        {
            true
        }
    };

    let builder = if register_blec_plugin {
        match std::panic::catch_unwind(tauri_plugin_blec::init) {
            Ok(plugin) => builder.plugin(plugin),
            Err(_) => {
                log::warn!("Bluetooth not available — BLE features disabled");
                builder
            }
        }
    } else {
        log::info!(
            "[blec] Skipping BLE plugin init — Bluetooth permission not granted yet. \
             Plugin will initialize after the user grants permission and the app restarts."
        );
        builder
    };

    let builder = if cfg!(target_os = "macos") {
        builder.plugin(tauri_plugin_macos_permissions::init())
    } else {
        builder
    };

    // Add automation plugin for E2E testing (macOS requires CrabNebula driver)
    // This plugin is only active when the app is launched via WebDriver
    let builder = builder.plugin(tauri_plugin_automation::init());

    // Create shared local proxy state (proxy starts on-demand when WiFi target is set)
    let local_proxy_state = Arc::new(LocalProxyState::new());

    // Create discovery state (mDNS + cache + static peers)
    let discovery_state = DiscoveryState::new();

    builder
        .manage(DaemonState {
            process: std::sync::Mutex::new(None),
            logs: std::sync::Mutex::new(std::collections::VecDeque::new()),
            status: std::sync::Mutex::new(DaemonStatus::Idle),
            generation: std::sync::Mutex::new(0),
            connection_mode: std::sync::Mutex::new(None),
        })
        .manage(local_proxy_state)
        .manage(discovery_state)
        .setup(
            move |#[cfg(target_os = "macos")] app, #[cfg(not(target_os = "macos"))] _app| {
                // 🔌 Start USB device monitor (Windows: event-driven, no polling, no terminal flicker)
                if let Err(e) = usb::start_monitor() {
                    log::warn!("Failed to start USB monitor: {}", e);
                }

                #[cfg(target_os = "macos")]
                {
                    if let Some(win) = app.get_webview_window("main") {
                        window::setup_transparent_titlebar(&win);
                        window::setup_content_process_handler(&win);
                    }
                    permissions::request_all_permissions();
                }

                Ok(())
            },
        )
        .invoke_handler(tauri::generate_handler![
            start_daemon,
            stop_daemon,
            set_daemon_external_mode,
            get_daemon_status,
            get_logs,
            open_external_camera_viewer,
            check_crash_marker,
            usb::check_usb_robot,
            window::apply_transparent_titlebar,
            window::close_window,
            permissions::open_camera_settings,
            permissions::open_microphone_settings,
            permissions::open_wifi_settings,
            permissions::open_files_settings,
            permissions::open_local_network_settings,
            permissions::check_local_network_permission,
            permissions::request_local_network_permission,
            permissions::check_location_permission,
            permissions::request_location_permission,
            permissions::open_location_settings,
            permissions::check_bluetooth_permission,
            permissions::request_bluetooth_permission,
            permissions::open_bluetooth_settings,
            wifi::scan_local_wifi_networks,
            wifi::get_current_wifi_ssid,
            update::check_daemon_update,
            update::check_remote_daemon_update,
            update::update_daemon,
            reset::reset_apps_venv,
            reset::reset_python_env,
            get_sidecar_source,
            set_local_proxy_target,
            clear_local_proxy_target,
            get_local_proxy_target,
            // Robot discovery (mDNS + manual IP)
            discovery::discover_robots,
            discovery::connect_to_ip,
            discovery::add_static_peer,
            discovery::remove_static_peer,
            discovery::get_static_peers,
            discovery::clear_discovery_cache,
        ])
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                let state: tauri::State<DaemonState> = window.state();

                // First close with a daemon of ours running: hide the window,
                // let the daemon put the robot to sleep, then close again.
                // The second pass lands below and kills the daemon as before.
                let owns_daemon = state.process.lock().map(|p| p.is_some()).unwrap_or(false)
                    && !daemon::is_external_mode();
                if owns_daemon && !GRACEFUL_CLOSE_DONE.swap(true, Ordering::SeqCst) {
                    log::info!("[tauri] Main window close requested - putting robot to sleep");
                    api.prevent_close();
                    let _ = window.hide();
                    let window = window.clone();
                    tauri::async_runtime::spawn(async move {
                        daemon::put_robot_to_sleep_and_stop(std::time::Duration::from_secs(12))
                            .await;
                        let _ = window.close();
                    });
                    return;
                }

                log::info!("[tauri] Main window close requested - killing daemon");
                let _ = transition_status(&state.status, DaemonStatus::Stopping);
                kill_daemon(&state);
                let _ = transition_status(&state.status, DaemonStatus::Idle);
            }
            tauri::WindowEvent::Destroyed if window.label() == "main" => {
                log::info!("[tauri] Main window destroyed - final cleanup");
                cleanup_system_daemons();
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            eprintln!("Fatal: failed to build Tauri application: {}", e);
            std::process::exit(1);
        })
        .run(|_app_handle, event| {
            match event {
                tauri::RunEvent::ExitRequested { .. } => {
                    log::info!("ExitRequested (Cmd+Q) - killing daemon");
                    cleanup_system_daemons();
                }
                tauri::RunEvent::Exit => {
                    // Final cleanup when app is about to exit
                    log::info!("Exit event - final cleanup");
                    cleanup_system_daemons();
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod camera_viewer_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    const EXPECTED: &str = "127.0.0.1:9";

    fn http_req(headers: &str) -> Vec<u8> {
        format!("GET / HTTP/1.1\r\n{headers}\r\n").into_bytes()
    }

    #[test]
    fn host_allowed_exact_match() {
        let req = http_req("Host: 127.0.0.1:9\r\n");
        assert!(camera_viewer_host_allowed(&req, EXPECTED));
    }

    #[test]
    fn host_allowed_case_insensitive_name() {
        let req = http_req("host: 127.0.0.1:9\r\n");
        assert!(camera_viewer_host_allowed(&req, EXPECTED));
    }

    #[test]
    fn host_rejected_when_missing() {
        let req = http_req("Accept: */*\r\n");
        assert!(!camera_viewer_host_allowed(&req, EXPECTED));
    }

    #[test]
    fn host_rejected_when_incomplete() {
        let req = b"GET / HTTP/1.1\r\nHost: 127.0.0.1:9\r\n";
        assert!(!camera_viewer_host_allowed(req, EXPECTED));
    }

    #[test]
    fn host_rejected_localhost() {
        let req = http_req("Host: localhost:9\r\n");
        assert!(!camera_viewer_host_allowed(&req, EXPECTED));
    }

    #[test]
    fn host_rejected_ipv6() {
        let req = http_req("Host: [::1]:9\r\n");
        assert!(!camera_viewer_host_allowed(&req, EXPECTED));
    }

    #[test]
    fn host_rejected_wrong_port() {
        let req = http_req("Host: 127.0.0.1:8\r\n");
        assert!(!camera_viewer_host_allowed(&req, EXPECTED));
    }

    #[test]
    fn host_rejected_duplicate() {
        let req = http_req("Host: 127.0.0.1:9\r\nHost: 127.0.0.1:9\r\n");
        assert!(!camera_viewer_host_allowed(&req, EXPECTED));
    }

    #[test]
    fn host_ignores_x_forwarded_host() {
        let forwarded_only = http_req("X-Forwarded-Host: 127.0.0.1:9\r\n");
        assert!(!camera_viewer_host_allowed(&forwarded_only, EXPECTED));
        let both = http_req("X-Forwarded-Host: evil.example\r\nHost: 127.0.0.1:9\r\n");
        assert!(camera_viewer_host_allowed(&both, EXPECTED));
    }

    fn camera_viewer_get(port: u16, host: &str) -> (String, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("read timeout");
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .expect("write timeout");
        let req = format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).expect("write request");
        let mut buf = Vec::new();
        let _ = stream.read_to_end(&mut buf);
        let text = String::from_utf8_lossy(&buf).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_str(), ""));
        (head.to_string(), body.to_string())
    }

    #[test]
    fn camera_viewer_get_framing() {
        const MARKER: &str = "camera-viewer-test-marker";
        *CAMERA_VIEWER_HTML.lock().unwrap() = MARKER.to_string();
        let port = ensure_camera_viewer_server().expect("bind camera viewer");
        let expected = format!("127.0.0.1:{port}");

        let (head, body) = camera_viewer_get(port, &expected);
        assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
        assert!(
            head.to_ascii_lowercase()
                .contains("cache-control: no-store"),
            "{head}"
        );
        assert_eq!(body, MARKER);

        let (head, body) = camera_viewer_get(port, "evil.example");
        assert!(head.starts_with("HTTP/1.1 403 "), "{head}");
        assert!(body.is_empty(), "{body}");
    }
}
