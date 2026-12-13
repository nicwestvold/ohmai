use crate::{Agent, Result, ledger::Ledger};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
pub enum Period {
    #[default]
    Month,
    Today,
    Since(String),
}

#[derive(Default)]
pub struct Query {
    pub period: Period,
    pub agent: Option<Agent>,
    pub session: Option<String>,
    pub project: Option<String>,
    pub by_model: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Prices {
    as_of: String,
    models: BTreeMap<String, Price>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Price {
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write5m: Option<f64>,
    cache_write1h: Option<f64>,
}

impl Prices {
    fn get(&self, model: &str) -> Option<&Price> {
        let mut name = model;
        for prefix in ["anthropic.", "anthropic/", "us.anthropic."] {
            name = name.strip_prefix(prefix).unwrap_or(name);
        }
        self.models
            .get(model)
            .or_else(|| self.models.get(name))
            .or_else(|| {
                let (base, date) = name.rsplit_once(['-', '@'])?;
                if date.len() != 8 || !date.bytes().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                self.models.get(base)
            })
    }
}

#[derive(Default, Serialize)]
pub struct Totals {
    pub responses: i64,
    pub tokens: i64,
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write_5m: i64,
    pub cache_write_1h: i64,
    pub reasoning: i64,
    pub known_cost_usd: f64,
    pub cost_usd: Option<f64>,
    pub unpriced_tokens: i64,
}

impl Totals {
    fn add(&mut self, count: i64, counts: [i64; 6], cost: Option<f64>) -> Result<()> {
        let [input, output, read, short, long, reasoning] = counts;
        let tokens = counts[..5]
            .iter()
            .try_fold(0i64, |a, n| a.checked_add(*n))
            .ok_or("overflow")?;
        for (field, delta) in [
            (&mut self.responses, count),
            (&mut self.input, input),
            (&mut self.output, output),
            (&mut self.cache_read, read),
            (&mut self.cache_write_5m, short),
            (&mut self.cache_write_1h, long),
            (&mut self.reasoning, reasoning),
            (&mut self.tokens, tokens),
        ] {
            *field = field.checked_add(delta).ok_or("overflow")?;
        }
        if let Some(cost) = cost {
            self.known_cost_usd += cost;
            if !self.known_cost_usd.is_finite() {
                return Err("invalid cost".into());
            }
        } else {
            self.unpriced_tokens += tokens;
        }
        self.cost_usd = (self.unpriced_tokens == 0).then_some(self.known_cost_usd);
        Ok(())
    }
}

#[derive(Serialize)]
pub struct Report {
    pub version: u8,
    pub since: String,
    pub through_ms: i64,
    pub prices_as_of: String,
    pub partial: bool,
    pub group_by: &'static str,
    pub groups: BTreeMap<String, Totals>,
    pub total: Totals,
}

pub(crate) fn summarize(
    ledger: &Ledger,
    query: &Query,
    now: SystemTime,
    partial: bool,
) -> Result<Report> {
    let prices: Prices = serde_json::from_str(include_str!(
        "../../../Packages/OhmaiCore/Sources/OhmaiUsage/Resources/prices.json"
    ))?;
    let through_ms = now.duration_since(UNIX_EPOCH)?.as_millis() as i64;
    let since = match &query.period {
        Period::Since(day) => day.clone(),
        period => ledger.db.query_row(
            "SELECT date(?/1000,'unixepoch','localtime',?)",
            params![
                through_ms,
                if matches!(period, Period::Today) {
                    "start of day"
                } else {
                    "start of month"
                }
            ],
            |row| row.get::<_, String>(0),
        )?,
    };
    let start: i64 = ledger.db.query_row(
        "SELECT CAST(strftime('%s', ?, 'utc') AS INTEGER)*1000",
        [&since],
        |r| r.get(0),
    )?;
    let mut groups = BTreeMap::<String, Totals>::new();
    let mut total = Totals {
        cost_usd: Some(0.0),
        ..Default::default()
    };
    // A concurrent watch may commit new records while this report is running.
    let snapshot = ledger.db.unchecked_transaction()?;
    let mut stmt = snapshot.prepare(
        "SELECT model,count(*),sum(input),sum(output),sum(cache_read),
            sum(short),sum(long),sum(reasoning),sum(cost)
        FROM records WHERE source=?1 AND ts>=?2 AND ts<=?3 AND (?4 IS NULL OR session=?4)
        AND (?5 IS NULL OR project=?5) GROUP BY model, cost IS NOT NULL",
    )?;
    for (id, source) in &ledger.sources {
        let mut rows = stmt.query(params![id, start, through_ms, query.session, query.project])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let responses: i64 = row.get(1)?;
            let counts: [i64; 6] = [
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            ];
            let recorded: Option<f64> = row.get(8)?;
            let cost = recorded.or_else(|| {
                let p = prices.get(&name)?;
                let rates = [
                    p.input,
                    p.output,
                    p.cache_read.unwrap_or(p.input * 0.1),
                    p.cache_write5m.unwrap_or(p.input * 1.25),
                    p.cache_write1h.unwrap_or(p.input * 2.),
                ];
                Some(
                    counts
                        .iter()
                        .zip(rates)
                        .map(|(n, rate)| *n as f64 * rate)
                        .sum::<f64>()
                        / 1_000_000.,
                )
            });
            let key = if query.by_model {
                name
            } else {
                source.agent.name().to_owned()
            };
            groups
                .entry(key)
                .or_default()
                .add(responses, counts, cost)?;
            total.add(responses, counts, cost)?;
        }
    }
    Ok(Report {
        version: 1,
        since,
        through_ms,
        prices_as_of: prices.as_of,
        partial,
        group_by: if query.by_model { "model" } else { "agent" },
        groups,
        total,
    })
}
