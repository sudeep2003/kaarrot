use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::watch;
use kaarrot_config::{Config, ServiceInstance};
use kaarrot_core::domain::service_directives;
use kaarrot_ipc::base::{
    AddableServiceType, ErrorCode, Request, Response, ServiceAvailability, ServiceRunState,
    ServiceStatus,
};
use kaarrot_platform::{ActivePortBinder, PlatformDirs, PortBinder};
use kaarrot_services::base::{
    available_versions, candidate_ports, current_os_arch, listing_url, version as svc_version,
    Multiplicity, ServiceDefinition, ServiceError, ServiceManager, ServiceProbes, ServiceRegistry,
    ServiceRunState as MgrRunState, ServiceVersion,
};
use kaarrot_services::supervise::{Downloader, SystemClock, TokioProcessSpawner};

use crate::base::service_install;
use crate::base::state::DaemonState;

pub type DaemonServiceManager = ServiceManager<TokioProcessSpawner, SystemClock, ServiceProbes>;

#[must_use]
pub fn new_manager(dirs: kaarrot_platform::PlatformDirs) -> DaemonServiceManager {
    ServiceManager::new(
        TokioProcessSpawner,
        SystemClock,
        ServiceProbes::new(),
        dirs,
        kaarrot_platform::ActivePortBinder::new(),
    )
}

fn registry() -> ServiceRegistry {
    ServiceRegistry::builtin()
}

fn parse_wire_id(id: &str) -> (String, Option<String>) {
    match id.split_once(':') {
        Some((ty, site)) => (ty.to_owned(), Some(site.to_owned())),
        None => (id.to_owned(), None),
    }
}

fn wire_id(type_id: &str, site: Option<&str>) -> String {
    match site {
        Some(s) => format!("{type_id}:{s}"),
        None => type_id.to_owned(),
    }
}

fn valid_site_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn valid_instance_id(wire_id: &str) -> bool {
    let (type_id, site) = parse_wire_id(wire_id);
    registry().get(&type_id).is_some() && site.as_deref().is_none_or(valid_site_label)
}

pub async fn list_services(state: &DaemonState) -> Response {
    Response::Services {
        services: service_statuses(state).await,
    }
}

pub async fn available_services(state: &DaemonState, dl: &dyn Downloader) -> Response {
    let (os, arch) = match current_os_arch() {
        Ok(p) => p,
        Err(e) => return service_error_response(&e),
    };
    let listing = match dl.download(&listing_url()).await {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => {
            return Response::Error {
                code: ErrorCode::Internal,
                message: format!("couldn't reach the services distribution: {e}"),
            }
        }
    };
    let reg = registry();
    let services = reg
        .iter()
        .filter(|d| d.requires_version())
        .map(|d| ServiceAvailability {
            service: d.id().to_string(),
            available: available_versions(&listing, d.id(), os, arch)
                .iter()
                .map(ToString::to_string)
                .collect(),
            installed: installed_versions(d.id(), &state.dirs)
                .iter()
                .map(ToString::to_string)
                .collect(),
        })
        .collect();
    Response::AvailableServices { services }
}

pub async fn addable_service_types(state: &DaemonState, dl: &dyn Downloader) -> Response {
    let listing = match current_os_arch() {
        Ok(_) => dl
            .download(&listing_url())
            .await
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default(),
        Err(_) => String::new(),
    };
    let (os, arch) =
        current_os_arch().unwrap_or((kaarrot_services::base::Os::Linux, kaarrot_services::base::Arch::X86_64));

    let reserved = {
        let cfg = state.config.lock().await;
        reserved_ports(&cfg)
    };

    let reg = registry();
    let types = reg
        .iter()
        .map(|d| {
            let available_versions: Vec<String> = if d.requires_version() {
                available_versions(&listing, d.id(), os, arch)
                    .iter()
                    .map(ToString::to_string)
                    .collect()
            } else {
                Vec::new()
            };
            let already_installed = matches!(d.multiplicity(), Multiplicity::Single)
                && !installed_versions(d.id(), &state.dirs).is_empty();
            let suggested_port =
                pick_free_port(d.default_port(), &reserved).unwrap_or(d.default_port());
            AddableServiceType {
                type_id: d.id().to_string(),
                display_name: d.display_name().to_string(),
                multiplicity: match d.multiplicity() {
                    Multiplicity::Single => "single".to_string(),
                    Multiplicity::PerSite => "per_site".to_string(),
                },
                requires_site: d.requires_site(),
                requires_version: d.requires_version(),
                already_installed,
                available_versions,
                default_port: d.default_port(),
                suggested_port,
            }
        })
        .collect();
    Response::AddableServices { types }
}

pub async fn install_service(
    service_id: &str,
    version: &str,
    state: &DaemonState,
    dl: &dyn Downloader,
) -> Response {
    let reg = registry();
    let Some(def) = reg.get(service_id) else {
        return unknown_service(service_id);
    };
    if !def.requires_version() {
        return service_type_mismatch(service_id, "is not installed by version");
    }
    let version: ServiceVersion = match version.parse() {
        Ok(v) => v,
        Err(e) => return service_error_response(&e),
    };
    if let Err(e) =
        service_install::install(def.id(), def.server_binary(), &version, &state.dirs, dl).await
    {
        return service_error_response(&e);
    }

    let (port, overrides) = {
        let cfg = state.config.lock().await;
        let inst = cfg.services.instances.get(def.id());
        (
            inst.and_then(|i| i.port).unwrap_or(def.default_port()),
            inst.map(|i| i.overrides.clone()).unwrap_or_default(),
        )
    };
    match ensure_and_persist(
        state,
        &def,
        def.id(),
        Some(version),
        port,
        None,
        None,
        overrides,
    )
    .await
    {
        Ok(()) => Response::Ok,
        Err(resp) => resp,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn ensure_and_persist(
    state: &DaemonState,
    def: &Arc<dyn ServiceDefinition>,
    wire: &str,
    version: Option<ServiceVersion>,
    port: u16,
    program_override: Option<PathBuf>,
    cwd: Option<PathBuf>,
    overrides: BTreeMap<String, String>,
) -> Result<(), Response> {
    {
        let mut mgr = state.service_manager.lock().await;
        mgr.ensure(
            Arc::clone(def),
            wire,
            version.clone(),
            port,
            program_override,
            cwd,
            overrides,
        )
        .await
        .map_err(|e| start_failure_response(def, wire, &e, &state.dirs))?;
    }
    let (type_id, site) = parse_wire_id(wire);
    let vstr = version.as_ref().map(ToString::to_string);
    persist_instance(state, wire, |inst| {
        inst.version = vstr;
        inst.port = Some(port);
        inst.site = site;
        let _ = &type_id;
    })
    .await
    .map(|_| ())
}

pub async fn change_service_version(
    service_id: &str,
    version: &str,
    state: &DaemonState,
    dl: &dyn Downloader,
) -> Response {
    let reg = registry();
    let Some(def) = reg.get(service_id) else {
        return unknown_service(service_id);
    };
    if !def.requires_version() {
        return service_type_mismatch(service_id, "has no versions to change");
    }
    let new_version: ServiceVersion = match version.parse() {
        Ok(v) => v,
        Err(e) => return service_error_response(&e),
    };

    let superseded: Vec<ServiceVersion> = installed_versions(def.id(), &state.dirs)
        .into_iter()
        .filter(|v| v != &new_version)
        .collect();

    if let Err(e) =
        service_install::install(def.id(), def.server_binary(), &new_version, &state.dirs, dl).await
    {
        return service_error_response(&e);
    }

    let (port, overrides) = {
        let cfg = state.config.lock().await;
        let inst = cfg.services.instances.get(def.id());
        (
            inst.and_then(|i| i.port).unwrap_or(def.default_port()),
            inst.map(|i| i.overrides.clone()).unwrap_or_default(),
        )
    };
    let outcome = {
        let mut mgr = state.service_manager.lock().await;
        mgr.restart(
            Arc::clone(&def),
            def.id(),
            Some(new_version.clone()),
            port,
            None,
            None,
            overrides,
        )
        .await
    };
    if let Err(e) = outcome {
        return start_failure_response(&def, def.id(), &e, &state.dirs);
    }

    if let Err(resp) = persist_instance(state, def.id(), |inst| {
        inst.version = Some(new_version.to_string());
        inst.port = Some(port);
    })
    .await
    {
        return resp;
    }
    for old in superseded {
        if let Err(e) = service_install::uninstall(
            def.id(),
            def.server_binary(),
            def.datadir_scope(),
            &old,
            &state.dirs,
            false,
        ) {
            tracing::warn!(service = def.id(), version = %old, error = %e,
                "couldn't remove superseded service version");
        }
    }
    Response::Ok
}

pub async fn uninstall_service(
    service_id: &str,
    version: &str,
    purge: bool,
    state: &DaemonState,
) -> Response {
    let reg = registry();
    let Some(def) = reg.get(service_id) else {
        return unknown_service(service_id);
    };
    let version: ServiceVersion = match version.parse() {
        Ok(v) => v,
        Err(e) => return service_error_response(&e),
    };
    let _ = state.service_manager.lock().await.stop(def.id()).await;
    match service_install::uninstall(
        def.id(),
        def.server_binary(),
        def.datadir_scope(),
        &version,
        &state.dirs,
        purge,
    ) {
        Ok(retained) => {
            if let Some(path) = retained {
                tracing::info!(service = def.id(), datadir = %path.display(),
                    "uninstalled service; datadir retained (use --purge to delete)");
            }
            Response::Ok
        }
        Err(e) => service_error_response(&e),
    }
}

#[allow(clippy::too_many_lines)]
pub async fn add_service(
    type_id: &str,
    site: Option<&str>,
    port: Option<u16>,
    version: Option<&str>,
    autostart: Option<bool>,
    state: &DaemonState,
    dl: &dyn Downloader,
) -> Response {
    let reg = registry();
    let Some(def) = reg.get(type_id) else {
        return unknown_service_type(type_id);
    };
    let autostart = autostart.unwrap_or(def.default_autostart());

    let (site_name, program_override, cwd) = if def.requires_site() {
        let Some(site_name) = site else {
            return err(
                ErrorCode::SiteNotFound,
                "this service requires a linked site",
            );
        };
        let (doc_root, php) = {
            let router = state.router.read().await;
            match router.get(site_name) {
                Some(s) => (s.document_root().to_path_buf(), s.php()),
                None => {
                    return err(
                        ErrorCode::SiteNotFound,
                        &format!("unknown site {site_name:?}"),
                    )
                }
            }
        };
        if !crate::base::laravel_detect::is_laravel(&doc_root) {
            return err(
                ErrorCode::SiteNotLaravel,
                &format!("site {site_name:?} is not a Laravel app (no artisan file)"),
            );
        }
        let php_cli = crate::base::php_install::cli_binary_path(&state.dirs, php);
        (Some(site_name.to_owned()), Some(php_cli), Some(doc_root))
    } else {
        (None, None, None)
    };

    let wire = wire_id(def.id(), site_name.as_deref());

    {
        let cfg = state.config.lock().await;
        let exists = cfg.services.instances.contains_key(&wire)
            || (matches!(def.multiplicity(), Multiplicity::Single)
                && !installed_versions(def.id(), &state.dirs).is_empty());
        if exists {
            return err(
                ErrorCode::InstanceAlreadyExists,
                &format!("{wire} already exists"),
            );
        }
    }

    let reserved = {
        let cfg = state.config.lock().await;
        reserved_ports(&cfg)
    };
    let chosen_port = match port {
        Some(p) => {
            if reserved.contains(&p) {
                return err(
                    ErrorCode::PortReserved,
                    &format!("port {p} is already reserved"),
                );
            }
            p
        }
        None => match pick_free_port(def.default_port(), &reserved) {
            Some(p) => p,
            None => return err(ErrorCode::Internal, "no free port available"),
        },
    };

    let version_obj = if def.requires_version() {
        let vstr = version.unwrap_or_default();
        let v: ServiceVersion = match vstr.parse() {
            Ok(v) => v,
            Err(e) => return service_error_response(&e),
        };
        if let Err(e) =
            service_install::install(def.id(), def.server_binary(), &v, &state.dirs, dl).await
        {
            return service_error_response(&e);
        }
        Some(v)
    } else {
        None
    };

    if let Err(resp) = persist_instance(state, &wire, |inst| {
        inst.version = version_obj.as_ref().map(ToString::to_string);
        inst.port = Some(chosen_port);
        inst.site.clone_from(&site_name);
        inst.enabled = autostart;
    })
    .await
    {
        return resp;
    }

    let outcome = ensure_and_persist(
        state,
        &def,
        &wire,
        version_obj,
        chosen_port,
        program_override,
        cwd,
        BTreeMap::new(),
    )
    .await;

    if let (Some(prefix), Some(site)) = (def.proxy_path(), site_name.as_deref()) {
        set_service_proxy(state, site, prefix, chosen_port).await;
    }

    match outcome {
        Ok(()) => Response::ServiceInstanceId { id: wire },
        Err(resp) => resp,
    }
}

pub async fn remove_service(service_id: &str, _purge: bool, state: &DaemonState) -> Response {
    {
        let mut mgr = state.service_manager.lock().await;
        let _ = mgr.stop(service_id).await;
    }
    let resp = {
        let mut cfg = state.config.lock().await;
        cfg.services.instances.remove(service_id);
        save_cfg(&cfg, state)
    };
    let (type_id, site) = parse_wire_id(service_id);
    if let (Some(def), Some(site)) = (registry().get(&type_id), site) {
        if let Some(prefix) = def.proxy_path() {
            clear_service_proxy(state, &site, prefix).await;
        }
    }
    resp
}

pub async fn set_service_autostart(
    service_id: &str,
    enabled: bool,
    state: &DaemonState,
) -> Response {
    persist_instance(state, service_id, |inst| inst.enabled = enabled)
        .await
        .unwrap_or_else(|resp| resp)
}

pub async fn set_service_site(service_id: &str, new_site: &str, state: &DaemonState) -> Response {
    let (type_id, old_site) = parse_wire_id(service_id);
    let reg = registry();
    let Some(def) = reg.get(&type_id) else {
        return unknown_service_type(&type_id);
    };
    if old_site.is_none() || !def.requires_site() {
        return service_type_mismatch(service_id, "is not a per-site service");
    }
    let doc_root = {
        let router = state.router.read().await;
        match router.get(new_site) {
            Some(s) => s.document_root().to_path_buf(),
            None => {
                return err(
                    ErrorCode::SiteNotFound,
                    &format!("unknown site {new_site:?}"),
                )
            }
        }
    };
    if !crate::base::laravel_detect::is_laravel(&doc_root) {
        return err(
            ErrorCode::SiteNotLaravel,
            &format!("site {new_site:?} is not a Laravel app"),
        );
    }
    let new_wire = wire_id(&type_id, Some(new_site));
    {
        let cfg = state.config.lock().await;
        if cfg.services.instances.contains_key(&new_wire) {
            return err(
                ErrorCode::InstanceAlreadyExists,
                &format!("{new_wire} already exists"),
            );
        }
    }
    {
        let mut mgr = state.service_manager.lock().await;
        let _ = mgr.stop(service_id).await;
    }
    {
        let mut cfg = state.config.lock().await;
        if let Some(mut inst) = cfg.services.instances.remove(service_id) {
            inst.site = Some(new_site.to_owned());
            cfg.services.instances.insert(new_wire.clone(), inst);
        }
        if let Response::Error { .. } = save_cfg(&cfg, state) {
            return err(ErrorCode::Internal, "persist config after re-link");
        }
    }
    if let Some(prefix) = def.proxy_path() {
        let port = {
            let cfg = state.config.lock().await;
            cfg.services
                .instances
                .get(&new_wire)
                .and_then(|i| i.port)
                .unwrap_or(def.default_port())
        };
        if let Some(old) = old_site.as_deref() {
            clear_service_proxy(state, old, prefix).await;
        }
        set_service_proxy(state, new_site, prefix, port).await;
    }
    Response::ServiceInstanceId { id: new_wire }
}

pub async fn start_service(service_id: &str, state: &DaemonState) -> Response {
    let (type_id, site) = parse_wire_id(service_id);
    let reg = registry();
    let Some(def) = reg.get(&type_id) else {
        return unknown_service(service_id);
    };

    if def.requires_site() {
        return start_per_site(&def, service_id, site.as_deref(), state).await;
    }

    let (configured_version, port, overrides) = {
        let cfg = state.config.lock().await;
        let inst = cfg.services.instances.get(service_id);
        (
            inst.and_then(|i| i.version.clone()),
            inst.and_then(|i| i.port).unwrap_or(def.default_port()),
            inst.map(|i| i.overrides.clone()).unwrap_or_default(),
        )
    };
    let version = match resolve_version(&def, configured_version.as_deref(), &state.dirs) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match ensure_and_persist(
        state,
        &def,
        service_id,
        Some(version),
        port,
        None,
        None,
        overrides,
    )
    .await
    {
        Ok(()) => Response::Ok,
        Err(resp) => resp,
    }
}

async fn start_per_site(
    def: &Arc<dyn ServiceDefinition>,
    wire: &str,
    site: Option<&str>,
    state: &DaemonState,
) -> Response {
    let Some(site_name) = site else {
        return err(
            ErrorCode::SiteNotFound,
            "per-site instance has no linked site",
        );
    };
    let (doc_root, php) = {
        let router = state.router.read().await;
        match router.get(site_name) {
            Some(s) => (s.document_root().to_path_buf(), s.php()),
            None => {
                return err(
                    ErrorCode::SiteNotFound,
                    &format!("unknown site {site_name:?}"),
                )
            }
        }
    };
    let port = {
        let cfg = state.config.lock().await;
        cfg.services
            .instances
            .get(wire)
            .and_then(|i| i.port)
            .unwrap_or(def.default_port())
    };
    let php_cli = crate::base::php_install::cli_binary_path(&state.dirs, php);
    match ensure_and_persist(
        state,
        def,
        wire,
        None,
        port,
        Some(php_cli),
        Some(doc_root),
        BTreeMap::new(),
    )
    .await
    {
        Ok(()) => Response::Ok,
        Err(resp) => resp,
    }
}

pub async fn stop_service(service_id: &str, state: &DaemonState) -> Response {
    let (type_id, _) = parse_wire_id(service_id);
    if registry().get(&type_id).is_none() {
        return unknown_service(service_id);
    }
    let mut mgr = state.service_manager.lock().await;
    match mgr.stop(service_id).await {
        Ok(()) => Response::Ok,
        Err(e) => service_error_response(&e),
    }
}

pub async fn restart_service(service_id: &str, state: &DaemonState) -> Response {
    let (type_id, site) = parse_wire_id(service_id);
    let reg = registry();
    let Some(def) = reg.get(&type_id) else {
        return unknown_service(service_id);
    };
    {
        let mut mgr = state.service_manager.lock().await;
        let _ = mgr.stop(service_id).await;
    }
    if def.requires_site() {
        return start_per_site(&def, service_id, site.as_deref(), state).await;
    }
    let (configured_version, port, overrides) = {
        let cfg = state.config.lock().await;
        let inst = cfg.services.instances.get(service_id);
        (
            inst.and_then(|i| i.version.clone()),
            inst.and_then(|i| i.port).unwrap_or(def.default_port()),
            inst.map(|i| i.overrides.clone()).unwrap_or_default(),
        )
    };
    let version = match resolve_version(&def, configured_version.as_deref(), &state.dirs) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let outcome = {
        let mut mgr = state.service_manager.lock().await;
        mgr.ensure(
            Arc::clone(&def),
            service_id,
            Some(version),
            port,
            None,
            None,
            overrides,
        )
        .await
    };
    match outcome {
        Ok(_) => Response::Ok,
        Err(e) => start_failure_response(&def, service_id, &e, &state.dirs),
    }
}

pub async fn set_service_port(service_id: &str, port: u16, state: &DaemonState) -> Response {
    let (type_id, site) = parse_wire_id(service_id);
    let Some(def) = registry().get(&type_id) else {
        return unknown_service(service_id);
    };
    {
        let cfg = state.config.lock().await;
        let own = cfg.services.instances.get(service_id).and_then(|i| i.port);
        let mut reserved = reserved_ports(&cfg);
        if let Some(p) = own {
            reserved.remove(&p);
        }
        if reserved.contains(&port) {
            return err(
                ErrorCode::PortInUse,
                &format!("port {port} is already in use"),
            );
        }
    }
    let resp = persist_instance(state, service_id, |inst| inst.port = Some(port))
        .await
        .unwrap_or_else(|resp| resp);
    if matches!(resp, Response::Ok) {
        if let (Some(prefix), Some(site)) = (def.proxy_path(), site.as_deref()) {
            set_service_proxy(state, site, prefix, port).await;
        }
    }
    resp
}

pub async fn set_service_overrides(
    service_id: &str,
    overrides: BTreeMap<String, String>,
    state: &DaemonState,
) -> Response {
    let (type_id, _) = parse_wire_id(service_id);
    let Some(def) = registry().get(&type_id) else {
        return unknown_service(service_id);
    };
    let Some(dialect) = def.override_capability() else {
        return no_override_support(&def);
    };
    for (key, value) in &overrides {
        if let Err(e) = service_directives::validate_name(key) {
            return err(ErrorCode::InvalidPath, &e.to_string());
        }
        if let Some(hint) = service_directives::reserved(dialect, key) {
            return err(
                ErrorCode::InvalidPath,
                &format!("{key} is managed by Kaarrot: {hint}"),
            );
        }
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if let Err(e) = service_directives::validate_value(dialect, value) {
            return err(ErrorCode::InvalidPath, &e.to_string());
        }
    }
    persist_instance(state, service_id, |inst| {
        for (key, value) in overrides {
            let value = value.trim();
            if value.is_empty() {
                inst.overrides.remove(&key);
            } else {
                inst.overrides.insert(key, value.to_owned());
            }
        }
    })
    .await
    .unwrap_or_else(|resp| resp)
}

pub async fn service_overrides(service_id: &str, state: &DaemonState) -> Response {
    let (type_id, _) = parse_wire_id(service_id);
    let Some(def) = registry().get(&type_id) else {
        return unknown_service(service_id);
    };
    if def.override_capability().is_none() {
        return no_override_support(&def);
    }
    let cfg = state.config.lock().await;
    Response::ServiceOverrides {
        overrides: cfg
            .services
            .instances
            .get(service_id)
            .map(|i| i.overrides.clone())
            .unwrap_or_default(),
    }
}

pub fn service_logs(service_id: &str, lines: u32, state: &DaemonState) -> Response {
    if !valid_instance_id(service_id) {
        return unknown_service(service_id);
    }
    let all = match read_log_lines(&state.dirs, service_id) {
        Ok(l) => l,
        Err(e) => {
            return Response::Error {
                code: ErrorCode::Internal,
                message: format!("read {service_id} log: {e}"),
            }
        }
    };
    let start = all.len().saturating_sub(lines as usize);
    Response::ServiceLogs {
        lines: all.get(start..).unwrap_or(&[]).to_vec(),
    }
}

#[must_use]
pub fn local_override_files(dirs: &PlatformDirs) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for def in registry().iter() {
        let Some(dialect) = def.override_capability() else {
            continue;
        };
        let path =
            svc_version::local_override_path(dirs, def.id(), service_directives::file_ext(dialect));
        if let Ok(content) = std::fs::read_to_string(&path) {
            out.push((def.id().to_owned(), path.display().to_string(), content));
        }
    }
    out
}

fn read_log_lines(dirs: &PlatformDirs, service_id: &str) -> Result<Vec<String>, std::io::Error> {
    let path = svc_version::instance_log_path(dirs, service_id);
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    Ok(content.lines().map(ToOwned::to_owned).collect())
}

pub async fn service_statuses(state: &DaemonState) -> Vec<ServiceStatus> {
    let snapshots = {
        let mut mgr = state.service_manager.lock().await;
        mgr.snapshots()
    };
    let instances = {
        let cfg = state.config.lock().await;
        cfg.services.instances.clone()
    };
    let reg = registry();
    let installed = svc_version::discover_installed(&state.dirs, &reg).unwrap_or_default();
    let versions_of = |id: &str| installed.get(id).map_or(&[][..], Vec::as_slice);
    let mut out = Vec::new();

    for def in reg.single_instance() {
        let inst = instances.get(def.id());
        out.push(build_status(
            def,
            def.id(),
            None,
            inst,
            &snapshots,
            versions_of(def.id()),
        ));
    }
    for (wire, inst) in &instances {
        let (type_id, site) = parse_wire_id(wire);
        let Some(def) = reg.get(&type_id) else {
            continue;
        };
        if !matches!(def.multiplicity(), Multiplicity::PerSite) {
            continue;
        }
        out.push(build_status(
            &def,
            wire,
            site,
            Some(inst),
            &snapshots,
            versions_of(def.id()),
        ));
    }
    out
}

fn build_status(
    def: &Arc<dyn ServiceDefinition>,
    wire: &str,
    site: Option<String>,
    inst: Option<&ServiceInstance>,
    snapshots: &[kaarrot_services::base::ServiceSnapshot],
    versions: &[ServiceVersion],
) -> ServiceStatus {
    let snap = snapshots.iter().find(|s| s.service == wire);
    let (run_state, pid, listen) = match snap {
        Some(s) => (
            map_run_state(s.state),
            s.pid,
            s.listen.as_ref().map(ToString::to_string),
        ),
        None => (ServiceRunState::Stopped, None, None),
    };
    let error = if run_state == ServiceRunState::Failed {
        Some("the service exited unexpectedly; view its logs for details".to_string())
    } else {
        None
    };
    ServiceStatus {
        service: wire.to_string(),
        display_name: def.display_name().to_string(),
        installed_versions: versions.iter().map(ToString::to_string).collect(),
        selected_version: inst.and_then(|i| i.version.clone()),
        state: run_state,
        pid,
        listen,
        port: inst.and_then(|i| i.port).unwrap_or(def.default_port()),
        enabled: inst.is_some_and(|i| i.enabled),
        supports_databases: def.as_database().is_some(),
        type_id: def.id().to_string(),
        site,
        error,
        supports_overrides: def.override_capability().is_some(),
    }
}

pub async fn auto_start_installed(state: Arc<DaemonState>) {
    let enabled: Vec<String> = {
        let cfg = state.config.lock().await;
        cfg.services
            .instances
            .iter()
            .filter(|(_, inst)| inst.enabled)
            .map(|(wire, _)| wire.clone())
            .collect()
    };
    let mut shutdown = state.shutdown_tx.subscribe();
    run_auto_start(enabled, &mut shutdown, |wire| {
        let state = state.clone();
        async move { start_one(&wire, &state).await }
    })
    .await;
}

async fn run_auto_start<F, Fut>(
    instances: Vec<String>,
    shutdown: &mut watch::Receiver<bool>,
    mut start_one: F,
) where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Result<(), ServiceError>>,
{
    if *shutdown.borrow() {
        return;
    }
    for wire in instances {
        tokio::select! {
            biased;
            _ = shutdown.changed() => return,
            res = start_one(wire.clone()) => match res {
                Ok(()) => tracing::info!(service = %wire, "auto-started service"),
                Err(e) => tracing::warn!(service = %wire, error = %e, "service auto-start failed"),
            },
        }
    }
}

async fn start_one(wire: &str, state: &DaemonState) -> Result<(), ServiceError> {
    let (type_id, site) = parse_wire_id(wire);
    let reg = registry();
    let Some(def) = reg.get(&type_id) else {
        return Ok(());
    };

    if def.requires_site() {
        let Some(site_name) = site else {
            return Ok(());
        };
        let resolved = {
            let router = state.router.read().await;
            router
                .get(&site_name)
                .map(|s| (s.document_root().to_path_buf(), s.php()))
        };
        let Some((doc_root, php)) = resolved else {
            return Ok(());
        };
        let port = {
            let cfg = state.config.lock().await;
            cfg.services
                .instances
                .get(wire)
                .and_then(|i| i.port)
                .unwrap_or(def.default_port())
        };
        let php_cli = crate::base::php_install::cli_binary_path(&state.dirs, php);
        let mut mgr = state.service_manager.lock().await;
        return mgr
            .ensure(
                def,
                wire,
                None,
                port,
                Some(php_cli),
                Some(doc_root),
                BTreeMap::new(),
            )
            .await
            .map(|_| ());
    }

    let (configured_version, port, overrides) = {
        let cfg = state.config.lock().await;
        let inst = cfg.services.instances.get(wire);
        (
            inst.and_then(|i| i.version.clone()),
            inst.and_then(|i| i.port).unwrap_or(def.default_port()),
            inst.map(|i| i.overrides.clone()).unwrap_or_default(),
        )
    };
    let version =
        match configured_version {
            Some(v) => v.parse::<ServiceVersion>()?,
            None => installed_versions(def.id(), &state.dirs).pop().ok_or(
                ServiceError::Unsupported {
                    service: wire.to_owned(),
                    detail: "no installed version to auto-start".to_owned(),
                },
            )?,
        };
    let mut mgr = state.service_manager.lock().await;
    mgr.ensure(def, wire, Some(version), port, None, None, overrides)
        .await
        .map(|_| ())
}

fn reserved_ports(cfg: &Config) -> BTreeSet<u16> {
    let reg = registry();
    let mut r = BTreeSet::new();
    for (wire, inst) in &cfg.services.instances {
        let (ty, _) = parse_wire_id(wire);
        let default = reg.get(&ty).map_or(0, |d| d.default_port());
        r.insert(inst.port.unwrap_or(default));
    }
    r.insert(cfg.mail.port);
    r.insert(cfg.dumps.port);
    r.insert(cfg.dns_port);
    r.insert(cfg.ports.http);
    r.insert(cfg.ports.https);
    r.insert(cfg.ports.fallback_http);
    r.insert(cfg.ports.fallback_https);
    r.remove(&0);
    r
}

fn pick_free_port(start: u16, reserved: &BTreeSet<u16>) -> Option<u16> {
    let binder = ActivePortBinder::new();
    candidate_ports(start, reserved).find(|p| binder.bind(*p).map(drop).is_ok())
}

async fn set_service_proxy(state: &DaemonState, site: &str, prefix: &str, port: u16) {
    let _ = crate::base::ipc_server::handle_mutation(
        Request::RemoveProxyRule {
            site: site.to_owned(),
            prefix: prefix.to_owned(),
        },
        state,
    )
    .await;
    let resp = crate::base::ipc_server::handle_mutation(
        Request::AddProxyRule {
            site: site.to_owned(),
            prefix: prefix.to_owned(),
            url: format!("http://127.0.0.1:{port}"),
        },
        state,
    )
    .await;
    if let Response::Error { message, .. } = resp {
        tracing::warn!(site, prefix, port, %message, "couldn't set the service's proxy rule");
    }
}

async fn clear_service_proxy(state: &DaemonState, site: &str, prefix: &str) {
    let _ = crate::base::ipc_server::handle_mutation(
        Request::RemoveProxyRule {
            site: site.to_owned(),
            prefix: prefix.to_owned(),
        },
        state,
    )
    .await;
}

fn installed_versions(type_id: &str, dirs: &PlatformDirs) -> Vec<ServiceVersion> {
    svc_version::discover_installed(dirs, &registry())
        .ok()
        .and_then(|mut m| m.remove(type_id))
        .unwrap_or_default()
}

#[allow(clippy::result_large_err)]
pub(crate) fn resolve_version(
    def: &Arc<dyn ServiceDefinition>,
    configured: Option<&str>,
    dirs: &PlatformDirs,
) -> Result<ServiceVersion, Response> {
    let mut installed = installed_versions(def.id(), dirs);
    if let Some(c) = configured {
        if let Ok(v) = c.parse::<ServiceVersion>() {
            if installed.contains(&v) {
                return Ok(v);
            }
        }
    }
    installed.pop().ok_or_else(|| Response::Error {
        code: ErrorCode::NotFound,
        message: format!(
            "no {} version installed - run `kaarrot service install {}` first",
            def.display_name(),
            def.id()
        ),
    })
}

async fn persist_instance(
    state: &DaemonState,
    wire: &str,
    f: impl FnOnce(&mut ServiceInstance),
) -> Result<Response, Response> {
    let mut cfg = state.config.lock().await;
    let (_, site) = parse_wire_id(wire);
    let inst = cfg
        .services
        .instances
        .entry(wire.to_string())
        .or_insert_with(|| ServiceInstance {
            site: site.clone(),
            ..ServiceInstance::default()
        });
    f(inst);
    match save_cfg(&cfg, state) {
        Response::Ok => Ok(Response::Ok),
        other => Err(other),
    }
}

fn save_cfg(cfg: &Config, state: &DaemonState) -> Response {
    if let Err(e) = cfg.validate() {
        return Response::Error {
            code: ErrorCode::Internal,
            message: format!("config validation failed: {e}"),
        };
    }
    if let Err(e) = cfg.save(&state.config_path) {
        return Response::Error {
            code: ErrorCode::Internal,
            message: format!("persist config: {e}"),
        };
    }
    Response::Ok
}

fn map_run_state(s: MgrRunState) -> ServiceRunState {
    match s {
        MgrRunState::Running => ServiceRunState::Running,
        MgrRunState::Failed => ServiceRunState::Failed,
    }
}

fn err(code: ErrorCode, message: &str) -> Response {
    Response::Error {
        code,
        message: message.to_string(),
    }
}

fn unknown_service(id: &str) -> Response {
    err(ErrorCode::NotFound, &format!("unknown service {id:?}"))
}

fn unknown_service_type(id: &str) -> Response {
    err(
        ErrorCode::UnknownServiceType,
        &format!("unknown service type {id:?}"),
    )
}

fn no_override_support(def: &Arc<dyn ServiceDefinition>) -> Response {
    err(
        ErrorCode::InvalidPath,
        &format!(
            "{} does not support configuration overrides",
            def.display_name()
        ),
    )
}

fn service_type_mismatch(id: &str, why: &str) -> Response {
    err(ErrorCode::InvalidPath, &format!("service {id:?} {why}"))
}

fn service_error_response(e: &ServiceError) -> Response {
    Response::Error {
        code: service_error_code(e),
        message: e.to_string(),
    }
}

const START_FAILURE_LOG_LINES: usize = 5;

fn start_failure_response(
    def: &Arc<dyn ServiceDefinition>,
    wire: &str,
    e: &ServiceError,
    dirs: &PlatformDirs,
) -> Response {
    let gave_up = matches!(
        e,
        ServiceError::PermanentFailure { .. } | ServiceError::HealthCheckTimedOut { .. }
    );
    let Some(dialect) = def.override_capability().filter(|_| gave_up) else {
        return service_error_response(e);
    };
    let mut tail: Vec<String> = read_log_lines(dirs, wire)
        .unwrap_or_default()
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .rev()
        .take(START_FAILURE_LOG_LINES)
        .collect();
    tail.reverse();
    let log_block = if tail.is_empty() {
        String::new()
    } else {
        format!("\nlast lines of the service log:\n{}", tail.join("\n"))
    };
    let local =
        svc_version::local_override_path(dirs, def.id(), service_directives::file_ext(dialect));
    Response::Error {
        code: service_error_code(e),
        message: format!(
            "{e}{log_block}\ncheck {} and `kaarrot service logs {wire}`",
            local.display()
        ),
    }
}

fn service_error_code(e: &ServiceError) -> ErrorCode {
    match e {
        ServiceError::PortInUse { .. } => ErrorCode::PortInUse,
        ServiceError::VersionNotInstalled { .. } => ErrorCode::NotFound,
        ServiceError::VersionUnavailable { .. }
        | ServiceError::UnsupportedPlatform { .. }
        | ServiceError::Unsupported { .. } => ErrorCode::InvalidPath,
        _ => ErrorCode::Internal,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use kaarrot_platform::PlatformDirs;

    use crate::base::test_support::{dirs_in, state_in};

    struct FakeDownloader {
        body: Option<Vec<u8>>,
    }

    #[async_trait::async_trait]
    impl Downloader for FakeDownloader {
        async fn download(&self, url: &str) -> Result<Vec<u8>, kaarrot_services::supervise::DownloadError> {
            match &self.body {
                Some(b) => Ok(b.clone()),
                None => Err(kaarrot_services::supervise::DownloadError::Transport {
                    url: url.to_owned(),
                    reason: "offline".into(),
                }),
            }
        }
    }

    fn def_of(id: &str) -> Arc<dyn ServiceDefinition> {
        registry().get(id).unwrap()
    }

    fn install_fake(dirs: &PlatformDirs, type_id: &str, version: &str) {
        let def = def_of(type_id);
        let ver: ServiceVersion = version.parse().unwrap();
        let bin = svc_version::install_dir(dirs, def.id(), &ver).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(def.server_binary().unwrap()), b"#!fake").unwrap();
    }

    #[cfg(unix)]
    fn install_failing_binary(
        dirs: &PlatformDirs,
        type_id: &str,
        version: &str,
        stderr_line: &str,
    ) {
        use std::os::unix::fs::PermissionsExt as _;
        let def = def_of(type_id);
        let path =
            svc_version::server_path(dirs, def.id(), def.server_binary().unwrap(), &ver(version));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!("#!/bin/sh\nprintf '%s\\n' '{stderr_line}' >&2\nexit 1\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        l.local_addr().unwrap().port()
    }

    fn ver(s: &str) -> ServiceVersion {
        s.parse().unwrap()
    }

    fn err_parts(r: Response) -> (ErrorCode, String) {
        match r {
            Response::Error { code, message } => (code, message),
            other => panic!("expected Response::Error, got {other:?}"),
        }
    }

    #[test]
    fn wire_id_round_trips() {
        assert_eq!(wire_id("redis", None), "redis");
        assert_eq!(wire_id("reverb", Some("blog")), "reverb:blog");
        assert_eq!(parse_wire_id("redis"), ("redis".to_owned(), None));
        assert_eq!(
            parse_wire_id("reverb:blog"),
            ("reverb".to_owned(), Some("blog".to_owned()))
        );
    }

    #[test]
    fn map_run_state_maps_both_variants() {
        assert_eq!(
            map_run_state(MgrRunState::Running),
            ServiceRunState::Running
        );
        assert_eq!(map_run_state(MgrRunState::Failed), ServiceRunState::Failed);
    }

    #[test]
    fn installed_versions_discovers_laid_down_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        install_fake(&dirs, "mariadb", "11.4");
        assert_eq!(installed_versions("mariadb", &dirs), vec![ver("11.4")]);
        assert!(installed_versions("mysql", &dirs).is_empty());
    }

    #[test]
    fn resolve_version_errors_when_nothing_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        match resolve_version(&def_of("redis"), None, &dirs) {
            Err(Response::Error { code, message }) => {
                assert_eq!(code, ErrorCode::NotFound);
                assert!(message.contains("redis"));
            }
            other => panic!("expected NotFound error, got {other:?}"),
        }
    }

    #[test]
    fn resolve_version_prefers_configured_then_latest() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = dirs_in(tmp.path());
        install_fake(&dirs, "postgres", "16.2");
        install_fake(&dirs, "postgres", "17.0");
        assert_eq!(
            resolve_version(&def_of("postgres"), Some("16.2"), &dirs).unwrap(),
            ver("16.2")
        );
        assert_eq!(
            resolve_version(&def_of("postgres"), Some("99.0"), &dirs).unwrap(),
            ver("17.0")
        );
    }

    #[test]
    fn reserved_ports_includes_defaults_and_infra() {
        let mut cfg = Config::default();
        cfg.services
            .instances
            .insert("redis".to_string(), ServiceInstance::default());
        let r = reserved_ports(&cfg);
        assert!(r.contains(&6379), "redis default port reserved: {r:?}");
        assert!(r.contains(&cfg.dns_port));
        assert!(r.contains(&cfg.ports.http));
    }

    #[test]
    fn pick_free_port_skips_reserved() {
        let mut reserved = BTreeSet::new();
        reserved.insert(8080);
        let picked = pick_free_port(8080, &reserved);

        let p = picked.expect("a free port above 8080 should exist");
        assert_ne!(p, 8080);
        assert!(p >= 8081);
    }

    #[tokio::test]
    async fn service_statuses_lists_single_instance_types_always() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let statuses = service_statuses(&state).await;
        assert_eq!(statuses.len(), registry().single_instance().count());
        for s in &statuses {
            assert_eq!(s.state, ServiceRunState::Stopped);
            assert!(!s.enabled);
        }
        let mysql = statuses.iter().find(|s| s.service == "mysql").unwrap();
        assert!(mysql.supports_databases);
        assert_eq!(mysql.type_id, "mysql");
        let redis = statuses.iter().find(|s| s.service == "redis").unwrap();
        assert!(!redis.supports_databases);
    }

    #[tokio::test]
    async fn service_statuses_includes_configured_per_site_instances() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        {
            let mut cfg = state.config.lock().await;
            cfg.services.instances.insert(
                "reverb:blog".to_string(),
                ServiceInstance {
                    site: Some("blog".to_string()),
                    port: Some(8081),
                    enabled: false,
                    ..ServiceInstance::default()
                },
            );
        }
        let statuses = service_statuses(&state).await;
        let reverb = statuses
            .iter()
            .find(|s| s.service == "reverb:blog")
            .unwrap();
        assert_eq!(reverb.type_id, "reverb");
        assert_eq!(reverb.site.as_deref(), Some("blog"));
        assert_eq!(reverb.port, 8081);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn available_services_excludes_versionless_types() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let dl = FakeDownloader {
            body: Some(b"{\"schema\":1,\"services\":{}}".to_vec()),
        };
        match available_services(&state, &dl).await {
            Response::AvailableServices { services } => {
                assert!(services.iter().all(|s| s.service != "reverb"));
                assert_eq!(
                    services.len(),
                    registry().iter().filter(|d| d.requires_version()).count()
                );
            }
            other => panic!("expected AvailableServices, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn stop_service_does_not_change_autostart() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        {
            let mut cfg = state.config.lock().await;
            cfg.services.instances.insert(
                "redis".to_string(),
                ServiceInstance {
                    enabled: true,
                    ..ServiceInstance::default()
                },
            );
        }
        assert!(matches!(stop_service("redis", &state).await, Response::Ok));
        let cfg = state.config.lock().await;
        assert!(
            cfg.services.instances.get("redis").unwrap().enabled,
            "stop must not clear the autostart flag"
        );
    }

    #[tokio::test]
    async fn set_service_autostart_persists() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(matches!(
            set_service_autostart("redis", false, &state).await,
            Response::Ok
        ));
        let cfg = state.config.lock().await;
        assert!(!cfg.services.instances.get("redis").unwrap().enabled);
    }

    #[tokio::test]
    async fn unknown_service_type_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let dl = FakeDownloader { body: None };
        let (code, _) =
            err_parts(add_service("nope", None, None, None, Some(true), &state, &dl).await);
        assert_eq!(code, ErrorCode::UnknownServiceType);
    }

    #[tokio::test]
    async fn set_service_port_persists_port() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(matches!(
            set_service_port("mysql", 13306, &state).await,
            Response::Ok
        ));
        let cfg = state.config.lock().await;
        assert_eq!(
            cfg.services.instances.get("mysql").unwrap().port,
            Some(13306)
        );
    }

    fn overrides_of(r: Response) -> BTreeMap<String, String> {
        match r {
            Response::ServiceOverrides { overrides } => overrides,
            other => panic!("expected Response::ServiceOverrides, got {other:?}"),
        }
    }

    fn one_override(key: &str, value: &str) -> BTreeMap<String, String> {
        BTreeMap::from([(key.to_string(), value.to_string())])
    }

    #[tokio::test]
    async fn set_service_overrides_persists_and_reads_back() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(matches!(
            set_service_overrides("mysql", one_override("max_connections", " 500 "), &state).await,
            Response::Ok
        ));
        assert_eq!(
            overrides_of(service_overrides("mysql", &state).await),
            one_override("max_connections", "500")
        );
    }

    #[tokio::test]
    async fn service_overrides_is_empty_for_an_unconfigured_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(overrides_of(service_overrides("postgres", &state).await).is_empty());
    }

    #[tokio::test]
    async fn set_service_overrides_refuses_a_reserved_key_with_its_hint() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let (code, message) = err_parts(
            set_service_overrides("mysql", one_override("bind_address", "0.0.0.0"), &state).await,
        );
        assert_eq!(code, ErrorCode::InvalidPath);
        assert!(
            message.contains("bind_address is managed by Kaarrot: Kaarrot pins this service to loopback"),
            "{message}"
        );
        let cfg = state.config.lock().await;
        assert!(!cfg.services.instances.contains_key("mysql"));
    }

    #[tokio::test]
    async fn set_service_overrides_refuses_a_bad_shape() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let (name_code, _) =
            err_parts(set_service_overrides("redis", one_override("!bad", "1"), &state).await);
        assert_eq!(name_code, ErrorCode::InvalidPath);
        let (value_code, _) = err_parts(
            set_service_overrides("redis", one_override("maxmemory", "64mb # nope"), &state).await,
        );
        assert_eq!(value_code, ErrorCode::InvalidPath);
    }

    #[tokio::test]
    async fn set_service_overrides_removes_on_an_empty_value() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(matches!(
            set_service_overrides("mysql", one_override("max_connections", "500"), &state).await,
            Response::Ok
        ));
        assert!(matches!(
            set_service_overrides("mysql", one_override("max_connections", ""), &state).await,
            Response::Ok
        ));
        assert!(overrides_of(service_overrides("mysql", &state).await).is_empty());
        assert!(
            matches!(
                set_service_overrides("mysql", one_override("max_connections", ""), &state).await,
                Response::Ok
            ),
            "removing an absent key is a no-op"
        );
    }

    #[tokio::test]
    async fn set_service_overrides_treats_a_blank_value_as_a_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(matches!(
            set_service_overrides("mysql", one_override("max_connections", "500"), &state).await,
            Response::Ok
        ));
        assert!(matches!(
            set_service_overrides("mysql", one_override("max_connections", "   "), &state).await,
            Response::Ok
        ));
        assert!(overrides_of(service_overrides("mysql", &state).await).is_empty());
    }

    #[tokio::test]
    async fn set_service_overrides_stores_a_trimmed_value() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        assert!(matches!(
            set_service_overrides("mysql", one_override("max_connections", "  500  "), &state)
                .await,
            Response::Ok
        ));
        assert_eq!(
            overrides_of(service_overrides("mysql", &state).await).get("max_connections"),
            Some(&"500".to_owned())
        );
    }

    #[tokio::test]
    async fn overrides_are_refused_for_services_without_the_capability() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        for wire in ["meilisearch", "reverb:blog"] {
            let (set_code, set_message) = err_parts(
                set_service_overrides(wire, one_override("max_connections", "500"), &state).await,
            );
            assert_eq!(set_code, ErrorCode::InvalidPath, "{wire}");
            assert!(
                set_message.contains("does not support configuration overrides"),
                "{set_message}"
            );
            let (read_code, _) = err_parts(service_overrides(wire, &state).await);
            assert_eq!(read_code, ErrorCode::InvalidPath, "{wire}");
        }
    }

    #[tokio::test]
    async fn set_service_overrides_does_not_change_the_run_state() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        {
            let mut cfg = state.config.lock().await;
            cfg.services.instances.insert(
                "mysql".to_string(),
                ServiceInstance {
                    enabled: true,
                    version: Some("9.7".to_string()),
                    ..ServiceInstance::default()
                },
            );
        }
        let before = service_statuses(&state).await;
        assert!(matches!(
            set_service_overrides("mysql", one_override("max_connections", "500"), &state).await,
            Response::Ok
        ));
        let after = service_statuses(&state).await;
        assert_eq!(before, after);
        let cfg = state.config.lock().await;
        let inst = cfg.services.instances.get("mysql").unwrap();
        assert!(inst.enabled);
        assert_eq!(inst.version.as_deref(), Some("9.7"));
    }

    #[tokio::test]
    async fn service_logs_tails_last_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let path = svc_version::log_path(&state.dirs, "mysql");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"l1\nl2\nl3\nl4\nl5\n").unwrap();
        match service_logs("mysql", 2, &state) {
            Response::ServiceLogs { lines } => assert_eq!(lines, vec!["l4", "l5"]),
            other => panic!("expected ServiceLogs, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn start_failure_surfaces_the_engines_own_stderr_line() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_in(tmp.path());
        let complaint = "FATAL CONFIG FILE ERROR (Redis 8.0): Bad directive max_clients";
        install_failing_binary(&state.dirs, "redis", "8", complaint);
        {
            let mut cfg = state.config.lock().await;
            cfg.services.instances.insert(
                "redis".to_owned(),
                ServiceInstance {
                    version: Some("8".to_owned()),
                    port: Some(free_port()),
                    ..ServiceInstance::default()
                },
            );
        }

        let (_, message) = err_parts(start_service("redis", &state).await);
        assert!(
            message.contains(complaint),
            "engine's own line missing from: {message}"
        );
        assert!(
            message.contains("conf.d/50-local.conf"),
            "override-file pointer missing from: {message}"
        );
        assert!(
            message.contains("`kaarrot service logs redis`"),
            "log-command pointer missing from: {message}"
        );
    }

    #[tokio::test]
    async fn auto_start_installed_is_noop_with_nothing_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(state_in(tmp.path()));
        auto_start_installed(state).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod auto_start_tests {
    use std::sync::Mutex;

    use super::{run_auto_start, watch, Arc, ServiceError};

    #[tokio::test]
    async fn skips_everything_when_shutdown_already_requested() {
        let (_tx, mut rx) = watch::channel(true);
        let started: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let rec = started.clone();
        run_auto_start(
            vec!["redis".to_string(), "mysql".to_string()],
            &mut rx,
            move |w| {
                let rec = rec.clone();
                async move {
                    rec.lock().unwrap().push(w);
                    Ok::<(), ServiceError>(())
                }
            },
        )
        .await;
        assert!(started.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn stops_after_shutdown_trips_mid_loop() {
        let (tx, mut rx) = watch::channel(false);
        let tx = Arc::new(tx);
        let started: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let rec = started.clone();
        run_auto_start(
            vec!["redis".to_string(), "mysql".to_string()],
            &mut rx,
            move |w| {
                let rec = rec.clone();
                let tx = tx.clone();
                async move {
                    rec.lock().unwrap().push(w);
                    let _ = tx.send(true);
                    Ok::<(), ServiceError>(())
                }
            },
        )
        .await;
        let started = started.lock().unwrap();
        assert_eq!(started.len(), 1, "only the first instance should start");
        assert_eq!(started[0], "redis");
    }
}
