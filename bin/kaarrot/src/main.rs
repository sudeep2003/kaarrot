use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use indicatif::{ProgressBar, ProgressStyle};
use kaarrot_client::DaemonClient;
use kaarrot_ipc::types::{
    AppTemplate, BulkResult, CreateProjectInput, DbEngine, InstalledBinary, NodeDetection, NodeVersion,
    PhpCompatibility, PhpExtension, PhpVersion, TunnelInfo, TunnelOverview, TunnelProvider, Project, ServiceStatus, UpdateProjectInput, WatcherConfig, WordPressSetupOptions,
    LogLine, WorkerInfo, WorkerKind, WorkerState,
};
use kaarrot_ipc::rpc::{JobProgress, JobStarted, JobState, XdebugInfo};
use kaarrot_ipc::base::{Diagnosis, Severity};
use kaarrot_ipc::{Event, Request};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;

macro_rules! println {
    () => {
        $crate::out::emit(format_args!(""), true)
    };
    ($($arg:tt)*) => {
        $crate::out::emit(format_args!($($arg)*), true)
    };
}
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::out::emit(format_args!($($arg)*), false)
    };
}

mod out;
mod path_shims;
mod update;

use path_shims::PathCmd;

#[derive(Parser)]
#[command(
    name = "kaarrot",
    version,
    about = "Fresh PHP Development — control kaarrotd from the terminal"
)]
struct Cli {
    /// Print the raw JSON response instead of formatted output.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the status of every service.
    Status,
    /// Start a service (apache, nginx, mysql, mariadb, postgres, redis, mailpit).
    ///
    /// PHP is not in the list: it starts and stops with the web servers that
    /// depend on it.
    Start { service: String },
    /// Stop a service.
    Stop { service: String },
    /// Restart a service.
    Restart { service: String },
    /// Start every service.
    StartAll,
    /// Stop every service.
    StopAll,
    /// PHP version management.
    Php {
        #[command(subcommand)]
        cmd: PhpCmd,
    },
    /// Node.js version management.
    Node {
        #[command(subcommand)]
        cmd: NodeCmd,
    },
    /// Auto-provision watcher (creates a site when a folder appears).
    Watcher {
        #[command(subcommand)]
        cmd: WatcherCmd,
    },
    /// Xdebug on/off (adds a managed conf.d/xdebug.ini and reloads PHP).
    Xdebug {
        #[command(subcommand)]
        cmd: XdebugCmd,
    },
    /// Site (project) management.
    Site {
        #[command(subcommand)]
        cmd: SiteCmd,
    },
    /// Binary management.
    Binary {
        #[command(subcommand)]
        cmd: BinaryCmd,
    },
    /// Database management on the managed MySQL, MariaDB or PostgreSQL.
    Db {
        /// Which server: mysql (the default), mariadb or postgres.
        #[arg(long, short = 'e', global = true, default_value = "mysql")]
        engine: DbEngine,
        #[command(subcommand)]
        cmd: DbCmd,
    },
    /// Stream live service logs (Ctrl-C to stop).
    Logs {
        /// Only show logs for this service (default: all).
        service: Option<String>,
    },
    /// Run a dev tool (composer, npm, git, php artisan, …) inside a site.
    ///
    /// `php` and `composer` run under the *site's* pinned PHP version — not
    /// whatever `php` happens to be first on your PATH — with that version's
    /// own php.ini. `kaarrot run <site> php -v` is the quickest way to confirm
    /// which interpreter a site's commands actually use.
    Run {
        /// Site name, domain, or id.
        site: String,
        /// The tool to run (composer, php, node, npm, npx, yarn, pnpm, bun, git).
        program: String,
        /// Arguments passed to the tool.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Share a site on a public URL (start / stop / ls / token).
    Tunnel {
        #[command(subcommand)]
        cmd: TunnelCmd,
    },
    /// A Laravel site's background workers: queue:work, schedule:work and
    /// Horizon, kept running and restarted when they exit.
    Workers {
        #[command(subcommand)]
        cmd: WorkersCmd,
    },
    /// Captured email (list / show / clear).
    Mail {
        #[command(subcommand)]
        cmd: MailCmd,
    },
    /// Read or write a daemon setting.
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// Health check — daemon, ports, certificates, PHP, services and sites,
    /// with the exact command to fix each problem found.
    Doctor,
    /// Put `php`, `composer` and `wp` on your own PATH.
    ///
    /// Writes one small launcher per tool into Kaarrot's `bin` directory and
    /// adds that directory to your user PATH. Inside a site, those tools then
    /// run under the site's *pinned* PHP; anywhere else they fall through to
    /// whatever you had before. Nothing is installed until you run this — your
    /// environment is yours.
    Path {
        #[command(subcommand)]
        cmd: PathCmd,
    },
    /// Internal: the entry point the generated PATH launchers call.
    #[command(hide = true)]
    Shim {
        /// The tool being invoked (php, composer, wp).
        tool: String,
        /// Arguments passed to the tool.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Print a shell completion script (bash, zsh, fish, powershell, elvish).
    Completions {
        /// Target shell.
        shell: Shell,
    },
    /// Check whether a newer Kaarrot release is available.
    ///
    /// Reads a signed release manifest and compares versions; nothing is
    /// downloaded or installed unless you ask for it. `--stage` downloads and
    /// verifies an update without touching your install; `--apply` installs it.
    ///
    /// Both refuse while this build carries a placeholder release-signing key —
    /// it cannot prove who produced an update, and an update is a program that
    /// gets run.
    Update {
        /// Check this channel instead of your saved one, for this check only.
        #[arg(long, value_name = "stable|edge")]
        channel: Option<String>,
        /// Save a new default channel.
        #[arg(long, value_name = "stable|edge")]
        set_channel: Option<String>,
        /// Report the last saved check without using the network.
        #[arg(long, conflicts_with_all = ["stage", "apply"])]
        cached: bool,
        /// Download and verify the update, without installing it.
        #[arg(long, conflicts_with = "apply")]
        stage: bool,
        /// Download, verify and install the update.
        #[arg(long)]
        apply: bool,
    },
    /// HTTPS: the local certificate authority that signs your sites' certificates.
    Ssl {
        #[command(subcommand)]
        cmd: SslCmd,
    },
    /// Check that the daemon is alive.
    Ping,
    /// Kaarrot's background service itself.
    Daemon {
        #[command(subcommand)]
        cmd: DaemonCmd,
    },
    /// Remove Kaarrot's hosts entries and trust in its certificate authority.
    /// Run by the uninstaller; sites, databases and certificates are kept.
    #[command(hide = true)]
    UninstallCleanup,
}

#[derive(Subcommand)]
enum SslCmd {
    /// Show whether this computer trusts the local certificate authority.
    Status,
    /// Trust it, so `https://` sites open without a warning. Windows asks you
    /// to approve the change.
    Trust,
}

#[derive(Subcommand)]
enum DaemonCmd {
    /// Stop the background service and every service it runs. An open
    /// Kaarrot window says so and offers to start it again.
    Stop,
}

#[derive(Subcommand)]
enum PhpCmd {
    /// List installed PHP versions.
    Ls,
    /// Switch the active PHP version (optionally for a single site).
    Use {
        version: String,
        /// Apply to one project id instead of globally.
        #[arg(long)]
        project: Option<String>,
    },
    /// Uninstall a PHP version (e.g. 8.3). Refused while a site uses it.
    Rm { version: String },
    /// List and switch a PHP version's extensions.
    Ext {
        #[command(subcommand)]
        cmd: PhpExtCmd,
    },
    /// Read and change your php.ini overrides (every PHP version reads them).
    Ini {
        #[command(subcommand)]
        cmd: PhpIniCmd,
    },
}

#[derive(Subcommand)]
enum PhpExtCmd {
    /// List the extensions a PHP version ships, which are on and which load.
    Ls {
        /// PHP version (default: the active one).
        #[arg(long)]
        php: Option<String>,
    },
    /// Switch an extension on (reloads that PHP version).
    On {
        name: String,
        /// PHP version (default: the active one).
        #[arg(long)]
        php: Option<String>,
    },
    /// Switch an extension off (reloads that PHP version).
    Off {
        name: String,
        /// PHP version (default: the active one).
        #[arg(long)]
        php: Option<String>,
    },
}

#[derive(Subcommand)]
enum PhpIniCmd {
    /// Print your overrides, or one setting's overridden value.
    Get { key: Option<String> },
    /// Set one override (`memory_limit 512M`), then restart PHP if it runs.
    Set { key: String, value: String },
    /// Drop one override, so Kaarrot's default applies again.
    Unset { key: String },
}

#[derive(Subcommand)]
enum NodeCmd {
    /// List installed Node.js versions.
    Ls,
    /// Set the active Node.js version.
    Use {
        version: String,
        /// Pin one project id to this version instead of changing the global
        /// one (same as `kaarrot site update <site> --node <version>`).
        #[arg(long)]
        project: Option<String>,
    },
    /// Install a Node.js version (e.g. 20, 22).
    Install { version: String },
    /// Uninstall a Node.js version (e.g. 22). Refused while it is in use.
    Rm { version: String },
}

#[derive(Subcommand)]
enum WatcherCmd {
    /// Show the current watcher config.
    Show,
    /// Watch a directory; new subfolders become sites.
    On {
        /// Directory to watch (e.g. your projects folder).
        dir: String,
        /// Auto-enable HTTPS on created sites.
        #[arg(long)]
        ssl: bool,
    },
    /// Stop watching.
    Off,
}

#[derive(Subcommand)]
enum XdebugCmd {
    /// Show the extension build this PHP needs, and whether it is installed and on.
    Show,
    /// Enable xdebug (installs the matching extension first if it is missing).
    On,
    /// Disable xdebug. The extension stays installed.
    Off,
    /// Download and verify the extension without turning it on.
    Install,
    /// Turn xdebug off and delete the installed extension.
    Remove,
}

#[derive(Subcommand)]
enum SiteCmd {
    /// List all sites.
    Ls,
    /// Create a site.
    Add {
        name: String,
        /// PHP version to serve it with.
        #[arg(long)]
        php: String,
        /// Enable HTTPS (generates a cert).
        #[arg(long)]
        ssl: bool,
        /// App template (laravel, wordpress, symfony, …). Default: blank.
        #[arg(long = "type")]
        app_type: Option<String>,
        /// Project directory (default: <home>/Kaarrot/<name>).
        #[arg(long)]
        path: Option<String>,
        /// WordPress site title (only used with `--type wordpress`).
        #[arg(long)]
        wp_title: Option<String>,
        /// WordPress admin username.
        #[arg(long)]
        wp_admin_user: Option<String>,
        /// WordPress admin email.
        #[arg(long)]
        wp_admin_email: Option<String>,
    },
    /// Update a site — rename, change PHP, or toggle SSL.
    Update {
        /// Site name, domain, or id.
        site: String,
        /// New name.
        #[arg(long)]
        name: Option<String>,
        /// New PHP version.
        #[arg(long)]
        php: Option<String>,
        /// Enable or disable HTTPS (`--ssl true` / `--ssl false`).
        #[arg(long)]
        ssl: Option<bool>,
        /// Pin the site's Node.js version (`22`), `global` to use the global
        /// version again, or `detect` to read it from the site's `.nvmrc` /
        /// `.node-version`.
        #[arg(long)]
        node: Option<String>,
    },
    /// List the available app templates.
    Templates,
    /// Delete a site (accepts its name, domain, or id). Asks first at a
    /// terminal; `--yes` skips the question.
    Rm {
        site: String,
        /// Delete without asking.
        #[arg(short, long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum BinaryCmd {
    /// List installed binaries.
    Ls,
    /// List binaries available to install.
    Available,
    /// Download and install a binary.
    Install { name: String },
    /// Reinstall a binary (stops its service, re-downloads, re-extracts).
    Reinstall { name: String },
    /// Uninstall a binary (deletes its folder). Refused while a running
    /// service, a site's pinned version or the active version still uses it.
    Rm { name: String },
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Print a setting's value.
    Get { key: String },
    /// Set a setting's value: theme (dark|light), boot_on_startup, notifications,
    /// auto_update, crash_guard, auto_create_database (true|false),
    /// php_pool_manager (builtin|kaarrot-pool), backup_folder (a folder, or empty
    /// for the default), backup_keep (1-1000).
    Set { key: String, value: String },
}

#[derive(Subcommand)]
enum TunnelCmd {
    /// Put a site on a public URL. Installs the provider's client the first
    /// time; prints the URL once the provider has assigned it.
    Start {
        /// Site name, domain, or id.
        site: String,
        /// `cloudflare` (no account needed) or `ngrok` (needs `tunnel token`).
        #[arg(long, default_value = "cloudflare")]
        provider: String,
    },
    /// Stop a site's tunnel.
    Stop {
        /// Site name, domain, or id.
        site: String,
    },
    /// List running tunnels.
    Ls,
    /// Save your ngrok authtoken (from the ngrok dashboard). `--clear` forgets it.
    Token {
        token: Option<String>,
        #[arg(long, conflicts_with = "token")]
        clear: bool,
    },
}

#[derive(Subcommand)]
enum WorkersCmd {
    /// Show each worker: whether it is kept running, its state and uptime.
    #[command(alias = "ls")]
    List {
        /// Site name, domain, or id.
        site: String,
    },
    /// Start a worker now (queue, schedule or horizon). Without one, starts
    /// every worker the site keeps running.
    Start {
        /// Site name, domain, or id.
        site: String,
        kind: Option<String>,
    },
    /// Stop a worker now. Without one, stops all of the site's workers. Does
    /// not change whether they are kept running.
    Stop {
        /// Site name, domain, or id.
        site: String,
        kind: Option<String>,
    },
    /// Restart a worker. Without one, restarts the site's running workers.
    Restart {
        /// Site name, domain, or id.
        site: String,
        kind: Option<String>,
    },
    /// Keep a worker running — start it now and with every daemon start.
    /// Enabling horizon disables queue, which Horizon replaces.
    Enable {
        /// Site name, domain, or id.
        site: String,
        kind: String,
    },
    /// Stop keeping a worker running (and stop it).
    Disable {
        /// Site name, domain, or id.
        site: String,
        kind: String,
    },
    /// Set the extra arguments appended to a worker's artisan command
    /// (`kaarrot workers args shop queue --queue=emails --memory=256`). A
    /// running worker restarts with them.
    Args {
        /// Site name, domain, or id.
        site: String,
        kind: String,
        /// The arguments. Omit them, or pass --clear, to remove them.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
        #[arg(long, conflicts_with = "args")]
        clear: bool,
    },
    /// Print a worker's log (default: the first one kept running, else queue).
    Logs {
        /// Site name, domain, or id.
        site: String,
        kind: Option<String>,
        /// How many lines to show.
        #[arg(long, short = 'n', default_value_t = 50)]
        lines: u32,
        /// Keep printing new lines (Ctrl-C to stop).
        #[arg(long, short = 'f')]
        follow: bool,
    },
}

/// What a kind-less `workers start|stop|restart` acts on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerVerb {
    Start,
    Stop,
    Restart,
}

#[derive(Subcommand)]
enum MailCmd {
    /// List captured messages.
    Ls,
    /// Print one message's raw source.
    Show { id: String },
    /// Delete one message.
    Rm { id: String },
    /// Delete all captured messages.
    Clear,
}

#[derive(Subcommand)]
enum DbCmd {
    /// List databases.
    Ls,
    /// Create a database.
    Create { name: String },
    /// Drop a database and all its tables. Asks first at a terminal; `--yes`
    /// skips the question.
    Drop {
        name: String,
        /// Drop without asking.
        #[arg(short, long)]
        yes: bool,
    },
}

/// How long `kaarrot daemon stop` waits for the daemon to finish: longer than
/// its own teardown budget (20 s for the services, 5 for Redis, 3 for its
/// background tasks).
const STOP_WAIT: Duration = Duration::from_secs(45);

/// Stop the running daemon, if there is one, and wait until it has exited —
/// so an installer, or a user about to replace files, can rely on it.
async fn daemon_stop(json: bool) -> Result<()> {
    let client = match kaarrot_client::connect().await {
        Ok(client) => client,
        Err(e) if e.is::<kaarrot_client::UntrustedDaemon>() => return Err(e),
        Err(_) => {
            if json {
                print_json(&serde_json::json!({ "was_running": false, "stopped": true }));
            } else {
                println!("Kaarrot's background service is not running.");
            }
            return Ok(());
        }
    };
    client
        .call(Request::Shutdown)
        .await
        .map_err(|e| anyhow!(kaarrot_client::explain_shutdown_error(&e)))?;
    if !json {
        println!("Stopping Kaarrot's background service and the services it runs…");
    }
    if tokio::time::timeout(STOP_WAIT, client.closed()).await.is_err() {
        bail!(
            "the background service is still stopping after {}s — see its log",
            STOP_WAIT.as_secs()
        );
    }
    if json {
        print_json(&serde_json::json!({ "was_running": true, "stopped": true }));
    } else {
        println!("Stopped.");
    }
    Ok(())
}

/// Say so when the running daemon was built apart from this CLI: after an
/// update the old daemon keeps running, and its answers can look odd.
async fn warn_if_versions_differ(client: &DaemonClient) {
    let (daemon_version, same_version, same_build) = match client.hello().await {
        Ok(reply) => {
            let same_build = kaarrot_client::is_expected_build(reply.daemon_build.as_deref());
            (reply.daemon_version, reply.same_version, same_build)
        }
        Err(_) => match client.call_typed::<String>(Request::Version).await {
            Ok(v) => {
                let same_version = v == kaarrot_client::CLIENT_VERSION;
                (v, same_version, true)
            }
            Err(_) => return,
        },
    };
    if let Some(warning) = version_warning(&daemon_version, same_version, same_build) {
        eprintln!("{warning}");
    }
}

/// The warning for a daemon that is not the one this CLI would start, if it
/// is not: another version, or — every development build sharing one
/// version — another build of this one.
fn version_warning(daemon_version: &str, same_version: bool, same_build: bool) -> Option<String> {
    let running = if !same_version {
        format!(
            "is version {daemon_version} and this kaarrot is {}",
            kaarrot_client::CLIENT_VERSION
        )
    } else if !same_build {
        format!("is a different build of version {daemon_version} from this kaarrot's")
    } else {
        return None;
    };
    Some(format!(
        "warning: the running background service {running} — run `kaarrot daemon stop` to \
         finish the update"
    ))
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli).await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<()> {
    if let Command::Completions { shell } = &cli.command {
        let mut cmd = Cli::command();
        let name = cmd.get_name().to_string();
        clap_complete::generate(*shell, &mut cmd, name, &mut std::io::stdout());
        return Ok(());
    }

    if let Command::Path { cmd } = cli.command {
        return path_shims::run(cmd);
    }

    if let Command::Daemon { cmd: DaemonCmd::Stop } = cli.command {
        return daemon_stop(cli.json).await;
    }

    let client = kaarrot_client::connect_or_spawn()
        .await
        .context("could not reach kaarrotd")?;
    warn_if_versions_differ(&client).await;
    let json = cli.json;

    match cli.command {
        Command::Status => {
            let v = call(&client, Request::GetStatus).await?;
            if json {
                print_json(&v);
            } else {
                print_services(&decode::<Vec<ServiceStatus>>(v)?);
            }
        }
        Command::Start { service } => service_action(&client, json, Request::StartService { name: service }).await?,
        Command::Stop { service } => service_action(&client, json, Request::StopService { name: service }).await?,
        Command::Restart { service } => service_action(&client, json, Request::RestartService { name: service }).await?,
        Command::StartAll => bulk(&client, json, Request::StartAll, Lifecycle::Start).await?,
        Command::StopAll => bulk(&client, json, Request::StopAll, Lifecycle::Stop).await?,

        Command::Php { cmd } => match cmd {
            PhpCmd::Ls => {
                let v = call(&client, Request::GetPhpVersions).await?;
                if json {
                    print_json(&v);
                } else {
                    for p in decode::<Vec<PhpVersion>>(v)? {
                        println!("{} {}", if p.is_active { "*" } else { " " }, p.version);
                    }
                }
            }
            PhpCmd::Use { version, project } => {
                call(&client, Request::SwitchPhp { version: version.clone(), project_id: project }).await?;
                println!("PHP switched to {version}");
            }
            PhpCmd::Rm { version } => {
                let name = runtime_binary("php", &version);
                remove_binary(&client, &name, json).await?;
            }
            PhpCmd::Ext { cmd } => {
                let (php, req) = match cmd {
                    PhpExtCmd::Ls { php } => (php, None),
                    PhpExtCmd::On { name, php } => (php, Some((name, true))),
                    PhpExtCmd::Off { name, php } => (php, Some((name, false))),
                };
                let version = match php {
                    Some(v) => v.strip_prefix("php-").unwrap_or(&v).to_owned(),
                    None => active_php(&client).await?,
                };
                let v = match &req {
                    None => call(&client, Request::ListPhpExtensions { version: version.clone() }).await?,
                    Some((name, enabled)) => {
                        call(
                            &client,
                            Request::SetPhpExtension {
                                version: version.clone(),
                                name: name.clone(),
                                enabled: *enabled,
                            },
                        )
                        .await?
                    }
                };
                if json {
                    print_json(&v);
                } else {
                    let list = decode::<Vec<PhpExtension>>(v)?;
                    match &req {
                        Some((name, enabled)) => {
                            let state = if *enabled { "on" } else { "off" };
                            println!("PHP {version}: {name} switched {state}");
                            let failed = list
                                .iter()
                                .any(|e| e.name == name.to_lowercase() && e.enabled && !e.loaded);
                            if failed {
                                println!("warning: PHP did not load {name} — check `kaarrot logs php`");
                            }
                        }
                        None => print_extensions(&version, &list),
                    }
                }
            }
            PhpCmd::Ini { cmd } => {
                let current = decode::<String>(call(&client, Request::ReadPhpUserIni).await?)?;
                match cmd {
                    PhpIniCmd::Get { key: None } => {
                        if json {
                            print_json(&serde_json::json!(current));
                        } else if current.trim().is_empty() {
                            println!("(no overrides: every setting is Kaarrot's default)");
                        } else if current.ends_with('\n') {
                            print!("{current}");
                        } else {
                            println!("{current}");
                        }
                    }
                    PhpIniCmd::Get { key: Some(key) } => match ini_value(&current, &key) {
                        Some(value) if json => print_json(&serde_json::json!(value)),
                        Some(value) => println!("{value}"),
                        None => bail!("{key} is not overridden (Kaarrot's default applies)"),
                    },
                    PhpIniCmd::Set { key, value } => {
                        let restarted = save_php_overrides(&client, ini_with(&current, &key, &value)).await?;
                        if !json {
                            println!("{key} = {value}{}", if restarted { " (PHP restarted)" } else { "" });
                        }
                    }
                    PhpIniCmd::Unset { key } => {
                        if ini_value(&current, &key).is_none() {
                            bail!("{key} is not overridden (Kaarrot's default applies)");
                        }
                        let restarted = save_php_overrides(&client, ini_without(&current, &key)).await?;
                        if !json {
                            println!(
                                "{key} back to Kaarrot's default{}",
                                if restarted { " (PHP restarted)" } else { "" }
                            );
                        }
                    }
                }
            }
        },

        Command::Node { cmd } => match cmd {
            NodeCmd::Ls => {
                let v = call(&client, Request::NodeList).await?;
                if json {
                    print_json(&v);
                } else {
                    for n in decode::<Vec<NodeVersion>>(v)? {
                        println!("{} {}", if n.is_active { "*" } else { " " }, n.version);
                    }
                }
            }
            NodeCmd::Use { version, project } => {
                let scoped = project.is_some();
                call(&client, Request::NodeUse { version: version.clone(), project_id: project }).await?;
                if scoped {
                    println!("Project pinned to Node {version}");
                } else {
                    println!("Active Node set to {version}");
                }
            }
            NodeCmd::Install { version } => {
                let name = format!("node-{version}");
                eprintln!("Installing Node {version}…");
                let v = install_with_progress(&client, &name, Request::InstallBinary { name: name.clone() }).await?;
                render_installed(v, json, "Installed")?;
            }
            NodeCmd::Rm { version } => {
                let name = runtime_binary("node", &version);
                remove_binary(&client, &name, json).await?;
            }
        },

        Command::Watcher { cmd } => match cmd {
            WatcherCmd::Show => {
                let v = call(&client, Request::GetWatcher).await?;
                if json {
                    print_json(&v);
                } else {
                    let c = decode::<WatcherConfig>(v)?;
                    println!("enabled:  {}", c.enabled);
                    println!("dir:      {}", c.dir.unwrap_or_else(|| "-".into()));
                    println!("auto_ssl: {}", c.auto_ssl);
                }
            }
            WatcherCmd::On { dir, ssl } => {
                let config = WatcherConfig { enabled: true, dir: Some(dir.clone()), auto_ssl: ssl };
                call(&client, Request::SetWatcher { config }).await?;
                println!("Watching {dir} for new sites");
            }
            WatcherCmd::Off => {
                let mut config = decode::<WatcherConfig>(call(&client, Request::GetWatcher).await?)?;
                config.enabled = false;
                call(&client, Request::SetWatcher { config }).await?;
                println!("Watcher disabled");
            }
        },

        Command::Xdebug { cmd } => match cmd {
            XdebugCmd::Show => {
                match call(&client, Request::XdebugStatus).await {
                    Ok(v) if json => print_json(&v),
                    Ok(v) => print_xdebug(&decode::<XdebugInfo>(v)?),
                    Err(e) => {
                        let on = decode::<bool>(call(&client, Request::GetXdebug).await?)?;
                        println!("xdebug: {}", if on { "on" } else { "off" });
                        println!("(no extension details: {e})");
                    }
                }
            }
            XdebugCmd::On => {
                let v = call(&client, Request::SetXdebug { enabled: true }).await?;
                if json {
                    print_json(&v);
                } else {
                    println!("xdebug enabled");
                    print_xdebug(&decode::<XdebugInfo>(v)?);
                }
            }
            XdebugCmd::Off => {
                let v = call(&client, Request::SetXdebug { enabled: false }).await?;
                if json {
                    print_json(&v);
                } else {
                    println!("xdebug disabled");
                }
            }
            XdebugCmd::Install => {
                let v = call(&client, Request::InstallXdebug).await?;
                if json {
                    print_json(&v);
                } else {
                    print_xdebug(&decode::<XdebugInfo>(v)?);
                }
            }
            XdebugCmd::Remove => {
                let v = call(&client, Request::RemoveXdebug).await?;
                if json {
                    print_json(&v);
                } else {
                    println!("xdebug disabled and the extension removed");
                }
            }
        },

        Command::Site { cmd } => match cmd {
            SiteCmd::Ls => {
                let v = call(&client, Request::GetProjects).await?;
                if json {
                    print_json(&v);
                } else {
                    print_projects(&decode::<Vec<Project>>(v)?);
                }
            }
            SiteCmd::Add {
                name,
                php,
                ssl,
                app_type,
                path,
                wp_title,
                wp_admin_user,
                wp_admin_email,
            } => {
                let wordpress = if app_type.as_deref() == Some("wordpress")
                    && (wp_title.is_some() || wp_admin_user.is_some() || wp_admin_email.is_some())
                {
                    let missing = missing_wordpress_flags(
                        wp_title.as_deref(),
                        wp_admin_user.as_deref(),
                        wp_admin_email.as_deref(),
                    );
                    if !missing.is_empty() {
                        bail!(
                            "An automatic WordPress install also needs {}",
                            missing.join(", ")
                        );
                    }
                    Some(WordPressSetupOptions {
                        install_mode: "wpcli".into(),
                        site_title: wp_title,
                        admin_user: wp_admin_user,
                        admin_password: Some(read_wp_admin_password()?),
                        admin_email: wp_admin_email,
                        blog_public: None,
                        locale: None,
                        core_version: None,
                        pretty_permalinks: None,
                    })
                } else {
                    None
                };
                let input = CreateProjectInput {
                    name,
                    php_version: php,
                    root_path: path,
                    ssl_enabled: Some(ssl),
                    app_type,
                    wordpress,
                    laravel: None,
                    extra_domains: None,
                };
                let v = call(&client, Request::CreateProject { input }).await?;
                if json {
                    print_json(&v);
                } else {
                    let p = decode::<Project>(v)?;
                    let scheme = if p.ssl_enabled { "https" } else { "http" };
                    println!("Created {} → {scheme}://{}", p.name, p.domain);
                }
            }
            SiteCmd::Update { site, name, php, ssl, node } => {
                let target = find_site(&client, &site).await?;
                let node = match node.as_deref() {
                    Some("detect") => {
                        let v = call(&client, Request::DetectProjectNode { id: target.id.clone() }).await?;
                        let found = decode::<NodeDetection>(v.clone())?;
                        if json && name.is_none() && php.is_none() && ssl.is_none() {
                            print_json(&v);
                            return Ok(());
                        }
                        print_node_detection(&target.name, &found);
                        if name.is_none() && php.is_none() && ssl.is_none() {
                            return Ok(());
                        }
                        None
                    }
                    Some("global") => Some(String::new()),
                    other => other.map(str::to_owned),
                };
                if let Some(version) = php.as_deref() {
                    let v = call(
                        &client,
                        Request::CheckProjectPhp { id: target.id.clone(), php_version: version.to_owned() },
                    )
                    .await?;
                    if let Some(warning) = decode::<PhpCompatibility>(v)?.warning {
                        eprintln!("warning: {warning}");
                    }
                }
                let input = UpdateProjectInput {
                    id: target.id.clone(),
                    name,
                    php_version: php,
                    ssl_enabled: ssl,
                    extra_domains: None,
                    node_version: node,
                };
                let v = call(&client, Request::UpdateProject { input }).await?;
                if json {
                    print_json(&v);
                } else {
                    let p = decode::<Project>(v)?;
                    let scheme = if p.ssl_enabled { "https" } else { "http" };
                    println!("Updated {} → {scheme}://{}", p.name, p.domain);
                }
            }
            SiteCmd::Templates => {
                let v = call(&client, Request::ListAppTemplates).await?;
                if json {
                    print_json(&v);
                } else {
                    for t in decode::<Vec<AppTemplate>>(v)? {
                        println!("{:<12} {}  (min PHP {})", t.id, t.display_name, t.min_php);
                    }
                }
            }
            SiteCmd::Rm { site, yes } => {
                let target = find_site(&client, &site).await?;
                let question = site_delete_question(
                    &target.name,
                    target.created_database.as_deref(),
                    &target.root_path,
                );
                if !confirm(yes, &question)? {
                    eprintln!("aborted");
                    std::process::exit(1);
                }
                let mut events = client.subscribe();
                call(&client, Request::DeleteProject { id: target.id.clone() }).await?;
                println!("Deleted {}", target.domain);
                let grace = if target.created_database.is_some() {
                    DELETE_WARNING_GRACE
                } else {
                    Duration::ZERO
                };
                for message in drain_project_warnings(&mut events, &target.domain, grace).await {
                    eprintln!("warning: {message}");
                }
            }
        },

        Command::Binary { cmd } => match cmd {
            BinaryCmd::Ls => {
                let v = call(&client, Request::GetBinaries).await?;
                if json {
                    print_json(&v);
                } else {
                    for b in decode::<Vec<InstalledBinary>>(v)? {
                        println!("{:<16} {}", b.name, b.version);
                    }
                }
            }
            BinaryCmd::Available => {
                let v = call(&client, Request::ListAvailableBinaries).await?;
                if json {
                    print_json(&v);
                } else {
                    for b in decode::<Vec<AvailableBinary>>(v)? {
                        println!("{:<16} {}", b.name, b.version);
                    }
                }
            }
            BinaryCmd::Install { name } => {
                eprintln!("Installing {name}…");
                run_install_job(
                    &client,
                    &name,
                    Request::InstallBinaryJob { name: name.clone() },
                    "Installed",
                    json,
                )
                .await?;
            }
            BinaryCmd::Reinstall { name } => {
                eprintln!("Reinstalling {name}…");
                run_install_job(
                    &client,
                    &name,
                    Request::ReinstallBinaryJob { name: name.clone() },
                    "Reinstalled",
                    json,
                )
                .await?;
            }
            BinaryCmd::Rm { name } => remove_binary(&client, &name, json).await?,
        },

        Command::Db { engine, cmd } => match cmd {
            DbCmd::Ls => {
                let v = call(&client, Request::db_list(engine)).await?;
                if json {
                    print_json(&v);
                } else {
                    for name in decode::<Vec<String>>(v)? {
                        println!("{name}");
                    }
                }
            }
            DbCmd::Create { name } => {
                call(&client, Request::DbCreate { name: name.clone(), engine }).await?;
                println!("Created database {name} on {}", engine.label());
            }
            DbCmd::Drop { name, yes } => {
                if !confirm(
                    yes,
                    &format!("Drop database {name} on {} and all its tables?", engine.label()),
                )? {
                    eprintln!("aborted");
                    std::process::exit(1);
                }
                call(&client, Request::DbDrop { name: name.clone(), engine }).await?;
                println!("Dropped database {name} from {}", engine.label());
            }
        },

        Command::Logs { service } => stream_logs(&client, service).await,
        Command::Run { site, program, args } => {
            let target = find_site(&client, &site).await?;
            if json {
                let v = call(
                    &client,
                    Request::RunTool { project_id: target.id.clone(), program, args },
                )
                .await?;
                print_json(&v);
            } else {
                let code = path_shims::run_in_site(&client, &target.id, &program, &args).await?;
                if code != 0 {
                    std::process::exit(code);
                }
            }
        }
        Command::Tunnel { cmd } => match cmd {
            TunnelCmd::Start { site, provider } => {
                let provider: TunnelProvider = provider.parse().map_err(|e: String| anyhow!(e))?;
                let target = find_site(&client, &site).await?;
                eprintln!("Starting a tunnel for {} via {}…", target.domain, provider.as_str());
                let v = call(
                    &client,
                    Request::StartTunnel { project_id: target.id.clone(), provider },
                )
                .await?;
                if json {
                    print_json(&v);
                } else {
                    let t = decode::<TunnelInfo>(v)?;
                    println!(
                        "{} → {}",
                        t.domain,
                        t.url.as_deref().unwrap_or("(connecting — see `kaarrot tunnel ls`)")
                    );
                }
            }
            TunnelCmd::Stop { site } => {
                let target = find_site(&client, &site).await?;
                let v = call(&client, Request::StopTunnel { project_id: target.id.clone() }).await?;
                if json {
                    print_json(&v);
                } else if v.is_null() {
                    println!("{} had no tunnel", target.domain);
                } else {
                    println!("Stopped the tunnel for {}", target.domain);
                }
            }
            TunnelCmd::Ls => {
                let v = call(&client, Request::ListTunnels).await?;
                if json {
                    print_json(&v);
                } else {
                    print_tunnels(&decode::<TunnelOverview>(v)?);
                }
            }
            TunnelCmd::Token { token, clear } => {
                let token = if clear {
                    String::new()
                } else {
                    token.ok_or_else(|| anyhow!("give the token, or --clear to forget the saved one"))?
                };
                let v = call(&client, Request::SetNgrokToken { token }).await?;
                if json {
                    print_json(&v);
                } else if decode::<TunnelOverview>(v)?.ngrok_token_saved {
                    println!("ngrok authtoken saved");
                } else {
                    println!("ngrok authtoken forgotten");
                }
            }
        },
        Command::Workers { cmd } => workers_command(&client, json, cmd).await?,
        Command::Mail { cmd } => match cmd {
            MailCmd::Ls => {
                let v = call(&client, Request::MailpitMessages).await?;
                if json {
                    print_json(&v);
                } else {
                    print_mail(&v);
                }
            }
            MailCmd::Show { id } => {
                let v = call(&client, Request::MailpitMessageRaw { id }).await?;
                let raw = v.as_str().unwrap_or("");
                if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
                    print!("{}", out::terminal_safe(&raw.replace("\r\n", "\n")));
                } else {
                    print!("{raw}");
                }
            }
            MailCmd::Rm { id } => {
                call(&client, Request::MailpitDelete { id: id.clone() }).await?;
                println!("Deleted message {id}");
            }
            MailCmd::Clear => {
                call(&client, Request::MailpitClearAll).await?;
                println!("Cleared all captured messages");
            }
        },
        Command::Config { cmd } => match cmd {
            ConfigCmd::Get { key } => {
                let v = call(&client, Request::GetSetting { key }).await?;
                if json {
                    print_json(&v);
                } else {
                    match decode::<Option<String>>(v)? {
                        Some(val) => println!("{val}"),
                        None => eprintln!("(not set)"),
                    }
                }
            }
            ConfigCmd::Set { key, value } => {
                call(&client, Request::SetSetting { key: key.clone(), value: value.clone() }).await?;
                println!("{key} = {value}");
            }
        },
        Command::Doctor => {
            let diagnoses = call(&client, Request::Doctor).await;
            if json {
                let v = diagnoses?;
                print_json(&v);
                exit_if_any_check_failed(&decode::<Vec<Diagnosis>>(v)?);
                return Ok(());
            }

            let ver = call(&client, Request::Version)
                .await
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_else(|| "unknown".into());
            println!("daemon:   reachable (kaarrotd {ver})");
            let list = decode::<Vec<ServiceStatus>>(call(&client, Request::GetStatus).await?)?;
            let running = list.iter().filter(|s| s.running).count();
            let conflicts = list.iter().filter(|s| s.conflict).count();
            print!("services: {running}/{} running", list.len());
            if conflicts > 0 {
                print!(", {conflicts} with a port conflict");
            }
            println!();
            for s in &list {
                if s.conflict {
                    println!(
                        "  ! {} — port {} is held by another process",
                        s.name,
                        s.port.map(|p| p.to_string()).unwrap_or_default()
                    );
                }
            }

            match diagnoses {
                Ok(v) => {
                    let items = decode::<Vec<Diagnosis>>(v)?;
                    print_diagnoses(&items);
                    exit_if_any_check_failed(&items);
                }
                Err(e) => eprintln!("\nchecks:   unavailable — {e}"),
            }
        }
        Command::Shim { tool, args } => {
            let code = path_shims::run_shim(&client, &tool, &args).await?;
            if code != 0 {
                std::process::exit(code);
            }
        }
        Command::Path { .. } => {}
        Command::Completions { .. } => {}
        Command::Daemon { .. } => {}
        Command::Update {
            channel,
            set_channel,
            cached,
            stage,
            apply,
        } => update::run(&client, json, channel, set_channel, cached, stage, apply).await?,
        Command::UninstallCleanup => {
            let v = call(&client, Request::ForgetSystemChanges).await?;
            if json {
                print_json(&v);
            } else {
                let done = decode::<kaarrot_ipc::types::SystemCleanup>(v)?;
                let n = done.hosts_entries_removed;
                println!(
                    "Removed {n} hosts entr{}; the certificate authority {}.",
                    if n == 1 { "y" } else { "ies" },
                    if done.ca_untrusted { "is no longer trusted" } else { "was not trusted" }
                );
            }
        }
        Command::Ssl { cmd } => {
            let v = call(
                &client,
                match cmd {
                    SslCmd::Status => Request::GetRootCaTrusted,
                    SslCmd::Trust => Request::TrustRootCa,
                },
            )
            .await?;
            if json {
                print_json(&v);
            } else if matches!(cmd, SslCmd::Trust) {
                println!("The local certificate authority is now trusted. Restart your browser to pick it up.");
            } else if v.as_bool() == Some(true) {
                println!("The local certificate authority is trusted.");
            } else {
                println!("The local certificate authority is not trusted. Run: kaarrot ssl trust");
            }
        }
        Command::Ping => {
            let v = call(&client, Request::Ping).await?;
            println!("{}", v.as_str().unwrap_or("pong"));
        }
    }

    Ok(())
}

/// Render doctor findings grouped worst-first.
///
/// Grouping is by severity rather than by check, because the question a user
/// opens `doctor` with is "is anything broken", not "what did check 7 say" — and
/// a `Fail` buried under four informational lines answers it badly. Within a
/// group the daemon's order is preserved: it is stable and roughly
/// cause-before-effect.
///
/// Remedies are printed on their own indented line so they can be copied
/// without dragging prose along.
/// The automatic-install flags that were not given (blank counts as missing).
fn missing_wordpress_flags(
    title: Option<&str>,
    user: Option<&str>,
    email: Option<&str>,
) -> Vec<&'static str> {
    [("--wp-title", title), ("--wp-admin-user", user), ("--wp-admin-email", email)]
        .into_iter()
        .filter(|(_, value)| value.is_none_or(|v| v.trim().is_empty()))
        .map(|(flag, _)| flag)
        .collect()
}

/// The WordPress admin password, asked for rather than taken as an argument
/// (an argument is kept in the shell's history and shown in process listings).
/// At a terminal the typing is not echoed; piped — a script — it is the first
/// line of stdin.
fn read_wp_admin_password() -> Result<String> {
    use std::io::{BufRead as _, IsTerminal as _};
    let password = if std::io::stdin().is_terminal() {
        rpassword::prompt_password("WordPress admin password: ")
            .context("could not read the WordPress admin password")?
    } else {
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .context("could not read the WordPress admin password from stdin")?;
        line.trim_end_matches(['\r', '\n']).to_owned()
    };
    if password.is_empty() {
        bail!("A WordPress admin password is required for an automatic install");
    }
    Ok(password)
}

/// Whether a verb that destroys unrecoverable data has to ask first: not when
/// `--yes` was given, and not when stdin is no terminal — a script or a test
/// harness piping the command would otherwise hang on a question nobody can
/// answer, so piped runs go ahead exactly as they did before the question.
fn needs_confirmation(yes_flag: bool, stdin_is_tty: bool) -> bool {
    !yes_flag && stdin_is_tty
}

/// Whether a `[y/N]` answer means yes: `y` or `yes` in any case, surrounding
/// whitespace ignored. Anything else — an empty line, a closed stdin — is no.
fn answer_is_yes(line: &str) -> bool {
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Asks `question` as `question [y/N]` and reads one line, unless
/// `needs_confirmation` says there is nothing to ask; `Ok(true)` lets the
/// command go ahead. The question goes to stderr so it never lands in a
/// redirected stdout.
fn confirm(yes_flag: bool, question: &str) -> Result<bool> {
    use std::io::{BufRead as _, IsTerminal as _, Write as _};
    if !needs_confirmation(yes_flag, std::io::stdin().is_terminal()) {
        return Ok(true);
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush().context("could not write the question")?;
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .context("could not read the answer")?;
    Ok(answer_is_yes(&line))
}

/// What `site rm` asks — the GUI's delete dialog, word for word: everything
/// that goes (the vhost, the hosts entry, and the database Kaarrot created
/// for the site, tables and all) and what stays (the files).
fn site_delete_question(name: &str, created_database: Option<&str>, root_path: &str) -> String {
    let database = match created_database {
        Some(db) => format!(", and permanently deletes its database {db} with all its tables."),
        None => ".".to_owned(),
    };
    format!(
        "Delete {name}? This removes its vhost and hosts entry{database} The files in {root_path} are kept."
    )
}

/// One entry of `binary available` — the fields the table shows. The reply
/// carries more (URL, digest, archive kind); `--json` prints all of it.
#[derive(serde::Deserialize)]
struct AvailableBinary {
    name: String,
    version: String,
}

/// `kaarrot doctor`'s exit status: 1 when any check failed, 0 otherwise
/// (warnings are advice, not failure). Without it a script or CI step could not
/// tell a broken setup from a healthy one — the command exited 0 either way.
/// The same contract the command-line tests pin ("FAIL → exit 1", JSON too).
fn doctor_exit_code(items: &[Diagnosis]) -> i32 {
    i32::from(items.iter().any(|d| d.severity == Severity::Fail))
}

fn exit_if_any_check_failed(items: &[Diagnosis]) {
    let code = doctor_exit_code(items);
    if code != 0 {
        use std::io::Write as _;
        let _ = std::io::stdout().flush();
        std::process::exit(code);
    }
}

fn print_diagnoses(items: &[Diagnosis]) {
    const GROUPS: [(Severity, &str); 3] = [
        (Severity::Fail, "FAIL"),
        (Severity::Warn, "WARN"),
        (Severity::Ok, "OK"),
    ];

    let fails = items.iter().filter(|d| d.severity == Severity::Fail).count();
    let warns = items.iter().filter(|d| d.severity == Severity::Warn).count();
    println!(
        "checks:   {} finding(s) — {fails} failing, {warns} warning",
        items.len()
    );

    for (severity, label) in GROUPS {
        for d in items.iter().filter(|d| d.severity == severity) {
            println!();
            println!("{label:<5} {}", d.title);
            for line in wrap(&d.detail, 72) {
                println!("      {line}");
            }
            if let Some(remedy) = &d.remedy {
                println!("      → {remedy}");
            }
        }
    }
}

/// Greedy word wrap at `width` columns. Words longer than `width` are left
/// intact rather than split — they are paths and commands, and breaking one
/// makes it uncopyable.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() && current.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Render the Mailpit message-list JSON as a compact table (falls back to raw
/// JSON if the shape is unexpected).
fn print_mail(v: &Value) {
    match v.get("messages").and_then(|m| m.as_array()) {
        Some(list) if !list.is_empty() => {
            println!("{:<28} {:<26} SUBJECT", "ID", "FROM");
            for m in list {
                let id = m.get("ID").and_then(|x| x.as_str()).unwrap_or("-");
                let from = m
                    .get("From")
                    .and_then(|f| f.get("Address"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("-");
                let subj = m.get("Subject").and_then(|x| x.as_str()).unwrap_or("");
                let (id, from, subj) =
                    (out::terminal_safe(id), out::terminal_safe(from), out::terminal_safe(subj));
                println!("{id:<28} {from:<26} {subj}");
            }
        }
        Some(_) => println!("(no messages)"),
        None => print_json(v),
    }
}

async fn call(client: &DaemonClient, req: Request) -> Result<Value> {
    client.call(req).await.map_err(|e| anyhow!(e))
}

fn decode<T: serde::de::DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).context("unexpected response from daemon")
}

/// Print an Xdebug report.
///
/// `installed` and `enabled` are shown as separate lines on purpose: they are
/// independent, and "enabled but not installed" is the state that used to look
/// like success while PHP quietly refused to load anything.
fn print_xdebug(i: &XdebugInfo) {
    println!("php:       {} ({})", i.php_version, i.php_build);
    println!("xdebug:    {}", i.xdebug_version);
    println!("installed: {}", if i.installed { "yes" } else { "no" });
    println!("enabled:   {}", if i.enabled { "yes" } else { "no" });
    println!("dll:       {}", i.dll_path);
    if !i.source_url.is_empty() {
        println!("source:    {}", i.source_url);
        println!("sha256:    {}", i.sha256);
    } else {
        println!("source:    (no Xdebug build is published for this PHP build)");
    }
}

/// The site a command names, by name, domain or id.
async fn find_site(client: &DaemonClient, site: &str) -> Result<Project> {
    decode::<Vec<Project>>(call(client, Request::GetProjects).await?)?
        .into_iter()
        .find(|p| p.id == site || p.name == site || p.domain == site)
        .ok_or_else(|| anyhow!("no site matching '{site}' (try `kaarrot site ls`)"))
}

fn parse_worker_kind(raw: &str) -> Result<WorkerKind> {
    raw.parse().map_err(|e: String| anyhow!(e))
}

async fn list_workers(client: &DaemonClient, project_id: &str) -> Result<Vec<WorkerInfo>> {
    decode(call(client, Request::ListWorkers { project_id: project_id.to_owned() }).await?)
}

/// The kinds a `start` / `stop` / `restart` without a kind acts on: the ones
/// kept running, the ones not stopped, the ones up or coming up.
fn default_worker_kinds(list: &[WorkerInfo], verb: WorkerVerb) -> Vec<WorkerKind> {
    list.iter()
        .filter(|w| match verb {
            WorkerVerb::Start => w.enabled,
            WorkerVerb::Stop => w.state != WorkerState::Stopped,
            WorkerVerb::Restart => matches!(
                w.state,
                WorkerState::Running | WorkerState::Starting | WorkerState::BackingOff
            ),
        })
        .map(|w| w.kind)
        .collect()
}

/// The extra arguments as one string, each argument holding a space quoted
/// back the way the daemon splits them.
fn join_worker_args(args: &[String]) -> String {
    args.iter()
        .map(|a| if a.contains(char::is_whitespace) { format!("\"{a}\"") } else { a.clone() })
        .collect::<Vec<_>>()
        .join(" ")
}

async fn worker_verb(
    client: &DaemonClient,
    json: bool,
    site: &str,
    kind: Option<&str>,
    verb: WorkerVerb,
) -> Result<()> {
    let target = find_site(client, site).await?;
    let kinds = match kind {
        Some(k) => vec![parse_worker_kind(k)?],
        None => default_worker_kinds(&list_workers(client, &target.id).await?, verb),
    };
    if kinds.is_empty() {
        let why = match verb {
            WorkerVerb::Start => "no workers are kept running — name one (queue, schedule, horizon) or `kaarrot workers enable`",
            WorkerVerb::Stop => "no workers are running",
            WorkerVerb::Restart => "no workers are running — start one first",
        };
        println!("{}: {why}", target.domain);
        return Ok(());
    }
    let mut done = Vec::new();
    for kind in kinds {
        let project_id = target.id.clone();
        let req = match verb {
            WorkerVerb::Start => Request::StartWorker { project_id, kind },
            WorkerVerb::Stop => Request::StopWorker { project_id, kind },
            WorkerVerb::Restart => Request::RestartWorker { project_id, kind },
        };
        done.push(decode::<WorkerInfo>(call(client, req).await?)?);
    }
    if json {
        print_json(&serde_json::to_value(&done).unwrap_or(Value::Null));
    } else {
        for w in &done {
            println!("{} {}: {}", target.domain, w.kind.as_str(), worker_state_label(w.state));
        }
    }
    Ok(())
}

async fn workers_command(client: &DaemonClient, json: bool, cmd: WorkersCmd) -> Result<()> {
    match cmd {
        WorkersCmd::List { site } => {
            let target = find_site(client, &site).await?;
            let v = call(client, Request::ListWorkers { project_id: target.id.clone() }).await?;
            if json {
                print_json(&v);
            } else {
                print_workers(&target.domain, &decode::<Vec<WorkerInfo>>(v)?);
            }
        }
        WorkersCmd::Start { site, kind } => {
            worker_verb(client, json, &site, kind.as_deref(), WorkerVerb::Start).await?;
        }
        WorkersCmd::Stop { site, kind } => {
            worker_verb(client, json, &site, kind.as_deref(), WorkerVerb::Stop).await?;
        }
        WorkersCmd::Restart { site, kind } => {
            worker_verb(client, json, &site, kind.as_deref(), WorkerVerb::Restart).await?;
        }
        WorkersCmd::Enable { site, kind } => set_worker_enabled(client, json, &site, &kind, true).await?,
        WorkersCmd::Disable { site, kind } => set_worker_enabled(client, json, &site, &kind, false).await?,
        WorkersCmd::Args { site, kind, args, clear } => {
            let target = find_site(client, &site).await?;
            let kind = parse_worker_kind(&kind)?;
            let extra_args = if clear { String::new() } else { join_worker_args(&args) };
            let v = call(
                client,
                Request::SetWorkerArgs { project_id: target.id.clone(), kind, extra_args },
            )
            .await?;
            if json {
                print_json(&v);
            } else {
                let w = decode::<WorkerInfo>(v)?;
                println!("{} {}: {}", target.domain, w.kind.as_str(), w.command);
            }
        }
        WorkersCmd::Logs { site, kind, lines, follow } => {
            let target = find_site(client, &site).await?;
            let kind = match kind {
                Some(k) => parse_worker_kind(&k)?,
                None => list_workers(client, &target.id)
                    .await?
                    .iter()
                    .find(|w| w.enabled)
                    .map_or(WorkerKind::Queue, |w| w.kind),
            };
            worker_logs(client, json, &target, kind, lines, follow).await?;
        }
    }
    Ok(())
}

async fn set_worker_enabled(
    client: &DaemonClient,
    json: bool,
    site: &str,
    kind: &str,
    enabled: bool,
) -> Result<()> {
    let target = find_site(client, site).await?;
    let kind = parse_worker_kind(kind)?;
    let v = call(
        client,
        Request::SetWorkerEnabled { project_id: target.id.clone(), kind, enabled },
    )
    .await?;
    if json {
        print_json(&v);
    } else {
        print_workers(&target.domain, &decode::<Vec<WorkerInfo>>(v)?);
    }
    Ok(())
}

async fn tail_worker(client: &DaemonClient, project_id: &str, kind: WorkerKind, lines: u32) -> Result<Vec<LogLine>> {
    decode(
        call(
            client,
            Request::TailWorkerLog { project_id: project_id.to_owned(), kind, lines },
        )
        .await?,
    )
}

/// Print a worker's log, and with `follow` keep printing what it adds: the
/// tail is polled, and only the lines after the last one shown are printed.
async fn worker_logs(
    client: &DaemonClient,
    json: bool,
    target: &Project,
    kind: WorkerKind,
    lines: u32,
    follow: bool,
) -> Result<()> {
    let first = tail_worker(client, &target.id, kind, lines).await?;
    if json && !follow {
        print_json(&serde_json::to_value(&first).unwrap_or(Value::Null));
        return Ok(());
    }
    if first.is_empty() && !follow {
        println!("The {} worker of {} has not logged anything yet", kind.as_str(), target.domain);
    }
    for line in &first {
        print_worker_line(line);
    }
    if !follow {
        return Ok(());
    }
    let mut last = first.last().cloned();
    loop {
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
            _ = tokio::signal::ctrl_c() => return Ok(()),
        }
        let recent = tail_worker(client, &target.id, kind, 500).await?;
        let start = last
            .as_ref()
            .and_then(|l| {
                recent
                    .iter()
                    .rposition(|r| r.timestamp == l.timestamp && r.message == l.message)
            })
            .map_or(0, |i| i + 1);
        for line in recent.iter().skip(start) {
            print_worker_line(line);
        }
        if let Some(newest) = recent.last() {
            last = Some(newest.clone());
        }
    }
}

fn print_worker_line(line: &LogLine) {
    let time = line.timestamp.get(11..19).unwrap_or(&line.timestamp);
    println!("{time} {:<5} {}", line.level.as_str(), line.message);
}

fn worker_state_label(state: WorkerState) -> &'static str {
    match state {
        WorkerState::Stopped => "stopped",
        WorkerState::Starting => "starting",
        WorkerState::Running => "running",
        WorkerState::BackingOff => "restarting",
        WorkerState::Failed => "failed",
    }
}

/// `45s`, `12m`, `3h 05m`, `2d 4h`.
fn short_uptime(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60),
        _ => format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3600),
    }
}

fn print_workers(domain: &str, list: &[WorkerInfo]) {
    println!("{domain}");
    println!("  {:<9} {:<8} {:<11} {:<8} {:<7} COMMAND", "WORKER", "KEPT ON", "STATE", "UPTIME", "PID");
    for w in list {
        println!(
            "  {:<9} {:<8} {:<11} {:<8} {:<7} {}",
            w.kind.as_str(),
            if w.enabled { "yes" } else { "no" },
            worker_state_label(w.state),
            w.uptime_secs.map_or_else(|| "-".to_owned(), short_uptime),
            w.pid.map_or_else(|| "-".to_owned(), |p| p.to_string()),
            w.command
        );
        if let Some(why) = &w.blocked {
            println!("  {:<9} unavailable: {why}", "");
        } else if let Some(err) = w.last_error.as_ref().filter(|_| w.state != WorkerState::Running) {
            println!("  {:<9} last error: {err}", "");
        }
    }
}

fn print_tunnels(o: &TunnelOverview) {
    if o.tunnels.is_empty() {
        println!("No tunnels running");
    } else {
        println!("{:<26} {:<11} {:<8} URL", "SITE", "PROVIDER", "STATE");
        for t in &o.tunnels {
            let state = match (t.running, &t.url) {
                (true, Some(_)) => "up",
                (true, None) => "starting",
                (false, _) => "exited",
            };
            println!(
                "{:<26} {:<11} {:<8} {}",
                t.domain,
                t.provider.as_str(),
                state,
                t.url.as_deref().unwrap_or("-")
            );
        }
    }
    let yes = |b: bool| if b { "yes" } else { "no" };
    println!(
        "cloudflared installed: {} · ngrok installed: {} · ngrok token saved: {}",
        yes(o.cloudflared_installed),
        yes(o.ngrok_installed),
        yes(o.ngrok_token_saved)
    );
}

/// The active PHP version label, for commands whose `--php` defaults to it.
async fn active_php(client: &DaemonClient) -> Result<String> {
    decode::<Vec<PhpVersion>>(call(client, Request::GetPhpVersions).await?)?
        .into_iter()
        .find(|p| p.is_active)
        .map(|p| p.version)
        .ok_or_else(|| anyhow!("no active PHP version — pass --php <version>"))
}

fn print_extensions(version: &str, list: &[PhpExtension]) {
    println!("PHP {version}");
    println!("  {:<18} {:<4} {:<7} NOTE", "EXTENSION", "ON", "LOADED");
    for e in list {
        let note = match (&e.locked, e.enabled && !e.loaded) {
            (Some(why), _) => why.clone(),
            (None, true) => "on, but PHP did not load it".to_owned(),
            (None, false) => String::new(),
        };
        println!(
            "  {:<18} {:<4} {:<7} {note}",
            e.name,
            if e.enabled { "on" } else { "-" },
            if e.loaded { "yes" } else { "-" },
        );
    }
}

/// The value an overrides file gives `key`, the last assignment winning (as PHP
/// reads it). `None` when it does not set it.
fn ini_value(text: &str, key: &str) -> Option<String> {
    text.lines().rev().find_map(|l| {
        let l = l.trim();
        if l.starts_with(';') || l.starts_with('#') {
            return None;
        }
        let (k, v) = l.split_once('=')?;
        k.trim().eq_ignore_ascii_case(key).then(|| v.trim().to_owned())
    })
}

/// `text` with `key` set to `value`: the first existing line for it replaced
/// (later duplicates dropped, so the new value is the one PHP reads), or a new
/// line appended.
fn ini_with(text: &str, key: &str, value: &str) -> String {
    let line = format!("{key} = {value}");
    let mut out: Vec<String> = Vec::new();
    let mut placed = false;
    for l in text.lines() {
        let t = l.trim();
        let is_key = !t.starts_with(';')
            && t.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key));
        if is_key {
            if !placed {
                out.push(line.clone());
                placed = true;
            }
        } else {
            out.push(l.to_owned());
        }
    }
    if !placed {
        out.push(line);
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    joined
}

/// `text` without any line setting `key`.
fn ini_without(text: &str, key: &str) -> String {
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| {
            let t = l.trim();
            t.starts_with(';')
                || !t.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        })
        .collect();
    if kept.is_empty() {
        String::new()
    } else {
        format!("{}\n", kept.join("\n"))
    }
}

/// Save the php.ini overrides (the daemon checks them first), then restart
/// PHP when it runs so the change is live. Returns whether it restarted.
async fn save_php_overrides(client: &DaemonClient, content: String) -> Result<bool> {
    call(client, Request::WritePhpUserIni { content }).await?;
    let running = decode::<Vec<ServiceStatus>>(call(client, Request::GetStatus).await?)?
        .iter()
        .any(|s| s.name == "php" && s.running);
    if running {
        call(client, Request::RestartService { name: "php".into() }).await?;
    }
    Ok(running)
}

/// The registry name of a runtime version: `8.3` → `php-8.3`. A name already
/// carrying the prefix passes through, so `php rm php-8.3` works too.
fn runtime_binary(runtime: &str, version: &str) -> String {
    let prefix = format!("{runtime}-");
    if version.starts_with(&prefix) {
        version.to_owned()
    } else {
        format!("{prefix}{version}")
    }
}

/// Uninstall one registry entry and report it.
async fn remove_binary(client: &DaemonClient, name: &str, json: bool) -> Result<()> {
    let v = call(client, Request::RemoveBinary { name: name.to_owned() }).await?;
    if json {
        print_json(&v);
    } else {
        let b = decode::<InstalledBinary>(v)?;
        println!("Removed {} {}", b.name, b.version);
    }
    Ok(())
}

/// Say what a site's Node version file asked for and what was pinned.
fn print_node_detection(site: &str, found: &NodeDetection) {
    match (&found.file, &found.requested, &found.matched) {
        (None, _, _) => println!("{site} has no .nvmrc or .node-version"),
        (Some(file), Some(req), Some(m)) => println!("{site}: {file} asks for {req} — pinned to Node {m}"),
        (Some(file), req, _) => println!(
            "{site}: {file} asks for {} — no installed Node matches, so nothing changed",
            req.as_deref().unwrap_or("nothing")
        ),
    }
    if let Some(v) = &found.node_version {
        println!("{site} runs Node {v}");
    }
}

fn print_json(v: &Value) {
    println!("{}", serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string()));
}

async fn service_action(client: &DaemonClient, json: bool, req: Request) -> Result<()> {
    let v = call(client, req).await?;
    if json {
        print_json(&v);
    } else {
        let s = decode::<ServiceStatus>(v)?;
        println!("{} → {}", s.name, if s.running { "running" } else { "stopped" });
    }
    Ok(())
}

/// Which bulk lifecycle a [`bulk`] call is driving — selects the event to watch
/// (`ServiceStarted` vs `ServiceStopped`) and the words used in the output.
#[derive(Clone, Copy)]
enum Lifecycle {
    Start,
    Stop,
}

/// Drive a `StartAll` / `StopAll` while rendering live per-service progress.
///
/// The daemon starts services in concurrent dependency tiers and pushes a
/// `ServiceStarted` / `ServiceStopped` event the instant each one flips state.
/// We subscribe *before* sending the request, then print a line per service as
/// its event lands, under a steady spinner — so the terminal is never blank
/// while services come up. In `--json` mode the spinner is skipped and the raw
/// `BulkResult` is printed so stdout stays clean and pipeable.
async fn bulk(client: &DaemonClient, json: bool, req: Request, phase: Lifecycle) -> Result<()> {
    if json {
        print_json(&call(client, req).await?);
        return Ok(());
    }

    let (verb, gerund) = match phase {
        Lifecycle::Start => ("running", "Starting"),
        Lifecycle::Stop => ("stopped", "Stopping"),
    };

    let mut events = client.subscribe();
    let spinner = ProgressBar::new_spinner();
    spinner.set_style(
        ProgressStyle::with_template("{spinner} {msg}")
            .unwrap_or_else(|_| ProgressStyle::default_spinner()),
    );
    spinner.enable_steady_tick(Duration::from_millis(90));
    spinner.set_message(format!("{gerund} services…"));

    let call_fut = call(client, req);
    tokio::pin!(call_fut);

    let mut events_open = true;
    let response = loop {
        tokio::select! {
            result = &mut call_fut => break result,
            ev = events.recv(), if events_open => match ev {
                Ok(event) => {
                    if let Some(name) = lifecycle_name(&event, phase) {
                        spinner.set_message(format!("{gerund} services… {name}"));
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => events_open = false,
            }
        }
    };

    spinner.finish_and_clear();
    let r = decode::<BulkResult>(response?)?;

    for s in &r.statuses {
        eprintln!("{}", service_line(&s.name, verb, s.port));
    }
    println!("{} service(s) {verb}, {} error(s)", r.statuses.len(), r.errors.len());
    for e in &r.errors {
        eprintln!("  {:<10} failed — {}", e.name, e.message);
    }
    Ok(())
}

/// How long `site rm` keeps listening for the daemon's `project:warning`
/// after the delete has replied.
///
/// The warning is emitted while the request is in flight, but the reply and
/// the event reach the connection's writer from different tasks, so they can
/// land in either order; this is the longest the straggler is waited for.
const DELETE_WARNING_GRACE: Duration = Duration::from_millis(300);

/// The `project:warning` notes the daemon pushed about `domain` — for a
/// delete, "deleted, but the database could not be dropped" — in the order
/// they arrived.
///
/// Everything already queued on `events` is taken whatever `grace` is; after
/// that, reading goes on until `grace` has passed or the stream closes. The
/// project is gone either way, so the caller prints these as warnings and
/// still exits 0 — the warning says what is left behind.
async fn drain_project_warnings(
    events: &mut tokio::sync::broadcast::Receiver<Event>,
    domain: &str,
    grace: Duration,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let deadline = tokio::time::sleep(grace);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            biased;
            ev = events.recv() => match ev {
                Ok(event) => {
                    warnings.extend(project_warning_for(&event, domain).map(str::to_owned));
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            () = &mut deadline => break,
        }
    }
    warnings
}

/// The message of a `project:warning` about `domain`; `None` for a warning
/// about another site or any other event.
fn project_warning_for<'a>(event: &'a Event, domain: &str) -> Option<&'a str> {
    match event {
        Event::ProjectWarning(w) if w.domain == domain => Some(&w.message),
        _ => None,
    }
}

/// Format one `  <service>  <verb> (:port)` result line.
fn service_line(name: &str, verb: &str, port: Option<u16>) -> String {
    let port = port.map(|p| format!(" (:{p})")).unwrap_or_default();
    format!("  {name:<10} {verb}{port}")
}

/// The service name from a `ServiceStarted` / `ServiceStopped` event when it
/// matches the lifecycle phase we're driving; `None` for any other event.
fn lifecycle_name(event: &Event, phase: Lifecycle) -> Option<&str> {
    match (phase, event) {
        (Lifecycle::Start, Event::ServiceStarted(s)) => Some(&s.name),
        (Lifecycle::Stop, Event::ServiceStopped(s)) => Some(&s.name),
        _ => None,
    }
}

/// Run an install as a daemon *job*: start it, then poll until it settles.
///
/// Preferred over [`install_with_progress`] for anything long. That path holds
/// one request open for the whole download and reads progress from the event
/// broadcast, which drops messages for a subscriber that falls behind — the
/// `Lagged` arm there has nothing it can do but ignore them. A job buffers its
/// output against a cursor instead, so every line is accounted for: the cursor
/// counts lines *ever produced*, and a jump means "you lost some" rather than a
/// silently stitched gap.
///
/// It also makes the work interruptible. Ctrl-C asks the daemon to cancel and
/// then keeps polling to a terminal state, rather than killing the client and
/// orphaning a half-written install directory on the server.
///
/// The byte-level progress bar still comes from the event stream, which is the
/// right split: the bar is a convenience and may miss frames, while the job is
/// the source of truth for whether the install actually happened.
async fn run_install_job(
    client: &DaemonClient,
    name: &str,
    request: Request,
    verb: &str,
    json: bool,
) -> Result<()> {
    let started: JobStarted = decode(call(client, request).await?)?;
    let job_id = started.job_id;

    let mut cursor = 0u64;
    let mut cancelling = false;
    loop {
        let progress: JobProgress = decode(
            call(
                client,
                Request::JobStatus {
                    job_id: job_id.clone(),
                    cursor,
                },
            )
            .await?,
        )?;

        for line in &progress.log {
            println!("{line}");
        }
        cursor = progress.next_cursor;

        match progress.state {
            JobState::Succeeded => return render_job_result(client, name, verb, json).await,
            JobState::Failed => {
                let why = progress.error.unwrap_or_else(|| "install failed".to_owned());
                return Err(anyhow!(why));
            }
            JobState::Cancelled => return Err(anyhow!("{verb} cancelled")),
            JobState::Running if cancelling => {
                tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
            }
            JobState::Running => {
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)) => {}
                    _ = tokio::signal::ctrl_c() => {
                        eprintln!("cancelling…");
                        cancelling = true;
                        let _ = call(client, Request::JobCancel { job_id: job_id.clone() }).await;
                    }
                }
            }
        }
    }
}

/// After a successful install job, report what actually landed.
///
/// A job's terminal poll carries no payload, so the installed record is read
/// back rather than inferred — if the name is not in the list afterwards, say
/// so plainly instead of printing a version we did not verify.
async fn render_job_result(
    client: &DaemonClient,
    name: &str,
    verb: &str,
    json: bool,
) -> Result<()> {
    let v = call(client, Request::GetBinaries).await?;
    let installed = decode::<Vec<InstalledBinary>>(v)?
        .into_iter()
        .find(|b| b.name == name);
    match installed {
        Some(b) if json => print_json(&serde_json::to_value(b)?),
        Some(b) => println!("{verb} {} {}", b.name, b.version),
        None => println!("{verb} {name}"),
    }
    Ok(())
}

/// How often a running job is polled. Short enough that output feels live,
/// long enough not to spin the daemon for a multi-minute download.
const POLL_INTERVAL_MS: u64 = 400;

/// Send an install request while rendering the daemon's live `BinaryDownload`
/// progress on stderr, then return the final response value. Progress is drawn
/// on stderr (a one-line, `\r`-updated bar) so `--json` stdout stays clean and
/// pipeable. Falls back to just the spinner-less request if the daemon never
/// reports progress (e.g. the server didn't send a Content-Length).
#[allow(dead_code, reason = "kept as the non-job path while jobs bed in")]
async fn install_with_progress(client: &DaemonClient, name: &str, request: Request) -> Result<Value> {
    use std::io::Write;

    let mut events = client.subscribe();
    let call_fut = call(client, request);
    tokio::pin!(call_fut);

    let mut drew_bar = false;
    let mut events_open = true;
    loop {
        tokio::select! {
            result = &mut call_fut => {
                if drew_bar {
                    eprintln!();
                }
                return result;
            }
            ev = events.recv(), if events_open => match ev {
                Ok(Event::BinaryDownload(p)) if p.name == name => {
                    drew_bar = true;
                    if p.total_bytes > 0 {
                        const WIDTH: usize = 24;
                        let filled = (p.progress_pct as usize * WIDTH) / 100;
                        let bar: String = std::iter::repeat_n('#', filled)
                            .chain(std::iter::repeat_n('-', WIDTH - filled))
                            .collect();
                        eprint!("\r  [{bar}] {:>3}%", p.progress_pct);
                    } else {
                        let mb = p.downloaded_bytes as f64 / (1024.0 * 1024.0);
                        eprint!("\r  downloaded {mb:.1} MB");
                    }
                    let _ = std::io::stderr().flush();
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => events_open = false,
            }
        }
    }
}

/// Render the `InstalledBinary` reply from an install/reinstall as either raw
/// JSON or a one-line `<verb> <name> <version>` summary.
fn render_installed(v: Value, json: bool, verb: &str) -> Result<()> {
    if json {
        print_json(&v);
    } else {
        let b = decode::<InstalledBinary>(v)?;
        println!("{verb} {} {}", b.name, b.version);
    }
    Ok(())
}

fn print_services(list: &[ServiceStatus]) {
    println!("{:<12} {:<9} {:>6} {:>9}", "SERVICE", "STATE", "PORT", "MEM (MB)");
    for s in list {
        let state = if s.running {
            "running"
        } else if s.conflict {
            "conflict"
        } else {
            "stopped"
        };
        let port = s.port.map(|p| p.to_string()).unwrap_or_else(|| "-".into());
        let mem = s.memory_mb.map(|m| m.to_string()).unwrap_or_else(|| "-".into());
        println!("{:<12} {:<9} {:>6} {:>9}", s.name, state, port, mem);
    }
}

fn print_projects(list: &[Project]) {
    println!("{:<20} {:<26} {:<5} {:<7} SSL", "NAME", "DOMAIN", "PHP", "NODE");
    for p in list {
        println!(
            "{:<20} {:<26} {:<5} {:<7} {}",
            p.name,
            p.domain,
            p.php_version,
            p.node_version.as_deref().unwrap_or("global"),
            if p.ssl_enabled { "on" } else { "off" }
        );
    }
}

async fn stream_logs(client: &DaemonClient, service: Option<String>) {
    let mut events = client.subscribe();
    match &service {
        Some(s) => eprintln!("Streaming logs for {s} (Ctrl-C to stop)…"),
        None => eprintln!("Streaming all service logs (Ctrl-C to stop)…"),
    }
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            recv = events.recv() => match recv {
                Ok(Event::ServiceLog(l)) => {
                    if service.as_ref().is_none_or(|s| *s == l.service) {
                        println!("[{}] {:<8} {:<5} {}", l.timestamp, l.service, l.level, l.message);
                    }
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kaarrot_ipc::base::DiagnosisCode;

    fn finding(severity: Severity) -> Diagnosis {
        Diagnosis {
            code: DiagnosisCode::NoSites,
            severity,
            title: String::new(),
            detail: String::new(),
            remedy: None,
        }
    }

    #[test]
    fn a_daemon_of_another_version_or_build_is_warned_about() {
        assert_eq!(version_warning("0.1.0", true, true), None);
        let other_version = version_warning("0.0.9", false, true).unwrap();
        assert!(
            other_version.contains("is version 0.0.9 and this kaarrot is"),
            "{other_version}"
        );
        let other_build = version_warning("0.1.0", true, false).unwrap();
        assert!(
            other_build.contains("is a different build of version 0.1.0"),
            "{other_build}"
        );
        assert!(other_build.contains("kaarrot daemon stop"), "{other_build}");
        assert_eq!(version_warning("0.0.9", false, false), Some(other_version));
    }

    #[test]
    fn missing_wordpress_flags_are_named_before_any_password_is_asked() {
        assert!(missing_wordpress_flags(Some("Blog"), Some("admin"), Some("a@b.test")).is_empty());
        assert_eq!(
            missing_wordpress_flags(Some("Blog"), None, Some("  ")),
            vec!["--wp-admin-user", "--wp-admin-email"]
        );
    }

    /// The flag is gone: clap refuses it rather than quietly accepting a
    /// password on the command line.
    #[test]
    fn the_password_flag_no_longer_exists() {
        let parsed = Cli::try_parse_from([
            "kaarrot", "site", "add", "blog", "--php", "8.4", "--type", "wordpress",
            "--wp-admin-pass", "secret",
        ]);
        assert!(parsed.is_err());
    }

    #[test]
    fn doctor_fails_only_when_a_check_failed() {
        assert_eq!(doctor_exit_code(&[]), 0);
        assert_eq!(doctor_exit_code(&[finding(Severity::Ok), finding(Severity::Warn)]), 0);
        assert_eq!(doctor_exit_code(&[finding(Severity::Ok), finding(Severity::Fail)]), 1);
    }

    fn project_warning(domain: &str, message: &str) -> Event {
        Event::ProjectWarning(kaarrot_ipc::event::ProjectWarning {
            domain: domain.to_owned(),
            message: message.to_owned(),
        })
    }

    #[test]
    fn only_a_warning_about_the_deleted_site_is_a_warning_for_it() {
        let ours = project_warning("shop.test", "the database was kept");
        assert_eq!(project_warning_for(&ours, "shop.test"), Some("the database was kept"));
        let theirs = project_warning("blog.test", "something else");
        assert_eq!(project_warning_for(&theirs, "shop.test"), None);
        let other_kind = Event::DatabaseDropped(kaarrot_ipc::event::DatabaseChanged {
            name: "db_shop".to_owned(),
            engine: kaarrot_ipc::types::DbEngine::Mysql,
        });
        assert_eq!(project_warning_for(&other_kind, "shop.test"), None);
    }

    /// The daemon pushes the "deleted, but the database could not be dropped"
    /// note while the delete is in flight; `site rm` has to print it, not just
    /// "Deleted". Everything queued is taken, other sites' warnings are not,
    /// and a closed stream ends the wait before the grace does.
    #[tokio::test]
    async fn site_rm_gathers_the_warnings_the_delete_left_behind() {
        let (tx, mut events) = tokio::sync::broadcast::channel(8);
        tx.send(project_warning("blog.test", "not ours")).unwrap();
        tx.send(project_warning("shop.test", "database `db_shop` could not be dropped"))
            .unwrap();
        tx.send(Event::DatabaseDropped(kaarrot_ipc::event::DatabaseChanged {
            name: "other".to_owned(),
            engine: kaarrot_ipc::types::DbEngine::Mysql,
        }))
        .unwrap();
        tx.send(project_warning("shop.test", "a second note")).unwrap();
        drop(tx);

        let warnings =
            drain_project_warnings(&mut events, "shop.test", Duration::from_secs(30)).await;
        assert_eq!(
            warnings,
            vec![
                "database `db_shop` could not be dropped".to_owned(),
                "a second note".to_owned()
            ]
        );
    }

    /// A site without a database waits for nothing — but still prints a
    /// warning that had already arrived.
    #[tokio::test]
    async fn a_zero_grace_still_drains_what_already_arrived() {
        let (tx, mut events) = tokio::sync::broadcast::channel(8);
        tx.send(project_warning("shop.test", "already here")).unwrap();

        let warnings = drain_project_warnings(&mut events, "shop.test", Duration::ZERO).await;
        assert_eq!(warnings, vec!["already here".to_owned()]);
        drop(tx);
    }

    #[test]
    fn runtime_versions_map_to_their_registry_names() {
        assert_eq!(runtime_binary("php", "8.3"), "php-8.3");
        assert_eq!(runtime_binary("php", "php-8.3"), "php-8.3");
        assert_eq!(runtime_binary("node", "22"), "node-22");
    }

    #[test]
    fn ini_overrides_are_read_and_rewritten_line_by_line() {
        let text = "; mine\nmemory_limit = 256M\nupload_max_filesize=8M\nmemory_limit=1G\n";
        assert_eq!(ini_value(text, "memory_limit").as_deref(), Some("1G"), "last one wins");
        assert_eq!(ini_value(text, "post_max_size"), None);
        let next = ini_with(text, "memory_limit", "512M");
        assert_eq!(next, "; mine\nmemory_limit = 512M\nupload_max_filesize=8M\n");
        assert_eq!(ini_with("", "display_errors", "Off"), "display_errors = Off\n");
        assert_eq!(ini_without(text, "memory_limit"), "; mine\nupload_max_filesize=8M\n");
        assert_eq!(ini_without("memory_limit=1G", "memory_limit"), "");
    }

    #[test]
    fn the_php_ext_and_ini_verbs_parse() {
        for argv in [
            vec!["kaarrot", "php", "ext", "ls"],
            vec!["kaarrot", "php", "ext", "on", "intl", "--php", "8.3"],
            vec!["kaarrot", "php", "ext", "off", "gd"],
            vec!["kaarrot", "php", "ini", "get"],
            vec!["kaarrot", "php", "ini", "get", "memory_limit"],
            vec!["kaarrot", "php", "ini", "set", "memory_limit", "512M"],
            vec!["kaarrot", "php", "ini", "unset", "memory_limit"],
            vec!["kaarrot", "tunnel", "start", "shop"],
            vec!["kaarrot", "tunnel", "start", "shop", "--provider", "ngrok"],
            vec!["kaarrot", "tunnel", "stop", "shop"],
            vec!["kaarrot", "tunnel", "ls"],
            vec!["kaarrot", "tunnel", "token", "abc"],
            vec!["kaarrot", "tunnel", "token", "--clear"],
            vec!["kaarrot", "site", "update", "shop", "--node", "22"],
        ] {
            assert!(Cli::try_parse_from(&argv).is_ok(), "{argv:?}");
        }
    }

    #[test]
    fn the_rm_verbs_parse() {
        for argv in [
            ["kaarrot", "binary", "rm", "redis"],
            ["kaarrot", "php", "rm", "8.3"],
            ["kaarrot", "node", "rm", "22"],
        ] {
            assert!(Cli::try_parse_from(argv).is_ok(), "{argv:?}");
        }
    }

    /// The two verbs that destroy unrecoverable data take `--yes` / `-y`;
    /// without it the flag reads false, so the question is asked.
    #[test]
    fn site_rm_and_db_drop_take_a_yes_flag() {
        let short = Cli::try_parse_from(["kaarrot", "site", "rm", "shop", "-y"]).unwrap();
        assert!(matches!(
            short.command,
            Command::Site { cmd: SiteCmd::Rm { ref site, yes: true } } if site == "shop"
        ));
        let long = Cli::try_parse_from(["kaarrot", "db", "drop", "x", "--yes"]).unwrap();
        assert!(matches!(
            long.command,
            Command::Db { cmd: DbCmd::Drop { ref name, yes: true }, .. } if name == "x"
        ));
        let asked = Cli::try_parse_from(["kaarrot", "db", "drop", "x"]).unwrap();
        assert!(matches!(asked.command, Command::Db { cmd: DbCmd::Drop { yes: false, .. }, .. }));
    }

    /// `kaarrot db` targets MySQL unless told otherwise, and `--engine` is
    /// accepted before or after the verb.
    #[test]
    fn db_commands_pick_their_server_with_engine() {
        let engine = |argv: &[&str]| match Cli::try_parse_from(argv).unwrap().command {
            Command::Db { engine, .. } => engine,
            _ => panic!("not a db command: {argv:?}"),
        };
        assert_eq!(engine(&["kaarrot", "db", "ls"]), DbEngine::Mysql);
        assert_eq!(engine(&["kaarrot", "db", "--engine", "mariadb", "ls"]), DbEngine::Mariadb);
        assert_eq!(engine(&["kaarrot", "db", "create", "shop", "-e", "postgres"]), DbEngine::Postgres);
        assert_eq!(engine(&["kaarrot", "db", "ls", "--engine", "pgsql"]), DbEngine::Postgres);
        assert!(Cli::try_parse_from(["kaarrot", "db", "--engine", "sqlite", "ls"]).is_err());
    }

    /// `--yes` and a piped stdin each skip the question; only an interactive
    /// run without the flag is asked.
    #[test]
    fn only_an_interactive_run_without_yes_is_asked() {
        assert!(needs_confirmation(false, true));
        assert!(!needs_confirmation(true, true));
        assert!(!needs_confirmation(false, false));
        assert!(!needs_confirmation(true, false));
    }

    /// `y` / `yes` in any case, trimmed, is yes; everything else — including
    /// the empty line a bare Enter gives — is no, the `[y/N]` default.
    #[test]
    fn only_y_or_yes_means_yes() {
        for line in ["y", "Y", "yes", "YES", " Yes \n", "y\r\n"] {
            assert!(answer_is_yes(line), "{line:?}");
        }
        for line in ["", "\n", "n", "N", "no", "yep", "ye", "y es", "yes please"] {
            assert!(!answer_is_yes(line), "{line:?}");
        }
    }

    /// The question mirrors the GUI's delete dialog: it names the database
    /// only when Kaarrot created one, and always says the files stay.
    #[test]
    fn the_site_rm_question_says_what_goes_and_what_stays() {
        assert_eq!(
            site_delete_question("shop", Some("db_shop"), "D:\\www\\shop"),
            "Delete shop? This removes its vhost and hosts entry, and permanently deletes \
             its database db_shop with all its tables. The files in D:\\www\\shop are kept."
        );
        assert_eq!(
            site_delete_question("blog", None, "D:\\www\\blog"),
            "Delete blog? This removes its vhost and hosts entry. The files in D:\\www\\blog are kept."
        );
    }

    #[test]
    fn available_binaries_decode_from_the_daemon_reply() {
        let reply = serde_json::json!([
            {"archive": "Zip", "name": "apache", "sha256": "ab", "url": "https://x", "version": "2.4.68"}
        ]);
        let list = decode::<Vec<AvailableBinary>>(reply).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].name.as_str(), list[0].version.as_str()), ("apache", "2.4.68"));
    }
}
