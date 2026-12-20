use super::*;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const COUNTS: &str = "https://chatgpt.com/backend-api/wham/analytics/daily-workspace-usage-counts";
const SPLIT: &str = "https://chatgpt.com/backend-api/wham/usage/daily-token-usage-breakdown";
const MAX_DAYS: u32 = 84;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct Counts {
    group_by: String,
    data: Vec<Day>,
}

#[derive(Deserialize)]
struct Day {
    date: NaiveDate,
    totals: Amounts,
    clients: Option<Vec<Client>>,
    models: Option<Vec<ModelTurns>>,
}

#[derive(Deserialize)]
struct Amounts {
    credits: f64,
    turns: Option<u64>,
    text_total_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct Client {
    client_id: String,
    credits: f64,
    #[serde(default)]
    turns: Option<u64>,
}

/// 按客户端聚合后的用量拆分（credits 与轮次分别累加）
#[derive(Debug, Clone, Copy, Default, Serialize)]
struct ClientSplit {
    credits: f64,
    turns: u64,
}

#[derive(Deserialize)]
struct ModelTurns {
    model: String,
    turns: u64,
}

#[derive(Deserialize)]
struct Breakdown {
    units: String,
    group_by: String,
    data: Vec<Shares>,
}

#[derive(Deserialize)]
struct Shares {
    date: NaiveDate,
    models: Vec<Share>,
}

#[derive(Deserialize)]
struct Share {
    model: String,
    speed: Option<String>,
    #[serde(rename = "credits")]
    weight: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    date: NaiveDate,
    credits: f64,
    turns: Option<u64>,
    tokens: Option<u64>,
    settled: bool,
    clients: BTreeMap<String, ClientSplit>,
    models: BTreeMap<String, f64>,
    model_turns: BTreeMap<String, u64>,
}

fn allocate(shares: Vec<Share>, credits: f64) -> BTreeMap<String, f64> {
    let mut weights = BTreeMap::new();
    for part in shares {
        if part.weight <= 0.0 || part.model.trim().is_empty() {
            continue;
        }
        let speed = part
            .speed
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "standard".into());
        let key = format!("{} · {speed}", part.model);
        *weights.entry(key).or_insert(0.0) += part.weight;
    }
    let total: f64 = weights.values().sum();
    if !total.is_finite() || total <= 0.0 || credits <= 0.0 {
        return BTreeMap::new();
    }
    for weight in weights.values_mut() {
        *weight = (*weight / total) * credits;
    }
    weights
}

fn rows(
    counts: Counts,
    split: Option<Breakdown>,
    start: NaiveDate,
    end: NaiveDate,
) -> Result<Vec<Row>, StatusCode> {
    if counts.group_by != "day" {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let mut shares: BTreeMap<_, _> = split
        .filter(|s| s.group_by == "day" && s.units == "percent")
        .into_iter()
        .flat_map(|s| s.data)
        .map(|d| (d.date, d.models))
        .collect();
    let mut result = BTreeMap::new();
    for d in counts.data {
        if !(start..=end).contains(&d.date) {
            continue;
        }
        let credits = d.totals.credits;
        if credits < 0.0 || result.contains_key(&d.date) {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let mut clients: BTreeMap<String, ClientSplit> = BTreeMap::new();
        for client in d.clients.unwrap_or_default() {
            let turns = client.turns.unwrap_or(0);
            if client.credits <= 0.0 && turns == 0 {
                continue;
            }
            let entry = clients.entry(client.client_id).or_default();
            entry.credits += client.credits;
            entry.turns += turns;
        }
        let models = allocate(shares.remove(&d.date).unwrap_or_default(), credits);
        let model_turns = d
            .models
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.turns > 0)
            .map(|m| (m.model, m.turns))
            .collect();
        result.insert(
            d.date,
            Row {
                date: d.date,
                credits,
                turns: d.totals.turns,
                tokens: d.totals.text_total_tokens,
                settled: d.date < end && d.totals.text_total_tokens.is_some(),
                clients,
                models,
                model_turns,
            },
        );
    }
    Ok(result.into_values().collect())
}

async fn read<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
) -> Result<T, StatusCode> {
    let response = request
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                StatusCode::GATEWAY_TIMEOUT
            } else {
                StatusCode::BAD_GATEWAY
            }
        })?;
    match response.status().as_u16() {
        200 => {}
        401 | 403 | 404 => return Err(StatusCode::FORBIDDEN),
        429 => return Err(StatusCode::SERVICE_UNAVAILABLE),
        _ => return Err(StatusCode::BAD_GATEWAY),
    }
    let mut data = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|_| StatusCode::BAD_GATEWAY)?;
        if data.len() + bytes.len() > MAX_BYTES {
            return Err(StatusCode::BAD_GATEWAY);
        }
        data.extend_from_slice(&bytes);
    }
    serde_json::from_slice(&data).map_err(|_| StatusCode::BAD_GATEWAY)
}

impl CodexService {
    pub(crate) async fn official_usage(&self, id: u64, days: u32) -> Result<Value, StatusCode> {
        let account = self.store.get(id).ok_or(StatusCode::NOT_FOUND)?;
        if account.chatgpt_account_id.trim().is_empty() {
            return Err(StatusCode::FORBIDDEN);
        }
        let end = Utc::now().date_naive();
        let span = if days == 0 {
            MAX_DAYS
        } else {
            days.min(MAX_DAYS)
        };
        let start = end - chrono::Duration::days(i64::from(span - 1));
        let query = format!("start_date={start}&end_date={end}&group_by=day");
        let get = |url: String| upstream::with_codex_headers(self.http.get(url), &account);
        let (counts, split) = tokio::join!(
            read::<Counts>(get(format!("{COUNTS}?{query}&workspace_user=true"))),
            read::<Breakdown>(get(format!("{SPLIT}?{query}"))),
        );
        let counts = counts.inspect_err(|s| tracing::warn!(id, status = %s, "官方历史查询失败"))?;
        let split = split
            .inspect_err(|s| tracing::warn!(id, status = %s, "模型拆分查询失败"))
            .ok();
        let rows = rows(counts, split, start, end)?;
        Ok(json!({"rows": rows, "start": start, "end": end, "creditsPerUsd": 25}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_history_normalizes_each_day_and_preserves_missing_values() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let raw = json!({"group_by":"day","data":[
            {"date":"2026-12-10","totals":{"credits":20,"turns":3,"text_total_tokens":123},
             "clients":[
                {"client_id":"CODEX_CLI","credits":0.0,"turns":3883},
                {"client_id":"CODEX_DESKTOP_APP","credits":5.0,"turns":11},
                {"client_id":"CODEX_UNKNOWN_DEFAULT","credits":0.0,"turns":0}
             ]},
            {"date":"2026-12-11","totals":{"credits":4}}
        ]});
        let split = json!({"group_by":"day","units":"percent","data":[
            {"date":"2026-12-10","models":[{"model":"A","credits":3},{"model":"B","credits":1}]}
        ]});
        let end = date.succ_opt().unwrap();
        let parsed = rows(
            serde_json::from_value(raw.clone()).unwrap(),
            Some(serde_json::from_value(split).unwrap()),
            date,
            end,
        )
        .unwrap();
        assert_eq!(parsed[0].models["A · standard"], 15.0);
        // clients：credits 为 0 但 turns > 0 的客户端保留轮次；全 0 的丢弃
        assert_eq!(parsed[0].clients.len(), 2);
        assert_eq!(parsed[0].clients["CODEX_CLI"].credits, 0.0);
        assert_eq!(parsed[0].clients["CODEX_CLI"].turns, 3883);
        assert_eq!(parsed[0].clients["CODEX_DESKTOP_APP"].credits, 5.0);
        assert_eq!(parsed[0].clients["CODEX_DESKTOP_APP"].turns, 11);
        assert!(!parsed[0].clients.contains_key("CODEX_UNKNOWN_DEFAULT"));
        assert!(parsed[0].settled);
        assert!(!parsed[1].settled);
        assert_eq!(parsed[1].tokens, None);
        let partial = rows(serde_json::from_value(raw).unwrap(), None, date, end).unwrap();
        assert_eq!(partial[0].credits, 20.0);
        assert!(partial[0].models.is_empty());
    }
}
