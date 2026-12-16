use kaarrot_ipc::{ServerMessage, MAX_FRAME_BYTES};

#[must_use]
pub fn encode_frame(msg: &ServerMessage) -> Option<String> {
    let line = serde_json::to_string(msg).ok()?;
    if line.len() <= MAX_FRAME_BYTES {
        return Some(line + "\n");
    }
    match msg {
        ServerMessage::Response { id, .. } => {
            let mb = |bytes: usize| bytes.div_ceil(1024 * 1024);
            tracing::warn!(id, bytes = line.len(), "reply exceeds the IPC frame limit; sending an error instead");
            let replacement = ServerMessage::err(
                *id,
                format!(
                    "The reply was {} MB, more than the {} MB a Kaarrot client accepts, so it was not sent.",
                    mb(line.len()),
                    mb(MAX_FRAME_BYTES)
                ),
            );
            serde_json::to_string(&replacement).ok().map(|l| l + "\n")
        }
        ServerMessage::Event { .. } => {
            tracing::warn!(bytes = line.len(), "event exceeds the IPC frame limit; dropped");
            None
        }
    }
}

#[must_use]
pub fn request_id_hint(line: &str) -> u64 {
    serde_json::from_str::<serde_json::Value>(line)
        .ok()
        .and_then(|v| v.get("id")?.as_u64())
        .unwrap_or(0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn parse(line: &str) -> ServerMessage {
        assert!(line.ends_with('\n'));
        serde_json::from_str(line.trim_end()).unwrap()
    }

    #[test]
    fn an_ordinary_reply_is_sent_as_is() {
        let msg = ServerMessage::ok(3, Value::String("pong".into()));
        let line = encode_frame(&msg).unwrap();
        assert_eq!(line, "{\"kind\":\"response\",\"id\":3,\"ok\":\"pong\"}\n");
    }

    #[test]
    fn a_reply_too_large_for_a_client_becomes_an_error_for_the_same_request() {
        let msg = ServerMessage::ok(42, Value::String("x".repeat(MAX_FRAME_BYTES)));
        let line = encode_frame(&msg).unwrap();
        assert!(line.len() <= MAX_FRAME_BYTES + 1);
        match parse(&line) {
            ServerMessage::Response { id, ok, err } => {
                assert_eq!(id, 42);
                assert!(ok.is_none());
                assert!(err.unwrap().contains("MB"));
            }
            other => panic!("expected a response, got {other:?}"),
        }
    }

    #[test]
    fn the_largest_acceptable_reply_still_goes_through() {
        let overhead = serde_json::to_string(&ServerMessage::ok(1, Value::String(String::new())))
            .unwrap()
            .len();
        let msg = ServerMessage::ok(1, Value::String("y".repeat(MAX_FRAME_BYTES - overhead)));
        let line = encode_frame(&msg).unwrap();
        assert_eq!(line.len(), MAX_FRAME_BYTES + 1);
        assert!(matches!(parse(&line), ServerMessage::Response { ok: Some(_), .. }));
    }

    #[test]
    fn the_id_is_recovered_from_a_request_the_daemon_cannot_parse() {
        assert_eq!(request_id_hint(r#"{"id":7,"method":"no_such_method"}"#), 7);
        assert_eq!(request_id_hint(r#"{"id":8,"method":"get_setting"}"#), 8);
        assert_eq!(request_id_hint("{not json"), 0);
        assert_eq!(request_id_hint(r#"{"id":-1}"#), 0);
        assert_eq!(request_id_hint(r#"{"method":"ping"}"#), 0);
    }
}
