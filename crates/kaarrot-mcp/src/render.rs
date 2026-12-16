use serde::Serialize;
use serde_json::{json, Value};
use crate::wire::{ErrorCode, Response, ServiceRunState, StatusReport};

pub(crate) fn render(tool: &str, response: &Response) -> Value {
    match response {
        Response::Error { code, message } => render_error(tool, *code, message),
        Response::JobStarted { job_id } => text_result(&encode(&json!({
            "job_id": job_id,
            "hint": "Work started in the background. Poll the job_status tool with this job_id, \
                     passing the next_cursor from each poll, until state is succeeded, failed, or \
                     cancelled.",
        }))),
        Response::Status { report } => text_result(&encode(&trim_status(report))),
        other => text_result(&encode(&to_value(other))),
    }
}

pub(crate) fn tool_error(text: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": true,
    })
}

fn text_result(text: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false,
    })
}

fn render_error(tool: &str, code: ErrorCode, message: &str) -> Value {
    if tool == "job_status" && code == ErrorCode::NotFound {
        return tool_error(&format!(
            "{message}. Jobs are held in memory, so this one has either already been pruned or was \
             lost when the daemon restarted. Check the outcome directly instead, e.g. with \
             list_sites or list_php."
        ));
    }
    let code = to_value(&code);
    let code = code.as_str().unwrap_or("error");
    tool_error(&format!("{message} (daemon error: {code})"))
}

fn trim_status(report: &StatusReport) -> Value {
    let php: Vec<Value> = report
        .php
        .iter()
        .map(|p| {
            json!({
                "version": p.version.to_string(),
                "state": to_value(&p.state),
                "installed_patch": p.installed_patch,
                "update_available": p.update_available,
            })
        })
        .collect();
    let services: Vec<Value> = report
        .services
        .iter()
        .map(|s| {
            json!({
                "id": s.service,
                "running": s.state == ServiceRunState::Running,
                "port": s.port,
            })
        })
        .collect();
    json!({
        "daemon_version": report.daemon_version,
        "uptime_secs": report.uptime_secs,
        "tld": report.tld,
        "http": port_status(report.http),
        "https": port_status(report.https),
        "dns_addr": report.dns_addr.to_string(),
        "resolver_installed": report.resolver_installed,
        "ca_trusted_system": report.ca.trusted_system,
        "default_php": report.default_php.to_string(),
        "php": php,
        "sites": {
            "parked": report.sites.parked,
            "linked": report.sites.linked,
            "secured": report.sites.secured,
        },
        "services": services,
        "mail": report.mail.as_ref().map(|m| json!({
            "enabled": m.enabled,
            "listening": m.listening,
            "port": m.port,
            "unread": m.unread,
        })),
        "symlink_protection": report.symlink_protection,
        "mcp_enabled": report.mcp_enabled,
        "web_unbound": report.web_unbound.as_ref().map(|w| json!({
            "http": w.http,
            "https": w.https,
        })),
        "dns_unbound": report.dns_unbound,
        "shadows": to_value(&report.shadows),
    })
}

fn port_status(port: crate::wire::PortStatus) -> Value {
    json!({
        "requested": port.requested,
        "bound": port.bound,
        "fell_back": port.fell_back,
    })
}

fn to_value<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn encode(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned())
}
