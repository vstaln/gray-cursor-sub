//! What is left of a login's plan.
//!
//! Grok Build 2 prints it with `grok usage --json`. The Cursor CLI from before
//! the rename only names the plan, so that login has no window to show.

use serde_json::{json, Value};
use std::process::{Command, Stdio};

use crate::setup::{Cli, INSTALL_HINT, LOGIN_HINT};

const TOO_OLD: &str = "Update Grok Build to see usage: grok update --channel unified";

pub fn read(cli: Cli, env: &[(String, String)]) -> Result<Value, String> {
    match cli {
        Cli::Grok => grok(env),
        Cli::Cursor => cli
            .login(env)
            .map(|login| json!({"plan": login["subscriptionTier"], "windows": []}))
            .ok_or_else(|| LOGIN_HINT.into()),
    }
}

fn grok(env: &[(String, String)]) -> Result<Value, String> {
    let bin = Cli::Grok.command().ok_or(INSTALL_HINT)?;
    let out = Command::new(&bin)
        .args(["usage", "--json"])
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{bin} usage: {e}"))?;
    if let Some(card) = card(&out.stdout) {
        return Ok(card);
    }
    let said = [out.stderr, out.stdout].concat();
    let said = String::from_utf8_lossy(&said);
    let line = said.lines().map(str::trim).find(|line| !line.is_empty());
    Err(match line {
        Some(line) if line.contains("can't show your plan's usage") => TOO_OLD.into(),
        Some(line) => line.chars().take(200).collect(),
        None => "Grok Build gave no usage".into(),
    })
}

fn card(raw: &[u8]) -> Option<Value> {
    let said: Value = serde_json::from_slice(raw).ok()?;
    let used = said["usedPercent"]
        .as_f64()
        .filter(|_| said["status"] == "ok")?;
    let period = said["period"].as_str().unwrap_or("plan");
    let mut rest = period.chars();
    let label: String = rest
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    let label = label + rest.as_str();
    Some(json!({
        "plan": said["plan"],
        "windows": [{
            "id": period,
            "label": label,
            "used_percent": used,
            "resets_at": said["resetsAt"],
        }],
    }))
}
