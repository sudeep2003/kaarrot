#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;

fn repeated_cid_message() -> Vec<u8> {
    let mut raw = String::from(
        "From: a@b.test\r\nTo: d@e.test\r\nSubject: cid\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/related; boundary=\"BB\"\r\n\r\n\
         --BB\r\nContent-Type: text/html\r\n\r\n",
    );
    for _ in 0..1_000 {
        raw.push_str("<img src=\"cid:x\">");
    }
    raw.push_str(
        "\r\n--BB\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64\r\n\
         Content-ID: <x>\r\n\r\n",
    );
    for _ in 0..575 {
        raw.push_str(&"QUFB".repeat(19));
        raw.push_str("\r\n");
    }
    raw.push_str("--BB--\r\n");
    raw.into_bytes()
}

#[tokio::test]
async fn opening_a_crafted_message_yields_a_bounded_reply() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(kaarrot_mail::Store::open(dir.path().to_path_buf()).unwrap());
    let raw = repeated_cid_message();
    store.append(&raw).await.unwrap();
    kaarrotd::state::publish_mail_store(&store);
    let id = store.list().await[0].id.clone();

    let reply = kaarrotd::handlers::mail::mailpit_message(id).await.unwrap();
    let frame = serde_json::to_string(&kaarrot_ipc::ServerMessage::ok(1, reply)).unwrap();

    assert!(
        frame.len() <= kaarrot_ipc::MAX_FRAME_BYTES,
        "a {}-byte message produced a {}-byte reply; the client refuses frames over {}",
        raw.len(),
        frame.len(),
        kaarrot_ipc::MAX_FRAME_BYTES
    );
}
