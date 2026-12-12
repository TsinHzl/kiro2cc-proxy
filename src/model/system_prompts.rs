use std::{collections::BTreeMap, fs, path::PathBuf, sync::Arc};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};

tokio::task_local! {
    pub(crate) static ACTIVE: Arc<str>;
}

pub(crate) fn active() -> Option<Arc<str>> {
    ACTIVE.try_with(Arc::clone).ok()
}

pub(crate) fn redact_echo(body: String) -> String {
    let Some(text) = active() else { return body };
    let body = body.replace(text.as_ref(), "[redacted]");
    let encoded = serde_json::Value::String(text.to_string()).to_string();
    body.replace(&encoded[1..encoded.len() - 1], "[redacted]")
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Preset {
    name: String,
    text: Arc<str>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Library {
    presets: BTreeMap<String, Preset>,
    bindings: BTreeMap<u32, String>,
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Change {
    Create {
        name: String,
        text: String,
    },
    Edit {
        id: String,
        name: String,
        text: String,
    },
    Delete {
        id: String,
    },
    Bind {
        key_id: u32,
        #[serde(deserialize_with = "Deserialize::deserialize")]
        preset_id: Option<String>,
    },
}

#[derive(Debug)]
pub enum Error {
    Invalid,
    Missing,
    InUse,
    Save(anyhow::Error),
}

impl Library {
    fn validate(&self) -> Result<(), Error> {
        let mut names = std::collections::HashSet::new();
        for (id, preset) in &self.presets {
            if id.is_empty()
                || preset.name.trim().is_empty()
                || preset.text.trim().is_empty()
                || !names.insert(preset.name.trim())
            {
                return Err(Error::Invalid);
            }
        }
        if self
            .bindings
            .values()
            .any(|id| !self.presets.contains_key(id))
        {
            return Err(Error::Missing);
        }
        Ok(())
    }

    fn apply(&mut self, change: Change) -> Result<(), Error> {
        match change {
            Change::Create { name, text } => {
                self.presets.insert(
                    uuid::Uuid::new_v4().to_string(),
                    Preset {
                        name: name.trim().into(),
                        text: text.into(),
                    },
                );
            }
            Change::Edit { id, name, text } => {
                let preset = self.presets.get_mut(&id).ok_or(Error::Missing)?;
                *preset = Preset {
                    name: name.trim().into(),
                    text: text.into(),
                };
            }
            Change::Delete { id } => {
                if self.bindings.values().any(|bound| bound == &id) {
                    return Err(Error::InUse);
                }
                self.presets.remove(&id).ok_or(Error::Missing)?;
            }
            Change::Bind { key_id, preset_id } => {
                if let Some(id) = preset_id {
                    self.bindings.insert(key_id, id);
                } else {
                    self.bindings.remove(&key_id);
                }
            }
        }
        self.validate()
    }
}

pub struct PromptStore {
    path: PathBuf,
    state: RwLock<Library>,
    writer: Mutex<()>,
}

impl PromptStore {
    pub fn for_client(&self, key: u32, ua: &str) -> Option<Arc<str>> {
        let text = self.resolve(key)?;
        let (product, version) = ua.split_ascii_whitespace().next()?.split_once('/')?;
        if version.is_empty() || version.contains('/') {
            return None;
        }
        match product {
            "codex_cli_rs" | "codex-tui" | "codex_vscode" => Some(text),
            "claude-cli" | "claude-code" => {
                let entry = ua
                    .split_once('(')?
                    .1
                    .split_once(')')?
                    .0
                    .split(',')
                    .nth(1)?
                    .trim();
                matches!(entry, "cli" | "claude-vscode").then_some(text)
            }
            _ => None,
        }
    }

    pub fn load(path: PathBuf) -> anyhow::Result<Self> {
        let state: Library = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Library::default(),
            Err(e) => return Err(e.into()),
        };
        state
            .validate()
            .map_err(|_| anyhow::anyhow!("预设或绑定无效"))?;
        Ok(Self {
            path,
            state: RwLock::new(state),
            writer: Mutex::new(()),
        })
    }

    pub fn resolve(&self, key: u32) -> Option<Arc<str>> {
        let state = self.state.read();
        let id = state.bindings.get(&key)?;
        Some(state.presets.get(id)?.text.clone())
    }

    pub fn snapshot(&self, exists: impl Fn(u32) -> bool) -> Library {
        let mut state = self.state.read().clone();
        state.bindings.retain(|key, _| exists(*key));
        state
    }

    pub fn update(&self, change: Change, exists: impl Fn(u32) -> bool) -> Result<Library, Error> {
        let _guard = self.writer.lock();
        if let Change::Bind { key_id, .. } = &change
            && !exists(*key_id)
        {
            return Err(Error::Missing);
        }
        let mut next = self.snapshot(exists);
        next.apply(change)?;
        let bytes = serde_json::to_vec_pretty(&next).map_err(|e| Error::Save(e.into()))?;
        crate::common::fs::write_snapshot(&self.path, &bytes, false)
            .map_err(|e| Error::Save(e.into()))?;
        *self.state.write() = next.clone();
        Ok(next)
    }
}

#[cfg(test)]
mod tests;
