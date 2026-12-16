#[test]
fn no_forbidden_crates_in_runtime_graph_and_unique_versions() {
    let graph = kaarrot_depcheck::DepGraph::for_package("kaarrot-proxy");
    graph.assert_none_of(&[
        "anyhow",
        "openssl",
        "openssl-sys",
        "native-tls",
        "hyper-tls",
        "tokio-native-tls",
        "webpki-roots",
    ]);
    graph.assert_at_most_one_version_each(&["hyper", "rustls", "tokio", "time"]);
}
