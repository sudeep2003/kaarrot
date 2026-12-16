use std::path::{Path, PathBuf};
use std::sync::Arc;

use sqlx::{Row, SqliteConnection, SqlitePool};

use kaarrot_core::domain::{conflicts_against, Domain, DomainConflict, SiteClaim};
use kaarrot_core::{
    CreateProjectInput, DbEngine, LaravelDatabase, LaravelSetupOptions, PhpCompatibility, Project,
    UpdateProjectInput,
};
use kaarrot_ipc::event::{DatabaseChanged, ProjectDeleted, ProjectSetup, ProjectWarning};
use kaarrot_ipc::Event;

use kaarrot_db::sqlite::settings;
use kaarrot_platform::ctx::Ctx;
use kaarrot_services::Orchestrator;
use kaarrot_tls::CertManager;
use kaarrot_vhost::hosts;

mod compensation;
pub mod node_pin;
mod project_root;
mod steps;
pub mod workers;

#[cfg(test)]
mod lifecycle_tests;

use compensation::{with_cleanup_notes, Created, VhostRestore};

static PROJECT_WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
use steps::{
    AppSetupRequest, DbCreateError, LifecycleSteps, RealSteps, TemplateRequest, UrlSyncRequest,
    VhostRequest,
};

use kaarrot_apps as apps;
use kaarrot_db::mysql as db_mysql;

pub struct ProjectCtx {
    pub db: SqlitePool,
    pub orchestrator: Arc<Orchestrator>,
    pub certs: Arc<CertManager>,
    pub workers: Arc<workers::Workers>,
}

const TLD: &str = "test";

fn fqdn(domain: &Domain) -> String {
    domain.to_fqdn(TLD)
}

fn parse_domain(raw: &str) -> Result<Domain, String> {
    let trimmed = raw.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        return Err("A domain cannot be blank".into());
    }
    let lowered = trimmed.to_ascii_lowercase();
    let suffix = format!(".{TLD}");
    let sub = lowered.strip_suffix(&suffix).unwrap_or(&lowered);
    Domain::parse_subpart(sub).map_err(|e| format!("`{trimmed}` is not a usable domain: {e}"))
}

fn parse_domains(raw: &[String]) -> Result<Vec<Domain>, String> {
    let mut out: Vec<Domain> = Vec::with_capacity(raw.len());
    for one in raw {
        let parsed = parse_domain(one)?;
        if out.contains(&parsed) {
            return Err(format!("`{}` is listed twice", fqdn(&parsed)));
        }
        out.push(parsed);
    }
    Ok(out)
}

fn conflict_message(conflicts: &[DomainConflict]) -> String {
    let lines: Vec<String> = conflicts
        .iter()
        .map(|c| {
            if c.holder_is_apex {
                format!(
                    "`{}` is the address of the site `{}`",
                    fqdn(&c.domain),
                    c.site
                )
            } else {
                format!("`{}` is already used by `{}`", fqdn(&c.domain), c.site)
            }
        })
        .collect();
    format!(
        "Domain conflict — {}. Two sites cannot answer to the same name.",
        lines.join("; ")
    )
}

async fn load_extra_domains(db: &SqlitePool, project_id: &str) -> Result<Vec<Domain>, String> {
    let rows = sqlx::query(
        "SELECT domain FROM project_domains WHERE project_id = ? ORDER BY position, domain",
    )
    .bind(project_id)
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let stored: String = r.get("domain");
            match Domain::parse_subpart(&stored) {
                Ok(d) => Some(d),
                Err(e) => {
                    tracing::warn!("ignoring unparseable stored domain {stored:?}: {e}");
                    None
                }
            }
        })
        .collect())
}

async fn load_all_extra_domains(
    db: &SqlitePool,
) -> Result<std::collections::HashMap<String, Vec<Domain>>, String> {
    let rows = sqlx::query(
        "SELECT project_id, domain FROM project_domains ORDER BY project_id, position, domain",
    )
    .fetch_all(db)
    .await
    .map_err(|e| e.to_string())?;

    let mut out: std::collections::HashMap<String, Vec<Domain>> = std::collections::HashMap::new();
    for r in rows {
        let id: String = r.get("project_id");
        let stored: String = r.get("domain");
        match Domain::parse_subpart(&stored) {
            Ok(d) => out.entry(id).or_default().push(d),
            Err(e) => tracing::warn!("ignoring unparseable stored domain {stored:?}: {e}"),
        }
    }
    Ok(out)
}

async fn write_extra_domains(
    conn: &mut SqliteConnection,
    project_id: &str,
    domains: &[Domain],
) -> Result<(), String> {
    sqlx::query("DELETE FROM project_domains WHERE project_id = ?")
        .bind(project_id)
        .execute(&mut *conn)
        .await
        .map_err(|e| e.to_string())?;
    for (position, domain) in domains.iter().enumerate() {
        sqlx::query("INSERT INTO project_domains (project_id, domain, position) VALUES (?, ?, ?)")
            .bind(project_id)
            .bind(domain.as_str())
            .bind(position as i64)
            .execute(&mut *conn)
            .await
            .map_err(|e| {
                format!(
                    "Could not store the domain `{}` — another site already claims it ({e})",
                    fqdn(domain)
                )
            })?;
    }
    Ok(())
}

async fn load_claims(db: &SqlitePool, exclude_id: Option<&str>) -> Result<Vec<SiteClaim>, String> {
    let rows = sqlx::query("SELECT id, name FROM projects ORDER BY created_at")
        .fetch_all(db)
        .await
        .map_err(|e| e.to_string())?;
    let extras = load_all_extra_domains(db).await?;

    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let id: String = r.get("id");
            if exclude_id == Some(id.as_str()) {
                return None;
            }
            let name: String = r.get("name");
            let own = extras.get(&id).map(Vec::as_slice).unwrap_or(&[]);
            Some(SiteClaim::new(&name, own))
        })
        .collect())
}

async fn ensure_no_domain_conflicts(
    db: &SqlitePool,
    claim: &SiteClaim,
    exclude_id: Option<&str>,
) -> Result<(), String> {
    let existing = load_claims(db, exclude_id).await?;
    let conflicts = conflicts_against(claim, &existing);
    if conflicts.is_empty() {
        return Ok(());
    }
    Err(conflict_message(&conflicts))
}

fn warn_unresolvable(ctx: &Ctx, domain: &str, hostnames: &[String]) {
    let wildcards = hosts::unresolvable(hostnames);
    if wildcards.is_empty() {
        return;
    }
    let list = wildcards.join(", ");
    tracing::warn!("{domain}: wildcard domains {list} are served but will not resolve on Windows");
    ctx.emit(Event::ProjectWarning(ProjectWarning {
        domain: domain.to_string(),
        message: format!(
            "Wildcard domains ({list}) are in the web-server config, but the Windows hosts file \
             cannot express a wildcard, so they will not resolve. Add each subdomain you actually \
             use as its own domain."
        ),
    }));
}

fn slugify(input: &str) -> String {
    input
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn check_slug(slug: &str) -> Result<(), String> {
    const DEVICES: &[&str] = &[
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
        "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    if slug.is_empty() {
        return Err("Project name must contain at least one alphanumeric character".into());
    }
    if slug.len() > 63 {
        return Err("Project name is too long — a domain name allows at most 63 characters".into());
    }
    if DEVICES.contains(&slug) {
        return Err(format!(
            "`{slug}` is a name Windows reserves — choose a different project name"
        ));
    }
    Ok(())
}

fn check_php_version(version: &str) -> Result<(), String> {
    let ok = version
        .split_once('.')
        .is_some_and(|(a, b)| [a, b].iter().all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit())));
    if ok {
        Ok(())
    } else {
        Err(format!("`{version}` is not a PHP version — use one like 8.4"))
    }
}

fn wanted_engine(app_type: &str, laravel: Option<&LaravelSetupOptions>) -> Option<DbEngine> {
    if app_type != "laravel" {
        return Some(DbEngine::Mysql);
    }
    match laravel.map(|l| l.database) {
        Some(LaravelDatabase::Sqlite) => None,
        driver => Some(driver.and_then(LaravelDatabase::server_engine).unwrap_or_default()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EngineChoice {
    engine: DbEngine,
    fallback_from: Option<DbEngine>,
}

fn choose_engine(wanted: DbEngine, installed: bool) -> EngineChoice {
    if installed || wanted == DbEngine::Mysql {
        EngineChoice { engine: wanted, fallback_from: None }
    } else {
        EngineChoice { engine: DbEngine::Mysql, fallback_from: Some(wanted) }
    }
}

fn fallback_warning(wanted: DbEngine) -> String {
    let label = wanted.label();
    format!(
        "{label} was chosen for this site's database, but {label} is not installed — \
         using MySQL instead. Install {label} from the Services screen to use it."
    )
}

async fn auto_create_project_database(
    ctx: &Ctx,
    db: &SqlitePool,
    steps: &dyn LifecycleSteps,
    plan: &CreatePlan,
) -> Result<Option<String>, String> {
    let (slug, domain, required) = (plan.slug.as_str(), plan.domain.as_str(), plan.quick_app);
    let Some(choice) = plan.db_engine else {
        return Ok(None);
    };
    let engine = choice.engine;
    let enabled = settings::get(db, "auto_create_database")
        .await
        .map_err(|e| e.to_string())?;
    if enabled.as_deref() == Some("false") {
        if required {
            return Err(
                "Quick Apps require auto database creation — enable it in settings or start MySQL."
                    .into(),
            );
        }
        return Ok(None);
    }

    if let Some(wanted) = choice.fallback_from {
        let message = fallback_warning(wanted);
        tracing::warn!("{domain}: {message}");
        ctx.emit(Event::ProjectWarning(ProjectWarning {
            domain: domain.to_owned(),
            message,
        }));
    }

    for _ in 0..DB_NAME_ATTEMPTS {
        let db_name = db_mysql::project_db_name(&db_mysql::random_db_prefix(), slug);
        match steps.create_database(engine, &db_name).await {
            Ok(()) => {
                ctx.emit(Event::DatabaseCreated(DatabaseChanged {
                    name: db_name.clone(),
                    engine,
                }));
                return Ok(Some(db_name));
            }
            Err(DbCreateError::AlreadyExists) => {}
            Err(DbCreateError::Other(e)) if required => {
                return Err(format!(
                    "Could not create database `{db_name}` — is {} running? {e}",
                    engine.label()
                ));
            }
            Err(DbCreateError::Other(e)) => return Ok(skip_database(ctx, domain, &e)),
        }
    }
    let taken = format!("{DB_NAME_ATTEMPTS} generated database names were all taken");
    if required {
        return Err(format!("Could not create a database for this site: {taken}"));
    }
    Ok(skip_database(ctx, domain, &taken))
}

fn skip_database(ctx: &Ctx, domain: &str, reason: &str) -> Option<String> {
    tracing::warn!("Auto-create DB skipped for {domain}: {reason}");
    ctx.emit(Event::ProjectWarning(ProjectWarning {
        domain: domain.to_string(),
        message: format!("Database not created: {reason}"),
    }));
    None
}

const DB_NAME_ATTEMPTS: usize = 5;

pub async fn get_projects(state: &ProjectCtx) -> Result<Vec<Project>, String> {
    let rows = sqlx::query(
        "SELECT id, name, domain, php_version, root_path, ssl_enabled, public_dir, app_type, created_database, created_database_engine, setup_options, install_status, node_version, created_at, updated_at
         FROM projects ORDER BY created_at DESC",
    )
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;

    let mut extras = load_all_extra_domains(&state.db).await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let id: String = r.get("id");
            let extra_domains = extras
                .remove(&id)
                .unwrap_or_default()
                .iter()
                .map(fqdn)
                .collect();
            Project {
                id,
                name: r.get("name"),
                domain: r.get("domain"),
                php_version: r.get("php_version"),
                root_path: r.get("root_path"),
                ssl_enabled: r.get::<i64, _>("ssl_enabled") != 0,
                public_dir: r.get("public_dir"),
                app_type: r.get("app_type"),
                created_database: r.get("created_database"),
                created_database_engine: recorded_engine(r.get("created_database_engine")),
                setup_options: r.get("setup_options"),
                install_status: r.get("install_status"),
                extra_domains,
                node_version: r.get("node_version"),
                created_at: r.get("created_at"),
                updated_at: r.get("updated_at"),
            }
        })
        .collect())
}

pub async fn create_project(
    ctx: &Ctx,
    state: &ProjectCtx,
    input: CreateProjectInput,
) -> Result<Project, String> {
    let steps = RealSteps {
        ctx: ctx.clone(),
        state,
    };
    create_project_with(ctx, &state.db, &steps, input).await
}

struct CreatePlan {
    slug: String,
    domain: String,
    app_type: String,
    php_version: String,
    quick_app: bool,
    ssl_enabled: bool,
    root_path: PathBuf,
    extra_domains: Vec<Domain>,
    hostnames: Vec<String>,
    alias_hostnames: Vec<String>,
    setup_options_json: Option<String>,
    db_engine: Option<EngineChoice>,
}

async fn create_project_with(
    ctx: &Ctx,
    db: &SqlitePool,
    steps: &dyn LifecycleSteps,
    input: CreateProjectInput,
) -> Result<Project, String> {
    let _writing = PROJECT_WRITES.lock().await;
    let plan = plan_create(ctx, db, steps, &input).await?;

    let mut created = Created::default();
    match build_project(ctx, db, steps, &plan, &input, &mut created).await {
        Ok(project) => Ok(project),
        Err(original) => {
            tracing::warn!(
                "create_project for {} failed ({original}) — undoing what it created",
                plan.domain
            );
            let notes = created.roll_back(steps).await;
            Err(with_cleanup_notes(&original, &notes))
        }
    }
}

async fn plan_create(
    ctx: &Ctx,
    db: &SqlitePool,
    steps: &dyn LifecycleSteps,
    input: &CreateProjectInput,
) -> Result<CreatePlan, String> {
    let slug = slugify(&input.name);
    check_slug(&slug)?;
    check_php_version(&input.php_version)?;
    let taken = sqlx::query("SELECT id FROM projects WHERE name = ?")
        .bind(&slug)
        .fetch_optional(db)
        .await
        .map_err(|e| e.to_string())?;
    if taken.is_some() {
        return Err(format!(
            "A project named `{slug}` already exists — choose a different name"
        ));
    }

    let domain = Domain::apex(&slug).to_fqdn(TLD);
    let app_type = input.app_type.clone().unwrap_or_else(|| "blank".into());
    let quick_app = apps::registry::needs_running_services(&app_type);

    let extra_domains = parse_domains(input.extra_domains.as_deref().unwrap_or(&[]))?;
    let claim = SiteClaim::new(&slug, &extra_domains);
    ensure_no_domain_conflicts(db, &claim, None).await?;

    let hostnames: Vec<String> = claim.effective().iter().map(fqdn).collect();
    let alias_hostnames: Vec<String> = hostnames.iter().skip(1).cloned().collect();

    let root_path = match input.root_path.as_deref() {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p),
        _ => {
            let home = ctx.home_dir().map_err(|e| e.to_string())?;
            home.join("Kaarrot").join(&slug)
        }
    };
    let data_dir = ctx.app_data_dir().map_err(|e| e.to_string())?;
    project_root::check_project_root(&root_path, &data_dir, &project_root::system_dirs())?;

    if let Some(spec) = apps::registry::find(&app_type) {
        if !apps::installer::php_version_meets(&input.php_version, spec.min_php) {
            return Err(format!(
                "{} requires PHP {} or newer (selected: {})",
                spec.display_name, spec.min_php, input.php_version
            ));
        }
    }

    let db_engine = match wanted_engine(&app_type, input.laravel.as_ref()) {
        Some(wanted) => {
            let installed = wanted == DbEngine::Mysql || steps.engine_installed(wanted).await;
            Some(choose_engine(wanted, installed))
        }
        None => None,
    };

    steps
        .ensure_services_for_quick_app(&app_type, db_engine.map(|c| c.engine))
        .await?;

    if app_type == "wordpress" {
        let wp = input.wordpress.as_ref().cloned().unwrap_or_default();
        wp.validate_wpcli().map_err(|e| e.to_string())?;
        if wp.uses_wpcli() {
            steps.ensure_php_cli(&input.php_version).await?;
        }
    }

    let setup_options_json = if app_type == "wordpress" {
        input.wordpress.as_ref().and_then(|w| {
            let mut recorded = w.clone();
            recorded.admin_password = None;
            serde_json::to_string(&recorded).ok()
        })
    } else {
        None
    };

    Ok(CreatePlan {
        slug,
        domain,
        app_type,
        php_version: input.php_version.clone(),
        quick_app,
        ssl_enabled: input.ssl_enabled.unwrap_or(false),
        root_path,
        extra_domains,
        hostnames,
        alias_hostnames,
        setup_options_json,
        db_engine,
    })
}

async fn build_project(
    ctx: &Ctx,
    db: &SqlitePool,
    steps: &dyn LifecycleSteps,
    plan: &CreatePlan,
    input: &CreateProjectInput,
    created: &mut Created,
) -> Result<Project, String> {
    let directory_existed = steps.path_exists(&plan.root_path).await;
    steps
        .create_dir_all(&plan.root_path)
        .await
        .map_err(|e| format!("Failed to create project directory: {e}"))?;
    if directory_existed {
        created.files_in_existing_directory = Some(plan.root_path.clone());
    } else {
        created.directory = Some(plan.root_path.clone());
    }

    let public_dir = steps
        .install_template(TemplateRequest {
            app_type: &plan.app_type,
            root_path: &plan.root_path,
            slug: &plan.slug,
            php_version: &plan.php_version,
            wordpress: input.wordpress.as_ref(),
            laravel: input.laravel.as_ref(),
        })
        .await
        .map_err(|e| format!("Failed to install app template: {e}"))?;

    let created_database = auto_create_project_database(ctx, db, steps, plan).await?;
    let db_engine = plan.db_engine.map(|c| c.engine).unwrap_or_default();
    if let Some(name) = created_database.as_deref() {
        created.database = Some((db_engine, name.to_owned()));
    }

    let mut install_status = String::from("scaffolded");
    if apps::registry::find(&plan.app_type).is_some() {
        let outcome = steps
            .run_app_setup(AppSetupRequest {
                app_type: &plan.app_type,
                root_path: &plan.root_path,
                slug: &plan.slug,
                domain: &plan.domain,
                php_version: &plan.php_version,
                ssl_enabled: plan.ssl_enabled,
                created_database: created_database.as_deref(),
                database_engine: db_engine,
                wordpress: input.wordpress.as_ref(),
            })
            .await
            .map_err(|e| format!("App setup failed: {e}"))?;
        install_status = outcome.install_status.unwrap_or_else(|| {
            if plan.quick_app {
                "configured".into()
            } else {
                "scaffolded".into()
            }
        });
        if let Some(message) = outcome.message {
            ctx.emit(Event::ProjectSetup(ProjectSetup {
                domain: plan.domain.clone(),
                message,
                admin_username: outcome.admin_username,
                admin_password: outcome.admin_password,
            }));
        }
    }

    let doc_root = apps::document_root(&plan.root_path, public_dir.as_deref());

    let cert = if plan.ssl_enabled {
        if matches!(steps.existing_cert(&plan.domain).await, Ok(None)) {
            created.certificate = Some(plan.domain.clone());
        }
        Some(
            steps
                .issue_cert(&plan.domain)
                .await
                .map_err(|e| format!("Failed to generate SSL cert: {e}"))?,
        )
    } else {
        None
    };

    created.vhosts = Some(plan.domain.clone());
    steps
        .write_vhosts(VhostRequest {
            domain: &plan.domain,
            aliases: &plan.alias_hostnames,
            doc_root: &doc_root,
            ssl: cert
                .as_ref()
                .map(|c| (c.cert_path.as_str(), c.key_path.as_str())),
            php_version: &plan.php_version,
        })
        .await?;

    steps
        .add_hosts_entries(&plan.hostnames)
        .await
        .map_err(|e| format!("Failed to update hosts file: {e}"))?;
    created.hosts_entries = Some(plan.domain.clone());
    warn_unresolvable(ctx, &plan.domain, &plan.hostnames);

    let node_version =
        node_pin::detect_for_new_project(ctx, db, &plan.domain, &plan.root_path).await;
    let now = chrono::Utc::now().to_rfc3339();
    let project = Project {
        id: uuid::Uuid::new_v4().to_string(),
        name: plan.slug.clone(),
        domain: plan.domain.clone(),
        php_version: plan.php_version.clone(),
        root_path: plan.root_path.display().to_string(),
        ssl_enabled: plan.ssl_enabled,
        public_dir,
        app_type: plan.app_type.clone(),
        created_database_engine: created_database.as_ref().map(|_| db_engine),
        created_database,
        setup_options: plan.setup_options_json.clone(),
        install_status,
        extra_domains: plan.alias_hostnames.clone(),
        node_version,
        created_at: now.clone(),
        updated_at: now,
    };
    insert_project(db, &project, &plan.extra_domains).await?;

    if let Err(e) = steps.restart_web_servers().await {
        tracing::warn!(
            "Apache did not start after creating project {}: {e}. \
             The project is saved but its URL won't respond until Apache is running.",
            plan.domain
        );
        ctx.emit(Event::ProjectWarning(ProjectWarning {
            domain: plan.domain.clone(),
            message: format!("Apache could not start: {e}"),
        }));
    }

    if let Err(e) = steps.ensure_php_running(&project.php_version).await {
        tracing::warn!(
            "PHP {} did not start for project `{}`: {e}",
            project.php_version,
            project.name
        );
    }

    ctx.emit(Event::ProjectCreated(project.clone()));
    Ok(project)
}

async fn insert_project(
    db: &SqlitePool,
    project: &Project,
    extra_domains: &[Domain],
) -> Result<(), String> {
    let mut tx = db.begin().await.map_err(|e| e.to_string())?;

    sqlx::query(
        "INSERT INTO projects (id, name, domain, php_version, root_path, ssl_enabled, public_dir, app_type, created_database, created_database_engine, setup_options, install_status, node_version, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&project.id)
    .bind(&project.name)
    .bind(&project.domain)
    .bind(&project.php_version)
    .bind(&project.root_path)
    .bind(project.ssl_enabled as i64)
    .bind(&project.public_dir)
    .bind(&project.app_type)
    .bind(&project.created_database)
    .bind(project.created_database_engine.map(DbEngine::as_str))
    .bind(&project.setup_options)
    .bind(&project.install_status)
    .bind(&project.node_version)
    .bind(&project.created_at)
    .bind(&project.updated_at)
    .execute(&mut *tx)
    .await
    .map_err(|e| format!("Could not save the project `{}` — {e}", project.name))?;

    write_extra_domains(&mut tx, &project.id, extra_domains).await?;

    tx.commit().await.map_err(|e| e.to_string())
}

pub async fn check_php_compatibility(
    state: &ProjectCtx,
    id: &str,
    php_version: &str,
) -> Result<PhpCompatibility, String> {
    let project = project_row_by_id(&state.db, id).await?;
    let requirement = apps::php_requirement::read(Path::new(&project.root_path)).await;
    Ok(apps::php_requirement::check(&requirement, php_version.trim()))
}

pub async fn delete_project(ctx: &Ctx, state: &ProjectCtx, id: String) -> Result<(), String> {
    let steps = RealSteps {
        ctx: ctx.clone(),
        state,
    };
    delete_project_with(ctx, &state.db, &steps, id).await
}

async fn delete_project_with(
    ctx: &Ctx,
    db: &SqlitePool,
    steps: &dyn LifecycleSteps,
    id: String,
) -> Result<(), String> {
    let _writing = PROJECT_WRITES.lock().await;
    let row = sqlx::query(
        "SELECT name, domain, created_database, created_database_engine FROM projects WHERE id = ?",
    )
        .bind(&id)
        .fetch_optional(db)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Project not found".to_string())?;
    let name: String = row.get("name");
    let domain: String = row.get("domain");
    let created_database: Option<String> = row.get("created_database");
    let engine_column: Option<String> = row.get("created_database_engine");

    let extra_domains = load_extra_domains(db, &id).await?;
    let hostnames: Vec<String> = SiteClaim::new(&name, &extra_domains)
        .effective()
        .iter()
        .map(fqdn)
        .collect();

    let stopped_workers = steps.stop_workers(&id).await;

    if let Err(e) = steps.remove_hosts_entries(&hostnames).await {
        if !stopped_workers.is_empty() {
            steps.resume_workers(&id, &stopped_workers).await;
        }
        return Err(format!("Failed to update hosts file: {e}"));
    }

    steps.remove_vhosts(&domain).await?;
    let _ = steps.remove_cert(&domain).await;
    steps.reload_web_servers().await;

    if let Some(db_name) = created_database {
        drop_project_database(ctx, steps, &id, &domain, &db_name, engine_column.as_deref()).await;
    }

    let mut tx = db.begin().await.map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM project_domains WHERE project_id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    workers::store::forget_project(&mut tx, &id).await?;
    sqlx::query("DELETE FROM projects WHERE id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    steps.forget_worker_logs(&id).await;

    ctx.emit(Event::ProjectDeleted(ProjectDeleted { id }));
    Ok(())
}

async fn drop_project_database(
    ctx: &Ctx,
    steps: &dyn LifecycleSteps,
    id: &str,
    domain: &str,
    db_name: &str,
    engine_column: Option<&str>,
) {
    let warn = |message: String| {
        ctx.emit(Event::ProjectWarning(ProjectWarning {
            domain: domain.to_owned(),
            message,
        }));
    };
    let engine = match engine_column.map(str::parse::<DbEngine>).transpose() {
        Ok(engine) => engine.unwrap_or_default(),
        Err(e) => {
            tracing::warn!("Database {db_name} of project {id} has an unreadable server: {e}");
            warn(format!(
                "Project deleted, but its database `{db_name}` was not dropped: the server it is on \
                 could not be read ({e}). Drop it by hand from the server it was created on."
            ));
            return;
        }
    };
    match steps.drop_database(engine, db_name).await {
        Ok(()) => ctx.emit(Event::DatabaseDropped(DatabaseChanged {
            name: db_name.to_owned(),
            engine,
        })),
        Err(e) => {
            tracing::warn!("Failed to drop database {db_name} for project {id}: {e}");
            let label = engine.label();
            let command = match engine {
                DbEngine::Mysql => format!("kaarrot db drop {db_name}"),
                other => format!("kaarrot db drop {db_name} --engine {}", other.as_str()),
            };
            warn(format!(
                "Project deleted, but the {label} database `{db_name}` could not be dropped: {e}. \
                 It is still on the server — drop `{db_name}` by hand, or start {label} and drop it \
                 from the Databases screen or with `{command}`."
            ));
        }
    }
}

fn recorded_engine(column: Option<String>) -> Option<DbEngine> {
    column.and_then(|text| text.parse().ok())
}

async fn project_row_by_id(db: &sqlx::SqlitePool, id: &str) -> Result<Project, String> {
    let row = sqlx::query(
        "SELECT id, name, domain, php_version, root_path, ssl_enabled, public_dir, app_type, created_database, created_database_engine, setup_options, install_status, node_version, created_at, updated_at
         FROM projects WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(db)
    .await
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "Project not found".to_string())?;

    let extra_domains = load_extra_domains(db, id).await?.iter().map(fqdn).collect();

    Ok(Project {
        id: row.get("id"),
        name: row.get("name"),
        domain: row.get("domain"),
        php_version: row.get("php_version"),
        root_path: row.get("root_path"),
        ssl_enabled: row.get::<i64, _>("ssl_enabled") != 0,
        public_dir: row.get("public_dir"),
        app_type: row.get("app_type"),
        created_database: row.get("created_database"),
        created_database_engine: recorded_engine(row.get("created_database_engine")),
        setup_options: row.get("setup_options"),
        install_status: row.get("install_status"),
        extra_domains,
        node_version: row.get("node_version"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    })
}

pub async fn detect_node(ctx: &Ctx, state: &ProjectCtx, id: &str) -> Result<kaarrot_core::NodeDetection, String> {
    let _writing = PROJECT_WRITES.lock().await;
    let project = project_row_by_id(&state.db, id).await?;
    node_pin::detect(ctx, &state.db, &project).await
}

pub async fn set_node_version(ctx: &Ctx, state: &ProjectCtx, id: &str, version: &str) -> Result<Project, String> {
    let _writing = PROJECT_WRITES.lock().await;
    let pin = node_pin::validate_pin(&state.db, version).await?;
    node_pin::store_pin(&state.db, id, pin.as_deref()).await?;
    let project = project_row_by_id(&state.db, id).await?;
    ctx.emit(Event::ProjectUpdated(project.clone()));
    Ok(project)
}

pub async fn update_project(
    ctx: &Ctx,
    state: &ProjectCtx,
    input: UpdateProjectInput,
) -> Result<Project, String> {
    let steps = RealSteps {
        ctx: ctx.clone(),
        state,
    };
    update_project_with(ctx, &state.db, &steps, input).await
}

struct UpdatePlan {
    existing: Project,
    new_name: String,
    new_domain: String,
    new_php_version: String,
    new_ssl_enabled: bool,
    new_node_version: Option<String>,
    new_extra: Vec<Domain>,
    old_extra: Vec<Domain>,
    old_hostnames: Vec<String>,
    new_hostnames: Vec<String>,
    old_alias_hostnames: Vec<String>,
    alias_hostnames: Vec<String>,
    domain_changed: bool,
    ssl_changed: bool,
    php_changed: bool,
    domains_changed: bool,
    root_path: PathBuf,
    doc_root: PathBuf,
}

impl UpdatePlan {
    fn infra_changed(&self) -> bool {
        self.domain_changed || self.ssl_changed || self.php_changed || self.domains_changed
    }
}

async fn update_project_with(
    ctx: &Ctx,
    db: &SqlitePool,
    steps: &dyn LifecycleSteps,
    input: UpdateProjectInput,
) -> Result<Project, String> {
    let _writing = PROJECT_WRITES.lock().await;
    let plan = plan_update(db, &input).await?;

    let mut created = Created::default();
    match apply_update(ctx, db, steps, &plan, &input, &mut created).await {
        Ok(project) => {
            if plan.php_changed {
                steps.restart_workers(&project.id).await;
            }
            Ok(project)
        }
        Err(original) => {
            tracing::warn!(
                "update_project for {} failed ({original}) — undoing what it changed",
                plan.new_domain
            );
            let notes = created.roll_back(steps).await;
            Err(with_cleanup_notes(&original, &notes))
        }
    }
}

async fn plan_update(db: &SqlitePool, input: &UpdateProjectInput) -> Result<UpdatePlan, String> {
    let existing = project_row_by_id(db, &input.id).await?;

    let new_name = match input.name.as_deref() {
        Some(n) if !n.trim().is_empty() => {
            let slug = slugify(n);
            check_slug(&slug)?;
            if slug != existing.name {
                let taken = sqlx::query("SELECT id FROM projects WHERE name = ? AND id != ?")
                    .bind(&slug)
                    .bind(&input.id)
                    .fetch_optional(db)
                    .await
                    .map_err(|e| e.to_string())?;
                if taken.is_some() {
                    return Err(format!(
                        "A project named `{slug}` already exists — choose a different name"
                    ));
                }
            }
            slug
        }
        _ => existing.name.clone(),
    };

    let new_domain = Domain::apex(&new_name).to_fqdn(TLD);
    let new_php_version = input
        .php_version
        .clone()
        .unwrap_or_else(|| existing.php_version.clone());
    let new_ssl_enabled = input.ssl_enabled.unwrap_or(existing.ssl_enabled);
    let php_changed = new_php_version != existing.php_version;
    if php_changed {
        check_php_version(&new_php_version)?;
    }
    let new_node_version = match input.node_version.as_deref() {
        Some(requested) => node_pin::validate_pin(db, requested).await?,
        None => existing.node_version.clone(),
    };

    let old_extra = load_extra_domains(db, &input.id).await?;
    let new_extra = match input.extra_domains.as_deref() {
        Some(list) => parse_domains(list)?,
        None => old_extra.clone(),
    };

    let claim = SiteClaim::new(&new_name, &new_extra);
    ensure_no_domain_conflicts(db, &claim, Some(&input.id)).await?;

    let old_hostnames: Vec<String> = SiteClaim::new(&existing.name, &old_extra)
        .effective()
        .iter()
        .map(fqdn)
        .collect();
    let new_hostnames: Vec<String> = claim.effective().iter().map(fqdn).collect();
    let alias_hostnames: Vec<String> = new_hostnames.iter().skip(1).cloned().collect();
    let old_alias_hostnames: Vec<String> = old_hostnames.iter().skip(1).cloned().collect();
    let domains_changed = new_hostnames != old_hostnames;

    if let Some(spec) = apps::registry::find(&existing.app_type) {
        if !apps::installer::php_version_meets(&new_php_version, spec.min_php) {
            return Err(format!(
                "{} requires PHP {} or newer (selected: {})",
                spec.display_name, spec.min_php, new_php_version
            ));
        }
    }

    let domain_changed = new_domain != existing.domain;
    let ssl_changed = new_ssl_enabled != existing.ssl_enabled;
    let root_path = PathBuf::from(&existing.root_path);
    let doc_root = apps::document_root(&root_path, existing.public_dir.as_deref());

    Ok(UpdatePlan {
        existing,
        new_name,
        new_domain,
        new_php_version,
        new_ssl_enabled,
        new_node_version,
        new_extra,
        old_extra,
        old_hostnames,
        new_hostnames,
        old_alias_hostnames,
        alias_hostnames,
        domain_changed,
        ssl_changed,
        php_changed,
        domains_changed,
        root_path,
        doc_root,
    })
}

async fn apply_update(
    ctx: &Ctx,
    db: &SqlitePool,
    steps: &dyn LifecycleSteps,
    plan: &UpdatePlan,
    input: &UpdateProjectInput,
    created: &mut Created,
) -> Result<Project, String> {
    let existing = &plan.existing;

    if plan.infra_changed() {
        let cert = if plan.new_ssl_enabled {
            if matches!(steps.existing_cert(&plan.new_domain).await, Ok(None)) {
                created.certificate = Some(plan.new_domain.clone());
            }
            Some(
                steps
                    .issue_cert(&plan.new_domain)
                    .await
                    .map_err(|e| format!("Failed to generate SSL cert: {e}"))?,
            )
        } else {
            None
        };

        if plan.domain_changed {
            created.vhosts = Some(plan.new_domain.clone());
        } else {
            created.restore_vhosts = Some(VhostRestore {
                domain: existing.domain.clone(),
                aliases: plan.old_alias_hostnames.clone(),
                doc_root: plan.doc_root.clone(),
                ssl_enabled: existing.ssl_enabled,
                php_version: existing.php_version.clone(),
            });
        }

        steps
            .write_vhosts(VhostRequest {
                domain: &plan.new_domain,
                aliases: &plan.alias_hostnames,
                doc_root: &plan.doc_root,
                ssl: cert
                    .as_ref()
                    .map(|c| (c.cert_path.as_str(), c.key_path.as_str())),
                php_version: &plan.new_php_version,
            })
            .await?;
    }

    let now = chrono::Utc::now().to_rfc3339();
    save_project_changes(db, plan, input, &now).await?;

    if plan.domains_changed {
        if let Err(e) = steps
            .replace_hosts_entries(&plan.old_hostnames, &plan.new_hostnames)
            .await
        {
            let mut message = format!("Failed to update hosts file: {e}");
            if let Err(revert) = revert_project_changes(db, plan, input).await {
                tracing::warn!("rename of {}: could not put the old name back: {revert}", existing.domain);
                message.push_str(&format!(
                    " — and the new name could not be taken back out of Kaarrot's records \
                     ({revert}); rename the site again to finish"
                ));
            }
            return Err(message);
        }
        created.hosts_entries = Some(plan.new_domain.clone());
        warn_unresolvable(ctx, &plan.new_domain, &plan.new_hostnames);
    }

    if plan.domain_changed {
        if let Err(e) = steps.remove_vhosts(&existing.domain).await {
            tracing::warn!(
                "old vhost for {} left behind after rename: {e}",
                existing.domain
            );
            ctx.emit(Event::ProjectWarning(ProjectWarning {
                domain: plan.new_domain.clone(),
                message: format!(
                    "Renamed, but the old web-server configuration for `{}` could not be removed: \
                     {e}. Both names may answer until it is deleted.",
                    existing.domain
                ),
            }));
        }
        let _ = steps.remove_cert(&existing.domain).await;
    } else if plan.ssl_changed && !plan.new_ssl_enabled {
        let _ = steps.remove_cert(&plan.new_domain).await;
    }

    if plan.domain_changed || plan.ssl_changed {
        if let Err(e) = steps
            .sync_site_urls(UrlSyncRequest {
                app_type: &existing.app_type,
                project_root: &plan.root_path,
                doc_root: &plan.doc_root,
                php_version: &plan.new_php_version,
                domain: &plan.new_domain,
                ssl_enabled: plan.new_ssl_enabled,
            })
            .await
        {
            tracing::warn!("App config URL sync skipped for {}: {e}", existing.app_type);
        }
    }

    if plan.infra_changed() {
        steps.reload_web_servers().await;
    }

    if plan.php_changed {
        let requirement = apps::php_requirement::read(&plan.root_path).await;
        if let Some(warning) =
            apps::php_requirement::check(&requirement, &plan.new_php_version).warning
        {
            tracing::warn!("`{}` pinned to PHP {}: {warning}", plan.new_name, plan.new_php_version);
            ctx.emit(Event::ProjectWarning(ProjectWarning {
                domain: plan.new_domain.clone(),
                message: format!(
                    "`{}` is now on PHP {}, but {warning}",
                    plan.new_name, plan.new_php_version
                ),
            }));
        }
    }

    if let Err(e) = steps.ensure_php_running(&plan.new_php_version).await {
        tracing::warn!(
            "PHP {} did not start for `{}`: {e}",
            plan.new_php_version,
            plan.new_name
        );
    }

    let updated = Project {
        id: existing.id.clone(),
        name: plan.new_name.clone(),
        domain: plan.new_domain.clone(),
        php_version: plan.new_php_version.clone(),
        root_path: existing.root_path.clone(),
        ssl_enabled: plan.new_ssl_enabled,
        public_dir: existing.public_dir.clone(),
        app_type: existing.app_type.clone(),
        created_database: existing.created_database.clone(),
        created_database_engine: existing.created_database_engine,
        setup_options: existing.setup_options.clone(),
        install_status: existing.install_status.clone(),
        extra_domains: plan.alias_hostnames.clone(),
        node_version: plan.new_node_version.clone(),
        created_at: existing.created_at.clone(),
        updated_at: now,
    };

    ctx.emit(Event::ProjectUpdated(updated.clone()));
    Ok(updated)
}

async fn revert_project_changes(
    db: &SqlitePool,
    plan: &UpdatePlan,
    input: &UpdateProjectInput,
) -> Result<(), String> {
    let existing = &plan.existing;
    let mut tx = db.begin().await.map_err(|e| e.to_string())?;
    sqlx::query(
        "UPDATE projects SET name = ?, domain = ?, php_version = ?, ssl_enabled = ?, node_version = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&existing.name)
    .bind(&existing.domain)
    .bind(&existing.php_version)
    .bind(existing.ssl_enabled as i64)
    .bind(&existing.node_version)
    .bind(&existing.updated_at)
    .bind(&input.id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;
    if plan.domains_changed {
        write_extra_domains(&mut tx, &input.id, &plan.old_extra).await?;
    }
    tx.commit().await.map_err(|e| e.to_string())
}

async fn save_project_changes(
    db: &SqlitePool,
    plan: &UpdatePlan,
    input: &UpdateProjectInput,
    now: &str,
) -> Result<(), String> {
    let mut tx = db.begin().await.map_err(|e| e.to_string())?;

    sqlx::query(
        "UPDATE projects SET name = ?, domain = ?, php_version = ?, ssl_enabled = ?, node_version = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&plan.new_name)
    .bind(&plan.new_domain)
    .bind(&plan.new_php_version)
    .bind(plan.new_ssl_enabled as i64)
    .bind(&plan.new_node_version)
    .bind(now)
    .bind(&input.id)
    .execute(&mut *tx)
    .await
    .map_err(|e| e.to_string())?;

    if plan.domains_changed {
        write_extra_domains(&mut tx, &input.id, &plan.new_extra).await?;
    }

    tx.commit().await.map_err(|e| e.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn slugs_and_php_versions_that_cannot_work_are_refused() {
        assert!(check_slug("my-site").is_ok());
        assert!(check_slug(&"a".repeat(63)).is_ok());
        assert!(check_slug(&"a".repeat(64)).is_err());
        assert!(check_slug("con").is_err());
        assert!(check_slug("nul").is_err());
        assert!(check_slug("").is_err());
        assert!(check_php_version("8.4").is_ok());
        for bad in ["banana", "8", "8.", ".4", "8.4.1", "8.x", ""] {
            assert!(check_php_version(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn slugify_lowercases_and_collapses_separators() {
        assert_eq!(slugify("  My Cool Site  "), "my-cool-site");
        assert_eq!(slugify("Foo__Bar"), "foo-bar");
        assert_eq!(slugify("a!!!b"), "a-b");
        assert_eq!(slugify("3D Shop"), "3d-shop");
        assert_eq!(slugify("!!!"), "");
    }

    #[test]
    fn digit_leading_project_names_derive_a_creatable_database_name() {
        let slug = slugify("3D Shop");
        let naive = slug.replace('-', "_");
        assert_eq!(naive, "3d_shop");
        assert!(
            db_mysql::validate_db_name(&naive).is_err(),
            "the old derivation produced a name MySQL rejects"
        );

        let derived = db_mysql::derive_db_name(&slug);
        assert_eq!(derived, "db_3d_shop");
        assert!(db_mysql::validate_db_name(&derived).is_ok());
    }

    #[test]
    fn every_slug_derives_a_valid_database_name() {
        for name in [
            "My Cool Site",
            "3D Shop",
            "42",
            "-- drop table",
            "site.with.dots",
            "Ünïcödé Störe",
            "a really quite long project name that keeps on going well past sixty three characters",
        ] {
            let slug = slugify(name);
            if slug.is_empty() {
                continue;
            }
            let derived = db_mysql::derive_db_name(&slug);
            assert!(
                db_mysql::validate_db_name(&derived).is_ok(),
                "{name:?} slugged to {slug:?} and derived {derived:?}, which is not creatable"
            );
        }
    }

    #[test]
    fn ordinary_project_names_keep_their_existing_database_name() {
        for slug in ["blog", "my-shop", "acme-crm-v2"] {
            assert_eq!(db_mysql::derive_db_name(slug), slug.replace('-', "_"));
        }
    }

    #[test]
    fn a_domain_may_be_typed_with_or_without_the_tld() {
        assert_eq!(parse_domain("www.shop").unwrap().as_str(), "www.shop");
        assert_eq!(parse_domain("www.shop.test").unwrap().as_str(), "www.shop");
        assert_eq!(parse_domain("  WWW.Shop.Test. ").unwrap().as_str(), "www.shop");
        assert_eq!(parse_domain("*.shop.test").unwrap().as_str(), "*.shop");
    }

    #[test]
    fn parse_domain_rejects_what_a_server_could_not_match() {
        for bad in ["", "   ", "*", "sh op", "shop..test", "-shop", "shop_1"] {
            assert!(parse_domain(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn parse_domains_reports_a_repeated_name() {
        let listed = ["www.shop.test".to_owned(), "www.shop".to_owned()];
        let err = parse_domains(&listed).unwrap_err();
        assert!(err.contains("www.shop.test"), "got {err:?}");
        assert!(err.contains("twice"), "got {err:?}");
    }

    #[test]
    fn parse_domains_keeps_the_order_it_was_given() {
        let listed = ["b.shop".to_owned(), "a.shop".to_owned(), "*.shop".to_owned()];
        let parsed = parse_domains(&listed).unwrap();
        let subs: Vec<&str> = parsed.iter().map(Domain::as_str).collect();
        assert_eq!(subs, vec!["b.shop", "a.shop", "*.shop"]);
    }

    #[test]
    fn the_primary_domain_is_the_apex_of_the_slug() {
        assert_eq!(Domain::apex(&slugify("My Cool Site")).to_fqdn(TLD), "my-cool-site.test");
    }

    #[test]
    fn conflict_messages_distinguish_an_alias_from_an_address() {
        let alias = conflict_message(&[DomainConflict {
            domain: Domain::parse_subpart("acme-corp").unwrap(),
            site: "shop".into(),
            holder_is_apex: false,
        }]);
        assert!(alias.contains("`acme-corp.test` is already used by `shop`"), "got {alias:?}");

        let apex = conflict_message(&[DomainConflict {
            domain: Domain::parse_subpart("blog").unwrap(),
            site: "blog".into(),
            holder_is_apex: true,
        }]);
        assert!(apex.contains("`blog.test` is the address of the site `blog`"), "got {apex:?}");
    }

    #[test]
    fn the_name_set_splits_into_a_primary_and_its_aliases() {
        let extra = parse_domains(&[
            "www.shop".to_owned(),
            "acme-corp".to_owned(),
            "*.shop".to_owned(),
        ])
        .unwrap();
        let claim = SiteClaim::new("shop", &extra);
        let hostnames: Vec<String> = claim.effective().iter().map(fqdn).collect();
        assert_eq!(
            hostnames,
            vec![
                "shop.test".to_owned(),
                "www.shop.test".to_owned(),
                "acme-corp.test".to_owned(),
                "*.shop.test".to_owned(),
            ]
        );
        let aliases: Vec<String> = hostnames.iter().skip(1).cloned().collect();
        assert!(!aliases.contains(&"shop.test".to_owned()));

        assert_eq!(
            kaarrot_vhost::hosts::resolvable(&hostnames),
            vec!["shop.test", "www.shop.test", "acme-corp.test"]
        );
        assert_eq!(
            kaarrot_vhost::hosts::unresolvable(&hostnames),
            vec!["*.shop.test"]
        );
    }
}
