//! cline-sub — Gray sidecar that relays chat turns to the Cline CLI's
//! `cline --acp` subprocess. The vendor's own binary does the talking;
//! the sidecar is a model, not an agent runtime.

pub mod driver;
pub mod models;
pub mod setup;
pub mod usage;

use self::driver::ClineDriver;
use gray_acp::relay::{self, Intents, TurnFn};
use gray_acp::session::{self, Pool};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const PROVIDER_ID: &str = "cline";
const AUTH_CLI: &str = "cline-login";
const TOKEN_PREFIX: &str = "cline-sub-";

pub fn manifest() -> Value {
    json!({
        "name": "cline-sub",
        "display_name": "Cline",
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": "1.2",
        "capabilities": ["provider.credentials", "host.say"],
        "providers": [{
            "id": PROVIDER_ID,
            "name": "Cline CLI",
            "auth_methods": [
                {"id": AUTH_CLI, "kind": "oauth",
                 "name": "Cline login",
                 "operations": ["login", "refresh", "revoke", "models", "chat"]},
            ],
            "transport": {
                "kind": "openai-responses",
                "base_url": "https://127.0.0.1:1/",
                "authorization": {"kind": "bearer", "secret_name": "relay_token"},
            },
        }],
        "description": "drive the cline CLI as a subagent",
        "commands": ["/cline"],
        "command_descriptions": {"/cline": "switch to Cline models"},
    })
}

// ---------- errors ----------

#[derive(Debug)]
enum RpcError {
    Protocol(String),
    Unavailable(String),
    Rpc { code: &'static str, message: String },
}

fn unavailable(msg: impl Into<String>) -> RpcError {
    RpcError::Unavailable(msg.into())
}

fn error_value(e: &RpcError) -> Value {
    match e {
        RpcError::Rpc { code, message } => json!({
            "code": code, "message": message, "retryable": false, "terminal": true,
        }),
        RpcError::Unavailable(message) => json!({
            "code": "unavailable", "message": message, "retryable": true, "terminal": false,
        }),
        RpcError::Protocol(message) => json!({
            "code": "protocol", "message": message, "retryable": false, "terminal": true,
        }),
    }
}

// ---------- login ops ----------

struct LoginOp {
    child: Option<Child>,
    url: Arc<Mutex<Option<String>>>,
}
type Ops = Arc<Mutex<HashMap<String, LoginOp>>>;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

fn auth_start(ops: &Ops, params: &Value) -> Result<Value, RpcError> {
    let _method = params
        .get("auth_method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let bin = setup::resolve_command().ok_or_else(|| unavailable(setup::INSTALL_HINT))?;
    if setup::logged_in().is_some() {
        return Ok(json!({
            "operation_id": "",
            "status": "completed",
            "verification_uri": "",
            "expires_at": now_secs() + 600,
            "retry_after_ms": 0,
        }));
    }
    // `cline auth` prints/opens a verification URL; capture stdout for the
    // host browser flow.
    let mut child = Command::new(&bin)
        .arg("auth")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| unavailable(format!("cline auth: {e}")))?;
    let url: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    if let Some(stdout) = child.stdout.take() {
        let url2 = url.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(start) = line.find("http") {
                    let end = line[start..]
                        .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                        .map(|e| start + e)
                        .unwrap_or(line.len());
                    if let Ok(mut u) = url2.lock() {
                        if u.is_none() {
                            *u = Some(line[start..end].to_string());
                        }
                    }
                }
            }
        });
    }
    let op_id = uuid::Uuid::new_v4().to_string();
    ops.lock().unwrap().insert(
        op_id.clone(),
        LoginOp {
            child: Some(child),
            url,
        },
    );
    Ok(json!({
        "operation_id": op_id,
        "status": "pending",
        "verification_uri": "",
        "expires_at": now_secs() + setup::LOGIN_TIMEOUT.as_secs(),
        "retry_after_ms": 2000,
    }))
}

fn auth_poll(ops: &Ops, params: &Value) -> Result<Value, RpcError> {
    let op_id = params
        .get("operation_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if op_id.is_empty() {
        return Ok(match setup::logged_in() {
            Some(info) => json!({"state": "completed", "credential": login_material(&info)}),
            None => json!({"state": "failed", "error": {
                "code": "unavailable", "message": setup::LOGIN_HINT,
                "retryable": false, "terminal": true,
            }}),
        });
    }
    let (child_done, url) = {
        let mut g = ops.lock().unwrap();
        let Some(op) = g.get_mut(op_id) else {
            return Ok(json!({"state": "operation_lost"}));
        };
        let done = match op.child.as_mut().map(|c| c.try_wait()) {
            Some(Ok(Some(status))) => Some(status.success()),
            Some(Err(_)) => Some(false),
            _ => None,
        };
        let url = op.url.lock().ok().and_then(|u| u.clone());
        (done, url)
    };
    if let Some(info) = setup::logged_in() {
        ops.lock().unwrap().remove(op_id);
        return Ok(json!({"state": "completed", "credential": login_material(&info)}));
    }
    match child_done {
        Some(false) => {
            ops.lock().unwrap().remove(op_id);
            Ok(json!({"state": "failed", "error": {
                "code": "login_failed", "message": "cline auth exited without a session",
                "retryable": false, "terminal": true,
            }}))
        }
        _ => Ok(json!({
            "state": "pending",
            "verification_uri": url.unwrap_or_default(),
            "retry_after_ms": 2000,
        })),
    }
}

fn auth_cancel(ops: &Ops, params: &Value) -> Result<Value, RpcError> {
    let op_id = params
        .get("operation_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if let Some(mut op) = ops.lock().unwrap().remove(op_id) {
        if let Some(mut c) = op.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    Ok(json!({}))
}

fn auth_refresh(_params: &Value) -> Result<Value, RpcError> {
    match setup::logged_in() {
        Some(info) => Ok(json!({"credential": login_material(&info)})),
        None => Err(RpcError::Rpc {
            code: "invalid_grant",
            message: setup::LOGIN_HINT.into(),
        }),
    }
}

fn auth_revoke(_params: &Value) -> Result<Value, RpcError> {
    if let Some(bin) = setup::resolve_command() {
        for args in [&["auth", "logout"][..], &["logout"][..]] {
            let status = Command::new(&bin)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if matches!(status, Ok(s) if s.success()) {
                break;
            }
        }
    }
    Ok(json!({}))
}

fn login_material(info: &Value) -> Value {
    json!({
        "secrets": {"cline_login": "1"},
        "metadata": {
            "email": info.get("email").and_then(Value::as_str).unwrap_or(""),
            "cli_version": setup::cli_version().unwrap_or_default(),
        },
        "expires_at": null,
    })
}

// ---------- models + chat ----------

fn gate_auth() -> Result<(), RpcError> {
    if setup::resolve_command().is_none() {
        return Err(unavailable(setup::INSTALL_HINT));
    }
    if setup::logged_in().is_none() {
        return Err(unavailable(setup::LOGIN_HINT));
    }
    Ok(())
}

fn provider_models(_params: &Value) -> Result<Value, RpcError> {
    gate_auth()?;
    let rows = models::catalog();
    if rows.is_empty() {
        return Err(unavailable(
            "cline model discovery failed (ACP probe; set GRAY_CLINE_SUB_MODELS)",
        ));
    }
    Ok(json!({
        "provider": PROVIDER_ID,
        "models": rows,
        "default_model": rows.first().and_then(|m| m.get("id")).cloned().unwrap_or(Value::Null),
    }))
}

fn provider_chat(intents: &Intents, pool: &Arc<Pool>, params: &Value) -> Result<Value, RpcError> {
    let provider = params
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if provider != PROVIDER_ID {
        return Err(RpcError::Protocol("unknown provider".into()));
    }
    gate_auth()?;
    let model = params
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let pool2 = pool.clone();
    let turn: TurnFn =
        Arc::new(move |raw: &[u8], cancel: &AtomicBool| session::run_turn(&pool2, raw, cancel));
    let (relay_url, relay_token) =
        relay::mint_turn(intents, model, turn, TOKEN_PREFIX).map_err(unavailable)?;
    Ok(json!({
        "relay_url": relay_url,
        "relay_token": relay_token,
    }))
}

fn command_run(params: &Value) -> Result<Value, RpcError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if name != "/cline" {
        return Err(RpcError::Protocol(format!("unknown command {name}")));
    }
    let argv: Vec<String> = params
        .get("argv")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    match argv.first().map(String::as_str).unwrap_or("") {
        "" => Ok(json!({})), // bare /cline → provider-login shortcut
        "status" => {
            let text = match setup::logged_in() {
                Some(info) => format!(
                    "Cline: signed in{} (cli {})",
                    info.get("email")
                        .and_then(Value::as_str)
                        .filter(|e| !e.is_empty())
                        .map(|e| format!(" as {e}"))
                        .unwrap_or_default(),
                    setup::cli_version().unwrap_or_else(|| "?".into()),
                ),
                None => match setup::cli_version() {
                    Some(v) => {
                        format!("Cline CLI {v} present but not signed in — run `cline auth`")
                    }
                    None => setup::INSTALL_HINT.into(),
                },
            };
            Ok(json!({"text": text}))
        }
        _ => Err(RpcError::Protocol("usage: /cline [status]".into())),
    }
}

// ---------- sidecar loop ----------

fn dispatch(
    method: &str,
    params: &Value,
    ops: &Ops,
    intents: &Intents,
    pool: &Arc<Pool>,
) -> Result<Value, RpcError> {
    match method {
        "plugin/manifest" => Ok(manifest()),
        "provider/auth/start" => auth_start(ops, params),
        "provider/auth/poll" => auth_poll(ops, params),
        "provider/auth/cancel" => auth_cancel(ops, params),
        "provider/auth/refresh" => auth_refresh(params),
        "provider/auth/revoke" => auth_revoke(params),
        "provider/usage" => usage::handle(params).map_err(unavailable),
        "provider/models" => provider_models(params),
        "provider/chat" => provider_chat(intents, pool, params),
        "command/run" => command_run(params),
        "plugin/tools" => Ok(json!({"tools": []})),
        "event/notify" | "plugin/shutdown" => Ok(json!({})),
        _ => Err(RpcError::Protocol(format!("unknown method {method}"))),
    }
}

/// What this CLI keeps between calls.
#[derive(Clone)]
pub struct Sidecar {
    ops: Ops,
    intents: Intents,
    pool: Arc<Pool>,
}

impl Default for Sidecar {
    fn default() -> Self {
        Self {
            ops: Arc::new(Mutex::new(HashMap::new())),
            intents: Default::default(),
            pool: Pool::new(Arc::new(ClineDriver)),
        }
    }
}

impl Sidecar {
    /// One call from Gray. The error is the object that goes in the reply.
    pub fn handle(&self, method: &str, params: &Value) -> Result<Value, Value> {
        dispatch(method, params, &self.ops, &self.intents, &self.pool).map_err(|e| error_value(&e))
    }
}
