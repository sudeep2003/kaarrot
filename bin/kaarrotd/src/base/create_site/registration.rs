use std::path::Path;
use std::sync::Arc;

use kaarrot_ipc::base::{CreateSiteSpec, Request, Response};

use crate::base::state::DaemonState;

pub(super) async fn register(
    name: &str,
    parent_dir: &Path,
    project_dir: &Path,
    spec: &CreateSiteSpec,
    state: &Arc<DaemonState>,
) -> Result<(), String> {
    let parent_canon = tokio::fs::canonicalize(parent_dir)
        .await
        .unwrap_or_else(|_| parent_dir.to_path_buf());
    let (is_parked, default_php) = {
        let cfg = state.config.lock().await;
        let parked = cfg
            .parked
            .paths
            .contains(parent_canon.to_string_lossy().as_ref());
        (parked, cfg.php.default)
    };

    if is_parked {
        mutate_ok(
            crate::base::ipc_server::handle_mutation(
                Request::Park {
                    path: parent_dir.to_path_buf(),
                },
                state,
            )
            .await,
        )?;
    } else {
        mutate_ok(
            crate::base::ipc_server::handle_mutation(
                Request::Link {
                    name: name.to_owned(),
                    path: project_dir.to_path_buf(),
                },
                state,
            )
            .await,
        )?;
    }

    if spec.php != default_php {
        mutate_ok(
            crate::base::ipc_server::handle_mutation(
                Request::SetPhp {
                    name: name.to_owned(),
                    version: spec.php,
                },
                state,
            )
            .await,
        )?;
    }
    if spec.secure {
        mutate_ok(
            crate::base::ipc_server::handle_mutation(
                Request::SetSecure {
                    name: name.to_owned(),
                    secure: true,
                },
                state,
            )
            .await,
        )?;
    }
    Ok(())
}

pub(super) fn mutate_ok(resp: Response) -> Result<(), String> {
    match resp {
        Response::Ok => Ok(()),
        Response::Error { message, .. } => Err(message),
        other => Err(format!("unexpected response: {other:?}")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use kaarrot_ipc::base::ErrorCode;

    #[test]
    fn mutate_ok_maps_responses() {
        assert!(mutate_ok(Response::Ok).is_ok());
        assert_eq!(
            mutate_ok(Response::Error {
                code: ErrorCode::Internal,
                message: "boom".to_owned(),
            }),
            Err("boom".to_owned())
        );
        assert!(mutate_ok(Response::JobStarted {
            job_id: "j1".to_owned()
        })
        .is_err());
    }
}
