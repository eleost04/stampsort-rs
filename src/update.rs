use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Debug, Serialize, Deserialize)]
struct Asset {
    name: String,
    size: u64,
    sha256: String,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Manifest {
    version: String,
    published: String,
    notes: String,
    installer: Asset,
    #[serde(skip_serializing_if = "Option::is_none")]
    portable: Option<Asset>,
    #[serde(default, skip_serializing)]
    sig: String,
}
const BUILTINS: [&str; 3] = [
    "https://ghfast.top",
    "https://gh-proxy.com",
    "https://ghproxy.net",
];
const DIRECT: &str = "github";

pub fn custom_sources(text: &str) -> Result<Vec<&str>> {
    let mut list = Vec::new();
    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let url = url::Url::parse(line).context("请输入完整的 HTTPS 加速地址")?;
        ensure!(
            line.starts_with("https://")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && !line.contains(char::is_whitespace)
                && !line.contains('\\')
                && line.len() <= 512,
            "地址须为 HTTPS 前缀，不含账号、参数或片段"
        );
        let prefix = line.trim_end_matches('/');
        if !list.contains(&prefix) {
            list.push(prefix);
        }
        ensure!(list.len() <= 5, "最多设置 5 个加速地址");
    }
    ensure!(!list.is_empty(), "请先填写自定义加速地址");
    Ok(list)
}

fn sources(settings: &crate::job::Options) -> Result<Vec<&str>> {
    match settings.update_source.as_str() {
        "auto" => Ok(std::iter::once(DIRECT).chain(BUILTINS).collect()),
        "custom" => custom_sources(&settings.update_proxies),
        s if BUILTINS.contains(&s) => Ok(vec![s]),
        _ => Ok(vec![DIRECT]),
    }
}

fn asset_url(source: &str, name: &str) -> String {
    let url = format!("https://github.com/eleost04/stampsort-rs/releases/latest/download/{name}");
    if source == DIRECT {
        url
    } else {
        format!("{source}/{url}")
    }
}

fn fetch(source: &str, name: &str, limit: u64) -> Result<Vec<u8>> {
    let timeout = if name == "latest.json" { 8 } else { 90 };
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(timeout)))
        .user_agent("stampsort-rs")
        .build()
        .new_agent();
    Ok(agent
        .get(asset_url(source, name))
        .call()?
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()?)
}

fn try_sources<T>(list: &[&str], mut attempt: impl FnMut(&str) -> Result<T>) -> Result<T> {
    let mut errors = Vec::new();
    for &source in list {
        match attempt(source) {
            Ok(value) => return Ok(value),
            Err(e) => errors.push(format!(
                "{}: {e}",
                if source == DIRECT { "GitHub" } else { source }
            )),
        }
    }
    anyhow::bail!("{}", errors.join("；"))
}

fn verify(data: &[u8]) -> Result<Manifest> {
    let m: Manifest = serde_json::from_slice(data)?;
    let key: [u8; 32] = STANDARD
        .decode(include_str!("update-public-key.txt").trim())?
        .try_into()
        .map_err(|_| anyhow::anyhow!("无效发布公钥"))?;
    let sig = Signature::from_slice(&STANDARD.decode(&m.sig)?)?;
    // Match encoding/json's HTML escapes and field order used by the signing tool.
    let text = serde_json::to_string(&m)?
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    VerifyingKey::from_bytes(&key)?.verify_strict(text.as_bytes(), &sig)?;
    let i = &m.installer;
    ensure!(
        i.size > 0
            && i.size <= 256 << 20
            && i.name.ends_with(".exe")
            && !i.name.contains(['/', '\\'])
            && i.sha256.len() == 64,
        "无效安装包信息"
    );
    Ok(m)
}
fn newer(m: &Manifest) -> Result<bool> {
    Ok(semver::Version::parse(m.version.trim_start_matches('v'))?
        > semver::Version::parse(env!("CARGO_PKG_VERSION"))?)
}
fn manifest(source: &str) -> Result<Manifest> {
    verify(&fetch(source, "latest.json", 1 << 20)?)
}
pub fn check(settings: &crate::job::Options) -> Result<Value> {
    try_sources(&sources(settings)?, |name| {
        let m = manifest(name)?;
        Ok(
            json!({"available":newer(&m)?,"latest":m.version,"notes":m.notes,"source":name,"size":m.installer.size,"current":env!("CARGO_PKG_VERSION")}),
        )
    })
}

pub fn install(
    data: &std::path::Path,
    status: &Value,
    settings: &crate::job::Options,
) -> Result<()> {
    ensure!(
        cfg!(windows) && status["available"] == true,
        "没有可安装的 Windows 版本"
    );
    let mut list = sources(settings)?;
    list.sort_by_key(|s| status["source"] != *s);
    let bytes = try_sources(&list, |source| {
        let m = manifest(source)?;
        ensure!(
            newer(&m)? && m.version == status["latest"],
            "发布版本已变更，请重新检查"
        );
        download_installer(source, &m)
    })?;
    let file = data.join("stampsort-rs-setup.exe");
    crate::job::atomic(&file, &bytes)?;
    std::process::Command::new(file)
        .args(["/S", "/relaunch"])
        .spawn()?;
    Ok(())
}

fn download_installer(source: &str, m: &Manifest) -> Result<Vec<u8>> {
    let bytes = fetch(source, &m.installer.name, m.installer.size + 1)?;
    use sha2::Digest;
    ensure!(
        bytes.len() as u64 == m.installer.size
            && format!("{:x}", sha2::Sha256::digest(&bytes))
                .eq_ignore_ascii_case(&m.installer.sha256),
        "安装包校验失败"
    );
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn proxy_selection() {
        let list = super::custom_sources(
            "https://example.org/a/\nhttps://example.org/a\nhttps://example.net",
        )
        .unwrap();
        assert_eq!(list.len(), 2);
        assert!(
            super::asset_url(list[0], "latest.json")
                .starts_with("https://example.org/a/https://github.com/")
        );
        for bad in [
            "",
            "http://example.org",
            "https://user@example.org",
            "https://example.org/?a=b",
        ] {
            assert!(super::custom_sources(bad).is_err());
        }
        let auto = super::sources(&crate::job::Options::default())
            .unwrap()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert_eq!(auto[0], "github");
        let selected = super::try_sources(&list, |name| {
            anyhow::ensure!(name == list[1], "first unavailable");
            Ok(name.to_owned())
        })
        .unwrap();
        assert_eq!(selected, list[1]);
    }

    #[test]
    #[ignore = "requires a packaged release in dist"]
    fn packaged_manifest() {
        let bytes = std::fs::read("dist/latest.json").unwrap();
        let m = super::verify(&bytes).unwrap();
        assert_eq!(m.version, env!("CARGO_PKG_VERSION"));
        assert!(!super::newer(&m).unwrap());
        let mut tampered: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        tampered["version"] = "999.0.0".into();
        assert!(super::verify(&serde_json::to_vec(&tampered).unwrap()).is_err());
    }

    #[test]
    #[ignore = "downloads the public GitHub release"]
    fn published_update() {
        let m = super::manifest("github").unwrap();
        assert_eq!(m.version, env!("CARGO_PKG_VERSION"));
        super::download_installer("github", &m).unwrap();
    }

    #[test]
    fn unsigned_manifest_refused() {
        let manifest=br#"{"version":"5.0.0","published":"","notes":"","installer":{"name":"release.exe","sha256":"","size":1},"sig":""}"#;
        assert!(super::verify(manifest).is_err());
    }
}
