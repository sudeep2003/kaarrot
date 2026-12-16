use std::path::{Path, PathBuf};

use kaarrot_core::DbEngine;

use crate::steps::{CertPaths, LifecycleSteps, VhostRequest};

fn path_text(path: &Path) -> String {
    path.display().to_string()
}

pub(crate) struct VhostRestore {
    pub domain: String,
    pub aliases: Vec<String>,
    pub doc_root: PathBuf,
    pub ssl_enabled: bool,
    pub php_version: String,
}

#[derive(Default)]
pub(crate) struct Created {
    pub directory: Option<PathBuf>,
    pub files_in_existing_directory: Option<PathBuf>,
    pub database: Option<(DbEngine, String)>,
    pub certificate: Option<String>,
    pub vhosts: Option<String>,
    pub restore_vhosts: Option<VhostRestore>,
    pub hosts_entries: Option<String>,
}

impl Created {
    pub(crate) async fn roll_back(self, steps: &dyn LifecycleSteps) -> Vec<String> {
        let mut failures: Vec<String> = Vec::new();

        if let Some(domain) = &self.vhosts {
            if let Err(e) = steps.remove_vhosts(domain).await {
                tracing::warn!("rollback: could not remove the vhost for {domain}: {e}");
                failures.push(format!(
                    "the web-server configuration for `{domain}` could not be removed ({e}) — delete it by hand or create the project again"
                ));
            }
        } else if let Some(restore) = &self.restore_vhosts {
            restore_previous_vhost(steps, restore, &mut failures).await;
        }

        if let Some(domain) = &self.certificate {
            if let Err(e) = steps.remove_cert(domain).await {
                tracing::warn!("rollback: could not remove the certificate for {domain}: {e}");
                failures.push(format!(
                    "the certificate issued for `{domain}` could not be removed ({e})"
                ));
            }
        }

        if let Some((engine, name)) = &self.database {
            if let Err(e) = steps.drop_database(*engine, name).await {
                tracing::warn!("rollback: could not drop the database {name}: {e}");
                failures.push(format!(
                    "the {} database `{name}` could not be dropped ({e}) — drop it by hand; no project uses it",
                    engine.label()
                ));
            }
        }

        if let Some(path) = &self.directory {
            if let Err(e) = steps.remove_dir_all(path).await {
                tracing::warn!("rollback: could not remove {}: {e}", path_text(path));
                failures.push(format!(
                    "the project directory `{}` could not be removed ({e})",
                    path_text(path)
                ));
            }
        }

        if self.vhosts.is_some() || self.restore_vhosts.is_some() {
            steps.reload_web_servers().await;
        }

        let mut notes = Vec::new();
        if let Some(domain) = &self.hosts_entries {
            notes.push(format!(
                "The hosts file was already updated for `{domain}` and any other name this site \
                 answers to, and was left that way: undoing it needs a second administrator \
                 prompt, and this attempt has already asked you for one. Those names now resolve \
                 to a site nothing is serving, which is harmless — saving the project successfully \
                 writes the same entries again, and deleting it removes them."
            ));
        }
        notes.extend(failures);
        if let Some(path) = &self.files_in_existing_directory {
            notes.push(format!(
                "`{}` existed before this attempt and was left untouched, along with anything \
                 scaffolded into it — Kaarrot never deletes a directory it did not create.",
                path_text(path)
            ));
        }
        notes
    }
}

async fn restore_previous_vhost(
    steps: &dyn LifecycleSteps,
    restore: &VhostRestore,
    failures: &mut Vec<String>,
) {
    let cert: Option<CertPaths> = if restore.ssl_enabled {
        match steps.existing_cert(&restore.domain).await {
            Ok(Some(paths)) => Some(paths),
            found => {
                let why = match found {
                    Err(e) => e,
                    _ => "its certificate is no longer on disk".to_owned(),
                };
                tracing::warn!(
                    "rollback: leaving the new vhost for {} in place — {why}",
                    restore.domain
                );
                failures.push(format!(
                    "the previous web-server configuration for `{}` could not be restored ({why}); it now reflects the settings this attempt tried to apply",
                    restore.domain
                ));
                return;
            }
        }
    } else {
        None
    };

    let ssl = cert
        .as_ref()
        .map(|c| (c.cert_path.as_str(), c.key_path.as_str()));
    if let Err(e) = steps
        .write_vhosts(VhostRequest {
            domain: &restore.domain,
            aliases: &restore.aliases,
            doc_root: &restore.doc_root,
            ssl,
            php_version: &restore.php_version,
        })
        .await
    {
        tracing::warn!(
            "rollback: could not restore the vhost for {}: {e}",
            restore.domain
        );
        failures.push(format!(
            "the previous web-server configuration for `{}` could not be restored ({e}); it now reflects the settings this attempt tried to apply",
            restore.domain
        ));
    }
}

pub(crate) fn with_cleanup_notes(original: &str, notes: &[String]) -> String {
    if notes.is_empty() {
        return original.to_owned();
    }
    let body = notes
        .iter()
        .map(|n| format!("- {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{original}\n\nCleanup after the failed attempt:\n{body}")
}
