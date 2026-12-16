use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::{json, Value};

use kaarrot_mail::{MailDetail, MailSummary, Store};

fn store() -> Result<std::sync::Arc<Store>, String> {
    crate::state::mail_store()
        .ok_or_else(|| "Mail capture is not available — the daemon is still starting.".to_string())
}

pub async fn mailpit_messages() -> Result<Value, String> {
    let store = store()?;
    let (total, unread) = store.counts().await;
    let entries = store.list().await;

    let mut messages = Vec::with_capacity(entries.len());
    for entry in &entries {
        messages.push(summary_json(entry, store.dir()).await);
    }

    Ok(json!({
        "messages": messages,
        "messages_count": total,
        "total": total,
        "unread": unread,
        "count": messages.len(),
        "start": 0,
        "tags": [],
    }))
}

pub async fn mailpit_message(id: String) -> Result<Value, String> {
    let store = store()?;
    let detail = store
        .get(&id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("No captured message with id {id}"))?;
    let created = created_at(&id, detail.date_epoch, store.dir()).await;
    Ok(detail_json(&detail, created))
}

pub async fn mailpit_message_raw(id: String) -> Result<String, String> {
    let store = store()?;
    store
        .raw(&id)
        .await
        .map_err(|e| e.to_string())?
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .ok_or_else(|| format!("No captured message with id {id}"))
}

pub async fn mailpit_clear_all() -> Result<(), String> {
    store()?.clear().await.map_err(|e| e.to_string())
}

pub async fn mailpit_delete(id: String) -> Result<(), String> {
    let store = store()?;
    delete_from(&store, id).await
}

async fn delete_from(store: &Store, id: String) -> Result<(), String> {
    let removed = store
        .delete_many(std::slice::from_ref(&id))
        .await
        .map_err(|e| e.to_string())?;
    if removed == 0 {
        return Err(format!("No captured message with id {id}"));
    }
    Ok(())
}

async fn summary_json(summary: &MailSummary, dir: &Path) -> Value {
    json!({
        "ID": summary.id,
        "From": address_json(&summary.from),
        "To": address_list_json(&summary.to),
        "Subject": summary.subject,
        "Created": created_at(&summary.id, summary.date_epoch, dir).await,
        "Snippet": "",
        "Read": summary.read,
    })
}

fn detail_json(detail: &MailDetail, created: String) -> Value {
    let attachments: Vec<Value> = detail
        .attachments
        .iter()
        .map(|a| {
            json!({
                "FileName": a.filename,
                "ContentType": a.content_type,
                "Size": a.size,
            })
        })
        .collect();

    json!({
        "ID": detail.id,
        "From": address_json(&detail.from),
        "To": address_list_json(&detail.to),
        "Subject": detail.subject,
        "Date": created,
        "Text": detail.text_body.clone().unwrap_or_default(),
        "HTML": detail.html_body.clone().unwrap_or_default(),
        "Attachments": attachments,
    })
}

fn address_json(display: &str) -> Value {
    let display = display.trim();
    if display.is_empty() {
        return Value::Null;
    }
    match split_display(display) {
        Some((name, addr)) => json!({ "Name": name, "Address": addr }),
        None => json!({ "Name": "", "Address": display }),
    }
}

fn address_list_json(list: &[String]) -> Value {
    Value::Array(
        list.iter()
            .map(|s| address_json(s))
            .filter(|v| !v.is_null())
            .collect(),
    )
}

fn split_display(display: &str) -> Option<(String, String)> {
    let open = display.rfind('<')?;
    let close = display.rfind('>')?;
    if close < open {
        return None;
    }
    let addr = display.get(open + 1..close)?.trim();
    if addr.is_empty() {
        return None;
    }
    let name = display
        .get(..open)?
        .trim()
        .trim_matches('"')
        .trim()
        .to_string();
    Some((name, addr.to_string()))
}

async fn created_at(id: &str, date_epoch: u64, dir: &Path) -> String {
    if let Some(ts) = rfc3339(date_epoch) {
        return ts;
    }
    let Ok(meta) = tokio::fs::metadata(dir.join(format!("{id}.eml"))).await else {
        return String::new();
    };
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| rfc3339(d.as_secs()))
        .unwrap_or_default()
}

fn rfc3339(epoch: u64) -> Option<String> {
    if epoch == 0 {
        return None;
    }
    let secs = i64::try_from(epoch).ok()?;
    Some(chrono::DateTime::from_timestamp(secs, 0)?.to_rfc3339())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn msg(subject: &str, extra: &str) -> Vec<u8> {
        format!(
            "From: Example <hello@example.com>\r\n\
             To: test@test.com\r\n\
             Subject: {subject}\r\n{extra}\
             Content-Type: text/plain; charset=utf-8\r\n\
             \r\n\
             body text\r\n"
        )
        .into_bytes()
    }

    const DATED: &str = "Date: Mon, 21 Jul 2025 21:07:30 +0000\r\n";

    async fn store_with(messages: &[Vec<u8>]) -> (tempfile::TempDir, std::sync::Arc<Store>) {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(Store::open(dir.path().to_path_buf()).unwrap());
        for m in messages {
            store.append(m).await.unwrap();
        }
        (dir, store)
    }

    #[test]
    fn a_named_address_splits_into_name_and_address() {
        let v = address_json("Example <hello@example.com>");
        assert_eq!(v["Name"], "Example");
        assert_eq!(v["Address"], "hello@example.com");
    }

    #[test]
    fn a_bare_address_has_an_empty_name() {
        let v = address_json("test@test.com");
        assert_eq!(v["Name"], "");
        assert_eq!(v["Address"], "test@test.com");
    }

    #[test]
    fn a_quoted_display_name_loses_its_quotes() {
        let v = address_json("\"Doe, John\" <john@example.com>");
        assert_eq!(v["Name"], "Doe, John");
        assert_eq!(v["Address"], "john@example.com");
    }

    #[test]
    fn an_absent_address_is_null_not_an_empty_object() {
        assert!(address_json("").is_null());
        assert!(address_json("   ").is_null());
    }

    #[test]
    fn malformed_angle_brackets_fall_back_to_the_whole_string() {
        for weird in ["no-brackets", "a@b.c>", "<>", "name <>"] {
            let v = address_json(weird);
            assert_eq!(v["Address"], weird.trim(), "{weird}");
            assert_eq!(v["Name"], "");
        }
    }

    #[test]
    fn a_recipient_list_renders_as_an_array_dropping_empties() {
        let v = address_list_json(&[
            "One <a@b.c>".to_string(),
            String::new(),
            "d@e.f".to_string(),
        ]);
        let list = v.as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["Name"], "One");
        assert_eq!(list[1]["Address"], "d@e.f");
    }

    #[test]
    fn an_epoch_renders_as_rfc3339_and_zero_does_not() {
        let ts = rfc3339(1_753_132_050).unwrap();
        assert!(
            chrono::DateTime::parse_from_rfc3339(&ts).is_ok(),
            "not rfc3339: {ts}"
        );
        assert!(rfc3339(0).is_none(), "0 is the decoder's 'no usable date'");
    }

    #[tokio::test]
    async fn a_message_with_no_date_header_falls_back_to_the_file_time() {
        let (_dir, store) = store_with(&[msg("No date", "")]).await;
        let entry = &store.list().await[0];
        assert_eq!(entry.date_epoch, 0, "fixture must have no parseable date");

        let created = created_at(&entry.id, entry.date_epoch, store.dir()).await;
        assert!(
            chrono::DateTime::parse_from_rfc3339(&created).is_ok(),
            "receipt time should stand in: {created:?}"
        );
        assert!(!created.starts_with("1970"), "must not render as the epoch");
    }

    #[tokio::test]
    async fn a_missing_eml_yields_an_empty_time_rather_than_a_wrong_one() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(created_at("000000", 0, dir.path()).await, "");
    }

    #[tokio::test]
    async fn deleting_an_unknown_id_is_an_error_and_a_known_one_is_not() {
        let (_dir, store) = store_with(&[msg("Keep me", DATED)]).await;
        let id = store.list().await[0].id.clone();

        let err = delete_from(&store, "zzz".to_string()).await.unwrap_err();
        assert!(err.contains("No captured message with id zzz"), "{err}");
        assert_eq!(store.count().await, 1, "nothing may be removed by a miss");

        delete_from(&store, id.clone()).await.unwrap();
        assert_eq!(store.count().await, 0);
        assert!(delete_from(&store, id).await.is_err());
    }

    #[tokio::test]
    async fn the_list_row_carries_every_key_clients_read() {
        let (_dir, store) = store_with(&[msg("Password Reset", DATED)]).await;
        let entry = &store.list().await[0];
        let row = summary_json(entry, store.dir()).await;

        assert_eq!(row["ID"], entry.id.as_str());
        assert_eq!(row["From"]["Address"], "hello@example.com");
        assert_eq!(row["From"]["Name"], "Example");
        assert_eq!(row["To"][0]["Address"], "test@test.com");
        assert_eq!(row["Subject"], "Password Reset");
        assert_eq!(row["Snippet"], "");
        assert_eq!(row["Read"], false);
        assert!(chrono::DateTime::parse_from_rfc3339(row["Created"].as_str().unwrap()).is_ok());
    }

    #[tokio::test]
    async fn text_only_mail_reports_an_empty_html_part_not_null() {
        let (_dir, store) = store_with(&[msg("Plain", DATED)]).await;
        let id = store.list().await[0].id.clone();
        let detail = store.get(&id).await.unwrap().unwrap();

        let v = detail_json(&detail, "2025-07-21T21:07:30+00:00".to_string());
        assert_eq!(v["HTML"], "");
        assert!(v["Text"].as_str().unwrap().contains("body text"));
        assert_eq!(v["Attachments"].as_array().unwrap().len(), 0);
        assert_eq!(v["ID"], id.as_str());
        assert_eq!(v["Date"], "2025-07-21T21:07:30+00:00");
    }

    #[tokio::test]
    async fn attachments_are_listed_as_metadata_without_their_bytes() {
        let raw = b"From: a@b.c\r\n\
To: d@e.f\r\n\
Subject: Invoice\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"B\"\r\n\
\r\n\
--B\r\n\
Content-Type: text/plain\r\n\
\r\n\
see attached\r\n\
--B\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
ZmFrZS1wZGY=\r\n\
--B--\r\n"
            .to_vec();
        let (_dir, store) = store_with(&[raw]).await;
        let id = store.list().await[0].id.clone();
        let detail = store.get(&id).await.unwrap().unwrap();

        let v = detail_json(&detail, String::new());
        let atts = v["Attachments"].as_array().unwrap();
        assert_eq!(atts.len(), 1);
        assert_eq!(atts[0]["FileName"], "invoice.pdf");
        assert_eq!(atts[0]["ContentType"], "application/pdf");
        assert!(atts[0]["Size"].as_u64().unwrap() > 0);
        assert!(
            atts[0].get("Data").is_none(),
            "base64 bytes must stay off the IPC frame"
        );
    }
}
