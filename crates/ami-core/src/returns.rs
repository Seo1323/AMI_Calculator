//! Money-weighted rate of return (XIRR) of a series of dated cash flows.
//!
//! The rate is a ratio, not an amount, so it is solved in `f64` and handed back as a rounded `Decimal`.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use serde::{Deserialize, Serialize};

/// Return of a portfolio over its whole life, percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Irr {
    pub percent: Decimal,
    /// True when the history spans a year or more and `percent` is per year; otherwise it is the
    /// return over the period so far (a few weeks annualized would look absurd).
    pub annualized: bool,
}

/// Annual rate `r` that makes the flows' value at `r` zero. Flows are from the investor's side:
/// money put in is negative, money taken out (and today's value) positive. None without both signs
/// or when no rate fits (the range is wide because a few days of history annualize to extreme rates).
pub fn xirr(flows: &[(NaiveDate, f64)]) -> Option<f64> {
    let first = flows.iter().map(|f| f.0).min()?;
    if !(flows.iter().any(|f| f.1 < 0.0) && flows.iter().any(|f| f.1 > 0.0)) {
        return None;
    }
    let npv = |r: f64| -> f64 {
        flows
            .iter()
            .map(|(d, v)| v / (1.0 + r).powf((*d - first).num_days() as f64 / 365.0))
            .sum()
    };
    // Bisection: slower than Newton but cannot diverge, and 300 halvings are microseconds.
    let (mut lo, mut hi) = (-0.999_999_999_f64, 1e9_f64);
    let (f_lo, f_hi) = (npv(lo), npv(hi));
    if !f_lo.is_finite() || !f_hi.is_finite() || f_lo.signum() == f_hi.signum() {
        return None;
    }
    for _ in 0..300 {
        let mid = (lo + hi) / 2.0;
        let f = npv(mid);
        if f == 0.0 {
            return Some(mid);
        }
        if f.signum() == f_lo.signum() {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some((lo + hi) / 2.0)
}

/// Return of money put in over time. `inflows` are money put in (positive) or taken out (negative) per
/// date, `value` is what the portfolio is worth on `today`.
pub fn money_weighted(
    inflows: &[(NaiveDate, Decimal)],
    value: Decimal,
    today: NaiveDate,
) -> Option<Irr> {
    let first = inflows.iter().map(|f| f.0).min()?;
    let mut flows: Vec<(NaiveDate, f64)> = inflows
        .iter()
        .map(|(d, v)| Some((*d, -v.to_f64()?)))
        .collect::<Option<_>>()?;
    flows.push((today, value.to_f64()?));
    let rate = xirr(&flows)?;
    let days = (today - first).num_days();
    let (r, annualized) = if days >= 365 {
        (rate, true)
    } else {
        ((1.0 + rate).powf(days.max(0) as f64 / 365.0) - 1.0, false)
    };
    Some(Irr {
        percent: Decimal::from_f64(r * 100.0)?.round_dp(2),
        annualized,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn ten_percent_over_one_year() {
        let r = money_weighted(&[(d(2025, 1, 1), dec!(1000))], dec!(1100), d(2026, 1, 1)).unwrap();
        assert_eq!(
            r,
            Irr {
                percent: dec!(10.00),
                annualized: true
            }
        );
    }

    #[test]
    fn a_late_deposit_weighs_less_than_an_early_one() {
        // 1000 in for a year, another 1000 for the last half year, 2150 at the end.
        let r = money_weighted(
            &[(d(2024, 1, 1), dec!(1000)), (d(2024, 7, 1), dec!(1000))],
            dec!(2150),
            d(2025, 1, 1),
        )
        .unwrap();
        // simple gain is 7.5%, but the second 1000 worked only half the time: about 10% a year
        assert!(r.percent > dec!(9.8) && r.percent < dec!(10.2), "{r:?}");
        assert!(r.annualized);
    }

    #[test]
    fn under_a_year_the_period_return_is_reported() {
        let r = money_weighted(&[(d(2026, 1, 1), dec!(1000))], dec!(1050), d(2026, 7, 1)).unwrap();
        assert_eq!(
            r,
            Irr {
                percent: dec!(5.00),
                annualized: false
            }
        );
    }

    #[test]
    fn a_loss_and_a_withdrawal() {
        // 1000 in, 500 out after a year, 400 left after two: a loss
        let r = money_weighted(
            &[(d(2024, 1, 1), dec!(1000)), (d(2025, 1, 1), dec!(-500))],
            dec!(400),
            d(2026, 1, 1),
        )
        .unwrap();
        assert!(r.percent < dec!(0), "{r:?}");
    }

    #[test]
    fn nothing_to_solve_gives_none() {
        assert_eq!(money_weighted(&[], dec!(100), d(2026, 1, 1)), None);
        // everything taken out and nothing left: only one sign
        assert_eq!(xirr(&[(d(2026, 1, 1), 100.0)]), None);
        // a total loss has no rate above -99.99%
        assert_eq!(
            money_weighted(&[(d(2025, 1, 1), dec!(1000))], dec!(0), d(2026, 1, 1)),
            None
        );
    }
}
