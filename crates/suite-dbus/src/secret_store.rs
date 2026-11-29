//! Linux Secret Service (`org.freedesktop.secrets`) client compatible with Python `keyring`/`secretstorage`.
//!
//! Searches by `{"service": service, "username": username}` without requiring an `application`
//! attribute, so secrets written by Python `keyring` (e.g. `application="Python keyring library"`)
//! are read transparently on KWallet (`ksecretd`) and GNOME Keyring.

use std::collections::HashMap;
use std::time::Duration;

use zbus::zvariant::{OwnedObjectPath, OwnedValue, Str, Value};

use crate::DbusError;

const SERVICE_BUS: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
const COLLECTION_IFACE: &str = "org.freedesktop.Secret.Collection";
const ITEM_IFACE: &str = "org.freedesktop.Secret.Item";
const SESSION_IFACE: &str = "org.freedesktop.Secret.Session";
const PROMPT_IFACE: &str = "org.freedesktop.Secret.Prompt";

/// Native `zbus` client for `org.freedesktop.secrets`.
#[derive(Debug, Clone)]
pub struct LinuxSecretStore {
    timeout: Duration,
}

impl Default for LinuxSecretStore {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxSecretStore {
    pub fn new() -> Self {
        Self {
            timeout: Duration::from_secs(10),
        }
    }

    /// Reads a UTF-8 secret stored under `(service, username)`, returning `Ok(None)` if absent.
    pub async fn get_password(
        &self,
        service: &str,
        username: &str,
    ) -> Result<Option<String>, DbusError> {
        let fut = async {
            let conn = zbus::Connection::session().await?;
            let session = Self::open_plain_session(&conn).await?;
            let result = Self::get_password_in_session(&conn, &session, service, username).await;
            Self::close_session(&conn, &session).await;
            result
        };
        tokio::time::timeout(self.timeout, fut)
            .await
            .map_err(|_| DbusError::Timeout)?
    }

    /// Stores or replaces a UTF-8 secret under `(service, username)` in the default collection.
    pub async fn set_password(
        &self,
        service: &str,
        username: &str,
        label: &str,
        secret: &str,
    ) -> Result<(), DbusError> {
        let fut = async {
            let conn = zbus::Connection::session().await?;
            let session = Self::open_plain_session(&conn).await?;
            let result =
                Self::set_password_in_session(&conn, &session, service, username, label, secret)
                    .await;
            Self::close_session(&conn, &session).await;
            result
        };
        tokio::time::timeout(self.timeout, fut)
            .await
            .map_err(|_| DbusError::Timeout)?
    }

    async fn open_plain_session(conn: &zbus::Connection) -> Result<OwnedObjectPath, DbusError> {
        let empty = Value::Str(Str::from(""));
        let reply = conn
            .call_method(
                Some(SERVICE_BUS),
                SERVICE_PATH,
                Some(SERVICE_IFACE),
                "OpenSession",
                &("plain", empty),
            )
            .await?;
        let (_output, session_path): (OwnedValue, OwnedObjectPath) = reply.body().deserialize()?;
        Ok(session_path)
    }

    async fn close_session(conn: &zbus::Connection, session: &OwnedObjectPath) {
        let _ = conn
            .call_method(
                Some(SERVICE_BUS),
                session.as_str(),
                Some(SESSION_IFACE),
                "Close",
                &(),
            )
            .await;
    }

    async fn unlock_objects(
        conn: &zbus::Connection,
        objects: &[OwnedObjectPath],
    ) -> Result<Vec<OwnedObjectPath>, DbusError> {
        let reply = conn
            .call_method(
                Some(SERVICE_BUS),
                SERVICE_PATH,
                Some(SERVICE_IFACE),
                "Unlock",
                &(objects,),
            )
            .await?;
        let (unlocked, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
            reply.body().deserialize()?;
        if prompt.as_str() != "/" {
            let _ = Self::run_prompt(conn, &prompt).await?;
        }
        Ok(unlocked)
    }

    async fn run_prompt(
        conn: &zbus::Connection,
        prompt_path: &OwnedObjectPath,
    ) -> Result<bool, DbusError> {
        let proxy = zbus::Proxy::new(conn, SERVICE_BUS, prompt_path.as_str(), PROMPT_IFACE).await?;
        let mut stream = proxy.receive_signal("Completed").await?;
        let _: () = proxy.call("Prompt", &("",)).await?;
        if let Some(msg) = futures_util::StreamExt::next(&mut stream).await {
            let (dismissed, _result): (bool, OwnedValue) = msg.body().deserialize()?;
            return Ok(!dismissed);
        }
        Ok(false)
    }

    async fn get_password_in_session(
        conn: &zbus::Connection,
        session: &OwnedObjectPath,
        service: &str,
        username: &str,
    ) -> Result<Option<String>, DbusError> {
        let mut attrs: HashMap<&str, &str> = HashMap::new();
        attrs.insert("service", service);
        attrs.insert("username", username);

        let reply = conn
            .call_method(
                Some(SERVICE_BUS),
                SERVICE_PATH,
                Some(SERVICE_IFACE),
                "SearchItems",
                &(attrs,),
            )
            .await?;
        let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
            reply.body().deserialize()?;

        let item_path = if let Some(first) = unlocked.into_iter().next() {
            first
        } else if let Some(first_locked) = locked.into_iter().next() {
            let _ = Self::unlock_objects(conn, std::slice::from_ref(&first_locked)).await?;
            first_locked
        } else {
            return Ok(None);
        };

        let secret_reply = conn
            .call_method(
                Some(SERVICE_BUS),
                item_path.as_str(),
                Some(ITEM_IFACE),
                "GetSecret",
                &(session,),
            )
            .await?;
        let (_sess, _params, value_bytes, _content_type): (
            OwnedObjectPath,
            Vec<u8>,
            Vec<u8>,
            String,
        ) = secret_reply.body().deserialize()?;

        let text = String::from_utf8(value_bytes).map_err(|_| DbusError::SecretInvalidUtf8)?;
        Ok(Some(text))
    }

    async fn set_password_in_session(
        conn: &zbus::Connection,
        session: &OwnedObjectPath,
        service: &str,
        username: &str,
        label: &str,
        secret: &str,
    ) -> Result<(), DbusError> {
        let alias_reply = conn
            .call_method(
                Some(SERVICE_BUS),
                SERVICE_PATH,
                Some(SERVICE_IFACE),
                "ReadAlias",
                &("default",),
            )
            .await?;
        let collection_path: OwnedObjectPath = alias_reply.body().deserialize()?;
        if collection_path.as_str() == "/" {
            return Err(DbusError::SecretCollectionMissing);
        }

        let _ = Self::unlock_objects(conn, std::slice::from_ref(&collection_path)).await?;

        let mut attrs: HashMap<String, String> = HashMap::new();
        attrs.insert("service".to_string(), service.to_string());
        attrs.insert("username".to_string(), username.to_string());

        let mut props: HashMap<&str, Value<'_>> = HashMap::new();
        props.insert(
            "org.freedesktop.Secret.Item.Label",
            Value::Str(Str::from(label)),
        );
        props.insert("org.freedesktop.Secret.Item.Attributes", Value::from(attrs));

        let secret_struct: (OwnedObjectPath, Vec<u8>, Vec<u8>, &str) = (
            session.clone(),
            Vec::new(),
            secret.as_bytes().to_vec(),
            "text/plain",
        );

        let create_reply = conn
            .call_method(
                Some(SERVICE_BUS),
                collection_path.as_str(),
                Some(COLLECTION_IFACE),
                "CreateItem",
                &(props, secret_struct, true),
            )
            .await?;
        let (_item, prompt): (OwnedObjectPath, OwnedObjectPath) =
            create_reply.body().deserialize()?;
        if prompt.as_str() != "/" {
            let ok = Self::run_prompt(conn, &prompt).await?;
            if !ok {
                return Err(DbusError::SecretPromptDismissed);
            }
        }
        Ok(())
    }
}
