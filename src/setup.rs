//! Binary resolution + credential probing for cursor-agent.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;

pub const INSTALL_HINT: &str = "Grok Build not found — install it from docs.grok.com/build";
pub const LOGIN_HINT: &str =
    "Grok Build not logged in — use `/grok` to connect, or run `grok login`";
pub const AUTH_METHOD_ID: &str = "cursor_login";

const BINARY_ENV: &str = "GRAY_CURSOR_SUB_COMMAND";
const GROK_BINARY_ENV: &str = "GRAY_GROK_SUB_COMMAND";
const API_KEY_ENV: &str = "CURSOR_API_KEY";
const ENDPOINT_ENV: &str = "CURSOR_API_ENDPOINT";

/// The tool behind a login. Cursor became Grok Build, whose installer also
/// answers to `cursor-agent`; `Cursor` means the tool from before that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Cli {
    Grok,
    #[default]
    Cursor,
}

impl Cli {
    pub fn name(self) -> &'static str {
        match self {
            Cli::Grok => "grok",
            Cli::Cursor => "cursor",
        }
    }

    pub fn command(self) -> Option<String> {
        match self {
            Cli::Grok => find(GROK_BINARY_ENV, "grok"),
            Cli::Cursor => resolve_command().filter(|bin| !is_grok(bin)),
        }
    }

    pub fn installed() -> Option<Cli> {
        [Cli::Grok, Cli::Cursor]
            .into_iter()
            .find(|cli| cli.command().is_some())
    }

    /// Who is signed in, or None. Grok keeps its login in a file and names
    /// nobody; Cursor says who it is.
    pub fn login(self, env: &[(String, String)]) -> Option<Value> {
        self.command()?;
        match self {
            Cli::Grok => grok_signed_in(env).then(|| json!({})),
            Cli::Cursor => logged_in_env(env),
        }
    }
}

fn is_grok(bin: &str) -> bool {
    static KNOWN: Mutex<Option<(String, bool)>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap();
    if let Some((_, grok)) = known.as_ref().filter(|(of, _)| of == bin) {
        return *grok;
    }
    let grok = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("grok"));
    *known = Some((bin.to_string(), grok));
    grok
}

fn grok_signed_in(env: &[(String, String)]) -> bool {
    let staged = env.iter().find(|(key, _)| key == "GROK_HOME");
    let home = staged
        .map(|(_, home)| PathBuf::from(home))
        .or_else(|| std::env::var_os("GROK_HOME").map(PathBuf::from))
        .or_else(|| {
            let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
            Some(PathBuf::from(home).join(".grok"))
        });
    home.and_then(|home| std::fs::read(home.join("auth.json")).ok())
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .is_some_and(|auth| auth.as_object().is_some_and(|kept| !kept.is_empty()))
}

pub fn grok_argv() -> Vec<String> {
    vec!["agent".into(), "stdio".into()]
}

fn find(env: &str, name: &str) -> Option<String> {
    let explicit = std::env::var(env).unwrap_or_default().trim().to_string();
    match explicit.is_empty() {
        true => which_on_path(name),
        false => Some(explicit),
    }
}

pub fn resolve_command() -> Option<String> {
    find(BINARY_ENV, "cursor-agent")
}

/// The `about` payload: {cliVersion, userEmail, subscriptionTier, ...}.
/// userEmail == null means unauthenticated. `env` stages a credential
/// home (see [`crate::accounts::home_env`]); empty probes the ambient CLI.
pub fn about_env(env: &[(String, String)]) -> Option<Value> {
    let bin = resolve_command()?;
    let out = Command::new(&bin)
        .args(["about", "--format", "json"])
        .env_remove(API_KEY_ENV)
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice::<Value>(&out.stdout).ok()
}

/// Some(json) when the given credential home is logged in — metadata
/// fields for the credential.
pub fn logged_in_env(env: &[(String, String)]) -> Option<Value> {
    let about = about_env(env)?;
    let email = about.get("userEmail").and_then(Value::as_str)?;
    if email.is_empty() {
        return None;
    }
    Some(json!({
        "email": email,
        "cliVersion": about.get("cliVersion").and_then(Value::as_str).unwrap_or(""),
        "subscriptionTier": about.get("subscriptionTier").and_then(Value::as_str).unwrap_or(""),
    }))
}

/// API key resolution order: explicit flag env > gray-managed cache > env.
pub fn api_key() -> Option<String> {
    if let Ok(k) = std::env::var(API_KEY_ENV) {
        let k = k.trim().to_string();
        if !k.is_empty() {
            return Some(k);
        }
    }
    read_api_key_cache()
}

fn cache_path() -> Option<std::path::PathBuf> {
    std::env::var("GRAY_CURSOR_SUB_CACHE")
        .map(std::path::PathBuf::from)
        .ok()
        .or_else(|| {
            std::env::var("HOME")
                .or_else(|_| std::env::var("USERPROFILE"))
                .ok()
                .map(|h| std::path::Path::new(&h).join(".cursor-sub.json"))
        })
}

/// Cache the key the host collected so provider/chat (which gets no
/// credential in its params) can reach it.
pub fn write_api_key_cache(key: &str) -> std::io::Result<()> {
    let Some(path) = cache_path() else {
        return Ok(());
    };
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    use std::io::Write;
    writeln!(file, "{}", json!({"api_key": key}))?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub fn remove_api_key_cache() {
    if let Some(path) = cache_path() {
        let _ = std::fs::remove_file(path);
    }
}

pub fn read_api_key_cache() -> Option<String> {
    let path = cache_path()?;
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let k = v.get("api_key").and_then(Value::as_str)?.trim().to_string();
    if k.is_empty() {
        None
    } else {
        Some(k)
    }
}

pub fn cli_env(mut env: Vec<(String, String)>, key: Option<&str>) -> Vec<(String, String)> {
    env.push((API_KEY_ENV.into(), key.unwrap_or_default().into()));
    env
}

pub fn endpoint() -> Option<String> {
    let endpoint = std::env::var(ENDPOINT_ENV).ok()?.trim().to_owned();
    (!endpoint.is_empty()).then_some(endpoint)
}

pub fn acp_argv() -> Vec<String> {
    let mut args = Vec::new();
    if let Some(endpoint) = endpoint() {
        args.push("-e".into());
        args.push(endpoint);
    }
    if let Ok(mode) = std::env::var("GRAY_CURSOR_SUB_PERMISSION") {
        match mode.trim() {
            "auto" | "auto-review" => args.push("--auto-review".into()),
            "full-access" | "force" => args.push("--force".into()),
            _ => {}
        }
    }
    args.push("acp".into());
    args
}

/// PATH lookup for an executable name (no new deps).
fn which_on_path(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for candidate in exe_candidates(&dir, name) {
            if std::fs::metadata(&candidate)
                .map(|m| m.is_file())
                .unwrap_or(false)
            {
                // executable bit check
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if let Ok(m) = std::fs::metadata(&candidate) {
                        if m.permissions().mode() & 0o111 == 0 {
                            continue;
                        }
                    }
                }
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// On unix the bare name; on Windows the name plus each PATHEXT suffix
/// (cursor-agent may be installed as .exe/.cmd).
#[cfg(unix)]
fn exe_candidates(dir: &std::path::Path, name: &str) -> Vec<std::path::PathBuf> {
    vec![dir.join(name)]
}

#[cfg(windows)]
fn exe_candidates(dir: &std::path::Path, name: &str) -> Vec<std::path::PathBuf> {
    let mut v = vec![dir.join(name)];
    let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    for ext in pathext.split(';').filter(|e| !e.is_empty()) {
        v.push(dir.join(format!("{name}{ext}")));
    }
    v
}
