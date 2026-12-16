pub fn get_log_dir() -> Result<String, String> {
    crate::logging::dir()
        .map(|p| p.display().to_string())
        .ok_or_else(|| {
            "kaarrotd has no writable log directory and is logging to stderr only".to_string()
        })
}
