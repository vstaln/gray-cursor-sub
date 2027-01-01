//! The Grok, Copilot and Cline plugins, folded in as parts. Each keeps its
//! provider, sign-in methods, command and settings, and runs on its own
//! thread. This file only decides which one a call is for.

use std::io::Write;
use std::sync::mpsc::{channel, Sender};
use std::thread::JoinHandle;

use cursor_sub::{cline, copilot, grok};
use serde_json::{json, Value};

pub fn manifest(name: &str) -> Value {
    match name {
        "grok" => grok::manifest(),
        "copilot" => copilot::manifest(),
        _ => cline::manifest(),
    }
}

/// Add what a folded plugin declared on its own to the merged manifest.
pub fn add_to_manifest(into: &mut Value, sub: &Value) {
    for key in ["providers", "commands", "subcommands"] {
        let Some(more) = sub[key].as_array() else {
            continue;
        };
        match into[key].as_array_mut() {
            Some(list) => list.extend(more.iter().cloned()),
            None => into[key] = json!(more),
        }
    }
    if let Some(more) = sub["command_descriptions"].as_object() {
        for (command, text) in more {
            into["command_descriptions"][command] = text.clone();
        }
    }
}

enum Sub {
    Grok(grok::Sidecar),
    Copilot(copilot::Sidecar),
    Cline(cline::Sidecar),
}

impl Sub {
    fn new(name: &str) -> Self {
        match name {
            "grok" => Self::Grok(Default::default()),
            "copilot" => Self::Copilot(Default::default()),
            _ => Self::Cline(Default::default()),
        }
    }

    fn handle(&self, method: &str, params: &Value) -> Result<Value, Value> {
        match self {
            Self::Grok(s) => s.handle(method, params),
            Self::Copilot(s) => s.handle(method, params),
            Self::Cline(s) => s.handle(method, params),
        }
    }
}

struct Call {
    id: Value,
    method: String,
    params: Value,
}

pub struct Subs {
    calls: Vec<(&'static str, Sender<Call>)>,
    threads: Vec<JoinHandle<()>>,
}

impl Subs {
    pub fn start(names: impl Iterator<Item = &'static str>) -> Self {
        let mut subs = Self {
            calls: Vec::new(),
            threads: Vec::new(),
        };
        for name in names {
            let (tx, rx) = channel::<Call>();
            subs.calls.push((name, tx));
            subs.threads.push(std::thread::spawn(move || {
                let sub = Sub::new(name);
                for call in rx {
                    let reply = reply(name, &sub, &call);
                    if call.id.is_null() {
                        continue;
                    }
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "{reply}").and_then(|()| out.flush());
                }
            }));
        }
        subs
    }

    /// Finish what was asked, then let each plugin stop its CLI.
    pub fn close(self) {
        drop(self.calls);
        for thread in self.threads {
            let _ = thread.join();
        }
    }

    /// Hand a call to the folded plugin it is for. Gives the params back when
    /// the call is Cursor's.
    pub fn send(&self, id: &Value, method: &str, mut params: Value) -> Option<Value> {
        let Some(name) = owner(method, &params) else {
            return Some(params);
        };
        let Some((_, tx)) = self.calls.iter().find(|(n, _)| *n == name) else {
            return Some(params);
        };
        if let Some(op) = params["operation_id"].as_str() {
            params["operation_id"] = json!(op.split_once(':').map_or(op, |(_, op)| op));
        }
        let _ = tx.send(Call {
            id: id.clone(),
            method: method.to_string(),
            params,
        });
        None
    }
}

/// Gray names the provider on every provider call except a sign-in's poll and
/// cancel, which carry only the operation id. So those ids are marked with the
/// part's name on the way out (see `reply`).
fn owner(method: &str, params: &Value) -> Option<&'static str> {
    let name = match method {
        "command/run" => params["name"].as_str()?.trim_start_matches('/'),
        "provider/auth/poll" | "provider/auth/cancel" => {
            params["operation_id"].as_str()?.split_once(':')?.0
        }
        _ if method.starts_with("provider/") => params["provider"].as_str()?,
        _ => return None,
    };
    ["grok", "copilot", "cline"]
        .into_iter()
        .find(|n| *n == name)
}

fn reply(name: &str, sub: &Sub, call: &Call) -> Value {
    match sub.handle(&call.method, &call.params) {
        Ok(mut result) => {
            if let Some(op) = result["operation_id"].as_str() {
                result["operation_id"] = json!(format!("{name}:{op}"));
            }
            json!({"id": call.id, "result": result})
        }
        Err(error) => json!({"id": call.id, "error": error}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_go_to_the_plugin_they_name() {
        let for_provider = |p: &str| owner("provider/chat", &json!({"provider": p}));
        assert_eq!(for_provider("grok"), Some("grok"));
        assert_eq!(for_provider("cursor"), None);
        let command = |n: &str| owner("command/run", &json!({"name": n}));
        assert_eq!(command("/copilot"), Some("copilot"));
        assert_eq!(command("/cursor"), None);
        let poll = |op: &str| owner("provider/auth/poll", &json!({"operation_id": op}));
        assert_eq!(poll("cline:abc"), Some("cline"));
        assert_eq!(poll("cline:"), Some("cline"));
        assert_eq!(poll("2f1c-uuid"), None);
        assert_eq!(owner("plugin/manifest", &json!({})), None);
    }

    #[test]
    fn a_part_that_is_off_is_not_called() {
        let subs = Subs::start(std::iter::empty());
        let params = json!({"provider": "grok"});
        assert_eq!(
            subs.send(&json!(1), "provider/chat", params.clone()),
            Some(params)
        );
    }

    #[test]
    fn a_reply_carries_the_call_id_and_an_error_stays_an_error() {
        let call = Call {
            id: json!(7),
            method: "command/run".into(),
            params: json!({"name": "/grok", "argv": ["nope"]}),
        };
        let reply = reply("grok", &Sub::new("grok"), &call);
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["error"]["code"], "protocol");
    }
}
