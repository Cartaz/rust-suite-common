//! XDG Desktop Portal `GlobalShortcuts` client built natively on `zbus`.
//!
//! Runs on a dedicated lightweight single-threaded Tokio thread so it never
//! blocks UI event loops (`calloop` or `iced`) and never inflates thread counts.
//! Always registers the host app-id via `org.freedesktop.host.portal.Registry`
//! on the same D-Bus connection before calling `CreateSession`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::oneshot;
use tracing::{debug, info, warn};
use zbus::MatchRule;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use crate::portal_registry::{PORTAL_PATH, PORTAL_SERVICE, register_host_app};

const GLOBAL_SHORTCUTS_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
const SESSION_IFACE: &str = "org.freedesktop.portal.Session";
const METHOD_REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const REGISTRY_TIMEOUT: Duration = Duration::from_secs(1);

static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

/// Stable shortcut descriptor submitted to `BindShortcuts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutSpec {
    pub id: String,
    pub description: String,
    pub preferred_trigger: String,
}

impl ShortcutSpec {
    pub fn new(
        id: impl Into<String>,
        description: impl Into<String>,
        preferred_trigger: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            description: description.into(),
            preferred_trigger: preferred_trigger.into(),
        }
    }
}

/// Events emitted by the portal worker back to the application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalShortcutEvent {
    RegistrationFinished { success: bool, message: String },
    Activated(String),
}

/// Converts Qt-style shortcut strings (`Ctrl+Shift+F9`, `Meta+Alt+P`) into XDG
/// shortcuts trigger format (`CTRL+SHIFT+F9`, `LOGO+ALT+P`).
pub fn qt_to_xdg_trigger(sequence: &str) -> String {
    sequence
        .split('+')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "CTRL",
            "alt" => "ALT",
            "shift" => "SHIFT",
            "meta" | "super" => "LOGO",
            _ => part,
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Computes the expected XDG Portal Request object path from a D-Bus unique name
/// (e.g. `:1.234`) and handle token.
pub fn request_path(unique_name: &str, token: &str) -> String {
    let sender = unique_name
        .strip_prefix(':')
        .unwrap_or(unique_name)
        .replace('.', "_");
    format!("/org/freedesktop/portal/desktop/request/{sender}/{token}")
}

fn next_token(app_prefix: &str, kind: &str) -> String {
    let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let safe_prefix: String = app_prefix
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("{safe_prefix}_{kind}_{pid}_{seq}")
}

/// Extracts bound shortcut IDs from a `BindShortcuts` response vardict.
pub fn bound_shortcut_ids(results: &HashMap<String, OwnedValue>) -> HashSet<String> {
    let mut ids = HashSet::new();
    let Some(raw) = results.get("shortcuts") else {
        return ids;
    };
    if let Ok(items) = <Vec<(String, HashMap<String, OwnedValue>)>>::try_from(raw.clone()) {
        for (id, _) in items {
            ids.insert(id);
        }
    }
    ids
}

/// Active background `GlobalShortcuts` portal worker handle.
pub struct GlobalShortcutsPortal {
    stop_tx: Option<oneshot::Sender<()>>,
    join: Option<JoinHandle<()>>,
}

impl GlobalShortcutsPortal {
    /// Starts the portal worker on a dedicated thread. `on_event` is invoked
    /// from the worker thread whenever registration finishes or a shortcut fires.
    pub fn start<F>(
        app_id: impl Into<String>,
        shortcuts: Vec<ShortcutSpec>,
        parent_window: impl Into<String>,
        on_event: F,
    ) -> Self
    where
        F: Fn(GlobalShortcutEvent) + Send + 'static,
    {
        let app_id = app_id.into();
        let parent_window = parent_window.into();
        let (stop_tx, stop_rx) = oneshot::channel();

        let join = thread::Builder::new()
            .name(format!("{app_id}-global-shortcuts"))
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        on_event(GlobalShortcutEvent::RegistrationFinished {
                            success: false,
                            message: format!("Failed to initialize portal runtime: {err}"),
                        });
                        return;
                    }
                };
                rt.block_on(run_portal_session(
                    app_id,
                    shortcuts,
                    parent_window,
                    stop_rx,
                    on_event,
                ));
            })
            .ok();

        Self {
            stop_tx: Some(stop_tx),
            join,
        }
    }

    /// Signals the portal worker to close its D-Bus session and waits for exit.
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for GlobalShortcutsPortal {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn run_portal_session<F>(
    app_id: String,
    shortcuts: Vec<ShortcutSpec>,
    parent_window: String,
    mut stop_rx: oneshot::Receiver<()>,
    on_event: F,
) where
    F: Fn(GlobalShortcutEvent) + Send + 'static,
{
    let conn = match tokio::time::timeout(METHOD_REPLY_TIMEOUT, zbus::Connection::session()).await {
        Ok(Ok(c)) => c,
        Ok(Err(err)) => {
            warn!("GlobalShortcuts D-Bus session unavailable: {err}");
            on_event(GlobalShortcutEvent::RegistrationFinished {
                success: false,
                message: err.to_string(),
            });
            return;
        }
        Err(_) => {
            warn!("GlobalShortcuts D-Bus connection timed out");
            on_event(GlobalShortcutEvent::RegistrationFinished {
                success: false,
                message: "D-Bus session connection timed out".into(),
            });
            return;
        }
    };

    // Host Registry MUST run on this exact connection before any portal method.
    register_host_app(&conn, &app_id, REGISTRY_TIMEOUT).await;

    // Pre-subscribe Request.Response and GlobalShortcuts.Activated BEFORE sending
    // CreateSession/BindShortcuts so fast portal responses are buffered, never lost.
    let response_rule = match MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(REQUEST_IFACE)
        .and_then(|b| b.member("Response"))
        .and_then(|b| b.path_namespace("/org/freedesktop/portal/desktop/request"))
    {
        Ok(b) => b.build(),
        Err(err) => {
            on_event(GlobalShortcutEvent::RegistrationFinished {
                success: false,
                message: format!("Invalid Response match rule: {err}"),
            });
            return;
        }
    };
    let activated_rule = match MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(GLOBAL_SHORTCUTS_IFACE)
        .and_then(|b| b.member("Activated"))
        .and_then(|b| b.path(PORTAL_PATH))
    {
        Ok(b) => b.build(),
        Err(err) => {
            on_event(GlobalShortcutEvent::RegistrationFinished {
                success: false,
                message: format!("Invalid Activated match rule: {err}"),
            });
            return;
        }
    };

    let mut response_stream =
        match zbus::MessageStream::for_match_rule(response_rule, &conn, Some(16)).await {
            Ok(s) => s,
            Err(err) => {
                on_event(GlobalShortcutEvent::RegistrationFinished {
                    success: false,
                    message: format!("Failed to subscribe to Request.Response: {err}"),
                });
                return;
            }
        };

    let mut activated_stream =
        match zbus::MessageStream::for_match_rule(activated_rule, &conn, Some(32)).await {
            Ok(s) => s,
            Err(err) => {
                on_event(GlobalShortcutEvent::RegistrationFinished {
                    success: false,
                    message: format!("Failed to subscribe to GlobalShortcuts.Activated: {err}"),
                });
                return;
            }
        };

    let mut early_responses: VecDeque<(String, u32, HashMap<String, OwnedValue>)> = VecDeque::new();
    let unique_name = conn
        .unique_name()
        .map(|n| n.as_str().to_owned())
        .unwrap_or_default();

    let requested_ids: HashSet<String> = shortcuts.iter().map(|s| s.id.clone()).collect();
    let session_handle = match create_and_bind(
        &conn,
        &app_id,
        &unique_name,
        &shortcuts,
        &requested_ids,
        &parent_window,
        &mut response_stream,
        &mut early_responses,
        &mut stop_rx,
    )
    .await
    {
        Ok(handle) => handle,
        Err(BindFailure {
            message,
            session_to_close,
            stopped,
        }) => {
            if let Some(handle) = session_to_close {
                close_session(&conn, &handle).await;
            }
            if !stopped {
                warn!("Global shortcuts inactive: {message}");
                on_event(GlobalShortcutEvent::RegistrationFinished {
                    success: false,
                    message,
                });
            }
            return;
        }
    };

    info!("Global shortcuts registered via XDG Desktop Portal");
    on_event(GlobalShortcutEvent::RegistrationFinished {
        success: true,
        message: String::new(),
    });

    // Activation loop
    loop {
        tokio::select! {
            _ = &mut stop_rx => {
                break;
            }
            maybe_msg = activated_stream.next() => {
                let Some(msg_res) = maybe_msg else {
                    break;
                };
                let Ok(msg) = msg_res else {
                    continue;
                };
                let body = msg.body();
                if let Ok((sess, shortcut_id, _timestamp, _opts)) = body.deserialize::<(
                    OwnedObjectPath,
                    String,
                    u64,
                    HashMap<String, OwnedValue>,
                )>() && sess.as_str() == session_handle
                    && requested_ids.contains(&shortcut_id)
                {
                    on_event(GlobalShortcutEvent::Activated(shortcut_id));
                }
            }
        }
    }

    close_session(&conn, &session_handle).await;
}

struct BindFailure {
    message: String,
    session_to_close: Option<String>,
    stopped: bool,
}

#[allow(clippy::too_many_arguments)]
async fn create_and_bind(
    conn: &zbus::Connection,
    app_id: &str,
    unique_name: &str,
    shortcuts: &[ShortcutSpec],
    requested_ids: &HashSet<String>,
    parent_window: &str,
    response_stream: &mut zbus::MessageStream,
    early_responses: &mut VecDeque<(String, u32, HashMap<String, OwnedValue>)>,
    stop_rx: &mut oneshot::Receiver<()>,
) -> Result<String, BindFailure> {
    let create_token = next_token(app_id, "create");
    let session_token = next_token(app_id, "session");
    let expected_create_path = request_path(unique_name, &create_token);

    let mut create_opts: HashMap<&str, Value<'_>> = HashMap::new();
    create_opts.insert("handle_token", Value::from(create_token.as_str()));
    create_opts.insert("session_handle_token", Value::from(session_token.as_str()));

    let create_reply = tokio::time::timeout(
        METHOD_REPLY_TIMEOUT,
        conn.call_method(
            Some(PORTAL_SERVICE),
            PORTAL_PATH,
            Some(GLOBAL_SHORTCUTS_IFACE),
            "CreateSession",
            &(create_opts,),
        ),
    )
    .await
    .map_err(|_| BindFailure {
        message: "CreateSession timed out".into(),
        session_to_close: None,
        stopped: false,
    })?
    .map_err(|e| BindFailure {
        message: format!("CreateSession failed: {e}"),
        session_to_close: None,
        stopped: false,
    })?;

    let create_path = create_reply
        .body()
        .deserialize::<OwnedObjectPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or(expected_create_path);

    let (response, results) =
        wait_for_response(response_stream, early_responses, &create_path, stop_rx)
            .await
            .map_err(|(msg, stopped)| BindFailure {
                message: msg,
                session_to_close: None,
                stopped,
            })?;

    if response != 0 {
        let message = if response == 1 {
            "Registrazione scorciatoie annullata dall'utente".into()
        } else {
            format!("CreateSession terminata senza successo (codice {response})")
        };
        return Err(BindFailure {
            message,
            session_to_close: None,
            stopped: false,
        });
    }

    let session_handle = extract_session_handle(&results).ok_or_else(|| BindFailure {
        message: "CreateSession non ha restituito una sessione valida".into(),
        session_to_close: None,
        stopped: false,
    })?;

    let bind_token = next_token(app_id, "bind");
    let expected_bind_path = request_path(unique_name, &bind_token);
    let session_obj_path =
        ObjectPath::try_from(session_handle.as_str()).map_err(|e| BindFailure {
            message: format!("Session handle path non valido: {e}"),
            session_to_close: Some(session_handle.clone()),
            stopped: false,
        })?;

    let payload: Vec<(&str, HashMap<&str, Value<'_>>)> = shortcuts
        .iter()
        .map(|spec| {
            let mut props = HashMap::new();
            props.insert("description", Value::from(spec.description.as_str()));
            props.insert(
                "preferred_trigger",
                Value::from(spec.preferred_trigger.as_str()),
            );
            (spec.id.as_str(), props)
        })
        .collect();

    let mut bind_opts: HashMap<&str, Value<'_>> = HashMap::new();
    bind_opts.insert("handle_token", Value::from(bind_token.as_str()));

    let bind_reply = tokio::time::timeout(
        METHOD_REPLY_TIMEOUT,
        conn.call_method(
            Some(PORTAL_SERVICE),
            PORTAL_PATH,
            Some(GLOBAL_SHORTCUTS_IFACE),
            "BindShortcuts",
            &(session_obj_path, payload, parent_window, bind_opts),
        ),
    )
    .await
    .map_err(|_| BindFailure {
        message: "BindShortcuts timed out".into(),
        session_to_close: Some(session_handle.clone()),
        stopped: false,
    })?
    .map_err(|e| BindFailure {
        message: format!("BindShortcuts failed: {e}"),
        session_to_close: Some(session_handle.clone()),
        stopped: false,
    })?;

    let bind_path = bind_reply
        .body()
        .deserialize::<OwnedObjectPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or(expected_bind_path);

    let (response, results) =
        wait_for_response(response_stream, early_responses, &bind_path, stop_rx)
            .await
            .map_err(|(msg, stopped)| BindFailure {
                message: msg,
                session_to_close: Some(session_handle.clone()),
                stopped,
            })?;

    if response != 0 {
        let message = if response == 1 {
            "Configurazione scorciatoie annullata dall'utente".into()
        } else {
            format!("BindShortcuts terminata senza successo (codice {response})")
        };
        return Err(BindFailure {
            message,
            session_to_close: Some(session_handle),
            stopped: false,
        });
    }

    if bound_shortcut_ids(&results) != *requested_ids {
        return Err(BindFailure {
            message: "Il portal non ha registrato tutte le scorciatoie richieste".into(),
            session_to_close: Some(session_handle),
            stopped: false,
        });
    }

    Ok(session_handle)
}

fn extract_session_handle(results: &HashMap<String, OwnedValue>) -> Option<String> {
    let raw = results.get("session_handle")?;
    if let Ok(s) = String::try_from(raw.clone())
        && s.starts_with('/')
    {
        return Some(s);
    }
    if let Ok(p) = OwnedObjectPath::try_from(raw.clone()) {
        let s = p.as_str().to_owned();
        if s.starts_with('/') {
            return Some(s);
        }
    }
    None
}

async fn wait_for_response(
    stream: &mut zbus::MessageStream,
    early_responses: &mut VecDeque<(String, u32, HashMap<String, OwnedValue>)>,
    expected_path: &str,
    stop_rx: &mut oneshot::Receiver<()>,
) -> Result<(u32, HashMap<String, OwnedValue>), (String, bool)> {
    if let Some(pos) = early_responses
        .iter()
        .position(|(path, _, _)| path == expected_path)
    {
        let (_, code, results) = early_responses.remove(pos).expect("index valid");
        return Ok((code, results));
    }

    loop {
        tokio::select! {
            _ = &mut *stop_rx => {
                return Err(("Registrazione GlobalShortcuts interrotta".into(), true));
            }
            maybe_msg = stream.next() => {
                let Some(msg_res) = maybe_msg else {
                    return Err(("Flusso D-Bus chiuso durante l'attesa della risposta portal".into(), false));
                };
                let Ok(msg) = msg_res else {
                    continue;
                };
                let path = msg
                    .header()
                    .path()
                    .map(|p| p.as_str().to_owned())
                    .unwrap_or_default();
                let Ok((code, results)) = msg
                    .body()
                    .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                else {
                    continue;
                };
                if path == expected_path {
                    return Ok((code, results));
                }
                if early_responses.len() >= 16 {
                    early_responses.pop_front();
                }
                early_responses.push_back((path, code, results));
            }
        }
    }
}

async fn close_session(conn: &zbus::Connection, session_handle: &str) {
    let res = tokio::time::timeout(
        Duration::from_secs(1),
        conn.call_method(
            Some(PORTAL_SERVICE),
            session_handle,
            Some(SESSION_IFACE),
            "Close",
            &(),
        ),
    )
    .await;
    if let Err(err) = res {
        debug!("Close session timed out for {session_handle}: {err}");
    } else if let Ok(Err(err)) = res {
        debug!("Close session failed for {session_handle}: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qt_shortcuts_convert_to_xdg_trigger_format() {
        assert_eq!(qt_to_xdg_trigger("F9"), "F9");
        assert_eq!(qt_to_xdg_trigger("Ctrl+Shift+F9"), "CTRL+SHIFT+F9");
        assert_eq!(qt_to_xdg_trigger("Meta+Alt+P"), "LOGO+ALT+P");
    }

    #[test]
    fn request_path_uses_xdg_sender_convention() {
        assert_eq!(
            request_path(":1.234", "magicscribe_test"),
            "/org/freedesktop/portal/desktop/request/1_234/magicscribe_test"
        );
    }

    #[test]
    fn bound_shortcuts_empty_fails_closed() {
        let empty = HashMap::new();
        assert!(bound_shortcut_ids(&empty).is_empty());
    }
}
