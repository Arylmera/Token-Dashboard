//! Spend of the current day, week (from Monday) and month against the caps the
//! user set. UTC, like the month-to-date figures of the other budget reports.

use std::path::Path;

use rusqlite::Connection;
use serde::Serialize;

use crate::burn_rate::spend_since;
use crate::preferences::get_budgets;
use crate::pricing::Pricing;
use crate::queries::{get_plan, open_ro};

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    /// 80 % is spent, or the spend so far leads past the cap.
    Warn,
    /// The cap is spent.
    Over,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BudgetWindow {
    pub cap_usd: f64,
    pub used_usd: f64,
    /// Spend at the end of the period, when it goes on at the same rate.
    pub projected_usd: f64,
    pub status: Status,
}

/// `None` for a period without a cap.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct BudgetWindows {
    pub daily: Option<BudgetWindow>,
    pub weekly: Option<BudgetWindow>,
    pub monthly: Option<BudgetWindow>,
}

/// Below this share of the period a projection says nothing: one dollar in the
/// first minutes of a month would be thousands.
const MIN_ELAPSED: f64 = 0.1;

fn window(cap_usd: f64, used_usd: f64, elapsed: f64) -> BudgetWindow {
    let projected_usd = if elapsed < MIN_ELAPSED {
        used_usd
    } else {
        used_usd / elapsed.min(1.0)
    };
    let status = if used_usd >= cap_usd {
        Status::Over
    } else if used_usd >= 0.8 * cap_usd || projected_usd > cap_usd {
        Status::Warn
    } else {
        Status::Ok
    };
    BudgetWindow {
        cap_usd,
        used_usd,
        projected_usd,
        status,
    }
}

/// Dollar caps belong to the API plan; a subscription has token limits.
pub fn windows<P: AsRef<Path>>(db: P, pricing: &Pricing) -> rusqlite::Result<BudgetWindows> {
    let db = db.as_ref();
    if get_plan(db)? != "api" {
        return Ok(BudgetWindows::default());
    }
    let caps = get_budgets(db)?;
    let conn = open_ro(db)?;
    let of = |cap: Option<f64>, start: &str, end: &str| {
        cap.map(|cap| current(&conn, pricing, cap, start, end))
            .transpose()
    };
    Ok(BudgetWindows {
        daily: of(caps.daily, "'now', 'start of day'", "'+1 day'")?,
        // The coming Sunday, or today when it is one, less six days.
        weekly: of(
            caps.weekly,
            "'now', 'start of day', 'weekday 0', '-6 days'",
            "'+7 days'",
        )?,
        monthly: of(caps.monthly, "'now', 'start of month'", "'+1 month'")?,
    })
}

/// `start` and `end` are SQLite date arguments, written above.
fn current(
    conn: &Connection,
    pricing: &Pricing,
    cap: f64,
    start: &str,
    end: &str,
) -> rusqlite::Result<BudgetWindow> {
    let sql = format!(
        "SELECT date({start}), (julianday('now') - julianday({start})) \
                / (julianday({start}, {end}) - julianday({start}))"
    );
    let (day, elapsed): (String, f64) = conn.query_row(&sql, [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(window(cap, spend_since(conn, pricing, &day)?, elapsed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_follows_the_spend_and_the_projection() {
        let got = |used, elapsed| window(100.0, used, elapsed).status;
        assert_eq!(got(30.0, 0.5), Status::Ok);
        assert_eq!(got(60.0, 0.5), Status::Warn, "leads to 120");
        assert_eq!(got(85.0, 0.95), Status::Warn, "80 % is spent");
        assert_eq!(got(100.0, 0.95), Status::Over);
        assert_eq!(got(5.0, 0.01), Status::Ok, "too early to project");
        assert_eq!(window(100.0, 60.0, 0.5).projected_usd, 120.0);
    }

    #[test]
    fn each_period_counts_its_own_days() {
        let f = tempfile::NamedTempFile::new().unwrap();
        crate::db::init_db(f.path()).unwrap();
        let conn = Connection::open(f.path()).unwrap();
        conn.execute_batch(
            "INSERT OR REPLACE INTO plan (k, v) VALUES ('plan', 'api'), \
             ('budget_daily_usd', '10'), ('budget_weekly_usd', '1000'), ('budget_monthly_usd', '1000')",
        )
        .unwrap();
        // $5 at each of these moments: now, and in the last second before the
        // day, the week and the month.
        for (i, at) in [
            "'now'",
            "'now', 'start of day', '-1 second'",
            "'now', 'start of day', 'weekday 0', '-6 days', '-1 second'",
            "'now', 'start of month', '-1 second'",
        ]
        .iter()
        .enumerate()
        {
            let sql = format!(
                "INSERT INTO messages (uuid, session_id, project_slug, type, timestamp, model, input_tokens) \
                 VALUES ('m{i}', 's', 'p', 'assistant', strftime('%Y-%m-%dT%H:%M:%SZ', {at}), 'claude-opus-4-7', 1000000)"
            );
            conn.execute(&sql, []).unwrap();
        }
        let spent = |start: &str| -> f64 {
            let sql =
                format!("SELECT 5.0 * COUNT(*) FROM messages WHERE timestamp >= date({start})");
            conn.query_row(&sql, [], |r| r.get(0)).unwrap()
        };
        let got = windows(f.path(), &Pricing::embedded()).unwrap();
        assert_eq!(got.daily.unwrap().used_usd, 5.0);
        assert_eq!(
            got.weekly.unwrap().used_usd,
            spent("'now', 'start of day', 'weekday 0', '-6 days'")
        );
        assert_eq!(
            got.monthly.unwrap().used_usd,
            spent("'now', 'start of month'")
        );

        conn.execute("UPDATE plan SET v = 'max' WHERE k = 'plan'", [])
            .unwrap();
        let got = windows(f.path(), &Pricing::embedded()).unwrap();
        assert_eq!(got, BudgetWindows::default());
    }
}
