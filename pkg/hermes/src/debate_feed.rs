//! Loss-tolerant notification feed for operator-backed debate snapshots.

use corv::DebateStreamEvent;
use tokio::{runtime::Handle, sync::mpsc, task::JoinHandle};

use crate::Store;

/// Resnapshot observed debates after each drained batch and after stream closure.
pub fn start_debate_feed(
    mut stream: mpsc::Receiver<DebateStreamEvent>,
    store: Store,
    runtime: Handle,
) -> JoinHandle<()> {
    runtime.spawn(async move {
        feed(&mut stream, || store.resnapshot_debates()).await;
    })
}

async fn feed<T>(stream: &mut mpsc::Receiver<T>, mut resnapshot: impl FnMut()) {
    while stream.recv().await.is_some() {
        while stream.try_recv().is_ok() {}
        resnapshot();
    }
    resnapshot();
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::feed;

    #[tokio::test]
    async fn closed_stream_triggers_a_final_resnapshot() {
        let (sender, mut stream) = mpsc::channel::<()>(1);
        drop(sender);
        let mut reads = 0;
        feed(&mut stream, || reads += 1).await;
        assert_eq!(reads, 1);
    }
}
