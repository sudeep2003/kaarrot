use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use kaarrot_core::domain::PhpVersion;

pub type JobId = String;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateSiteSpec {
    pub name: String,
    pub parent_dir: PathBuf,
    pub php: PhpVersion,
    pub secure: bool,
    pub framework: Framework,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "framework", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Framework {
    Laravel {
        options: LaravelOptions,
    },
    Wordpress {
        options: WordPressOptions,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct LaravelOptions {
    pub starter_kit: StarterKit,
    pub auth: AuthProvider,
    pub livewire_class_components: bool,
    pub teams: bool,
    pub testing: Testing,
    pub database: Database,
    pub js: JsRuntime,
    pub git: bool,
    pub boost: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StarterKit {
    None,
    React,
    Vue,
    Livewire,
    Svelte,
    Community(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthProvider {
    Laravel,
    WorkOs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Testing {
    Pest,
    PhpUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Database {
    Sqlite,
    Mysql,
    Mariadb,
    Pgsql,
    Sqlsrv,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JsRuntime {
    Npm,
    Bun,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordPressOptions {
    pub core_version: Option<String>,
    pub locale: String,
    pub admin_user: String,
    pub admin_email: String,
    pub admin_password: String,
    pub site_title: String,
    pub table_prefix: String,
    pub database: WordPressDatabase,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordPressDatabase {
    pub engine: WordPressDbEngine,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WordPressDbEngine {
    Mysql,
    Mariadb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}
