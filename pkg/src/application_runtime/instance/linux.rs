use std::path::Path;

use tokio::sync::mpsc;
use zbus::fdo::RequestNameFlags;
use zbus::{Connection, fdo, interface};

use super::{DesktopAction, LaunchKind, instance_name};
use crate::application_ui::labels::errors as labels;
use crate::utils::error::YachError;

const OBJECT_PATH: &str = "/app/yach/Instance";
const INTERFACE: &str = "app.yach.Instance";

pub(crate) struct Instance {
    connection: Connection,
}

#[cfg(test)]
mod tests {
    use std::env::{current_exe, var_os};
    use std::process::Command;
    use std::time::Duration;

    use tempfile::tempdir;
    use tokio::runtime::Builder;
    use tokio::sync::mpsc;
    use tokio::time::timeout;

    use super::{DesktopAction, Instance, LaunchKind, YachError};

    #[test]
    fn session_bus_enforces_ownership_and_forwards_activation() {
        const CHILD: &str = "YACH_INSTANCE_TEST_CHILD";
        if var_os(CHILD).is_none() {
            let status = Command::new("dbus-run-session")
                .arg("--")
                .arg(current_exe().unwrap())
                .args([
                    "--exact",
                    "application_runtime::instance::linux::tests::session_bus_enforces_ownership_and_forwards_activation",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let executor = Builder::new_multi_thread().enable_all().build().unwrap();
        executor.block_on(async {
            let profile = tempdir().unwrap();
            let other_profile = tempdir().unwrap();
            let (actions, mut requests) = mpsc::channel(4);
            let primary = Instance::claim(profile.path(), LaunchKind::Daemon, actions.clone())
                .await
                .unwrap()
                .unwrap();
            let second = Instance::claim(profile.path(), LaunchKind::Window, actions.clone())
                .await
                .unwrap();
            assert!(second.is_none());
            assert_eq!(
                timeout(Duration::from_secs(3), requests.recv())
                    .await
                    .unwrap(),
                Some(DesktopAction::Open)
            );
            assert!(matches!(
                Instance::claim(profile.path(), LaunchKind::Command, actions.clone()).await,
                Err(YachError::AlreadyRunning)
            ));
            let independent = Instance::claim(other_profile.path(), LaunchKind::Daemon, actions.clone())
                .await
                .unwrap()
                .unwrap();
            independent.close().await.unwrap();
            primary.close().await.unwrap();
            let replacement = Instance::claim(profile.path(), LaunchKind::Daemon, actions)
                .await
                .unwrap()
                .unwrap();
            replacement.close().await.unwrap();
        });
    }
}

struct Activation {
    actions: mpsc::Sender<DesktopAction>,
    desktop: bool,
}

#[interface(name = "app.yach.Instance")]
impl Activation {
    fn activate(&self) -> fdo::Result<()> {
        if !self.desktop {
            return Err(fdo::Error::Failed(labels::INSTANCE_BUSY.into()));
        }
        self.actions
            .try_send(DesktopAction::Open)
            .map_err(|error| fdo::Error::Failed(labels::activation_failed(error)))
    }
}

impl Instance {
    pub(crate) async fn claim(
        data_dir: &Path,
        kind: LaunchKind,
        actions: mpsc::Sender<DesktopAction>,
    ) -> Result<Option<Self>, YachError> {
        let name = instance_name(data_dir);
        let connection = Connection::session().await?;
        connection
            .object_server()
            .at(
                OBJECT_PATH,
                Activation {
                    actions,
                    desktop: kind != LaunchKind::Command,
                },
            )
            .await?;
        match connection
            .request_name_with_flags(name.as_str(), RequestNameFlags::DO_NOT_QUEUE)
            .await
        {
            Ok(_) => Ok(Some(Self { connection })),
            Err(zbus::Error::NameTaken) => {
                if kind == LaunchKind::Command {
                    return Err(YachError::AlreadyRunning);
                }
                if kind == LaunchKind::Window {
                    connection
                        .call_method(Some(name.as_str()), OBJECT_PATH, Some(INTERFACE), "Activate", &())
                        .await?;
                }
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) async fn close(self) -> Result<(), YachError> {
        self.connection.close().await?;
        Ok(())
    }
}
