pub use kaarrot_core::AppTemplate;

#[derive(Clone, Copy, Debug)]
pub enum AppSetup {
    None,
    WordPress,
    Laravel,
    Symfony,
    CakePhp,
    Drupal,
}

#[derive(Clone, Debug)]
pub struct AppSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    pub public_dir: Option<&'static str>,
    pub min_php: &'static str,
    pub method: InstallMethod,
    pub setup: AppSetup,
}

#[derive(Clone, Debug)]
pub enum InstallMethod {
    Blank,
    WordPressArchive,
    ComposerCreate { package: &'static str, post_artisan: bool },
}

const TEMPLATES: &[AppSpec] = &[
    AppSpec {
        id: "blank",
        display_name: "Blank PHP project",
        description: "Empty folder with a starter index.php",
        public_dir: None,
        min_php: "8.1",
        method: InstallMethod::Blank,
        setup: AppSetup::None,
    },
    AppSpec {
        id: "wordpress",
        display_name: "WordPress",
        description: "Latest WordPress from wordpress.org",
        public_dir: None,
        min_php: "8.1",
        method: InstallMethod::WordPressArchive,
        setup: AppSetup::WordPress,
    },
    AppSpec {
        id: "laravel",
        display_name: "Laravel",
        description: "Fresh Laravel app via Composer",
        public_dir: Some("public"),
        min_php: "8.3",
        method: InstallMethod::ComposerCreate {
            package: "laravel/laravel",
            post_artisan: true,
        },
        setup: AppSetup::Laravel,
    },
    AppSpec {
        id: "symfony",
        display_name: "Symfony",
        description: "Symfony skeleton via Composer",
        public_dir: Some("public"),
        min_php: "8.4",
        method: InstallMethod::ComposerCreate {
            package: "symfony/skeleton",
            post_artisan: false,
        },
        setup: AppSetup::Symfony,
    },
    AppSpec {
        id: "cakephp",
        display_name: "CakePHP",
        description: "CakePHP app skeleton via Composer",
        public_dir: Some("webroot"),
        min_php: "8.2",
        method: InstallMethod::ComposerCreate {
            package: "cakephp/app",
            post_artisan: false,
        },
        setup: AppSetup::CakePhp,
    },
    AppSpec {
        id: "drupal",
        display_name: "Drupal",
        description: "Drupal recommended project via Composer",
        public_dir: Some("web"),
        min_php: "8.3",
        method: InstallMethod::ComposerCreate {
            package: "drupal/recommended-project",
            post_artisan: false,
        },
        setup: AppSetup::Drupal,
    },
];

pub fn find(id: &str) -> Option<&'static AppSpec> {
    TEMPLATES.iter().find(|t| t.id == id)
}

pub fn needs_running_services(id: &str) -> bool {
    find(id).is_some_and(|t| !matches!(t.setup, AppSetup::None))
}

pub fn requires_composer(id: &str) -> bool {
    find(id).is_some_and(|t| matches!(t.method, InstallMethod::ComposerCreate { .. }))
}

pub fn list_templates() -> Vec<AppTemplate> {
    TEMPLATES
        .iter()
        .map(|t| AppTemplate {
            id: t.id.into(),
            display_name: t.display_name.into(),
            description: t.description.into(),
            public_dir: t.public_dir.map(str::to_string),
            min_php: t.min_php.into(),
            requires_composer: matches!(t.method, InstallMethod::ComposerCreate { .. }),
        })
        .collect()
}
