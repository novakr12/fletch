use std::collections::HashMap;
use std::future::poll_fn;
use std::pin::pin;
use tokio::sync::oneshot;
use zbus::export::futures_core::Stream;
use zbus::zvariant::Value;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const APP_ID: &str = "io.github.novakr12.Fletch";

pub async fn wait_for_click(title: &str, body: &str, answered: oneshot::Receiver<()>) -> bool {
    let Ok(bus) = crate::system::session_bus().await else {
        return false;
    };
    ask(&bus, title, body, answered).await.unwrap_or(false)
}

async fn ask(
    bus: &zbus::Connection,
    title: &str,
    body: &str,
    mut answered: oneshot::Receiver<()>,
) -> zbus::Result<bool> {
    let proxy = zbus::Proxy::new(bus, NAME, PATH, NAME).await?;
    let mut signals = pin!(proxy.receive_all_signals().await?);
    let actions = ["default", "Open"];
    let hints = HashMap::from([("desktop-entry", Value::from(APP_ID))]);
    let request = (
        "Fletch",
        0u32,
        APP_ID,
        title,
        escape_markup(body),
        &actions[..],
        hints,
        0i32,
    );
    let note: u32 = proxy.call("Notify", &request).await?;
    loop {
        let signal = tokio::select! {
            _ = &mut answered => {
                proxy.call::<_, _, ()>("CloseNotification", &note).await?;
                return Ok(false);
            }
            signal = poll_fn(|cx| signals.as_mut().poll_next(cx)) => signal,
        };
        let Some(signal) = signal else {
            return Ok(false);
        };
        let header = signal.header();
        let body = signal.body();
        match header.member().map(|member| member.as_str()) {
            Some("ActionInvoked") if body.deserialize::<(u32, &str)>()?.0 == note => {
                return Ok(true);
            }
            Some("NotificationClosed") if body.deserialize::<(u32, u32)>()?.0 == note => {
                return Ok(false);
            }
            _ => {}
        }
    }
}

fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::mpsc;
    use zbus::object_server::SignalEmitter;

    struct FakeDesktop {
        clicks: bool,
        seen: mpsc::UnboundedSender<String>,
    }

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl FakeDesktop {
        #[allow(clippy::too_many_arguments)]
        async fn notify(
            &self,
            _app: String,
            _replaces: u32,
            _icon: String,
            title: String,
            body: String,
            _actions: Vec<String>,
            _hints: HashMap<String, zbus::zvariant::OwnedValue>,
            _timeout: i32,
            #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        ) -> u32 {
            let _ = self.seen.send(format!("{title}|{body}"));
            let _ = Self::notification_closed(&emitter, 6, 2).await;
            if self.clicks {
                let _ = Self::action_invoked(&emitter, 7, "default").await;
            }
            7
        }

        fn close_notification(&self, note: u32) {
            let _ = self.seen.send(format!("closed {note}"));
        }

        #[zbus(signal)]
        async fn action_invoked(
            emitter: &SignalEmitter<'_>,
            id: u32,
            key: &str,
        ) -> zbus::Result<()>;

        #[zbus(signal)]
        async fn notification_closed(
            emitter: &SignalEmitter<'_>,
            id: u32,
            reason: u32,
        ) -> zbus::Result<()>;
    }

    async fn run(clicks: bool, answer: bool) -> (bool, Vec<String>) {
        let (seen, mut log) = mpsc::unbounded_channel();
        let (ours, theirs) = tokio::net::UnixStream::pair().expect("socket pair");
        let desktop = zbus::connection::Builder::unix_stream(theirs)
            .server(zbus::Guid::generate())
            .expect("server")
            .p2p()
            .serve_at(PATH, FakeDesktop { clicks, seen })
            .expect("serve")
            .build();
        let client = zbus::connection::Builder::unix_stream(ours).p2p().build();
        let (desktop, client) = tokio::try_join!(desktop, client).expect("connect");
        let (answered_tx, answered) = oneshot::channel();
        let answering = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if answer {
                drop(answered_tx);
            } else {
                std::mem::forget(answered_tx);
            }
        };
        let asked = ask(&client, "Backup is waiting", "Keep <a> & <b>?", answered);
        let (clicked, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(asked, answering)
        })
        .await
        .expect("finished in time");
        drop(desktop);
        log.close();
        let mut seen = Vec::new();
        while let Some(line) = log.recv().await {
            seen.push(line);
        }
        (clicked.expect("no bus error"), seen)
    }

    #[tokio::test]
    async fn reports_a_click_and_closes_an_answered_question() {
        let shown = "Backup is waiting|Keep &lt;a&gt; &amp; &lt;b&gt;?".to_string();
        assert_eq!(run(true, false).await, (true, vec![shown.clone()]));
        assert_eq!(
            run(false, true).await,
            (false, vec![shown, "closed 7".to_string()])
        );
    }
}
