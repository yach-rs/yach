use std::path::{Path, PathBuf};

use hades::user::BillScene;

pub(crate) fn bill_art_path(scene: BillScene) -> PathBuf {
    let filename = match scene {
        BillScene::Welcome => "bill-welcome.png",
        BillScene::Cache => "bill-cache.png",
        BillScene::Cleanup => "bill-cleanup.png",
        BillScene::Debugging => "bill-debugging.png",
        BillScene::Dependency => "bill-dependency.png",
        BillScene::Friday => "bill-friday.png",
        BillScene::Localhost => "bill-localhost.png",
        BillScene::Meeting => "bill-meeting.png",
        BillScene::Prototype => "bill-prototype.png",
        BillScene::Rebase => "bill-rebase.png",
        BillScene::Review => "bill-review.png",
        BillScene::Standup => "bill-standup.png",
        BillScene::Tests => "bill-tests.png",
    };

    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("pkg/content/logos/bill")
        .join(filename)
}
