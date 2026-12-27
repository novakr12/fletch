//! Desktop appearance detection for Linux via the XDG desktop portal.
//!
//! `org.freedesktop.portal.Settings` publishes the user's color-scheme
//! preference under `org.freedesktop.appearance` / `color-scheme` as a `u32`:
//! `0` = no preference, `1` = prefer dark, `2` = prefer light. Asking the portal
//! directly keeps the app on a single D-Bus stack (`zbus`) instead of pulling in
//! a separate platform theme crate.

use std::future::poll_fn;
use std::pin::pin;
use std::time::Duration;
use tokio::sync::mpsc;
use zbus::export::futures_core::Stream;
use zbus::{OwnedVariant, Variant};

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS_IFACE: &str = "org.freedesktop.portal.Settings";
const APPEARANCE_NAMESPACE: &str = "org.freedesktop.appearance";
const COLOR_SCHEME_KEY: &str = "color-scheme";
const SETTING_CHANGED: &str = "SettingChanged";

const READ_TIMEOUT: Duration = Duration::from_millis(1_500);
const WATCH_RETRY_PAUSE: Duration = Duration::from_secs(5);

/// The desktop's current color-scheme preference.
///
/// `Some(true)` means the desktop prefers a dark theme, `Some(false)` a light
/// one or has no preference, which is how GNOME reports light mode, and `None`
/// means no portal answered.
pub async fn read_color_scheme() -> Option<bool> {
    let future = async {
        let conn = crate::system::session_bus().await.ok()?;
        let proxy = settings_proxy(&conn).await?;
        read_scheme(&proxy).await
    };
    tokio::time::timeout(READ_TIMEOUT, future)
        .await
        .ok()
        .flatten()
}

/// Report color-scheme changes until `tx` is closed.
///
/// Sends `true` for a dark preference and `false` for a light one, starting
/// with the current value so a late subscriber never starts out of date.
pub async fn watch_color_scheme(tx: mpsc::Sender<bool>) {
    while watch_session(&tx).await {
        tokio::time::sleep(WATCH_RETRY_PAUSE).await;
        if tx.is_closed() {
            return;
        }
    }
}

/// Watch one portal session. Returns `true` when it should be retried.
async fn watch_session(tx: &mpsc::Sender<bool>) -> bool {
    let Ok(conn) = crate::system::session_bus().await else {
        return true;
    };
    let Some(proxy) = settings_proxy(&conn).await else {
        return true;
    };
    let Ok(signals) = proxy.receive_all_signals().await else {
        return true;
    };
    let mut signals = pin!(signals);

    // Re-read after subscribing so a change from before the subscription is
    // still reported, then follow the signal for everything after it.
    if let Some(dark) = read_scheme(&proxy).await
        && tx.send(dark).await.is_err()
    {
        return false;
    }

    loop {
        let Some(message) = poll_fn(|cx| signals.as_mut().poll_next(cx)).await else {
            return true;
        };
        if message.header().member().map(|member| member.as_str()) != Some(SETTING_CHANGED) {
            continue;
        }
        let Ok((namespace, key, value)) = message
            .body()
            .deserialize::<(String, String, OwnedVariant)>()
        else {
            continue;
        };
        if namespace != APPEARANCE_NAMESPACE || key != COLOR_SCHEME_KEY {
            continue;
        }
        let Some(dark) = scheme_from_value(&value) else {
            continue;
        };
        if tx.send(dark).await.is_err() {
            return false;
        }
    }
}

async fn settings_proxy(conn: &zbus::Connection) -> Option<zbus::Proxy<'_>> {
    let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(conn)
        .destination(PORTAL_DEST)
        .path(PORTAL_PATH)
        .interface(SETTINGS_IFACE)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .ok()?;
    Some(proxy)
}

async fn read_scheme(proxy: &zbus::Proxy<'_>) -> Option<bool> {
    let one: Result<OwnedVariant, zbus::Error> = proxy
        .call("ReadOne", &(APPEARANCE_NAMESPACE, COLOR_SCHEME_KEY))
        .await;
    if let Ok(value) = one {
        return scheme_from_value(&value);
    }
    // Older portals do not implement `ReadOne`, only the deprecated `Read`.
    let value: OwnedVariant = proxy
        .call("Read", &(APPEARANCE_NAMESPACE, COLOR_SCHEME_KEY))
        .await
        .ok()?;
    scheme_from_value(&value)
}

/// Interpret a portal setting value, unwrapping nested variants if needed.
fn scheme_from_value(value: &Variant<'_>) -> Option<bool> {
    match value {
        Variant::U32(code) => scheme_from_code(*code),
        Variant::I32(code) => scheme_from_code(u32::try_from(*code).ok()?),
        Variant::Variant(inner) => scheme_from_value(inner),
        _ => None,
    }
}

fn scheme_from_code(code: u32) -> Option<bool> {
    match code {
        1 => Some(true),
        0 | 2 => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_portal_codes() {
        assert_eq!(scheme_from_value(&Variant::U32(1)), Some(true));
        assert_eq!(scheme_from_value(&Variant::U32(2)), Some(false));
        assert_eq!(scheme_from_value(&Variant::U32(0)), Some(false));
        assert_eq!(scheme_from_value(&Variant::U32(9)), None);
        assert_eq!(
            scheme_from_value(&Variant::Variant(Box::new(Variant::U32(1)))),
            Some(true)
        );
        assert_eq!(scheme_from_value(&Variant::Bool(true)), None);
    }
}
