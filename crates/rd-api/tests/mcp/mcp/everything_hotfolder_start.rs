//! RD-1710-04 over MCP: the switch that starts a watched folder's containers after the check is off
//! unless it is passed, and a change that does not name it leaves it as it is.

use serde_json::json;

use super::{envelope, handshake, installation_parts};
use crate::common::API_BEARER;

#[tokio::test]
async fn the_switch_of_a_watched_folder_is_set_and_kept_over_mcp() {
    let directory = tempfile::tempdir().expect("tempdir");
    let (router, database) = installation_parts(directory.path()).await;
    let session = handshake(&router, API_BEARER).await;
    let folder = |name: &str| {
        json!({
            "name": name,
            "path": directory.path().join(name),
            "import_mode": "review",
            "processed_path": "processed",
            "failed_path": "failed",
        })
    };
    let mut on = folder("on");
    on["start_containers"] = json!(true);
    for arguments in [folder("off"), on] {
        envelope(
            &router,
            API_BEARER,
            &session,
            "create_hotfolder",
            &arguments,
        )
        .await;
    }
    let switch = async |name: &str| {
        let folders = database.list_hotfolders().await.expect("folders");
        let folder = folders.into_iter().find(|folder| folder.name == name);
        let folder = folder.unwrap_or_else(|| panic!("no folder {name}"));
        (folder.id.to_string(), folder.start_containers)
    };
    assert!(!switch("off").await.1);
    let (id, on) = switch("on").await;
    assert!(on);

    let renamed = json!({ "id": id, "name": "renamed" });
    envelope(&router, API_BEARER, &session, "update_hotfolder", &renamed).await;
    assert!(switch("renamed").await.1);
}
