use std::sync::Arc;

#[cfg(target_os = "linux")]
use std::time::Duration;

use notify_rust::Notification;
use tokio::sync::{broadcast::error::RecvError, watch};

#[cfg(target_os = "linux")]
use tokio::time::timeout;

use aves::flow::{FlowBroadcast, FlowExecutionStatus};

use crate::application_ui::labels::tray as labels;
use crate::backend::YachBackend;
use crate::utils::events::YachBroadcast;

pub(super) async fn start_notification_bridge(app: Arc<YachBackend>, enabled: watch::Receiver<bool>) {
    let mut broadcasts = app.subscribe_broadcasts();
    loop {
        let broadcast = match broadcasts.recv().await {
            Ok(broadcast) => broadcast,
            Err(RecvError::Lagged(skipped)) => {
                tracing::warn!(skipped, "Desktop notification bridge missed broadcasts");
                continue;
            }
            Err(RecvError::Closed) => break,
        };

        if !*enabled.borrow() {
            continue;
        }
        if let YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged { snapshot, .. }) = broadcast
            && let Some(title) = notification_title(&snapshot.status)
        {
            let mut notification = Notification::new();
            notification.appname("Yach").summary(title);

            #[cfg(target_os = "linux")]
            match timeout(Duration::from_secs(5), notification.show_async()).await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => tracing::error!(%error, "Desktop notification delivery failed"),
                Err(error) => tracing::error!(%error, "Desktop notification delivery timed out"),
            }

            #[cfg(not(target_os = "linux"))]
            match tokio::task::spawn_blocking(move || notification.show().map(|_| ())).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::error!(%error, "Desktop notification delivery failed"),
                Err(error) => tracing::error!(%error, "Desktop notification task failed"),
            }
        }
    }
}

fn notification_title(status: &FlowExecutionStatus) -> Option<&'static str> {
    match status {
        FlowExecutionStatus::Succeeded => Some(labels::TASK_COMPLETED_NOTIFICATION_TITLE),
        FlowExecutionStatus::Failed => Some(labels::TASK_FAILED_NOTIFICATION_TITLE),
        FlowExecutionStatus::Active | FlowExecutionStatus::Aborting | FlowExecutionStatus::Aborted => None,
    }
}

#[cfg(test)]
mod tests {
    use aves::flow::FlowExecutionStatus;

    use crate::application_ui::labels::tray as labels;

    use super::notification_title;

    #[test]
    fn only_success_and_failure_generate_notifications() {
        assert_eq!(
            notification_title(&FlowExecutionStatus::Succeeded),
            Some(labels::TASK_COMPLETED_NOTIFICATION_TITLE)
        );
        assert_eq!(
            notification_title(&FlowExecutionStatus::Failed),
            Some(labels::TASK_FAILED_NOTIFICATION_TITLE)
        );
        for status in [
            FlowExecutionStatus::Active,
            FlowExecutionStatus::Aborting,
            FlowExecutionStatus::Aborted,
        ] {
            assert_eq!(notification_title(&status), None);
        }
    }
}
