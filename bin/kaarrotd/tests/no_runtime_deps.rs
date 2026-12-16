#[test]
fn no_forbidden_crates_in_runtime_graph_and_unique_versions() {
    let graph = kaarrot_depcheck::DepGraph::for_package("kaarrotd");
    graph.assert_none_of(&[
        "openssl",
        "openssl-sys",
        "native-tls",
        "hyper-tls",
        "tokio-native-tls",
        "fs2",
    ]);
    graph.assert_at_most_one_version_each(&["hyper", "rustls", "tokio", "time"]);
}
