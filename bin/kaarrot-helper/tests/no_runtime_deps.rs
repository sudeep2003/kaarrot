#[test]
fn no_http_or_openssl_in_runtime_graph() {
    kaarrot_depcheck::DepGraph::for_package("kaarrot-helper").assert_none_of(&[
        "reqwest",
        "hyper",
        "openssl",
        "openssl-sys",
        "native-tls",
    ]);
}

#[test]
fn no_tls_or_database_stack() {
    kaarrot_depcheck::DepGraph::for_package("kaarrot-helper").assert_none_of(&[
        "kaarrot-tls",
        "rcgen",
        "sqlx",
        "sqlx-core",
        "sqlx-mysql",
        "sqlx-sqlite",
    ]);
}
