#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use kaarrot_ipc::rpc::{UpdateChannel, UpdateSource};
use kaarrot_platform::ctx::{Ctx, NullSink};
use kaarrotd::update::{self, Feed};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn serve_with<F>(build: F) -> (String, ServerGuard)
where
    F: FnOnce(&str) -> HashMap<String, Vec<u8>>,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let routes = build(&base);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let routes = routes.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                let request = String::from_utf8_lossy(buf.get(..n).unwrap_or_default()).into_owned();
                let path = request
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_owned();
                let response = match routes.get(&path) {
                    Some(body) => {
                        let mut head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        head.extend_from_slice(body);
                        head
                    }
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                let _ = stream.write_all(&response).await;
                let _ = stream.flush().await;
            });
        }
    });
    (base, ServerGuard(handle))
}

async fn serve(routes: HashMap<String, Vec<u8>>) -> (String, ServerGuard) {
    serve_with(|_| routes).await
}

struct ServerGuard(tokio::task::JoinHandle<()>);

impl Drop for ServerGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Signer(minisign::KeyPair);

impl Signer {
    fn new() -> Self {
        Self(minisign::KeyPair::generate_unencrypted_keypair().unwrap())
    }

    fn public_key(&self) -> String {
        self.0.pk.to_base64()
    }

    fn sign(&self, bytes: &[u8]) -> String {
        minisign::sign(
            Some(&self.0.pk),
            &self.0.sk,
            std::io::Cursor::new(bytes),
            Some("kaarrot release fixture"),
            Some("kaarrot test"),
        )
        .unwrap()
        .into_string()
    }
}

fn manifest(stable: &str, artifact_url: &str, artifact_name: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "schema": 1,
        "stable": {
            "tag_name": stable,
            "prerelease": false,
            "draft": false,
            "body": "fixture release",
            "assets": [
                { "name": artifact_name, "browser_download_url": artifact_url, "size": 0 },
                { "name": format!("{artifact_name}.minisig"), "browser_download_url": format!("{artifact_url}.minisig"), "size": 0 },
                { "name": "SHA256SUMS", "browser_download_url": format!("{artifact_url}.sums"), "size": 0 }
            ]
        },
        "rc": null
    }))
    .unwrap()
}

fn ctx_in(dir: &Path) -> Ctx {
    Ctx::with_dirs(dir.to_path_buf(), None, Arc::new(NullSink))
}

async fn store(ctx: &Ctx) -> sqlx::SqlitePool {
    kaarrot_db::sqlite::initialize(ctx).await.unwrap()
}

fn snapshot_on_disk(dir: &Path) -> Option<serde_json::Value> {
    let bytes = std::fs::read(dir.join("cache").join("update-check.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[tokio::test]
async fn a_signed_manifest_is_fetched_verified_and_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = store(&ctx).await;

    let signer = Signer::new();
    let body = manifest(
        "v99.0.1",
        "https://cdn.test/Kaarrot_Windows_x86_64_v99-0-1.zip",
        "Kaarrot_Windows_x86_64_v99-0-1.zip",
    );
    let routes = HashMap::from([
        ("/latest.json".to_owned(), body.clone()),
        (
            "/latest.json.minisig".to_owned(),
            signer.sign(&body).into_bytes(),
        ),
    ]);
    let (base, _guard) = serve(routes).await;

    let feed = Feed {
        manifest_url: format!("{base}/latest.json"),
        public_key: signer.public_key(),
    };
    let status = update::check(&ctx, &db, None, &feed).await.unwrap();

    assert_eq!(status.source, UpdateSource::Live, "this was a real fetch");
    assert_eq!(status.latest_stable.as_deref(), Some("99.0.1"));
    assert!(status.available, "99.0.1 is newer than the running version");
    assert_eq!(status.target.as_deref(), Some("99.0.1"));
    assert_eq!(status.channel, UpdateChannel::Stable);

    let cached = snapshot_on_disk(tmp.path()).expect("the check should have been persisted");
    assert_eq!(cached.get("target").and_then(|v| v.as_str()), Some("99.0.1"));
}

#[tokio::test]
async fn tampering_with_a_signed_manifest_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = store(&ctx).await;

    let signer = Signer::new();
    let genuine = manifest(
        "v99.0.1",
        "https://cdn.test/Kaarrot_Windows_x86_64_v99-0-1.zip",
        "Kaarrot_Windows_x86_64_v99-0-1.zip",
    );
    let signature = signer.sign(&genuine);

    let forged = manifest(
        "v99.9.9",
        "https://evil.test/Kaarrot_Windows_x86_64_v99-9-9.zip",
        "Kaarrot_Windows_x86_64_v99-9-9.zip",
    );
    assert_ne!(genuine, forged, "the fixture must actually differ");

    let routes = HashMap::from([
        ("/latest.json".to_owned(), forged),
        ("/latest.json.minisig".to_owned(), signature.into_bytes()),
    ]);
    let (base, _guard) = serve(routes).await;

    let feed = Feed {
        manifest_url: format!("{base}/latest.json"),
        public_key: signer.public_key(),
    };
    let status = update::check(&ctx, &db, None, &feed).await.unwrap();

    assert!(!status.available, "a forged manifest must not offer an update");
    assert_eq!(status.target, None);
    assert_eq!(status.latest_stable, None, "nothing from it may be believed");
    assert_eq!(status.latest_edge, None);
    assert_eq!(status.checked_at_epoch, None, "this was not a successful check");
    assert!(
        snapshot_on_disk(tmp.path()).is_none(),
        "an unverified manifest must never reach the cache"
    );
}

#[tokio::test]
async fn a_manifest_signed_by_the_wrong_key_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = store(&ctx).await;

    let ours = Signer::new();
    let theirs = Signer::new();
    let body = manifest(
        "v99.0.1",
        "https://evil.test/Kaarrot_Windows_x86_64_v99-0-1.zip",
        "Kaarrot_Windows_x86_64_v99-0-1.zip",
    );
    let routes = HashMap::from([
        ("/latest.json".to_owned(), body.clone()),
        (
            "/latest.json.minisig".to_owned(),
            theirs.sign(&body).into_bytes(),
        ),
    ]);
    let (base, _guard) = serve(routes).await;

    let status = update::check(
        &ctx,
        &db,
        None,
        &Feed {
            manifest_url: format!("{base}/latest.json"),
            public_key: ours.public_key(),
        },
    )
    .await
    .unwrap();

    assert!(!status.available);
    assert_eq!(status.latest_stable, None);
    assert!(snapshot_on_disk(tmp.path()).is_none());
}

#[tokio::test]
async fn an_unreachable_host_falls_back_to_the_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = store(&ctx).await;

    let signer = Signer::new();
    let body = manifest(
        "v99.0.1",
        "https://cdn.test/Kaarrot_Windows_x86_64_v99-0-1.zip",
        "Kaarrot_Windows_x86_64_v99-0-1.zip",
    );
    let routes = HashMap::from([
        ("/latest.json".to_owned(), body.clone()),
        (
            "/latest.json.minisig".to_owned(),
            signer.sign(&body).into_bytes(),
        ),
    ]);
    let (base, guard) = serve(routes).await;
    let feed = Feed {
        manifest_url: format!("{base}/latest.json"),
        public_key: signer.public_key(),
    };
    let live = update::check(&ctx, &db, None, &feed).await.unwrap();
    assert_eq!(live.source, UpdateSource::Live);

    drop(guard);

    let cached = update::check(&ctx, &db, None, &feed).await.unwrap();
    assert_eq!(cached.source, UpdateSource::Cached);
    assert_eq!(cached.target.as_deref(), Some("99.0.1"));
    assert_eq!(cached.checked_at_epoch, live.checked_at_epoch);
}

#[tokio::test]
async fn the_channel_preference_selects_the_release() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = store(&ctx).await;

    let signer = Signer::new();
    let body = serde_json::to_vec(&serde_json::json!({
        "schema": 1,
        "stable": { "tag_name": "v99.0.1", "prerelease": false, "draft": false, "assets": [] },
        "rc": { "tag_name": "v99.1.0-rc.1", "prerelease": true, "draft": false, "assets": [] }
    }))
    .unwrap();
    let routes = HashMap::from([
        ("/latest.json".to_owned(), body.clone()),
        (
            "/latest.json.minisig".to_owned(),
            signer.sign(&body).into_bytes(),
        ),
    ]);
    let (base, _guard) = serve(routes).await;
    let feed = Feed {
        manifest_url: format!("{base}/latest.json"),
        public_key: signer.public_key(),
    };

    let status = update::check(&ctx, &db, None, &feed).await.unwrap();
    assert_eq!(status.channel, UpdateChannel::Stable);
    assert_eq!(status.target.as_deref(), Some("99.0.1"));
    assert_eq!(status.latest_edge.as_deref(), Some("99.1.0-rc.1"));

    update::set_channel(&db, UpdateChannel::Edge).await.unwrap();
    let status = update::check(&ctx, &db, None, &feed).await.unwrap();
    assert_eq!(status.channel, UpdateChannel::Edge);
    assert_eq!(status.target.as_deref(), Some("99.1.0-rc.1"));

    let status = update::check(&ctx, &db, Some(UpdateChannel::Stable), &feed)
        .await
        .unwrap();
    assert_eq!(status.target.as_deref(), Some("99.0.1"));
    let status = update::check(&ctx, &db, None, &feed).await.unwrap();
    assert_eq!(status.channel, UpdateChannel::Edge, "the override was not persisted");
}

fn artifact_name_for_this_host() -> &'static str {
    if cfg!(target_os = "windows") {
        "Kaarrot_Windows_x86_64_v99-0-1.zip"
    } else if cfg!(target_os = "macos") {
        "Kaarrot_MacOS_AppleSilicon_v99-0-1.app.tar.gz"
    } else {
        "Kaarrot_Linux_x86_64_v99-0-1.deb"
    }
}

fn release_routes(
    base: &str,
    signer: &Signer,
    name: &str,
    artifact: &[u8],
    checksum_of: &[u8],
) -> HashMap<String, Vec<u8>> {
    let body = manifest("v99.0.1", &format!("{base}/{name}"), name);
    HashMap::from([
        ("/latest.json".to_owned(), body.clone()),
        (
            "/latest.json.minisig".to_owned(),
            signer.sign(&body).into_bytes(),
        ),
        (format!("/{name}"), artifact.to_vec()),
        (
            format!("/{name}.minisig"),
            signer.sign(artifact).into_bytes(),
        ),
        (
            format!("/{name}.sums"),
            format!("{}  {name}
", kaarrot_update::sha256_hex(checksum_of)).into_bytes(),
        ),
    ])
}

fn staging_dir_is_empty(dir: &Path) -> bool {
    let staging = dir.join("cache").join("update");
    !staging.exists()
        || std::fs::read_dir(&staging)
            .map(|mut d| d.next().is_none())
            .unwrap_or(true)
}

#[tokio::test]
async fn a_verified_artifact_is_staged_with_its_signature() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = store(&ctx).await;

    let signer = Signer::new();
    let name = artifact_name_for_this_host();
    let artifact = b"not really an archive, but these exact bytes are what must verify".to_vec();

    let bytes = artifact.clone();
    let (base, _guard) = serve_with(|base| release_routes(base, &signer, name, &bytes, &bytes)).await;

    let staged = update::stage(
        &ctx,
        &db,
        None,
        &Feed {
            manifest_url: format!("{base}/latest.json"),
            public_key: signer.public_key(),
        },
    )
    .await
    .unwrap();

    assert_eq!(staged.version, "99.0.1");
    assert!(staged.path.ends_with(name));
    assert_eq!(
        std::fs::read(&staged.path).unwrap(),
        artifact,
        "the staged bytes must be the verified bytes"
    );
    assert!(
        Path::new(&staged.signature_path).exists(),
        "the applier re-verifies, so the signature must be staged beside it"
    );

    #[cfg(target_os = "windows")]
    assert_eq!(
        staged.kind,
        kaarrot_ipc::rpc::StagedUpdateKind::WindowsZip,
        "the Windows artifact must be the one selected on Windows"
    );
}

#[tokio::test]
async fn an_artifact_that_fails_its_checksum_is_not_written() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = store(&ctx).await;

    let signer = Signer::new();
    let name = artifact_name_for_this_host();
    let served = b"the bytes actually served".to_vec();
    let promised = b"the bytes the manifest promised".to_vec();

    let (base, _guard) =
        serve_with(|base| release_routes(base, &signer, name, &served, &promised)).await;

    let err = update::stage(
        &ctx,
        &db,
        None,
        &Feed {
            manifest_url: format!("{base}/latest.json"),
            public_key: signer.public_key(),
        },
    )
    .await
    .unwrap_err();

    assert!(err.contains("checksum"), "{err}");
    assert!(
        staging_dir_is_empty(tmp.path()),
        "a failed verification must not leave an artifact staged"
    );
}

#[tokio::test]
async fn an_artifact_signed_by_the_wrong_key_is_not_written() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = store(&ctx).await;

    let ours = Signer::new();
    let theirs = Signer::new();
    let name = artifact_name_for_this_host();
    let artifact = b"bytes with an internally consistent but foreign signature".to_vec();

    let bytes = artifact.clone();
    let (base, _guard) = serve_with(|base| {
        let mut routes = release_routes(base, &ours, name, &bytes, &bytes);
        routes.insert(
            format!("/{name}.minisig"),
            theirs.sign(&bytes).into_bytes(),
        );
        routes
    })
    .await;

    let err = update::stage(
        &ctx,
        &db,
        None,
        &Feed {
            manifest_url: format!("{base}/latest.json"),
            public_key: ours.public_key(),
        },
    )
    .await
    .unwrap_err();

    assert!(err.contains("signature"), "{err}");
    assert!(
        staging_dir_is_empty(tmp.path()),
        "an artifact we cannot attribute must not be staged"
    );
}

#[tokio::test]
async fn the_shipping_feed_refuses_to_stage() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = ctx_in(tmp.path());
    let db = store(&ctx).await;

    let err = update::stage(&ctx, &db, None, &Feed::production())
        .await
        .unwrap_err();
    assert!(err.contains("placeholder"), "{err}");
    assert!(staging_dir_is_empty(tmp.path()));
}
