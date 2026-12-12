use std::cmp::Ordering;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{self, AtomicU64};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const LATEST_URL: &str = "https://api.github.com/repos/tave-teny/channel-router/releases/latest";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Installer,
    Bundle,
    Page,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Package {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
    pub size: u64,
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub method: Method,
    pub package: Option<Package>,
}

pub enum Next {
    Quit,
    Wait,
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Package>,
}

pub fn current_version() -> String {
    if cfg!(debug_assertions) {
        if let Ok(version) = std::env::var("CHANNEL_ROUTER_PRETEND_VERSION") {
            return version;
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

fn parse(version: &str) -> Option<([u64; 3], Option<&str>)> {
    let version = version.trim().trim_start_matches('v');
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let mut numbers = [0u64; 3];
    let mut parts = core.split('.');
    for slot in &mut numbers {
        *slot = parts.next()?.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some((numbers, pre))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (Some((new, new_pre)), Some((old, old_pre))) = (parse(candidate), parse(current)) else { return false };
    match new.cmp(&old) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => match (new_pre, old_pre) {
            (None, Some(_)) => true,
            (Some(a), Some(b)) => a > b,
            _ => false,
        },
    }
}

fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    let config = ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent(format!("channel-router/{}", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .build();
    ureq::Agent::new_with_config(config)
}

#[cfg(windows)]
fn method() -> Method {
    let installed = std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join(r"Programs\ChannelRouter"));
    let running = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    match (installed, running) {
        (Some(installed), Some(running)) if same(&installed, &running) => Method::Installer,
        _ => Method::Page,
    }
}

#[cfg(target_os = "macos")]
fn running_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let bundle = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app"))?;
    if bundle.to_string_lossy().contains("/AppTranslocation/") {
        return None;
    }
    Some(bundle.to_path_buf())
}

#[cfg(target_os = "macos")]
fn method() -> Method {
    let Some(bundle) = running_bundle() else { return Method::Page };
    if crate::own_device::installed() && bundle == Path::new("/Applications/Channel Router.app") {
        return Method::Installer;
    }
    let writable = bundle.parent().is_some_and(|dir| {
        let probe = dir.join(format!(".channel-router-probe-{}", std::process::id()));
        let made = std::fs::create_dir(&probe).is_ok();
        let _ = std::fs::remove_dir(&probe);
        made
    });
    if writable { Method::Bundle } else { Method::Page }
}

fn package_name(method: Method) -> Option<&'static str> {
    match method {
        Method::Installer if cfg!(windows) => Some("channel-router-windows-x64-setup.exe"),
        Method::Installer => Some("channel-router-macos.pkg"),
        Method::Bundle => Some("channel-router-macos.zip"),
        Method::Page => None,
    }
}

pub fn check() -> Result<Option<Release>> {
    let mut response = agent()
        .get(LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .context("GitHub could not be reached")?;
    let published: Published = response.body_mut().read_json().context("GitHub sent an answer the app does not understand")?;
    if published.draft || published.prerelease {
        return Ok(None);
    }
    let version = published.tag_name.trim_start_matches('v').to_string();
    if !is_newer(&version, &current_version()) {
        return Ok(None);
    }
    let mut method = method();
    let package = package_name(method).and_then(|name| published.assets.into_iter().find(|a| a.name == name));
    if package.is_none() {
        method = Method::Page;
    }
    Ok(Some(Release { version, page: published.html_url, method, package }))
}

fn download_dir() -> PathBuf {
    std::env::temp_dir().join("channel-router-update")
}

pub fn download(package: &Package, received: &AtomicU64) -> Result<PathBuf> {
    let dir = download_dir();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).with_context(|| format!("could not create {}", dir.display()))?;
    let path = dir.join(&package.name);
    let mut file = std::fs::File::create(&path).with_context(|| format!("could not create {}", path.display()))?;
    let response = agent().get(&package.url).call().context("the download could not be started")?;
    let mut body = response.into_body().into_reader();
    let mut hash = Sha256::new();
    let mut total = 0u64;
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = body.read(&mut chunk).context("the download broke off")?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > package.size {
            bail!("the download is larger than announced");
        }
        hash.update(&chunk[..n]);
        file.write_all(&chunk[..n]).context("the download could not be saved")?;
        received.store(total, atomic::Ordering::Relaxed);
    }
    file.flush()?;
    drop(file);
    if total != package.size {
        bail!("the download is incomplete");
    }
    if let Some(expected) = package.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) {
        let actual: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = std::fs::remove_file(&path);
            bail!("the download does not match the published checksum");
        }
    }
    Ok(path)
}

#[cfg(windows)]
pub fn install(method: Method, file: &Path) -> Result<Next> {
    if method != Method::Installer {
        bail!("this copy of the app cannot update itself");
    }
    std::process::Command::new(file)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/MERGETASKS=!vbcable", "/RELAUNCH=1"])
        .spawn()
        .context("the installer could not be started")?;
    Ok(Next::Quit)
}

#[cfg(target_os = "macos")]
pub fn install(method: Method, file: &Path) -> Result<Next> {
    use std::process::Command;
    match method {
        Method::Installer => {
            let opened = Command::new("/usr/bin/open").arg(file).status().context("the installer could not be opened")?;
            if !opened.success() {
                bail!("the installer could not be opened");
            }
            Ok(Next::Wait)
        }
        Method::Bundle => {
            let bundle = running_bundle().context("the app is not running from an app bundle")?;
            let staging = replace_bundle(&bundle, file)?;
            Command::new("/bin/sh")
                .arg("-c")
                .arg(r#"while /bin/kill -0 "$1" 2>/dev/null; do /bin/sleep 0.2; done; /bin/rm -rf "$2"; /usr/bin/open "$3""#)
                .arg("sh")
                .arg(std::process::id().to_string())
                .arg(&staging)
                .arg(&bundle)
                .spawn()
                .context("the app could not be set to open again")?;
            Ok(Next::Quit)
        }
        Method::Page => bail!("this copy of the app cannot update itself"),
    }
}

#[cfg(target_os = "macos")]
fn replace_bundle(bundle: &Path, zip: &Path) -> Result<PathBuf> {
    use std::process::Command;
    let parent = bundle.parent().context("the app bundle has no folder")?;
    let staging = parent.join(".Channel Router update");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir(&staging).with_context(|| format!("could not write to {}", parent.display()))?;
    let unpacked = Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(zip).arg(&staging).status()?;
    let fresh = staging.join("Channel Router.app");
    if !unpacked.success() || !fresh.exists() {
        let _ = std::fs::remove_dir_all(&staging);
        bail!("the download could not be unpacked");
    }
    let signed = Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&fresh).status()?;
    if !signed.success() {
        let _ = std::fs::remove_dir_all(&staging);
        bail!("the downloaded app is not intact");
    }
    let previous = staging.join("previous.app");
    std::fs::rename(bundle, &previous).with_context(|| format!("could not move {}", bundle.display()))?;
    if let Err(e) = std::fs::rename(&fresh, bundle) {
        let _ = std::fs::rename(&previous, bundle);
        return Err(e).with_context(|| format!("could not put the new app at {}", bundle.display()));
    }
    Ok(staging)
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn a_higher_version_is_newer() {
        assert!(is_newer("0.4.0", "0.3.0"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(is_newer("0.3.10", "0.3.9"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.0", "0.3.0"));
    }

    #[test]
    fn a_release_is_newer_than_its_candidates() {
        assert!(is_newer("0.4.0", "0.4.0-rc1"));
        assert!(is_newer("0.4.0-rc2", "0.4.0-rc1"));
        assert!(!is_newer("0.4.0-rc1", "0.4.0"));
        assert!(!is_newer("0.3.0", "0.4.0-rc1"));
    }

    #[test]
    fn versions_that_cannot_be_read_are_never_newer() {
        assert!(!is_newer("latest", "0.3.0"));
        assert!(!is_newer("0.4", "0.3.0"));
        assert!(!is_newer("0.4.0.1", "0.3.0"));
    }
}
