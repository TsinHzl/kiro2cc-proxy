use super::*;
use crate::model::usage::CodexIdentity;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Totals {
    pub requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    reasoning_tokens: u64,
    cost: f64,
}

impl From<DayTotals> for Totals {
    fn from(t: DayTotals) -> Self {
        Self {
            requests: t.requests,
            input_tokens: t.input_tokens,
            output_tokens: t.output_tokens,
            cache_read_tokens: t.cache_read_tokens,
            reasoning_tokens: t.reasoning_tokens,
            cost: t.cost,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct ModelRow {
    pub model: String,
    #[serde(flatten)]
    totals: Totals,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeyRow {
    pub api_key_id: u32,
    pub name: Option<String>,
    pub masked: Option<String>,
    #[serde(flatten)]
    totals: Totals,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexStats {
    from_date: String,
    to_date: String,
    pub total: Totals,
    pub history: BTreeMap<String, Totals>,
    pub models: Vec<ModelRow>,
    pub by_api_key: Vec<KeyRow>,
    pub retried: u64,
    quality: serde_json::Value,
}

impl UsageTracker {
    /// 与使用日志共用北京时间日汇总，跨 Key、模型合并同一账号的请求数与输入输出 Token。
    pub(crate) fn codex_today_totals(&self) -> BTreeMap<CodexIdentity, (u64, u64)> {
        let today = cst_date_of(&Utc::now());
        let mut totals = BTreeMap::new();
        for (key, row) in self.daily.read().iter() {
            if let Some(id) = key.codex
                && key.date == today
            {
                let (requests, tokens) = totals.entry(id).or_insert((0, 0_u64));
                *requests += row.requests;
                *tokens = tokens
                    .saturating_add(row.input_tokens)
                    .saturating_add(row.output_tokens);
            }
        }
        totals
    }

    pub(crate) fn codex_stats(&self, id: CodexIdentity, days: u32) -> CodexStats {
        let range = StatsRange::resolve(days, &cst_date_of(&Utc::now()));
        let mut agg = DailyAggregate::default();
        let mut quality = QualityAcc::default();
        let mut retried = 0;
        {
            let records = self.records.read();
            let daily = self.daily.read();
            for (key, totals) in daily.iter() {
                if key.codex == Some(id) && range.contains(&key.date) {
                    agg.merge_row(key, totals, &range.to_s);
                }
            }
            let from = agg.earliest_daily_date.as_ref().unwrap_or(&range.from_s);
            let bounds = cst_date_range_to_utc(from, &range.to_s);
            for r in records.iter() {
                let Some(c) = r.codex.filter(|c| c.account == id) else {
                    continue;
                };
                if record_in_range(r.created_at, bounds, from, &range.to_s, range.all_range) {
                    quality.push(r);
                    retried += u64::from(c.retried);
                }
            }
        }
        CodexStats::assemble(range, agg, retried, quality.finalize())
    }
}

impl CodexStats {
    fn assemble(
        range: StatsRange,
        agg: DailyAggregate,
        retried: u64,
        q: UsageQualityStats,
    ) -> Self {
        let from_date = if range.all_range {
            agg.earliest_daily_date.unwrap_or(range.from_s)
        } else {
            range.from_s
        };
        CodexStats {
            from_date,
            to_date: range.to_s,
            total: agg.total.into(),
            history: agg
                .by_date
                .into_iter()
                .map(|(d, t)| (d, t.into()))
                .collect(),
            models: agg
                .by_model
                .into_iter()
                .map(|(model, t)| ModelRow {
                    model,
                    totals: t.into(),
                })
                .collect(),
            by_api_key: agg
                .by_key
                .into_iter()
                .map(|(api_key_id, t)| KeyRow {
                    api_key_id,
                    name: None,
                    masked: None,
                    totals: t.into(),
                })
                .collect(),
            retried,
            quality: serde_json::json!({
                "completedRequests": q.completed_requests,
                "avgDurationMs": q.avg_duration_ms,
                "durationSamples": q.duration_samples,
                "avgFirstTokenMs": q.avg_first_token_ms,
                "firstTokenSamples": q.first_token_samples,
                "p95DurationMs": q.p95_duration_ms,
                "streamRate": q.stream_rate,
                "streamRequests": q.stream_requests,
            }),
        }
    }
}
