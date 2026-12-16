mod cakephp;
mod context;
mod drupal;
mod env_wiring;
mod laravel;
mod options;
mod salts;
mod symfony;
mod sync;
mod util;
mod wordpress;

pub use options::WordPressSetupOptions;

pub use sync::{sync_site_urls, UrlSync};

pub use context::{SetupContext, SetupResult};

use anyhow::Result;

use super::registry::{AppSetup, AppSpec};

pub async fn run(spec: &AppSpec, ctx: &SetupContext<'_>) -> Result<SetupResult> {
    match spec.setup {
        AppSetup::None => Ok(SetupResult::default()),
        AppSetup::WordPress => wordpress::setup(ctx).await,
        AppSetup::Laravel => laravel::setup(ctx).await,
        AppSetup::Symfony => symfony::setup(ctx).await,
        AppSetup::CakePhp => cakephp::setup(ctx).await,
        AppSetup::Drupal => drupal::setup(ctx).await,
    }
}
