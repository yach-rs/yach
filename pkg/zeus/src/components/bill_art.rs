use std::path::{Path, PathBuf};

use hades::user::BillScene;

/// Every scene an earned Bill can show; Welcome is reserved for the first Bill and Pairing for pairing.
pub(crate) const BILL_SCENES: [BillScene; 12] = [
    BillScene::Cache,
    BillScene::Cleanup,
    BillScene::Debugging,
    BillScene::Dependency,
    BillScene::Friday,
    BillScene::Localhost,
    BillScene::Meeting,
    BillScene::Prototype,
    BillScene::Rebase,
    BillScene::Review,
    BillScene::Standup,
    BillScene::Tests,
];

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
        BillScene::Pairing => "bill-pairing.png",
    };

    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../content/logos/bill")
        .join(filename)
}
