//! System color-scheme subscription.
//!
//! Non-Linux platforms get the mode straight from `iced`. On Linux there is no
//! platform theme to ask, so `fletch_core::appearance` watches the XDG desktop
//! portal instead.

use iced::Subscription;
use iced::theme::Mode;

#[cfg(not(target_os = "linux"))]
pub fn theme_changes() -> Subscription<Mode> {
    iced::system::theme_changes()
}

#[cfg(target_os = "linux")]
pub fn theme_changes() -> Subscription<Mode> {
    Subscription::run(theme_stream)
}

#[cfg(target_os = "linux")]
fn theme_stream() -> impl iced::futures::Stream<Item = Mode> + use<> {
    use iced::futures::SinkExt;
    use iced::futures::channel::mpsc as futures_mpsc;
    use iced::stream;

    stream::channel(4, move |mut tx: futures_mpsc::Sender<Mode>| async move {
        // Report the current preference first so a freshly started palette
        // does not have to wait for the next portal change.
        if tx.send(current_mode().await).await.is_err() {
            return;
        }

        let (scheme_tx, mut scheme_rx) = tokio::sync::mpsc::channel::<bool>(4);
        let watcher = tokio::spawn(fletch_core::appearance::watch_color_scheme(scheme_tx));
        while let Some(dark) = scheme_rx.recv().await {
            let mode = if dark { Mode::Dark } else { Mode::Light };
            if tx.send(mode).await.is_err() {
                break;
            }
        }
        watcher.abort();
    })
}

#[cfg(target_os = "linux")]
async fn current_mode() -> Mode {
    match fletch_core::appearance::read_color_scheme().await {
        Some(true) => Mode::Dark,
        Some(false) => Mode::Light,
        None => Mode::None,
    }
}
