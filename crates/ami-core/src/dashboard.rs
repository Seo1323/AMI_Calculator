//! One-call overview for the dashboard: total portfolio value and portfolio tiles.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::Result;
use crate::model::{AccountType, Portfolio};
use crate::money::{Currency, Money};
use crate::portfolio;
use crate::store::Store;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllocationSlice {
    pub instrument_id: Uuid,
    pub symbol: String,
    pub current_percent: Decimal,
    pub target_percent: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioTile {
    pub id: Uuid,
    pub name: String,
    /// In the dashboard currency (None if it cannot be converted).
    pub value: Option<Decimal>,
    pub gain: Option<Decimal>,
    /// Weighted mean of the manual interest rates, percent (see `PortfolioView`).
    pub avg_interest_percent: Option<Decimal>,
    pub max_deviation: Option<Decimal>,
    pub needs_rebalance: bool,
    pub complete: bool,
    /// The trade history is broken (see `PortfolioView::problem`); the numbers are left out.
    pub has_problem: bool,
    /// See `PortfolioView::money_return`.
    pub money_return: Option<crate::returns::Irr>,
    pub account_type: AccountType,
    /// Net money put in this calendar year, in the portfolio's own currency (IKE/IKZE limits are in PLN).
    pub contributed_this_year: Option<Decimal>,
    pub base_currency: Currency,
    /// Monthly contribution plan (amount in `base_currency`).
    pub plan: Option<portfolio::PlanStatus>,
    pub allocation: Vec<AllocationSlice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard {
    pub currency: Currency,
    pub total_value: Decimal,
    pub total_gain: Decimal,
    /// Mean of the manual interest rates across all portfolios, weighted by value.
    pub avg_interest_percent: Option<Decimal>,
    /// Money-weighted return of all portfolios together; None unless every portfolio is fully valued.
    pub money_return: Option<crate::returns::Irr>,
    /// Currencies that could not be converted (their amounts are left out).
    pub missing_rates: Vec<String>,
    pub portfolios: Vec<PortfolioTile>,
    /// Bonds held in any portfolio, for the calendar of interest periods and maturities.
    pub bonds: Vec<HeldBond>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldBond {
    pub portfolio_id: Uuid,
    pub portfolio_name: String,
    pub symbol: String,
    pub name: String,
    pub quantity: Decimal,
    /// In the dashboard currency, if known.
    pub value: Option<Decimal>,
    pub interest_percent: Option<Decimal>,
    pub start_date: Option<chrono::NaiveDate>,
    pub maturity_date: Option<chrono::NaiveDate>,
}

pub fn build(store: &Store, currency: &Currency) -> Result<Dashboard> {
    let fx = store.fx_table()?;
    let mut missing: Vec<String> = Vec::new();
    let mut note_missing = |c: &Currency| {
        if !missing.contains(&c.to_string()) {
            missing.push(c.to_string());
        }
    };
    let mut convert = |amount: Decimal, from: &Currency| -> Option<Decimal> {
        match fx.convert(&Money::new(amount, from.clone()), currency) {
            Ok(m) => Some(m.amount),
            Err(_) => {
                note_missing(from);
                None
            }
        }
    };

    let mut total_value = Decimal::ZERO;
    let mut total_gain = Decimal::ZERO;
    let (mut interest_sum, mut interest_weight) = (Decimal::ZERO, Decimal::ZERO);
    let mut tiles = Vec::new();
    let mut bonds = Vec::new();
    // All money put in, in the dashboard currency; None once any portfolio cannot be counted whole.
    let mut flows: Option<Vec<(chrono::NaiveDate, Decimal)>> = Some(Vec::new());
    let mut list = store.list::<Portfolio>()?;
    list.sort_by(|a, b| a.name.cmp(&b.name));
    for p in list {
        let v = portfolio::view(store, p.meta.id)?;
        portfolio::record_today(store, &v)?;
        let base = &v.portfolio.base_currency;
        let value = convert(v.total_value, base);
        let gain = convert(v.total_gain, base);
        total_value += value.unwrap_or_default();
        total_gain += gain.unwrap_or_default();
        if let (Some(rate), Some(w)) = (v.avg_interest_percent, convert(v.interest_value, base)) {
            interest_sum += rate * w;
            interest_weight += w;
        }
        let complete = v.missing_prices.is_empty() && v.missing_rates.is_empty();
        if !(complete && v.problem.is_none() && value.is_some() && v.flows.is_some()) {
            flows = None;
        }
        if let Some(all) = flows.as_mut() {
            for (day, amount) in v.flows.iter().flatten() {
                match convert(*amount, base) {
                    Some(a) => all.push((*day, a)),
                    None => {
                        flows = None;
                        break;
                    }
                }
            }
        }
        for pos in v.positions.iter().filter(|p| {
            p.instrument.kind == crate::model::InstrumentKind::Bond && p.quantity > Decimal::ZERO
        }) {
            bonds.push(HeldBond {
                portfolio_id: p.meta.id,
                portfolio_name: p.name.clone(),
                symbol: pos.instrument.symbol.clone(),
                name: pos.instrument.name.clone(),
                quantity: pos.quantity,
                value: pos
                    .value
                    .and_then(|x| convert(x, base))
                    .map(|x| x.round_dp(2)),
                interest_percent: pos.instrument.interest_percent,
                start_date: pos.instrument.start_date,
                maturity_date: pos.instrument.maturity_date,
            });
        }
        tiles.push(PortfolioTile {
            id: p.meta.id,
            name: p.name,
            value: value.map(|x| x.round_dp(2)),
            gain: gain.map(|x| x.round_dp(2)),
            avg_interest_percent: v.avg_interest_percent,
            max_deviation: v.max_deviation,
            needs_rebalance: v.needs_rebalance,
            complete,
            has_problem: v.problem.is_some(),
            money_return: v.money_return,
            account_type: v.portfolio.account_type,
            contributed_this_year: v.contributed_this_year,
            base_currency: base.clone(),
            plan: v.plan,
            allocation: v
                .positions
                .iter()
                .map(|pos| AllocationSlice {
                    instrument_id: pos.instrument.meta.id,
                    symbol: pos.instrument.symbol.clone(),
                    current_percent: pos.current_percent.unwrap_or_default(),
                    target_percent: pos.target_percent,
                })
                .collect(),
        });
    }

    Ok(Dashboard {
        currency: currency.clone(),
        total_value: total_value.round_dp(2),
        total_gain: total_gain.round_dp(2),
        avg_interest_percent: interest_sum
            .checked_div(interest_weight)
            .map(|a| a.round_dp(2)),
        money_return: flows.and_then(|f| {
            crate::returns::money_weighted(&f, total_value, chrono::Local::now().date_naive())
        }),
        missing_rates: missing,
        portfolios: tiles,
        bonds,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use chrono::{NaiveDate, Utc};
    use rust_decimal_macros::dec;

    #[test]
    fn total_converts_and_reports_missing_rates() {
        let s = Store::open_in_memory().unwrap();
        let pln = Currency::new("PLN").unwrap();
        let eur = Currency::new("EUR").unwrap();
        let mut ids = Vec::new();
        for (name, cur) in [("PLN", &pln), ("EUR", &eur)] {
            let p = s
                .save(Portfolio {
                    meta: Meta::new(),
                    name: name.into(),
                    base_currency: cur.clone(),
                    tolerance_percent: dec!(5),
                    account_type: AccountType::default(),
                    plan_amount: None,
                    plan_day: None,
                })
                .unwrap();
            let i = s
                .save(Instrument {
                    meta: Meta::new(),
                    symbol: name.into(),
                    name: name.into(),
                    kind: InstrumentKind::Etf,
                    currency: cur.clone(),
                    quote_source: QuoteSource::Manual,
                    fractional: false,
                    interest_percent: None,
                    capitalization: None,
                    start_date: None,
                    maturity_date: None,
                })
                .unwrap();
            s.save(Trade {
                meta: Meta::new(),
                portfolio_id: p.meta.id,
                instrument_id: i.meta.id,
                date: NaiveDate::from_ymd_opt(2026, 11, 18).unwrap(),
                side: TradeSide::Buy,
                quantity: dec!(10),
                price: dec!(100),
                fee: dec!(0),
            })
            .unwrap();
            s.set_quote(&Quote {
                instrument_id: i.meta.id,
                price: dec!(100),
                currency: cur.clone(),
                source: "manual".into(),
                fetched_at: Utc::now(),
                return_12m_percent: None,
                dividend_yield_percent: None,
            })
            .unwrap();
            ids.push(p.meta.id);
        }
        let d = build(&s, &pln).unwrap();
        assert_eq!(d.total_value, dec!(1000));
        assert_eq!(d.missing_rates, ["EUR"]);

        s.set_fx_rate(&FxRate {
            currency: eur,
            rate_pln: dec!(4.25),
            source: "nbp".into(),
            fetched_at: Utc::now(),
        })
        .unwrap();
        let d = build(&s, &pln).unwrap();
        assert_eq!(d.total_value, dec!(5250));
        assert!(d.missing_rates.is_empty());
    }

    #[test]
    fn interest_is_weighted_by_value() {
        let s = Store::open_in_memory().unwrap();
        let pln = Currency::new("PLN").unwrap();
        let p = s
            .save(Portfolio {
                meta: Meta::new(),
                name: "P".into(),
                base_currency: pln.clone(),
                tolerance_percent: dec!(5),
                account_type: AccountType::default(),
                plan_amount: None,
                plan_day: None,
            })
            .unwrap();
        // 1000 at 6% + 3000 at 2% = 3% overall; the unrated ETF must not count.
        for (kind, qty, rate) in [
            (InstrumentKind::Bond, dec!(10), Some(dec!(6))),
            (InstrumentKind::Deposit, dec!(3000), Some(dec!(2))),
            (InstrumentKind::Etf, dec!(10), None),
        ] {
            let i = s
                .save(Instrument {
                    meta: Meta::new(),
                    symbol: format!("{kind:?}"),
                    name: "x".into(),
                    kind,
                    currency: pln.clone(),
                    quote_source: QuoteSource::Manual,
                    fractional: false,
                    interest_percent: rate,
                    capitalization: None,
                    start_date: None,
                    maturity_date: None,
                })
                .unwrap();
            s.save(Trade {
                meta: Meta::new(),
                portfolio_id: p.meta.id,
                instrument_id: i.meta.id,
                date: NaiveDate::from_ymd_opt(2026, 11, 18).unwrap(),
                side: TradeSide::Buy,
                quantity: qty,
                price: if kind == InstrumentKind::Deposit {
                    dec!(1)
                } else {
                    dec!(100)
                },
                fee: dec!(0),
            })
            .unwrap();
            s.set_quote(&Quote {
                instrument_id: i.meta.id,
                price: if kind == InstrumentKind::Deposit {
                    dec!(1)
                } else {
                    dec!(100)
                },
                currency: pln.clone(),
                source: "manual".into(),
                fetched_at: Utc::now(),
                return_12m_percent: None,
                dividend_yield_percent: None,
            })
            .unwrap();
        }
        let d = build(&s, &pln).unwrap();
        assert_eq!(d.avg_interest_percent, Some(dec!(3)));
        assert_eq!(d.portfolios[0].avg_interest_percent, Some(dec!(3)));
    }

    #[test]
    fn history_records_one_value_per_day_and_tracks_invested() {
        let s = Store::open_in_memory().unwrap();
        let pln = Currency::new("PLN").unwrap();
        let p = s
            .save(Portfolio {
                meta: Meta::new(),
                name: "P".into(),
                base_currency: pln.clone(),
                tolerance_percent: dec!(5),
                account_type: AccountType::default(),
                plan_amount: None,
                plan_day: None,
            })
            .unwrap();
        let i = s
            .save(Instrument {
                meta: Meta::new(),
                symbol: "X".into(),
                name: "x".into(),
                kind: InstrumentKind::Etf,
                currency: pln.clone(),
                quote_source: QuoteSource::Manual,
                fractional: false,
                interest_percent: None,
                capitalization: None,
                start_date: None,
                maturity_date: None,
            })
            .unwrap();
        for (day, side, qty) in [
            (1, TradeSide::Buy, dec!(10)),
            (1, TradeSide::Buy, dec!(5)),
            (5, TradeSide::Sell, dec!(3)),
        ] {
            s.save(Trade {
                meta: Meta::new(),
                portfolio_id: p.meta.id,
                instrument_id: i.meta.id,
                date: NaiveDate::from_ymd_opt(2026, 11, day).unwrap(),
                side,
                quantity: qty,
                price: dec!(100),
                fee: dec!(0),
            })
            .unwrap();
        }
        s.set_quote(&Quote {
            instrument_id: i.meta.id,
            price: dec!(110),
            currency: pln.clone(),
            source: "manual".into(),
            fetched_at: Utc::now(),
            return_12m_percent: None,
            dividend_yield_percent: None,
        })
        .unwrap();
        build(&s, &pln).unwrap();
        build(&s, &pln).unwrap(); // same day: still one row
        let h = portfolio::history(&s, p.meta.id).unwrap();
        assert_eq!(h.values.len(), 1);
        assert_eq!(h.values[0].value, dec!(1320)); // 12 units x 110
        let inv: Vec<_> = h.invested.iter().map(|x| x.value).collect();
        assert_eq!(inv, [dec!(1500), dec!(1200)]);
    }
}
