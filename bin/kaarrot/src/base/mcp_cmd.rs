use std::future::Future;
use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::time::Duration;

use kaarrot_ipc::base::{Request, Response};
use kaarrot_mcp::{Availability, Outgoing, Server};

use crate::base::error::ClientError;
use crate::base::transport;

const TOOL_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(10);

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

const MAX_LINE_BYTES: usize = 1024 * 1024;

pub async fn run() -> ExitCode {
    let availability = probe_availability().await;
    eprintln!(
        "kaarrot mcp: serving MCP over stdio ({}). Tools are gated by Kaarrot's Settings > General > AI Agents.",
        match availability {
            Availability::Enabled => "enabled",
            Availability::Disabled => "disabled",
            Availability::Unknown => "daemon unreachable",
        }
    );

    let server = Server::new(availability, env!("CARGO_PKG_VERSION"));
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    run_loop(stdin.lock(), stdout.lock(), server, |request, timeout| {
        exchange(request, timeout)
    })
    .await
}

async fn probe_availability() -> Availability {
    availability_from(exchange(Request::Status, PROBE_TIMEOUT).await)
}

fn availability_from(result: Result<Response, String>) -> Availability {
    match result {
        Ok(Response::Status { report }) => {
            if report.mcp_enabled {
                Availability::Enabled
            } else {
                Availability::Disabled
            }
        }
        _ => Availability::Unknown,
    }
}

async fn exchange(request: Request, timeout: Duration) -> Result<Response, String> {
    match tokio::time::timeout(timeout, transport::exchange(&request)).await {
        Err(_elapsed) => Err(TIMED_OUT.to_owned()),
        Ok(Ok(response)) => Ok(response),
        Ok(Err(e)) => Err(describe(&e)),
    }
}

const TIMED_OUT: &str = "The Kaarrot daemon accepted the connection but did not respond in time; it may be stuck. Ask the user to check on Kaarrot (restarting it from the app, or `kaarrot restart daemon`).";

const NOT_RUNNING: &str = "The Kaarrot daemon is not running. Ask the user to start Kaarrot (open the Kaarrot app, or run `kaarrotd`), then retry.";

const CLOSED: &str = "The Kaarrot daemon closed the connection without answering: it may have crashed, or the response may have exceeded Kaarrot's 16 MiB IPC limit. If this was list_dumps, retry with a recent since_id to fetch a smaller page.";

fn describe(error: &ClientError) -> String {
    match error {
        ClientError::ConnectionClosed(_)
        | ClientError::Ipc(
            kaarrot_ipc::base::IpcError::Io { .. } | kaarrot_ipc::base::IpcError::UnexpectedEof { .. },
        ) => CLOSED.to_owned(),
        e if e.is_daemon_down() => NOT_RUNNING.to_owned(),
        e => format!("Kaarrot's daemon could not carry out the request: {e}"),
    }
}

pub async fn run_loop<R, W, F, Fut>(
    mut reader: R,
    mut writer: W,
    mut server: Server,
    mut exchange: F,
) -> ExitCode
where
    R: BufRead,
    W: Write,
    F: FnMut(Request, Duration) -> Fut,
    Fut: Future<Output = Result<Response, String>>,
{
    loop {
        let line = match read_line(&mut reader) {
            Ok(Input::Eof) => break,
            Err(error) => {
                eprintln!("kaarrot mcp: reading stdin failed: {error}");
                return ExitCode::FAILURE;
            }
            Ok(Input::TooLong) => {
                if write_line(
                    &mut writer,
                    &kaarrot_mcp::parse_error_reply("message exceeds the maximum line length"),
                )
                .is_err()
                {
                    break;
                }
                continue;
            }
            Ok(Input::Line(line)) => line,
        };

        let outgoing = server.handle_line(&line);
        let reply = match outgoing {
            Outgoing::None => continue,
            Outgoing::Reply(reply) => reply,
            Outgoing::CallDaemon(call) => {
                let result = call_daemon(&mut exchange, &call).await;
                call.complete(result)
            }
            Outgoing::PolicyBlocked(call) => {
                if let Some(fresh) = repoll(&mut exchange).await {
                    server.set_availability(fresh);
                }
                if server.availability() == Availability::Enabled {
                    let result = call_daemon(&mut exchange, &call).await;
                    call.complete(result)
                } else {
                    server.gate_reply(&call)
                }
            }
        };

        if write_line(&mut writer, &reply).is_err() {
            break;
        }
    }
    ExitCode::SUCCESS
}

async fn call_daemon<F, Fut>(
    exchange: &mut F,
    call: &kaarrot_mcp::PendingCall,
) -> Result<kaarrot_mcp::wire::Response, String>
where
    F: FnMut(Request, Duration) -> Fut,
    Fut: Future<Output = Result<Response, String>>,
{
    let request: Request = bridge(&call.request)
        .map_err(|e| format!("Kaarrot could not encode the {} request: {e}", call.tool()))?;
    let response = exchange(request, TOOL_EXCHANGE_TIMEOUT).await?;
    bridge(&response)
        .map_err(|e| format!("Kaarrot could not decode the {} answer: {e}", call.tool()))
}

fn bridge<T: serde::Serialize, U: serde::de::DeserializeOwned>(
    value: &T,
) -> Result<U, serde_json::Error> {
    serde_json::from_value(serde_json::to_value(value)?)
}

async fn repoll<F, Fut>(exchange: &mut F) -> Option<Availability>
where
    F: FnMut(Request, Duration) -> Fut,
    Fut: Future<Output = Result<Response, String>>,
{
    match availability_from(exchange(Request::Status, PROBE_TIMEOUT).await) {
        Availability::Unknown => None,
        known => Some(known),
    }
}

enum Input {
    Line(String),
    TooLong,
    Eof,
}

fn read_line<R: BufRead>(reader: &mut R) -> std::io::Result<Input> {
    let mut buf = Vec::new();
    let mut limited = std::io::Read::take(&mut *reader, MAX_LINE_BYTES as u64 + 1);
    let read = limited.read_until(b'\n', &mut buf)?;
    if read == 0 {
        return Ok(Input::Eof);
    }
    if read > MAX_LINE_BYTES && !buf.ends_with(b"\n") {
        discard_to_newline(reader)?;
        return Ok(Input::TooLong);
    }
    Ok(Input::Line(String::from_utf8_lossy(&buf).into_owned()))
}

fn discard_to_newline<R: BufRead>(reader: &mut R) -> std::io::Result<()> {
    loop {
        let (consumed, done) = {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                return Ok(());
            }
            match available.iter().position(|b| *b == b'\n') {
                Some(at) => (at + 1, true),
                None => (available.len(), false),
            }
        };
        reader.consume(consumed);
        if done {
            return Ok(());
        }
    }
}

fn write_line<W: Write>(writer: &mut W, line: &str) -> std::io::Result<()> {
    writeln!(writer, "{line}")?;
    writer.flush()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use serde_json::{json, Value};
    use kaarrot_ipc::base::StatusReport;

    use super::*;

    #[derive(Default)]
    struct FakeDaemon {
        calls: Rc<RefCell<Vec<(Request, Duration)>>>,
        status_enabled: Rc<RefCell<Vec<bool>>>,
    }

    impl FakeDaemon {
        fn exchanger(
            &self,
        ) -> impl FnMut(Request, Duration) -> std::future::Ready<Result<Response, String>> + '_
        {
            let calls = Rc::clone(&self.calls);
            let status = Rc::clone(&self.status_enabled);
            move |request, timeout| {
                calls.borrow_mut().push((request.clone(), timeout));
                let response = match request {
                    Request::Status => {
                        let mut queue = status.borrow_mut();
                        if queue.is_empty() {
                            return std::future::ready(Err("daemon down".to_owned()));
                        }
                        let enabled = queue.remove(0);
                        Ok(Response::Status {
                            report: Box::new(report_with(enabled)),
                        })
                    }
                    Request::ListSites => Ok(Response::Sites { sites: vec![] }),
                    _ => Ok(Response::Ok),
                };
                std::future::ready(response)
            }
        }

        fn requests(&self) -> Vec<Request> {
            self.calls.borrow().iter().map(|(r, _)| r.clone()).collect()
        }

        fn deadlines(&self) -> Vec<(Request, Duration)> {
            self.calls.borrow().clone()
        }

        fn status_probes(&self) -> usize {
            self.calls
                .borrow()
                .iter()
                .filter(|(r, _)| matches!(r, Request::Status))
                .count()
        }
    }

    fn report_with(mcp_enabled: bool) -> StatusReport {
        StatusReport {
            daemon_pid: 1,
            uptime_secs: 1,
            daemon_rss_bytes: None,
            tld: "test".into(),
            http: kaarrot_ipc::base::PortStatus {
                requested: 80,
                bound: 80,
                fell_back: false,
            },
            https: kaarrot_ipc::base::PortStatus {
                requested: 443,
                bound: 443,
                fell_back: false,
            },
            dns_addr: "127.0.0.1:1053".parse().unwrap(),
            ca: kaarrot_ipc::base::CaStatus {
                path: std::path::PathBuf::from("/x"),
                fingerprint: "ab".repeat(32),
                trusted_system: Some(true),
                php_trusts_ca: None,
                browser_trust: None,
            },
            resolver_installed: Some(true),
            port_redirect: None,
            foreign_web_listener: None,
            resolver_backup: None,
            default_php: kaarrot_core::domain::PhpVersion::new(8, 4),
            php: vec![],
            sites: kaarrot_ipc::base::SiteCounts::default(),
            load_avg: None,
            daemon_version: "2.0.3".into(),
            services: vec![],
            mail: None,
            web_unbound: None,
            dns_unbound: None,
            boot_id: None,
            shared_sites: 0,
            symlink_protection: true,
            shadows: vec![],
            mcp_enabled,
            lan_enabled: false,
            lan_ip: None,
            lan_setup_bound: None,
            port_redirect_targets: None,
            lan_redirect_targets: None,
        }
    }

    fn initialize() -> String {
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": kaarrot_mcp::LATEST_PROTOCOL_VERSION, "capabilities": {} },
        })
        .to_string()
    }

    fn call(id: i64, tool: &str) -> String {
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": tool, "arguments": {} },
        })
        .to_string()
    }

    async fn session(
        availability: Availability,
        input: &[String],
        fake: &FakeDaemon,
    ) -> Vec<Value> {
        let stdin = format!("{}\n", input.join("\n"));
        let mut stdout: Vec<u8> = Vec::new();
        let _code = run_loop(
            std::io::Cursor::new(stdin.into_bytes()),
            &mut stdout,
            Server::new(availability, "9.9.9"),
            fake.exchanger(),
        )
        .await;
        String::from_utf8(stdout)
            .expect("stdout is UTF-8")
            .lines()
            .map(|l| serde_json::from_str(l).expect("each stdout line is one JSON message"))
            .collect()
    }

    fn text_of(reply: &Value) -> &str {
        reply
            .pointer("/result/content/0/text")
            .and_then(Value::as_str)
            .expect("text content")
    }

    #[tokio::test]
    async fn happy_path_session_answers_each_request_in_order() {
        let fake = FakeDaemon::default();
        let out = session(
            Availability::Enabled,
            &[
                initialize(),
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
                json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }).to_string(),
                call(3, "list_sites"),
            ],
            &fake,
        )
        .await;

        assert_eq!(out.len(), 3, "the notification is not answered");
        assert_eq!(out[0]["id"], json!(1));
        assert!(out[0].pointer("/result/serverInfo").is_some());
        assert_eq!(out[1]["id"], json!(2));
        assert!(out[1].pointer("/result/tools").is_some());
        assert_eq!(out[2]["id"], json!(3));
        assert_eq!(out[2].pointer("/result/isError"), Some(&json!(false)));
        assert_eq!(
            fake.requests(),
            vec![Request::ListSites],
            "only the tool call reaches the daemon"
        );
    }

    #[tokio::test]
    async fn an_enabled_session_never_repolls_the_gate() {
        let fake = FakeDaemon::default();
        *fake.status_enabled.borrow_mut() = vec![false, false];
        let out = session(
            Availability::Enabled,
            &[initialize(), call(2, "list_sites"), call(3, "list_sites")],
            &fake,
        )
        .await;

        assert_eq!(out.len(), 3);
        assert_eq!(fake.status_probes(), 0, "no Status probe was sent");
        assert_eq!(
            fake.requests(),
            vec![Request::ListSites, Request::ListSites]
        );
    }

    #[tokio::test]
    async fn pings_and_notifications_never_touch_the_daemon() {
        let fake = FakeDaemon::default();
        let out = session(
            Availability::Disabled,
            &[
                initialize(),
                json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }).to_string(),
                json!({ "jsonrpc": "2.0", "method": "notifications/cancelled" }).to_string(),
            ],
            &fake,
        )
        .await;

        assert_eq!(
            out.len(),
            2,
            "initialize and ping answered, notification not"
        );
        assert_eq!(out[1]["result"], json!({}));
        assert!(
            fake.requests().is_empty(),
            "a gated session still does not poll for a ping: {:?}",
            fake.requests()
        );
    }

    #[tokio::test]
    async fn enabling_mid_session_lets_the_blocked_call_through() {
        let fake = FakeDaemon::default();
        *fake.status_enabled.borrow_mut() = vec![true];
        let out = session(
            Availability::Disabled,
            &[initialize(), call(2, "list_sites")],
            &fake,
        )
        .await;

        assert_eq!(out[1].pointer("/result/isError"), Some(&json!(false)));
        assert_eq!(
            fake.requests(),
            vec![Request::Status, Request::ListSites],
            "the re-poll runs first, then the call it unblocked"
        );
    }

    #[tokio::test]
    async fn a_still_disabled_call_gets_guidance_and_reaches_no_tool() {
        let fake = FakeDaemon::default();
        *fake.status_enabled.borrow_mut() = vec![false];
        let out = session(
            Availability::Disabled,
            &[initialize(), call(2, "list_sites")],
            &fake,
        )
        .await;

        assert_eq!(out[1]["id"], json!(2));
        assert_eq!(out[1].pointer("/result/isError"), Some(&json!(true)));
        assert!(
            text_of(&out[1]).contains("disabled"),
            "{}",
            text_of(&out[1])
        );
        assert_eq!(
            fake.requests(),
            vec![Request::Status],
            "the tool itself never ran"
        );
    }

    #[tokio::test]
    async fn an_unknown_session_that_finds_the_toggle_off_stops_blaming_the_daemon() {
        let fake = FakeDaemon::default();
        *fake.status_enabled.borrow_mut() = vec![false];
        let out = session(
            Availability::Unknown,
            &[initialize(), call(2, "list_sites")],
            &fake,
        )
        .await;

        let text = text_of(&out[1]);
        assert!(text.contains("disabled"), "{text}");
        assert!(!text.contains("could not be reached"), "{text}");
    }

    #[tokio::test]
    async fn a_failed_repoll_leaves_the_session_unknown_and_says_so() {
        let fake = FakeDaemon::default();
        let out = session(
            Availability::Unknown,
            &[initialize(), call(2, "list_sites")],
            &fake,
        )
        .await;

        assert_eq!(out[1]["id"], json!(2), "one reply, with the call's id");
        assert_eq!(out[1].pointer("/result/isError"), Some(&json!(true)));
        assert!(text_of(&out[1]).contains("could not be reached"));
        assert_eq!(fake.requests(), vec![Request::Status]);
    }

    #[tokio::test]
    async fn a_failing_tool_exchange_renders_as_a_failed_tool_result() {
        let mut stdout: Vec<u8> = Vec::new();
        let stdin = format!("{}\n{}\n", initialize(), call(2, "list_sites"));
        let _ = run_loop(
            std::io::Cursor::new(stdin.into_bytes()),
            &mut stdout,
            Server::new(Availability::Enabled, "9.9.9"),
            |_request, _timeout| std::future::ready(Err(NOT_RUNNING.to_owned())),
        )
        .await;

        let out: Vec<Value> = String::from_utf8(stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(out[1].pointer("/result/isError"), Some(&json!(true)));
        assert_eq!(text_of(&out[1]), NOT_RUNNING);
    }

    #[tokio::test]
    async fn malformed_and_oversized_input_keep_the_session_alive() {
        let fake = FakeDaemon::default();
        let long = "x".repeat(MAX_LINE_BYTES + 10);
        let out = session(
            Availability::Enabled,
            &[
                initialize(),
                "{not json".to_owned(),
                long,
                call(4, "list_sites"),
            ],
            &fake,
        )
        .await;

        assert_eq!(out.len(), 4, "every bad line is answered, none is fatal");
        assert_eq!(out[1].pointer("/error/code"), Some(&json!(-32700)));
        assert_eq!(out[2].pointer("/error/code"), Some(&json!(-32700)));
        assert!(
            out[2].pointer("/error/message").is_some_and(|m| m
                .as_str()
                .is_some_and(|s| s.contains("maximum line length"))),
            "the oversized line is named as such: {:?}",
            out[2]
        );
        assert_eq!(out[3]["id"], json!(4), "the session resynchronises");
    }

    #[tokio::test]
    async fn invalid_utf8_is_a_parse_error_not_a_torn_down_session() {
        let mut stdin: Vec<u8> = Vec::new();
        stdin.extend_from_slice(initialize().as_bytes());
        stdin.push(b'\n');
        stdin.extend_from_slice(&[0xff, 0xfe, b'\n']);
        stdin.extend_from_slice(call(3, "list_sites").as_bytes());
        stdin.push(b'\n');

        let fake = FakeDaemon::default();
        let mut stdout: Vec<u8> = Vec::new();
        let _ = run_loop(
            std::io::Cursor::new(stdin),
            &mut stdout,
            Server::new(Availability::Enabled, "9.9.9"),
            fake.exchanger(),
        )
        .await;

        let out: Vec<Value> = String::from_utf8(stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(out.len(), 3);
        assert_eq!(out[1].pointer("/error/code"), Some(&json!(-32700)));
        assert_eq!(out[2]["id"], json!(3));
    }

    #[tokio::test]
    async fn tool_calls_and_gate_repolls_get_different_deadlines() {
        let fake = FakeDaemon::default();
        *fake.status_enabled.borrow_mut() = vec![true];
        let _ = session(
            Availability::Disabled,
            &[initialize(), call(2, "list_sites")],
            &fake,
        )
        .await;

        assert_eq!(
            fake.deadlines(),
            vec![
                (Request::Status, PROBE_TIMEOUT),
                (Request::ListSites, TOOL_EXCHANGE_TIMEOUT),
            ]
        );
        assert!(
            PROBE_TIMEOUT < TOOL_EXCHANGE_TIMEOUT,
            "a re-poll must not be given longer than the call it is gating"
        );
    }

    #[test]
    fn availability_is_only_known_from_a_real_status_answer() {
        assert_eq!(
            availability_from(Ok(Response::Status {
                report: Box::new(report_with(true))
            })),
            Availability::Enabled
        );
        assert_eq!(
            availability_from(Ok(Response::Status {
                report: Box::new(report_with(false))
            })),
            Availability::Disabled
        );
        assert_eq!(
            availability_from(Err(NOT_RUNNING.to_owned())),
            Availability::Unknown,
            "an unreachable daemon is not a disabled toggle"
        );
        assert_eq!(
            availability_from(Err(TIMED_OUT.to_owned())),
            Availability::Unknown
        );
        assert_eq!(
            availability_from(Ok(Response::Ok)),
            Availability::Unknown,
            "an answer that is not a status tells us nothing about the gate"
        );
    }

    #[tokio::test]
    async fn resync_works_on_a_chunked_reader() {
        let fake = FakeDaemon::default();
        let long = "x".repeat(MAX_LINE_BYTES + 4096);
        let stdin = format!("{}\n{}\n{}\n", initialize(), long, call(3, "list_sites"));
        let mut stdout: Vec<u8> = Vec::new();
        let _ = run_loop(
            std::io::BufReader::with_capacity(64, std::io::Cursor::new(stdin.into_bytes())),
            &mut stdout,
            Server::new(Availability::Enabled, "9.9.9"),
            fake.exchanger(),
        )
        .await;

        let out: Vec<Value> = String::from_utf8(stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(out.len(), 3);
        assert_eq!(out[1].pointer("/error/code"), Some(&json!(-32700)));
        assert_eq!(
            out[2]["id"],
            json!(3),
            "the message after an oversized one must still be answered"
        );
    }

    fn call_of_length(target: usize) -> String {
        let line = |id: &str| {
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "job_status", "arguments": { "job_id": id } },
            })
            .to_string()
        };
        let overhead = line("").len();
        let padded = line(&"j".repeat(target - overhead));
        assert_eq!(padded.len(), target, "fixture is the length it claims");
        padded
    }

    #[tokio::test]
    async fn the_line_cap_is_inclusive() {
        for (length, expect_ok) in [(MAX_LINE_BYTES, true), (MAX_LINE_BYTES + 1, false)] {
            let fake = FakeDaemon::default();
            let out = session(
                Availability::Enabled,
                &[initialize(), call_of_length(length)],
                &fake,
            )
            .await;
            let rejected = out[1]
                .pointer("/error/message")
                .and_then(Value::as_str)
                .is_some_and(|m| m.contains("maximum line length"));
            assert_eq!(
                !rejected, expect_ok,
                "a {length}-byte line (cap is {MAX_LINE_BYTES})"
            );
        }
    }

    #[test]
    fn transport_failures_get_distinct_agent_facing_text() {
        assert_eq!(
            describe(&ClientError::DaemonUnreachable("refused".into())),
            NOT_RUNNING
        );
        assert_eq!(
            describe(&ClientError::ConnectionClosed("closed".into())),
            CLOSED,
            "a dropped connection is not the same as a daemon that never answered"
        );
        assert_eq!(
            describe(&ClientError::Ipc(kaarrot_ipc::base::IpcError::UnexpectedEof {
                bytes: 2
            })),
            CLOSED
        );
        assert_eq!(
            describe(&ClientError::Ipc(kaarrot_ipc::base::IpcError::Io {
                kind: std::io::ErrorKind::BrokenPipe
            })),
            CLOSED
        );
        let other = describe(&ClientError::Usage("bad".into()));
        assert!(
            other.contains("bad"),
            "the catch-all keeps the detail: {other}"
        );
        assert_ne!(other, NOT_RUNNING);
        assert_ne!(other, CLOSED);
    }

    #[test]
    fn the_closed_text_covers_both_causes_a_client_cannot_distinguish() {
        assert!(CLOSED.contains("crashed"));
        assert!(CLOSED.contains("16 MiB"), "names the frame limit");
        assert!(
            CLOSED.contains("since_id"),
            "tells list_dumps how to recover"
        );
    }
}
