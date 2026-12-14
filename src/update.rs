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
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .user_agent("stampsort-rs")
        .build()
        .into()
}
fn fetch(source: &str, name: &str, limit: u64) -> Result<Vec<u8>> {
    let a = agent();
    let url = if source == "openlist" {
        let base = option_env!("STAMPSORT_OPENLIST")
            .context("未配置网盘源")?
            .trim_end_matches('/');
        let body: Value = a
            .post(format!("{base}/api/fs/get"))
            .send_json(json!({"path":format!("/stampsort-rs/{name}")}))?
            .body_mut()
            .read_json()?;
        body["data"]["raw_url"]
            .as_str()
            .context("网盘未返回下载地址")?
            .to_owned()
    } else {
        format!("https://github.com/eleost04/stampsort-rs/releases/latest/download/{name}")
    };
    ensure!(url.starts_with("https://"), "更新必须使用 HTTPS");
    Ok(a.get(url)
        .call()?
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()?)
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
pub fn check(source: &str) -> Result<Value> {
    let (name, m) = match source {
        "openlist" => (source, manifest(source)?),
        "auto" if option_env!("STAMPSORT_OPENLIST").is_some() => match manifest("openlist") {
            Ok(m) => ("openlist", m),
            Err(_) => ("github", manifest("github")?),
        },
        _ => ("github", manifest("github")?),
    };
    Ok(
        json!({"available":newer(&m)?,"latest":m.version,"notes":m.notes,"source":name,"size":m.installer.size,"current":env!("CARGO_PKG_VERSION")}),
    )
}
pub fn install(data: &std::path::Path, status: &Value) -> Result<()> {
    ensure!(
        cfg!(windows) && status["available"] == true,
        "没有可安装的 Windows 版本"
    );
    let source = status["source"].as_str().context("未检查更新")?;
    let m = manifest(source)?;
    ensure!(
        newer(&m)? && m.version == status["latest"],
        "发布版本已变更，请重新检查"
    );
    let bytes = fetch(source, &m.installer.name, m.installer.size + 1)?;
    use sha2::Digest;
    ensure!(
        bytes.len() as u64 == m.installer.size
            && format!("{:x}", sha2::Sha256::digest(&bytes))
                .eq_ignore_ascii_case(&m.installer.sha256),
        "安装包校验失败"
    );
    let file = data.join("stampsort-rs-setup.exe");
    crate::job::atomic(&file, &bytes)?;
    std::process::Command::new(file)
        .args(["/S", "/relaunch"])
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn unsigned_manifest_refused() {
        let manifest=br#"{"version":"5.0.0","published":"","notes":"","installer":{"name":"release.exe","sha256":"","size":1},"sig":""}"#;
        assert!(super::verify(manifest).is_err());
    }
}
