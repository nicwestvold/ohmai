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
    long_context: Option<LongContext>,
    /// The provider publishes no price (OpenAI's `codex-auto-review`): $0, reported apart.
    #[serde(default)]
    no_published_price: bool,
}

/// Higher rates for a whole request whose input exceeds `above` tokens (OpenAI's long
/// context). Every rate is listed: providers that use it publish all of them.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LongContext {
    above: i64,
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write5m: f64,
    cache_write1h: f64,
}

impl Price {
    /// USD for one request: `[input, output, cache read, 5m write, 1h write]` tokens.
    fn cost(&self, tokens: [i64; 5]) -> f64 {
        let [input, _, read, short, long] = tokens;
        let prompt = input
            .saturating_add(read)
            .saturating_add(short)
            .saturating_add(long);
        let rates = match &self.long_context {
            Some(tier) if prompt > tier.above => [
                tier.input,
                tier.output,
                tier.cache_read,
                tier.cache_write5m,
                tier.cache_write1h,
            ],
            _ => [
                self.input,
                self.output,
                self.cache_read.unwrap_or(self.input * 0.1),
                self.cache_write5m.unwrap_or(self.input * 1.25),
                self.cache_write1h.unwrap_or(self.input * 2.),
            ],
        };
        tokens
            .iter()
            .zip(rates)
            .map(|(n, rate)| *n as f64 * rate)
            .sum::<f64>()
            / 1_000_000.
    }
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
                // Anthropic snapshots end in `-20250929`, OpenAI's in `-2026-12-11`.
                let digits =
                    |s: &str, n: usize| s.len() == n && s.bytes().all(|c| c.is_ascii_digit());
                if let Some((base, date)) = name.rsplit_once(['-', '@'])
                    && digits(date, 8)
                {
                    return self.models.get(base);
                }
                let (base, day) = name.rsplit_once('-')?;
                let (base, month) = base.rsplit_once('-')?;
                let (base, year) = base.rsplit_once('-')?;
                (digits(year, 4) && digits(month, 2) && digits(day, 2)).then_some(())?;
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
    /// Tokens from models with no published price, counted in the cost as $0.
    pub no_published_price_tokens: i64,
}

impl Totals {
    fn add(&mut self, count: i64, counts: [i64; 6], cost: Option<f64>, free: bool) -> Result<()> {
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
        if free {
            self.no_published_price_tokens += tokens;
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
    // One row per response: a long-context tier prices each request on its own size.
    let mut stmt = snapshot.prepare(
        "SELECT model,input,output,cache_read,short,long,reasoning,cost
        FROM records WHERE source=?1 AND ts>=?2 AND ts<=?3 AND (?4 IS NULL OR session=?4)
        AND (?5 IS NULL OR project=?5)",
    )?;
    for (id, source) in &ledger.sources {
        let mut rows = stmt.query(params![id, start, through_ms, query.session, query.project])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let responses = 1;
            let counts: [i64; 6] = [
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ];
            let recorded: Option<f64> = row.get(7)?;
            let [input, output, read, short, long, _] = counts;
            let price = prices.get(&name);
            let cost = recorded.or_else(|| Some(price?.cost([input, output, read, short, long])));
            let free = recorded.is_none() && price.is_some_and(|p| p.no_published_price);
            let key = if query.by_model {
                name
            } else {
                source.agent.name().to_owned()
            };
            groups
                .entry(key)
                .or_default()
                .add(responses, counts, cost, free)?;
            total.add(responses, counts, cost, free)?;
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

#[cfg(test)]
mod tests {
    use super::Prices;

    fn bundled() -> Prices {
        serde_json::from_str(include_str!(
            "../../../Packages/OhmaiCore/Sources/OhmaiUsage/Resources/prices.json"
        ))
        .unwrap()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn long_context_prices_the_whole_request() {
        let prices = bundled();
        let astra = prices.get("gpt-6.3-astra").unwrap();
        // Exactly at the threshold stays standard: 272,000 × $8.
        assert!(close(astra.cost([272_000, 0, 0, 0, 0]), 2.176));
        // One token over: every token at the long rates, cached input included.
        assert!(close(
            astra.cost([2_001, 1_000, 270_000, 0, 0]),
            0.032016 + 0.216 + 0.06
        ));
        // A typical cached Codex turn at the standard tier.
        assert!(close(astra.cost([10_000, 2_000, 200_000, 0, 0]), 0.24));
        // Models without a tier never switch.
        let opus = prices.get("claude-opus-5-5").unwrap();
        assert!(close(opus.cost([1_000_000, 0, 0, 0, 0]), 4.0));
    }

    #[test]
    fn openai_cache_writes_are_explicit() {
        let prices = bundled();
        let sol = prices.get("gpt-6.1-sol").unwrap();
        // Not Anthropic's 1.25x and 2x input. Writes count toward the long-context size.
        assert!(close(sol.cost([0, 0, 0, 100_000, 0]), 0.25));
        assert!(close(sol.cost([0, 0, 0, 0, 100_000]), 0.5));
        assert!(close(sol.cost([0, 0, 0, 300_000, 0]), 1.5));
    }

    #[test]
    fn lookup_strips_both_snapshot_styles() {
        let prices = bundled();
        assert!(prices.get("gpt-6.3-astra-2026-12-11").is_some());
        assert!(prices.get("claude-sonnet-4-6-20260101").is_some());
        assert!(prices.get("anthropic.claude-opus-5-5").is_some());
        assert!(prices.get("gpt-6.3-astra-2026-12").is_none());
        assert!(prices.get("gpt-unknown").is_none());
    }

    #[test]
    fn no_published_price_is_zero_and_flagged() {
        let prices = bundled();
        let review = prices.get("codex-auto-review").unwrap();
        assert!(review.no_published_price);
        assert_eq!(
            review.cost([1_000_000, 1_000_000, 1_000_000, 1_000_000, 0]),
            0.0
        );
        assert!(!prices.get("gpt-6.3-astra").unwrap().no_published_price);
    }
}
