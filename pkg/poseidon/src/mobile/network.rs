//! Coalesced platform network-change notifications.

#[cfg(target_os = "android")]
mod android;
#[cfg(all(target_os = "ios", not(test)))]
mod ios;

use std::sync::Mutex;

use tokio::sync::mpsc;

static NOTIFIER: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);

pub(super) fn bind() -> mpsc::Receiver<()> {
    let (sender, receiver) = mpsc::channel(1);
    if let Ok(mut slot) = NOTIFIER.lock() {
        *slot = Some(sender);
    }
    #[cfg(all(target_os = "ios", not(test)))]
    ios::bind();
    receiver
}

fn notify() {
    if let Ok(slot) = NOTIFIER.lock()
        && let Some(sender) = slot.as_ref()
    {
        let _ = sender.try_send(());
    }
}

#[cfg(test)]
mod tests {
    use super::{NOTIFIER, bind, notify};
    use tokio::sync::mpsc::error::TryRecvError;

    // The notifier is process-global, so keep its lifecycle cases together.
    #[tokio::test]
    async fn notification_lifecycle_coalesces_and_rebinds() {
        *NOTIFIER.lock().unwrap() = None;
        notify();
        let mut first = bind();
        assert_eq!(first.try_recv(), Err(TryRecvError::Empty));
        notify();
        notify();
        assert_eq!(first.try_recv(), Ok(()));
        assert_eq!(first.try_recv(), Err(TryRecvError::Empty));
        notify();
        assert_eq!(first.recv().await, Some(()));
        assert_eq!(first.try_recv(), Err(TryRecvError::Empty));

        let mut replacement = bind();
        assert_eq!(first.try_recv(), Err(TryRecvError::Disconnected));
        notify();
        assert_eq!(replacement.try_recv(), Ok(()));
        assert_eq!(replacement.try_recv(), Err(TryRecvError::Empty));
        drop(replacement);
        notify();
        *NOTIFIER.lock().unwrap() = None;
        let mut after_drop = bind();
        assert_eq!(after_drop.try_recv(), Err(TryRecvError::Empty));
        *NOTIFIER.lock().unwrap() = None;
    }
}
