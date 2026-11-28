//! Native Linux D-Bus desktop integrations (zero subprocess spawning):
//! - Freedesktop Notifications (`org.freedesktop.Notifications.Notify`) with hard timeout & u32 reply check
//! - Native XDG Portal File Dialogs via `rfd`

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;
use zbus::zvariant::Value;

#[derive(Debug, thiserror::Error)]
pub enum DbusError {
    #[error("D-Bus error: {0}")]
    Zbus(#[from] zbus::Error),
    #[error("D-Bus notification timed out")]
    Timeout,
}

/// Bounded Freedesktop D-Bus desktop notification client.
/// Lazily opens and reuses one session-bus connection (reconnecting on error)
/// without spawning external Python helpers.
#[derive(Debug, Clone)]
pub struct DesktopNotifier {
    app_name: String,
    icon_name: String,
    timeout: Duration,
    conn: Arc<Mutex<Option<zbus::Connection>>>,
}

impl DesktopNotifier {
    pub fn new(app_name: impl Into<String>, icon_name: impl Into<String>) -> Self {
        Self {
            app_name: app_name.into(),
            icon_name: icon_name.into(),
            timeout: Duration::from_secs(3),
            conn: Arc::new(Mutex::new(None)),
        }
    }

    async fn get_connection(&self) -> Result<zbus::Connection, DbusError> {
        let mut guard = self.conn.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }
        let fresh = zbus::Connection::session().await?;
        *guard = Some(fresh.clone());
        Ok(fresh)
    }

    /// Sends a Freedesktop notification and returns the confirmed `uint32` notification ID.
    /// Fails closed on timeout or D-Bus error so callers only mark an event notified after delivery.
    pub async fn notify(
        &self,
        title: &str,
        body: &str,
        expire_timeout_ms: i32,
    ) -> Result<u32, DbusError> {
        let fut = async {
            let conn = self.get_connection().await?;
            let actions: Vec<&str> = Vec::new();
            let hints: HashMap<&str, Value<'_>> = HashMap::new();
            let res = conn
                .call_method(
                    Some("org.freedesktop.Notifications"),
                    "/org/freedesktop/Notifications",
                    Some("org.freedesktop.Notifications"),
                    "Notify",
                    &(
                        self.app_name.as_str(),
                        0u32,
                        self.icon_name.as_str(),
                        title,
                        body,
                        actions,
                        hints,
                        expire_timeout_ms,
                    ),
                )
                .await;
            let reply = match res {
                Ok(r) => r,
                Err(err) => {
                    // Drop cached connection so next call reconnects cleanly.
                    *self.conn.lock().await = None;
                    return Err(DbusError::Zbus(err));
                }
            };
            let id: u32 = reply.body().deserialize()?;
            Ok::<u32, DbusError>(id)
        };

        tokio::time::timeout(self.timeout, fut)
            .await
            .map_err(|_| DbusError::Timeout)?
    }
}

/// Opens a native XDG Portal save-file dialog asynchronously.
pub async fn save_file_dialog(
    title: &str,
    default_filename: &str,
    filter_name: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    let handle = rfd::AsyncFileDialog::new()
        .set_title(title)
        .set_file_name(default_filename)
        .add_filter(filter_name, extensions)
        .save_file()
        .await?;
    Some(handle.path().to_path_buf())
}
