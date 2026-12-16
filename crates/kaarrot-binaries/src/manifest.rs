use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;

use kaarrot_core::ArchiveKind;

const PLACEHOLDER_MANIFEST_PUBLIC_KEY: &str =
    "PLACEHOLDER-no-binary-list-signing-key-has-been-generated-yet";

pub const MANIFEST_PUBLIC_KEY: &str = "RWSX8aMHK+v5v0hKO11EHajx/cHRU6zDinjw616K4AAWd3Z0pQ77dEKu";

#[must_use]
pub fn manifest_key_is_placeholder() -> bool {
    MANIFEST_PUBLIC_KEY == PLACEHOLDER_MANIFEST_PUBLIC_KEY
}

pub const MANIFEST_URL: Option<&str> = Some("https://registry.kaarrot.com/binaries.json");

const MANIFEST_URL_ENV: &str = "KAARROT_BINARIES_MANIFEST_URL";

const MANIFEST_SCHEMA: u32 = 1;

const FETCH_TIMEOUT_SECS: u64 = 15;

const MAX_MANIFEST_BYTES: u64 = 512 * 1024;

const CACHE_FILE: &str = "_manifest.json";
const CACHE_SIG_FILE: &str = "_manifest.json.minisig";

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ManifestEntry {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub archive: Option<ArchiveKind>,
}

#[derive(Debug, Deserialize)]
struct ManifestDoc {
    schema: u32,
    #[serde(default)]
    binaries: Vec<ManifestEntry>,
}

#[derive(Debug, Clone)]
pub(crate) struct ManifestSource {
    pub url: String,
    pub public_key: String,
}

impl ManifestSource {
    fn production() -> Option<Self> {
        let overridden = std::env::var(MANIFEST_URL_ENV)
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if overridden.is_none() && manifest_key_is_placeholder() {
            return None;
        }
        let url = overridden.or_else(|| MANIFEST_URL.map(str::to_owned))?;
        Some(Self {
            url,
            public_key: MANIFEST_PUBLIC_KEY.to_owned(),
        })
    }

    fn signature_url(&self) -> String {
        format!("{}.minisig", self.url)
    }

    fn refuse_reason(&self) -> Option<&'static str> {
        (manifest_key_is_placeholder() && self.public_key == MANIFEST_PUBLIC_KEY).then_some(
            "this build carries a placeholder binary-list signing key, so it cannot verify who \
             produced the list",
        )
    }
}

pub(crate) async fn load(cache_dir: &Path) -> Option<Vec<ManifestEntry>> {
    let src = ManifestSource::production()?;
    let mut memo = MEMO.lock().await;
    if let Some((at, entries)) = memo.as_ref() {
        if at.elapsed() < MEMO_TTL {
            return entries.clone();
        }
    }
    let entries = load_from(&src, cache_dir).await;
    *memo = Some((Instant::now(), entries.clone()));
    entries
}

const MEMO_TTL: Duration = Duration::from_secs(10 * 60);

static MEMO: tokio::sync::Mutex<Option<(Instant, Option<Vec<ManifestEntry>>)>> =
    tokio::sync::Mutex::const_new(None);

async fn load_from(src: &ManifestSource, cache_dir: &Path) -> Option<Vec<ManifestEntry>> {
    if let Some(reason) = src.refuse_reason() {
        tracing::warn!("hosted binary list ignored: {reason}; using the compiled-in registry");
        return None;
    }

    match fetch_verified(src).await {
        Ok((entries, body, signature)) => {
            write_cache(cache_dir, &body, &signature).await;
            Some(entries)
        }
        Err(e) => {
            tracing::warn!(
                "hosted binary list unavailable ({e}); trying the last-good cache, then the \
                 compiled-in registry"
            );
            read_cache(src, cache_dir).await
        }
    }
}

async fn fetch_verified(src: &ManifestSource) -> Result<(Vec<ManifestEntry>, Vec<u8>, Vec<u8>)> {
    let body = fetch(&src.url).await?;
    let signature = fetch(&src.signature_url()).await?;
    let entries = verify_and_parse(&src.public_key, &signature, &body)?;
    Ok((entries, body, signature))
}

fn verify_and_parse(public_key: &str, signature: &[u8], body: &[u8]) -> Result<Vec<ManifestEntry>> {
    let signature = std::str::from_utf8(signature)
        .context("the binary list signature is not valid UTF-8")?;
    kaarrot_update::verify_minisign(public_key, signature, body)
        .map_err(|e| anyhow!("binary list signature verification failed: {e}"))?;

    let doc: ManifestDoc =
        serde_json::from_slice(body).context("binary list is not a valid manifest document")?;
    if doc.schema != MANIFEST_SCHEMA {
        return Err(anyhow!(
            "binary list declares schema {} but this build understands {MANIFEST_SCHEMA}",
            doc.schema
        ));
    }
    Ok(doc.binaries)
}

fn transport_is_acceptable(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _port)| host);
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

async fn fetch(url: &str) -> Result<Vec<u8>> {
    use futures_util::StreamExt as _;

    if !transport_is_acceptable(url) {
        return Err(anyhow!("refusing to fetch the binary list over {url}"));
    }
    let client = super::installer::http_client()?;
    tokio::time::timeout(Duration::from_secs(FETCH_TIMEOUT_SECS), async {
        let response = client
            .get(url)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?
            .error_for_status()
            .with_context(|| format!("HTTP error for {url}"))?;
        if response
            .content_length()
            .is_some_and(|n| n > MAX_MANIFEST_BYTES)
        {
            return Err(anyhow!("{url} is larger than the {MAX_MANIFEST_BYTES}-byte limit"));
        }

        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.with_context(|| format!("reading {url}"))?;
            if body.len() as u64 + chunk.len() as u64 > MAX_MANIFEST_BYTES {
                return Err(anyhow!("{url} is larger than the {MAX_MANIFEST_BYTES}-byte limit"));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    })
    .await
    .map_err(|_| anyhow!("fetching {url} timed out after {FETCH_TIMEOUT_SECS}s"))?
}

async fn write_cache(cache_dir: &Path, body: &[u8], signature: &[u8]) {
    if let Err(e) = tokio::fs::create_dir_all(cache_dir).await {
        tracing::debug!("could not create the binary-list cache directory: {e}");
        return;
    }
    for (name, bytes) in [(CACHE_SIG_FILE, signature), (CACHE_FILE, body)] {
        if let Err(e) = tokio::fs::write(cache_dir.join(name), bytes).await {
            tracing::debug!("could not cache {name}: {e}");
            return;
        }
    }
}

async fn read_cache(src: &ManifestSource, cache_dir: &Path) -> Option<Vec<ManifestEntry>> {
    let body = tokio::fs::read(cache_dir.join(CACHE_FILE)).await.ok()?;
    let signature = tokio::fs::read(cache_dir.join(CACHE_SIG_FILE)).await.ok()?;
    match verify_and_parse(&src.public_key, &signature, &body) {
        Ok(entries) => Some(entries),
        Err(e) => {
            tracing::warn!(
                "cached binary list rejected ({e}); using the compiled-in registry"
            );
            None
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    struct Signed {
        public_key: String,
        body: Vec<u8>,
        signature: Vec<u8>,
    }

    fn sign(body: &str) -> Signed {
        let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let signature = minisign::sign(
            Some(&kp.pk),
            &kp.sk,
            std::io::Cursor::new(body.as_bytes()),
            Some("test binary list"),
            Some("kaarrot test"),
        )
        .unwrap()
        .into_string();
        kaarrot_update::verify_minisign(&kp.pk.to_base64(), &signature, body.as_bytes())
            .expect("a freshly signed body must verify with the production verifier");
        Signed {
            public_key: kp.pk.to_base64(),
            body: body.as_bytes().to_vec(),
            signature: signature.into_bytes(),
        }
    }

    const ONE_ENTRY: &str = r#"{
      "schema": 1,
      "binaries": [
        {
          "name": "php-8.4",
          "version": "8.4.99",
          "url": "https://downloads.php.net/~windows/releases/php-8.4.99-nts-Win32-vs17-x64.zip",
          "sha256": "43a8f67ed2e5223fafb21293c85976361808855405278cef2cf3037c3ae2529c",
          "archive": "Zip"
        }
      ]
    }"#;

    const UNREACHABLE: &str = "https://127.0.0.1:1/binaries.json";

    fn source_for(s: &Signed) -> ManifestSource {
        ManifestSource {
            url: UNREACHABLE.to_owned(),
            public_key: s.public_key.clone(),
        }
    }

    #[test]
    fn a_valid_signature_yields_the_entries() {
        let s = sign(ONE_ENTRY);
        let entries = verify_and_parse(&s.public_key, &s.signature, &s.body).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "php-8.4");
        assert_eq!(entries[0].version.as_deref(), Some("8.4.99"));
        assert!(entries[0].url.as_deref().unwrap().ends_with("-x64.zip"));
    }

    #[test]
    fn a_tampered_body_is_rejected() {
        let s = sign(ONE_ENTRY);
        let tampered = ONE_ENTRY.replace("downloads.php.net", "evil.example");
        let err = verify_and_parse(&s.public_key, &s.signature, tampered.as_bytes())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("signature verification failed"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn a_signature_from_another_key_is_rejected() {
        let ours = sign(ONE_ENTRY);
        let theirs = sign(ONE_ENTRY);
        let err = verify_and_parse(&ours.public_key, &theirs.signature, &ours.body)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("signature verification failed"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn an_unknown_schema_is_rejected_even_when_correctly_signed() {
        let s = sign(&ONE_ENTRY.replace("\"schema\": 1", "\"schema\": 2"));
        let err = verify_and_parse(&s.public_key, &s.signature, &s.body)
            .unwrap_err()
            .to_string();
        assert!(err.contains("schema 2"), "unexpected error: {err}");
    }

    #[test]
    fn malformed_json_is_rejected_after_a_good_signature() {
        let s = sign("{ this is not json");
        let err = verify_and_parse(&s.public_key, &s.signature, &s.body)
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a valid manifest"), "unexpected error: {err}");
    }

    #[tokio::test]
    async fn an_unreachable_list_falls_back_to_nothing_when_there_is_no_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let s = sign(ONE_ENTRY);
        assert!(
            load_from(&source_for(&s), tmp.path()).await.is_none(),
            "an unreachable list must resolve to the compiled-in registry, not an error"
        );
    }

    #[tokio::test]
    async fn an_unreachable_list_falls_back_to_the_verified_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let s = sign(ONE_ENTRY);
        write_cache(tmp.path(), &s.body, &s.signature).await;

        let entries = load_from(&source_for(&s), tmp.path())
            .await
            .expect("a cache that still verifies is usable while the host is down");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "php-8.4");
    }

    #[tokio::test]
    async fn a_signed_list_repoints_a_compiled_in_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let s = sign(ONE_ENTRY);
        write_cache(tmp.path(), &s.body, &s.signature).await;

        let entries = load_from(&source_for(&s), tmp.path())
            .await
            .expect("a signed list must be usable");
        let out = crate::overlay(
            vec![kaarrot_core::BinarySpec {
                name: "php-8.4".into(),
                version: "8.4.25".into(),
                url: "https://downloads.php.net/~windows/releases/php-8.4.25-nts-Win32-vs17-x64.zip"
                    .into(),
                sha256: Some(
                    "0000000000000000000000000000000000000000000000000000000000000000".into(),
                ),
                archive: ArchiveKind::Zip,
            }],
            entries,
        );

        assert_eq!(out.len(), 1);
        assert_eq!(out[0].version, "8.4.99");
        assert!(
            out[0].url.contains("php-8.4.99"),
            "the hosted URL should have replaced the compiled-in one: {}",
            out[0].url
        );
        assert_eq!(
            out[0].sha256.as_deref(),
            Some("43a8f67ed2e5223fafb21293c85976361808855405278cef2cf3037c3ae2529c"),
            "and the hosted pin with it"
        );
    }

    #[tokio::test]
    async fn a_tampered_cache_is_rejected_on_read() {
        let tmp = tempfile::tempdir().unwrap();
        let s = sign(ONE_ENTRY);
        write_cache(tmp.path(), &s.body, &s.signature).await;
        let tampered = ONE_ENTRY.replace("downloads.php.net", "evil.example");
        tokio::fs::write(tmp.path().join(CACHE_FILE), &tampered)
            .await
            .unwrap();

        assert!(
            load_from(&source_for(&s), tmp.path()).await.is_none(),
            "a local file is not a trusted file — the cache must be re-verified on read"
        );
    }

    #[test]
    fn the_compiled_in_location_is_used_now_the_key_is_real() {
        assert_eq!(
            MANIFEST_URL,
            Some("https://registry.kaarrot.com/binaries.json"),
            "the list's location is compiled into every build, so moving it strands every \
             installed copy on the old host — change it deliberately"
        );
        assert!(
            !manifest_key_is_placeholder() && ManifestSource::production().is_some(),
            "the real key is compiled in, so the hosted list must be a source"
        );
    }

    #[test]
    fn the_signature_url_is_derived_from_the_list_url() {
        let src = ManifestSource {
            url: "https://h/binaries.json".to_owned(),
            public_key: "k".to_owned(),
        };
        assert_eq!(src.signature_url(), "https://h/binaries.json.minisig");
    }

    #[test]
    fn plain_http_is_refused_except_on_loopback() {
        assert!(transport_is_acceptable("https://files.example.com/binaries.json"));
        assert!(transport_is_acceptable("http://127.0.0.1:8080/binaries.json"));
        assert!(transport_is_acceptable("http://localhost/binaries.json"));
        assert!(!transport_is_acceptable("http://files.example.com/binaries.json"));
        assert!(
            !transport_is_acceptable("http://127.0.0.1.example.com/binaries.json"),
            "a hostname that merely starts with the loopback address is not loopback"
        );
        assert!(
            !transport_is_acceptable("http://127.0.0.1:8080@evil.example/binaries.json"),
            "the loopback address as userinfo is not the host being connected to"
        );
        assert!(!transport_is_acceptable("file:///etc/binaries.json"));
    }
}
