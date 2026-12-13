//! Reduce a single complete JSONL record to accounting fields. Never materialize
//! message content, tool arguments, instructions or transcript error strings.
use crate::Agent;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::time::UNIX_EPOCH;

#[derive(Default)]
pub struct Context {
    pub session: String,
    pub model: String,
    pub project: Option<String>,
}

pub struct Record {
    pub key: String,
    pub timestamp: i64,
    pub model: String,
    pub tokens: [i64; 6],
    pub cost: Option<f64>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Timestamp<'a> {
    Text(&'a str),
    Millis(i64),
}

impl Timestamp<'_> {
    fn millis(self) -> Option<i64> {
        match self {
            Self::Millis(n) => Some(n),
            Self::Text(s) => humantime::parse_rfc3339(s)
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_millis()
                .try_into()
                .ok(),
        }
    }
}

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    timestamp: Option<Timestamp<'a>>,
    id: Option<String>,
    #[serde(rename = "sessionId")]
    session: Option<String>,
    #[serde(rename = "requestId")]
    request: Option<String>,
    cwd: Option<String>,
    message: Option<&'a RawValue>,
    payload: Option<&'a RawValue>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Body {
    id: Option<String>,
    role: Option<String>,
    response_id: Option<String>,
    session_id: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    cwd: Option<String>,
    usage: Option<Usage>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Usage {
    #[serde(alias = "input")]
    input_tokens: Option<i64>,
    #[serde(alias = "output")]
    output_tokens: Option<i64>,
    #[serde(alias = "cacheRead")]
    cache_read_input_tokens: i64,
    #[serde(alias = "cacheWrite")]
    cache_write_input_tokens: i64,
    cached_input_tokens: i64,
    cache_creation_input_tokens: i64,
    cache_creation: Option<Creation>,
    output_tokens_details: Option<Details>,
    reasoning_output_tokens: i64,
    cost: Option<Cost>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Creation {
    ephemeral_5m_input_tokens: i64,
    ephemeral_1h_input_tokens: i64,
}

#[derive(Deserialize)]
struct Details {
    thinking_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct Cost {
    total: Option<f64>,
}

fn valid(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}

fn body(raw: Option<&RawValue>) -> Result<Body, ()> {
    serde_json::from_str(raw.ok_or(())?.get()).map_err(|_| ())
}

impl Context {
    fn project(&mut self, cwd: Option<String>) {
        if let Some(path) = cwd {
            self.project =
                (path.len() <= 4096 && std::path::Path::new(&path).is_absolute()).then_some(path);
        }
    }

    pub fn parse(&mut self, agent: Agent, bytes: &[u8]) -> Result<Option<Record>, ()> {
        // Skip common non-accounting records before JSON decoding.
        let has = |key: &[u8]| memchr::memmem::find(bytes, key).is_some();
        let candidate = match agent {
            Agent::Claude => has(br#""usage""#),
            Agent::Codex => {
                has(br#""token_usage_record""#)
                    || has(br#""session_meta""#)
                    || has(br#""turn_context""#)
            }
            Agent::Pi => has(br#""usage""#) || has(br#""session""#),
        };
        if !candidate {
            return Ok(None);
        }
        let line: Line = serde_json::from_slice(bytes).map_err(|_| ())?;
        let (key, model, usage) = match (agent, line.kind) {
            (Agent::Codex, "session_meta" | "turn_context") => {
                let meta = body(line.payload)?;
                if line.kind == "session_meta" {
                    self.session = meta.id.or(meta.session_id).filter(|s| valid(s)).ok_or(())?;
                    self.model.clear();
                    self.project = None;
                }
                if let Some(model) = meta.model {
                    self.model = valid(&model).then_some(model).ok_or(())?;
                }
                self.project(meta.cwd);
                return Ok(None);
            }
            (Agent::Codex, "token_usage_record") => {
                let b = body(line.payload)?;
                if let Some(id) = b.session_id {
                    self.session = valid(&id).then_some(id).ok_or(())?;
                }
                let id = b.response_id.filter(|s| valid(s)).ok_or(())?;
                let model = if self.model.is_empty() {
                    "unknown".into()
                } else {
                    self.model.clone()
                };
                (format!("codex:{id}"), model, b.usage.ok_or(())?)
            }
            (Agent::Claude, "assistant") => {
                let b = body(line.message)?;
                let Some(u) = b.usage else { return Ok(None) };
                let model = b.model.ok_or(())?;
                if model == "<synthetic>" {
                    return Ok(None);
                }
                let id = b.id.or(line.request).filter(|s| valid(s)).ok_or(())?;
                self.session = line.session.unwrap_or_default();
                self.project = None;
                self.project(line.cwd);
                (format!("claude:{id}"), model, u)
            }
            (Agent::Pi, "session") => {
                if let Some(id) = line.id {
                    self.session = valid(&id).then_some(id).ok_or(())?;
                }
                self.project(line.cwd);
                return Ok(None);
            }
            (Agent::Pi, "message" | "usage" | "compaction" | "branch_summary") => {
                let b: Body = if line.kind == "message" {
                    let msg = body(line.message)?;
                    if msg.role.as_deref() != Some("assistant") {
                        return Ok(None);
                    }
                    msg
                } else {
                    serde_json::from_slice(bytes).map_err(|_| ())?
                };
                let Some(u) = b.usage else { return Ok(None) };
                let id = line.id.filter(|s| valid(s)).ok_or(())?;
                let model = [b.provider, b.model]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("/");
                let model = if model.is_empty() {
                    "unknown".into()
                } else {
                    model
                };
                (format!("pi:{}:{id}", self.session), model, u)
            }
            _ => return Ok(None),
        };
        if !valid(&model) || (!self.session.is_empty() && !valid(&self.session)) {
            self.session.clear();
            return Err(());
        }
        let timestamp = line.timestamp.and_then(Timestamp::millis).ok_or(())?;
        if usage.input_tokens.is_none()
            && usage.output_tokens.is_none()
            && usage.cache_read_input_tokens == 0
            && usage.cache_write_input_tokens == 0
            && usage.cache_creation_input_tokens == 0
        {
            return Err(());
        }
        let mut input = usage.input_tokens.unwrap_or_default();
        let mut read = usage.cache_read_input_tokens;
        let mut short = usage.cache_write_input_tokens;
        let mut long = 0;
        let mut reasoning = usage.reasoning_output_tokens;
        let mut cost = None;
        match agent {
            Agent::Claude => {
                short = usage.cache_creation_input_tokens;
                if let Some(split) = usage.cache_creation {
                    short = split.ephemeral_5m_input_tokens;
                    long = split.ephemeral_1h_input_tokens;
                }
                reasoning = usage
                    .output_tokens_details
                    .and_then(|d| d.thinking_tokens)
                    .unwrap_or_default();
            }
            Agent::Codex => {
                read = usage.cached_input_tokens;
                input = input.checked_sub(read).ok_or(())?;
            }
            Agent::Pi => cost = usage.cost.and_then(|c| c.total),
        }
        let tokens = [
            input,
            usage.output_tokens.unwrap_or_default(),
            read,
            short,
            long,
            reasoning,
        ];
        if tokens.iter().any(|n| !(0..=1_000_000_000_000).contains(n))
            || cost.is_some_and(|v| v < 0.0 || !v.is_finite())
        {
            return Err(());
        }
        Ok(Some(Record {
            key,
            model,
            timestamp,
            tokens,
            cost,
        }))
    }
}
