//! Best-effort XDG host-app Registry (`org.freedesktop.host.portal.Registry`).
//!
//! Must be called on the exact same `zbus::Connection` before portal methods
//! (e.g. `GlobalShortcuts`, `RemoteDesktop`) so KDE Plasma associates the peer
//! with its `.desktop` file instead of the parent terminal.

use std::collections::HashMap;
use std::time::Duration;

use tracing::{debug, info};
use zbus::zvariant::Value;

pub const PORTAL_SERVICE: &str = "org.freedesktop.portal.Desktop";
pub const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const REGISTRY_IFACE: &str = "org.freedesktop.host.portal.Registry";

/// Best-effort registration of `app_id` on `conn`.
///
/// Never fails fatally: returns `true` if accepted, `false` if unavailable or rejected.
pub async fn register_host_app(conn: &zbus::Connection, app_id: &str, timeout: Duration) -> bool {
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    let body = (app_id, options);
    let call = conn.call_method(
        Some(PORTAL_SERVICE),
        PORTAL_PATH,
        Some(REGISTRY_IFACE),
        "Register",
        &body,
    );
    match tokio::time::timeout(timeout, call).await {
        Ok(Ok(_)) => {
            info!("XDG host portal peer registered with app-id '{app_id}'");
            true
        }
        Ok(Err(err)) => {
            debug!("XDG host Registry not applied for '{app_id}': {err}");
            false
        }
        Err(_) => {
            debug!("XDG host Registry timed out for '{app_id}'");
            false
        }
    }
}
