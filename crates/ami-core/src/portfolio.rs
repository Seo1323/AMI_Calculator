//! Portfolio state derived from trades, prices and exchange rates.

use std::collections::{BTreeMap, HashMap, VecDeque};

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{CoreError, Result};
use crate::fx::FxTable;
use crate::model::*;
use crate::money::{MAX_AMOUNT, Money};
use crate::rebalance::{self, Mode, Position, RebalanceInput, RebalanceResult};
use crate::store::Store;

const HUNDRED: Decimal = Decimal::ONE_HUNDRED;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Holding {
    pub quantity: Decimal,
    /// Remaining cost basis (FIFO: the cost of the lots still held) incl. buy fees, in instrument currency.
    pub cost: Decimal,
    /// Realised gain/loss from sells (FIFO, sell fees deducted), in instrument currency.
    pub realized: Decimal,
    /// Purchase lots still held, oldest first: (units, their cost incl. buy fee).
    #[serde(skip)]
    pub lots: VecDeque<(Decimal, Decimal)>,
}

impl Holding {
    /// Cost of the oldest `units` held (what a FIFO sale of them would take out), in instrument currency.
    pub fn fifo_cost(&self, units: Decimal) -> Decimal {
        let mut left = units;
        let mut cost = Decimal::ZERO;
        for (q, c) in &self.lots {
            if left <= Decimal::ZERO {
                break;
            }
            let take = left.min(*q);
            // divide first: cost x units could pass Decimal's range (cost alone can be 1e24)
            cost += if take == *q { *c } else { *c * (take / *q) };
            left -= take;
        }
        cost
    }
}

/// One sale with its FIFO cost, for the yearly tax summary (instrument currency).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sale {
    pub instrument_id: Uuid,
    pub date: NaiveDate,
    /// Units x price.
    pub proceeds: Decimal,
    /// FIFO cost of the units sold (incl. their buy fees) plus the sell fee.
    pub cost: Decimal,
}

/// Replays trades in date order. Fails if a sell exceeds the quantity held.
pub fn holdings(trades: &[Trade]) -> Result<BTreeMap<Uuid, Holding>> {
    replay(trades).map(|(h, _)| h)
}

/// Like [`holdings`], plus every sale with its FIFO cost (the method the Polish tax office uses).
pub fn replay(trades: &[Trade]) -> Result<(BTreeMap<Uuid, Holding>, Vec<Sale>)> {
    let mut sorted: Vec<&Trade> = trades
        .iter()
        .filter(|t| t.meta.deleted_at.is_none())
        .collect();
    // A trade has a date but no time, so within a day buys come first: a backfilled buy must not make an
    // earlier-entered sell of the same day look like an oversell.
    sorted.sort_by_key(|t| (t.date, t.side == TradeSide::Sell, t.meta.created_at));
    let mut map: BTreeMap<Uuid, Holding> = BTreeMap::new();
    let mut sales = Vec::new();
    for t in sorted {
        // A zero-quantity trade changes nothing (and a sell of 0 would divide the cost by a zero quantity).
        if t.quantity.is_zero() {
            continue;
        }
        // Saved before the limit existed? A product of absurd values would panic, so refuse it here.
        if t.quantity.max(t.price).max(t.fee) > MAX_AMOUNT {
            return Err(CoreError::Validation("trade value is too large".into()));
        }
        let h = map.entry(t.instrument_id).or_default();
        match t.side {
            TradeSide::Buy => {
                let cost = t.quantity * t.price + t.fee;
                h.quantity += t.quantity;
                h.cost += cost;
                h.lots.push_back((t.quantity, cost));
            }
            TradeSide::Sell => {
                if t.quantity > h.quantity {
                    return Err(CoreError::Oversold {
                        date: t.date.to_string(),
                    });
                }
                let cost_out = h.fifo_cost(t.quantity);
                let mut left = t.quantity;
                while left > Decimal::ZERO {
                    let Some((q, c)) = h.lots.front_mut() else {
                        break;
                    };
                    if *q <= left {
                        left -= *q;
                        h.lots.pop_front();
                    } else {
                        *c -= *c * (left / *q);
                        *q -= left;
                        left = Decimal::ZERO;
                    }
                }
                let proceeds = t.quantity * t.price;
                h.realized += proceeds - t.fee - cost_out;
                h.cost -= cost_out;
                h.quantity -= t.quantity;
                if h.quantity.is_zero() {
                    h.cost = Decimal::ZERO;
                    h.lots.clear();
                }
                sales.push(Sale {
                    instrument_id: t.instrument_id,
                    date: t.date,
                    proceeds,
                    cost: cost_out + t.fee,
                });
            }
        }
    }
    Ok((map, sales))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PositionView {
    pub instrument: Instrument,
    pub quantity: Decimal,
    /// Average purchase price in instrument currency.
    pub avg_cost: Option<Decimal>,
    pub price: Option<Decimal>,
    pub price_at: Option<DateTime<Utc>>,
    pub price_source: Option<String>,
    /// Value in the portfolio base currency (None if price or FX rate is missing).
    pub value: Option<Decimal>,
    /// Unrealised gain in base currency.
    pub gain: Option<Decimal>,
    pub realized: Decimal,
    pub target_percent: Decimal,
    pub current_percent: Option<Decimal>,
}

/// Why a portfolio could not be valued (its trade history is broken), in the frontend's error shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Problem {
    pub code: String,
    pub message: String,
}

/// Share of one asset kind (ETF, bonds, cash...) in the portfolio value.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KindShare {
    pub kind: InstrumentKind,
    /// Value in the portfolio base currency.
    pub value: Decimal,
    /// Percent of `total_value`.
    pub percent: Decimal,
}

/// Fixed order, so a kind keeps its place (and its chart color) whatever the amounts are.
const KIND_ORDER: [InstrumentKind; 7] = [
    InstrumentKind::Etf,
    InstrumentKind::Stock,
    InstrumentKind::Bond,
    InstrumentKind::Crypto,
    InstrumentKind::Cash,
    InstrumentKind::Deposit,
    InstrumentKind::Other,
];

/// Value per asset kind for the allocation chart: only valued positions count, kinds without value
/// are left out.
fn kind_shares(positions: &[PositionView], total: Decimal) -> Vec<KindShare> {
    if total <= Decimal::ZERO {
        return Vec::new();
    }
    KIND_ORDER
        .iter()
        .filter_map(|kind| {
            let value: Decimal = positions
                .iter()
                .filter(|p| p.instrument.kind == *kind)
                .filter_map(|p| p.value)
                .sum();
            (value > Decimal::ZERO).then(|| KindShare {
                kind: *kind,
                value: value.round_dp(2),
                percent: (value / total * HUNDRED).round_dp(2),
            })
        })
        .collect()
}

/// Mean of the manual interest rates weighted by position value, and the total weight.
/// Positions without a rate or without a value are left out.
fn weighted_interest(positions: &[PositionView]) -> (Option<Decimal>, Decimal) {
    let (mut sum, mut weight) = (Decimal::ZERO, Decimal::ZERO);
    for p in positions {
        if let (Some(rate), Some(v)) = (p.instrument.interest_percent, p.value) {
            sum += rate * v;
            weight += v;
        }
    }
    (
        sum.checked_div(weight).map(|a| a.round_dp(2)),
        weight.round_dp(2),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioView {
    pub portfolio: Portfolio,
    pub positions: Vec<PositionView>,
    /// Sum of positions whose value is known, in base currency.
    pub total_value: Decimal,
    pub total_gain: Decimal,
    pub targets_sum: Decimal,
    /// Symbols without a price.
    pub missing_prices: Vec<String>,
    /// Currencies without an exchange rate.
    pub missing_rates: Vec<String>,
    pub max_deviation: Option<Decimal>,
    pub needs_rebalance: bool,
    /// Split of the value by asset kind, for the pie chart.
    pub kind_shares: Vec<KindShare>,
    /// Value-weighted mean of the hand-entered interest rates (bonds, cash, deposits), percent.
    pub avg_interest_percent: Option<Decimal>,
    /// Value of the positions that have such a rate: the weight behind `avg_interest_percent`.
    pub interest_value: Decimal,
    /// Symbols valued at their purchase cost because no price was entered (bonds): an estimate.
    pub estimated_prices: Vec<String>,
    /// Money-weighted return (XIRR) of everything put in, against today's value; None while a price or
    /// rate is missing.
    pub money_return: Option<crate::returns::Irr>,
    /// Net money put in this calendar year (for the IKE/IKZE limit); None when a rate is missing.
    pub contributed_this_year: Option<Decimal>,
    /// Monthly contribution plan, if one is set.
    pub plan: Option<PlanStatus>,
    /// Money put in per trade in base currency, for the dashboard's combined return.
    /// None when a rate or an instrument is missing: the money put in is then unknown.
    #[serde(skip)]
    pub flows: Option<Vec<(NaiveDate, Decimal)>>,
    /// Set when the trade history is broken (e.g. a sale above the quantity held, after merging two
    /// backups). The view is then empty, but the trades stay listed so the bad one can be removed.
    pub problem: Option<Problem>,
}

struct Inputs {
    portfolio: Portfolio,
    instruments: HashMap<Uuid, Instrument>,
    holdings: BTreeMap<Uuid, Holding>,
    targets: HashMap<Uuid, Decimal>,
    quotes: HashMap<Uuid, Quote>,
    fx: FxTable,
    /// Money put in per trade in base currency (None: a rate is missing).
    flows: Option<Vec<(NaiveDate, Decimal)>>,
    last_buy: Option<NaiveDate>,
}

fn load(store: &Store, portfolio_id: Uuid) -> Result<Inputs> {
    let portfolio = store
        .get::<Portfolio>(portfolio_id)?
        .ok_or(CoreError::NotFound)?;
    let instruments: HashMap<Uuid, Instrument> = store
        .list::<Instrument>()?
        .into_iter()
        .map(|i| (i.meta.id, i))
        .collect();
    let mut quotes: HashMap<Uuid, Quote> = store
        .quotes()?
        .into_iter()
        .map(|q| (q.instrument_id, q))
        .collect();
    // Cash and deposits need no price entry: one unit is one unit of their own currency.
    for i in instruments
        .values()
        .filter(|i| matches!(i.kind, InstrumentKind::Cash | InstrumentKind::Deposit))
    {
        quotes.entry(i.meta.id).or_insert_with(|| Quote {
            instrument_id: i.meta.id,
            price: Decimal::ONE,
            currency: i.currency.clone(),
            source: "cash".into(),
            fetched_at: chrono::Utc::now(),
            return_12m_percent: None,
            dividend_yield_percent: None,
        });
    }
    let trades = store.trades_of(portfolio_id)?;
    let holdings = holdings(&trades)?;
    // Deleted (e.g. by a tombstone synced from another device) while still held: say so instead of
    // quietly dropping the position from every total.
    if let Some((id, _)) = holdings
        .iter()
        .find(|(id, h)| !h.quantity.is_zero() && !instruments.contains_key(id))
    {
        return Err(CoreError::MissingReference {
            table: "instrument".into(),
            id: id.to_string(),
        });
    }
    // A bond has no market feed: until its price is entered it is valued at what it cost, not at zero.
    // The cost basis includes buy fees, so the unit price is slightly above the entered purchase price
    // and the gain shows 0 rather than minus the fees.
    for (id, h) in &holdings {
        let Some(i) = instruments
            .get(id)
            .filter(|i| i.kind == InstrumentKind::Bond)
        else {
            continue;
        };
        let Some(unit_cost) = h.cost.checked_div(h.quantity) else {
            continue;
        };
        quotes.entry(*id).or_insert_with(|| Quote {
            instrument_id: *id,
            price: unit_cost.round_dp(6),
            currency: i.currency.clone(),
            source: "cost".into(),
            fetched_at: chrono::Utc::now(),
            return_12m_percent: None,
            dividend_yield_percent: None,
        });
    }
    let fx = store.fx_table()?;
    Ok(Inputs {
        holdings,
        targets: store
            .targets_of(portfolio_id)?
            .into_iter()
            .map(|t| (t.instrument_id, t.target_percent))
            .collect(),
        quotes,
        // a buy dated in the future has not happened yet, so it pays no plan date
        last_buy: trades
            .iter()
            .filter(|t| {
                t.side == TradeSide::Buy
                    && t.meta.deleted_at.is_none()
                    && t.date <= chrono::Local::now().date_naive()
            })
            .map(|t| t.date)
            .max(),
        flows: cash_flows(
            &trades,
            &instruments
                .iter()
                .map(|(id, i)| (*id, i.currency.clone()))
                .collect(),
            &fx,
            &portfolio.base_currency,
        ),
        fx,
        instruments,
        portfolio,
    })
}

impl Inputs {
    /// Instruments that are held or have a target, in a stable order.
    fn instrument_ids(&self) -> Vec<Uuid> {
        let mut ids: Vec<Uuid> = self
            .holdings
            .iter()
            .filter(|(_, h)| !h.quantity.is_zero())
            .map(|(id, _)| *id)
            .chain(self.targets.keys().copied())
            .filter(|id| self.instruments.contains_key(id))
            .collect();
        ids.sort_by_key(|id| (self.instruments[id].symbol.to_lowercase(), *id));
        ids.dedup();
        ids
    }

    fn to_base(&self, amount: Decimal, from: &crate::money::Currency) -> Option<Decimal> {
        self.fx
            .convert(
                &Money::new(amount, from.clone()),
                &self.portfolio.base_currency,
            )
            .ok()
            .map(|m| m.amount)
    }

    /// Unit price in base currency.
    fn price_in_base(&self, id: Uuid) -> Option<Decimal> {
        let q = self.quotes.get(&id)?;
        self.to_base(q.price, &q.currency)
    }
}

pub fn view(store: &Store, portfolio_id: Uuid) -> Result<PortfolioView> {
    match load(store, portfolio_id) {
        Ok(inp) => Ok(build_view(inp)),
        // One broken history must not take the dashboard and the portfolio list down with it.
        Err(
            e @ (CoreError::Oversold { .. }
            | CoreError::Validation(_)
            | CoreError::MissingReference { .. }),
        ) => {
            let portfolio = store
                .get::<Portfolio>(portfolio_id)?
                .ok_or(CoreError::NotFound)?;
            Ok(broken_view(portfolio, &e))
        }
        Err(e) => Err(e),
    }
}

fn broken_view(portfolio: Portfolio, e: &CoreError) -> PortfolioView {
    PortfolioView {
        portfolio,
        positions: Vec::new(),
        total_value: Decimal::ZERO,
        total_gain: Decimal::ZERO,
        targets_sum: Decimal::ZERO,
        missing_prices: Vec::new(),
        missing_rates: Vec::new(),
        max_deviation: None,
        needs_rebalance: false,
        kind_shares: Vec::new(),
        avg_interest_percent: None,
        interest_value: Decimal::ZERO,
        estimated_prices: Vec::new(),
        money_return: None,
        contributed_this_year: None,
        plan: None,
        flows: None,
        problem: Some(Problem {
            code: e.code().into(),
            message: e.to_string(),
        }),
    }
}

fn build_view(inp: Inputs) -> PortfolioView {
    let mut positions = Vec::new();
    let mut missing_prices = Vec::new();
    let mut missing_rates = Vec::new();

    for id in inp.instrument_ids() {
        let instrument = inp.instruments[&id].clone();
        let h = inp.holdings.get(&id).cloned().unwrap_or_default();
        let quote = inp.quotes.get(&id);
        let targeted = inp.targets.get(&id).is_some_and(|t| !t.is_zero());
        if quote.is_none() && (!h.quantity.is_zero() || targeted) {
            missing_prices.push(instrument.symbol.clone());
        }
        let unit = inp.price_in_base(id);
        if let Some(q) = quote
            && unit.is_none()
            && !missing_rates.contains(&q.currency.to_string())
        {
            missing_rates.push(q.currency.to_string());
        }
        // price x FX rate x quantity can pass Decimal's range even when each is within MAX_AMOUNT
        let value = unit.and_then(|p| p.checked_mul(h.quantity));
        let cost_base = inp.to_base(h.cost, &instrument.currency);
        // a held position whose cost cannot be converted has no gain: say which rate is missing
        let cost_currency = instrument.currency.to_string();
        if cost_base.is_none() && !h.quantity.is_zero() && !missing_rates.contains(&cost_currency) {
            missing_rates.push(cost_currency);
        }
        positions.push(PositionView {
            avg_cost: (!h.quantity.is_zero()).then(|| (h.cost / h.quantity).round_dp(6)),
            price: quote.map(|q| q.price),
            price_at: quote.map(|q| q.fetched_at),
            price_source: quote.map(|q| q.source.clone()),
            gain: value.zip(cost_base).map(|(v, c)| (v - c).round_dp(2)),
            value: value.map(|v| v.round_dp(2)),
            realized: h.realized.round_dp(2),
            quantity: h.quantity.normalize(),
            target_percent: inp.targets.get(&id).copied().unwrap_or_default(),
            current_percent: None,
            instrument,
        });
    }

    let total_value: Decimal = positions.iter().filter_map(|p| p.value).sum();
    let complete = missing_prices.is_empty() && missing_rates.is_empty();
    if total_value > Decimal::ZERO {
        for p in &mut positions {
            p.current_percent = p.value.map(|v| (v / total_value * HUNDRED).round_dp(2));
        }
    }
    let max_deviation = (complete && total_value > Decimal::ZERO)
        .then(|| {
            positions
                .iter()
                .filter_map(|p| p.current_percent.map(|c| (c - p.target_percent).abs()))
                .max()
        })
        .flatten();

    let kind_shares = kind_shares(&positions, total_value);
    let (avg_interest_percent, interest_value) = weighted_interest(&positions);
    let estimated_prices = positions
        .iter()
        .filter(|p| p.price_source.as_deref() == Some("cost"))
        .map(|p| p.instrument.symbol.clone())
        .collect();
    let today = chrono::Local::now().date_naive();
    PortfolioView {
        money_return: inp
            .flows
            .as_ref()
            .filter(|_| complete)
            .and_then(|f| crate::returns::money_weighted(f, total_value, today)),
        contributed_this_year: inp
            .flows
            .as_ref()
            .and_then(|f| contributed_in(f, today.year())),
        plan: inp
            .portfolio
            .plan_amount
            .zip(inp.portfolio.plan_day)
            .and_then(|(a, d)| plan_status(a, d, inp.last_buy, today)),
        flows: inp.flows.clone(),
        kind_shares,
        avg_interest_percent,
        interest_value,
        estimated_prices,
        needs_rebalance: max_deviation.is_some_and(|d| d > inp.portfolio.tolerance_percent),
        total_gain: positions.iter().filter_map(|p| p.gain).sum(),
        targets_sum: inp.targets.values().copied().sum(),
        portfolio: inp.portfolio,
        positions,
        total_value,
        missing_prices,
        missing_rates,
        max_deviation,
        problem: None,
    }
}

/// Money put in per trade (buy: cost plus fee, sell: minus proceeds after fee), in `base`, in date order.
/// shortcut: converted at today's rates, not those of the trade day (no historical FX); None when a rate
/// or an instrument currency is missing.
pub fn cash_flows(
    trades: &[Trade],
    currencies: &HashMap<Uuid, crate::money::Currency>,
    fx: &FxTable,
    base: &crate::money::Currency,
) -> Option<Vec<(NaiveDate, Decimal)>> {
    let mut sorted: Vec<&Trade> = trades
        .iter()
        .filter(|t| t.meta.deleted_at.is_none())
        .collect();
    sorted.sort_by_key(|t| t.date);
    sorted
        .into_iter()
        .map(|t| {
            let flow = match t.side {
                TradeSide::Buy => t.quantity.checked_mul(t.price)? + t.fee,
                TradeSide::Sell => -(t.quantity.checked_mul(t.price)? - t.fee),
            };
            let c = currencies.get(&t.instrument_id)?;
            let m = fx.convert(&Money::new(flow, c.clone()), base).ok()?;
            Some((t.date, m.amount))
        })
        .collect()
}

/// Where a monthly contribution plan stands today.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanStatus {
    pub amount: Decimal,
    /// The contribution to make next: the missed one while `due`, otherwise next month's.
    pub next_date: NaiveDate,
    /// No buy since the latest plan date that has passed.
    pub due: bool,
}

/// `day` of the month `months` after the month of `date` (day 1-28 exists in every month).
fn plan_date(date: NaiveDate, months: i32, day: u32) -> Option<NaiveDate> {
    let m = date.year() * 12 + date.month0() as i32 + months;
    NaiveDate::from_ymd_opt(m.div_euclid(12), m.rem_euclid(12) as u32 + 1, day)
}

/// Status of a plan with `amount` due on `day` of every month: a buy on or after the latest plan date
/// counts as that month's contribution.
pub fn plan_status(
    amount: Decimal,
    day: u32,
    last_buy: Option<NaiveDate>,
    today: NaiveDate,
) -> Option<PlanStatus> {
    let this_month = plan_date(today, 0, day)?;
    let latest = if this_month <= today {
        this_month
    } else {
        plan_date(today, -1, day)?
    };
    let due = last_buy.is_none_or(|b| b < latest);
    Some(PlanStatus {
        amount,
        next_date: if due {
            latest
        } else {
            plan_date(latest, 1, day)?
        },
        due,
    })
}

/// Net money put in during `year` (buys minus sales), never below zero: what counts against the yearly
/// IKE/IKZE limit.
/// shortcut: the app has no deposits, so the net of trades stands in for them (money sold and bought back
/// in the same year is not counted twice, a sale in December rebought in January is); upgrade with a
/// deposit record if that matters.
pub fn contributed_in(flows: &[(NaiveDate, Decimal)], year: i32) -> Option<Decimal> {
    flows
        .iter()
        .filter(|(d, _)| d.year() == year)
        .try_fold(Decimal::ZERO, |sum, (_, v)| sum.checked_add(*v))
        .map(|s| s.max(Decimal::ZERO).round_dp(2))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    pub day: chrono::NaiveDate,
    pub value: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    /// Portfolio value, one point per day the app computed it (starts when recording started).
    pub values: Vec<HistoryPoint>,
    /// Money put in so far (buys plus fees minus sales), from the trade history, per trade date.
    /// Converted at today's rates; empty when a rate is missing.
    pub invested: Vec<HistoryPoint>,
}

/// Stores today's value of a fully valued portfolio (called whenever a view is computed).
pub fn record_today(store: &Store, v: &PortfolioView) -> Result<()> {
    let complete = v.problem.is_none()
        && v.missing_prices.is_empty()
        && v.missing_rates.is_empty()
        && v.total_value > Decimal::ZERO;
    if complete {
        let day = chrono::Local::now().date_naive();
        store.record_value(
            v.portfolio.meta.id,
            day,
            &v.portfolio.base_currency,
            v.total_value,
        )?;
    }
    Ok(())
}

pub fn history(store: &Store, portfolio_id: Uuid) -> Result<History> {
    let p = store
        .get::<Portfolio>(portfolio_id)?
        .ok_or(CoreError::NotFound)?;
    let values = store
        .value_history(portfolio_id, &p.base_currency)?
        .into_iter()
        .map(|(day, value)| HistoryPoint { day, value })
        .collect();

    let currencies: HashMap<Uuid, crate::money::Currency> = store
        .list::<Instrument>()?
        .into_iter()
        .map(|i| (i.meta.id, i.currency))
        .collect();
    let flows = cash_flows(
        &store.trades_of(portfolio_id)?,
        &currencies,
        &store.fx_table()?,
        &p.base_currency,
    )
    .unwrap_or_default();
    let mut invested: Vec<HistoryPoint> = Vec::new();
    let mut total = Decimal::ZERO;
    for (day, amount) in flows {
        let Some(t) = total.checked_add(amount) else {
            invested.clear();
            break;
        };
        total = t;
        match invested.last_mut() {
            Some(last) if last.day == day => last.value = total.round_dp(2),
            _ => invested.push(HistoryPoint {
                day,
                value: total.round_dp(2),
            }),
        }
    }
    Ok(History { values, invested })
}

/// Rebalance a stored portfolio. Result position ids are instrument ids.
pub fn rebalance(
    store: &Store,
    portfolio_id: Uuid,
    contribution: Decimal,
    mode: Mode,
) -> Result<RebalanceResult> {
    let inp = load(store, portfolio_id)?;
    let mut positions = Vec::new();
    for id in inp.instrument_ids() {
        let instrument = &inp.instruments[&id];
        let price = inp
            .price_in_base(id)
            .ok_or_else(|| CoreError::MissingPrice(instrument.symbol.clone()))?;
        positions.push(Position {
            id: id.to_string(),
            quantity: inp
                .holdings
                .get(&id)
                .map(|h| h.quantity)
                .unwrap_or_default(),
            price,
            target_percent: inp.targets.get(&id).copied().unwrap_or_default(),
            fractional: instrument.fractional,
        });
    }
    let mut result = rebalance::compute(&RebalanceInput {
        positions,
        contribution,
        mode,
        tolerance_percent: inp.portfolio.tolerance_percent,
        fraction_decimals: 8,
    })?;
    result.tax = Some(sales_tax(&inp, &result));
    Ok(result)
}

/// Polish capital gains tax rate on an ordinary account.
const BELKA_PERCENT: Decimal = Decimal::from_parts(19, 0, 0, false, 0);

/// Tax on the sales of a rebalance: gain = sale value - FIFO cost of the units sold (oldest lots first,
/// as the tax office counts it), losses netted against gains, 19% of a positive total on an ordinary
/// account, nothing on IKE/IKZE.
/// shortcut: no sell fees, no losses carried over from earlier trades, and the cost of a foreign-currency
/// position is converted at today's rate instead of the rate of the purchase day (currency gains and
/// losses are ignored); upgrade if the estimate must match the PIT-38 to the grosz.
fn sales_tax(inp: &Inputs, result: &RebalanceResult) -> rebalance::TaxEstimate {
    let mut gain = Decimal::ZERO;
    for p in result
        .positions
        .iter()
        .filter(|p| p.units_to_trade < Decimal::ZERO)
    {
        let Some((id, h)) = Uuid::parse_str(&p.id)
            .ok()
            .and_then(|id| inp.holdings.get(&id).map(|h| (id, h)))
        else {
            continue;
        };
        let units = (-p.units_to_trade).min(h.quantity);
        let (Some(price), Some(cost)) = (
            inp.price_in_base(id),
            inp.instruments
                .get(&id)
                .and_then(|i| inp.to_base(h.fifo_cost(units), &i.currency)),
        ) else {
            continue;
        };
        let Some(g) = units
            .checked_mul(price)
            .and_then(|v| v.checked_sub(cost))
            .and_then(|v| gain.checked_add(v))
        else {
            continue;
        };
        gain = g;
    }
    let rate = match inp.portfolio.account_type {
        AccountType::Regular => BELKA_PERCENT,
        AccountType::Ike | AccountType::Ikze => Decimal::ZERO,
    };
    rebalance::TaxEstimate {
        realized_gain: gain.round_dp(2),
        rate_percent: rate,
        tax: (gain.max(Decimal::ZERO) * rate / HUNDRED).round_dp(2),
    }
}

/// Sales of one ordinary account in one tax year, in PLN.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxRow {
    pub portfolio_id: Uuid,
    pub name: String,
    pub sales: usize,
    pub revenue: Decimal,
    pub cost: Decimal,
    pub income: Decimal,
}

/// Estimate of the PIT-38 lines for shares and funds sold in one year on ordinary accounts (IKE and IKZE
/// are left out: selling there is not taxed).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxYear {
    pub year: i32,
    pub rows: Vec<TaxRow>,
    /// Przychód: units sold x price.
    pub revenue: Decimal,
    /// Koszty: FIFO purchase cost incl. buy fees, plus sell fees.
    pub cost: Decimal,
    /// Dochód (negative: strata).
    pub income: Decimal,
    /// 19% of the income rounded to whole zloty, rounded to whole zloty.
    pub tax: Decimal,
    /// Some sale was in a foreign currency: converted at today's rate, not the NBP rate of the day before.
    pub foreign: bool,
    /// Currencies without a rate: their sales are left out.
    pub missing_rates: Vec<String>,
    /// Portfolios whose trade history is broken: left out.
    pub problems: Vec<String>,
}

/// PIT-38 estimate for `year` across all ordinary accounts.
/// shortcut: foreign sales at today's rate (no historical NBP rates), no losses carried over from earlier
/// years; upgrade with stored NBP table A rates per trade day.
pub fn tax_year(store: &Store, year: i32) -> Result<TaxYear> {
    let pln = crate::money::Currency::new("PLN")?;
    let fx = store.fx_table()?;
    let currencies: HashMap<Uuid, crate::money::Currency> = store
        .list::<Instrument>()?
        .into_iter()
        .map(|i| (i.meta.id, i.currency))
        .collect();
    let mut out = TaxYear {
        year,
        rows: Vec::new(),
        revenue: Decimal::ZERO,
        cost: Decimal::ZERO,
        income: Decimal::ZERO,
        tax: Decimal::ZERO,
        foreign: false,
        missing_rates: Vec::new(),
        problems: Vec::new(),
    };
    let mut portfolios = store.list::<Portfolio>()?;
    portfolios.sort_by(|a, b| a.name.cmp(&b.name));
    for p in portfolios
        .into_iter()
        .filter(|p| p.account_type == AccountType::Regular)
    {
        let Ok((_, sales)) = replay(&store.trades_of(p.meta.id)?) else {
            out.problems.push(p.name);
            continue;
        };
        let (mut revenue, mut cost, mut count) = (Decimal::ZERO, Decimal::ZERO, 0);
        let mut broken = false;
        for sale in sales.iter().filter(|s| s.date.year() == year) {
            // a deleted instrument: its currency is unknown, so the portfolio cannot be counted whole
            let Some(c) = currencies.get(&sale.instrument_id) else {
                broken = true;
                break;
            };
            let conv = |a: Decimal| {
                fx.convert(&Money::new(a, c.clone()), &pln)
                    .ok()
                    .map(|m| m.amount)
            };
            let (Some(r), Some(k)) = (conv(sale.proceeds), conv(sale.cost)) else {
                if !out.missing_rates.contains(&c.to_string()) {
                    out.missing_rates.push(c.to_string());
                }
                continue;
            };
            out.foreign |= *c != pln;
            let (Some(r), Some(k)) = (revenue.checked_add(r), cost.checked_add(k)) else {
                broken = true;
                break;
            };
            (revenue, cost) = (r, k);
            count += 1;
        }
        let totals = (out.revenue.checked_add(revenue), out.cost.checked_add(cost));
        let (Some(total_revenue), Some(total_cost), false) = (totals.0, totals.1, broken) else {
            out.problems.push(p.name);
            continue;
        };
        if count == 0 {
            continue;
        }
        (out.revenue, out.cost) = (total_revenue, total_cost);
        out.rows.push(TaxRow {
            portfolio_id: p.meta.id,
            name: p.name,
            sales: count,
            revenue: revenue.round_dp(2),
            cost: cost.round_dp(2),
            income: (revenue - cost).round_dp(2),
        });
    }
    out.income = (out.revenue - out.cost).round_dp(2); // both below ~7.9e28 and non-negative: no overflow
    out.revenue = out.revenue.round_dp(2);
    out.cost = out.cost.round_dp(2);
    // Ordynacja podatkowa art. 63: under 50 groszy down, from 50 groszy up.
    let zloty = |d: Decimal| {
        d.round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
    };
    out.tax = zloty(zloty(out.income.max(Decimal::ZERO)) * BELKA_PERCENT / HUNDRED);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::money::Currency;
    use crate::money::MAX_AMOUNT;
    use chrono::NaiveDate;
    use rust_decimal_macros::dec;

    fn trade(
        instrument_id: Uuid,
        day: u32,
        side: TradeSide,
        quantity: Decimal,
        price: Decimal,
    ) -> Trade {
        Trade {
            meta: Meta::new(),
            portfolio_id: Uuid::nil(),
            instrument_id,
            date: NaiveDate::from_ymd_opt(2026, 1, day).unwrap(),
            side,
            quantity,
            price,
            fee: Decimal::ZERO,
        }
    }

    #[test]
    fn sales_take_the_oldest_lots_first() {
        let a = Uuid::now_v7();
        let h = holdings(&[
            trade(a, 1, TradeSide::Buy, dec!(10), dec!(100)),
            trade(a, 2, TradeSide::Buy, dec!(10), dec!(200)),
            trade(a, 3, TradeSide::Sell, dec!(5), dec!(300)),
        ])
        .unwrap();
        let h = &h[&a];
        assert_eq!(h.quantity, dec!(15));
        assert_eq!(h.cost, dec!(2500)); // 5 x 100 left of the first lot + 10 x 200
        assert_eq!(h.realized, dec!(1000)); // 5 x (300 - 100); the average cost would say 750
        // The next 10 units sold cost 5 x 100 + 5 x 200.
        assert_eq!(h.fifo_cost(dec!(10)), dec!(1500));
    }

    #[test]
    fn a_sale_across_lots_with_fees_is_listed_for_the_tax_summary() {
        let a = Uuid::now_v7();
        let mut b1 = trade(a, 1, TradeSide::Buy, dec!(4), dec!(10));
        b1.fee = dec!(2); // lot 1: 4 units for 42
        let b2 = trade(a, 2, TradeSide::Buy, dec!(4), dec!(20)); // lot 2: 4 units for 80
        let mut s = trade(a, 3, TradeSide::Sell, dec!(6), dec!(30));
        s.fee = dec!(3);
        let (h, sales) = replay(&[b1, b2, s]).unwrap();
        // 42 + half of 80 = 82 of cost, plus the 3 sell fee
        assert_eq!(sales.len(), 1);
        assert_eq!((sales[0].proceeds, sales[0].cost), (dec!(180), dec!(85)));
        assert_eq!(h[&a].realized, dec!(95));
        assert_eq!((h[&a].quantity, h[&a].cost), (dec!(2), dec!(40)));
    }

    #[test]
    fn trades_are_replayed_in_date_order() {
        let a = Uuid::now_v7();
        // Entered out of order: the sell on day 2 is valid because the buy is on day 1.
        let sell = trade(a, 2, TradeSide::Sell, dec!(1), dec!(10));
        let buy = trade(a, 1, TradeSide::Buy, dec!(1), dec!(10));
        assert!(holdings(&[sell, buy]).is_ok());
    }

    #[test]
    fn a_zero_quantity_trade_is_a_no_op_not_a_division_by_zero() {
        let a = Uuid::now_v7();
        // Selling 0 of something never held used to pass the oversell check and divide by zero.
        let h = holdings(&[trade(a, 1, TradeSide::Sell, dec!(0), dec!(10))]).unwrap();
        assert!(
            h.get(&a)
                .is_none_or(|h| h.quantity.is_zero() && h.cost.is_zero())
        );
        // The same on a real holding changes nothing.
        let h = holdings(&[
            trade(a, 1, TradeSide::Buy, dec!(10), dec!(100)),
            trade(a, 2, TradeSide::Sell, dec!(0), dec!(150)),
            trade(a, 3, TradeSide::Buy, dec!(0), dec!(150)),
        ])
        .unwrap();
        assert_eq!(
            (h[&a].quantity, h[&a].cost, h[&a].realized),
            (dec!(10), dec!(1000), dec!(0))
        );
    }

    #[test]
    fn a_buy_entered_later_on_the_same_day_covers_an_earlier_sell() {
        let a = Uuid::now_v7();
        let first_in = trade(a, 5, TradeSide::Sell, dec!(5), dec!(10));
        let mut later = trade(a, 5, TradeSide::Buy, dec!(10), dec!(10));
        later.meta.created_at = first_in.meta.created_at + chrono::Duration::seconds(1);
        assert_eq!(holdings(&[first_in, later]).unwrap()[&a].quantity, dec!(5));
    }

    #[test]
    fn a_deleted_instrument_that_is_still_held_is_reported() {
        let f = fixture();
        f.store.delete::<Instrument>(f.etf.meta.id).unwrap();
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        assert_eq!(
            v.problem.as_ref().map(|p| p.code.as_str()),
            Some("missingReference")
        );
    }

    #[test]
    fn an_out_of_range_valuation_is_missing_not_a_panic() {
        use crate::money::MAX_AMOUNT;
        let f = fixture();
        let mut t = trade(f.etf.meta.id, 2, TradeSide::Buy, MAX_AMOUNT, dec!(1));
        t.portfolio_id = f.portfolio.meta.id;
        f.store.save_trade(t).unwrap();
        f.store
            .set_quote(&quote(f.etf.meta.id, MAX_AMOUNT, "EUR"))
            .unwrap();
        f.store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: MAX_AMOUNT,
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        // 1e12 x 1e12 x 1e12 does not fit in a Decimal: the position is left unvalued
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        assert!(v.positions.iter().any(|p| p.value.is_none()));
        // and nothing downstream panics on it either
        let _ = crate::dashboard::build(&f.store, &Currency::new("PLN").unwrap());
        let _ = history(&f.store, f.portfolio.meta.id);
        let _ = rebalance(&f.store, f.portfolio.meta.id, dec!(100), Mode::Full);
    }

    #[test]
    fn overselling_is_rejected() {
        let a = Uuid::now_v7();
        let r = holdings(&[
            trade(a, 1, TradeSide::Buy, dec!(1), dec!(10)),
            trade(a, 2, TradeSide::Sell, dec!(2), dec!(10)),
        ]);
        assert!(matches!(r, Err(CoreError::Oversold { .. })));
    }

    struct Fixture {
        store: Store,
        portfolio: Portfolio,
        etf: Instrument,
        btc: Instrument,
    }

    fn fixture() -> Fixture {
        let store = Store::open_in_memory().unwrap();
        let pln = Currency::new("PLN").unwrap();
        let portfolio = store
            .save(Portfolio {
                meta: Meta::new(),
                name: "IKE".into(),
                base_currency: pln.clone(),
                tolerance_percent: dec!(5),
                account_type: AccountType::default(),
                plan_amount: None,
                plan_day: None,
            })
            .unwrap();
        let mk = |symbol: &str, kind, currency: &str, fractional| Instrument {
            meta: Meta::new(),
            symbol: symbol.into(),
            name: symbol.into(),
            kind,
            currency: Currency::new(currency).unwrap(),
            quote_source: QuoteSource::Manual,
            fractional,
            interest_percent: None,
            capitalization: None,
            start_date: None,
            maturity_date: None,
        };
        let etf = store
            .save(mk("VWCE", InstrumentKind::Etf, "EUR", false))
            .unwrap();
        let btc = store
            .save(mk("BTC", InstrumentKind::Crypto, "PLN", true))
            .unwrap();
        store
            .set_targets(
                portfolio.meta.id,
                &[(etf.meta.id, dec!(80)), (btc.meta.id, dec!(20))],
            )
            .unwrap();
        let mut t = trade(etf.meta.id, 1, TradeSide::Buy, dec!(10), dec!(100));
        t.portfolio_id = portfolio.meta.id;
        store.save_trade(t).unwrap();
        Fixture {
            store,
            portfolio,
            etf,
            btc,
        }
    }

    fn quote(id: Uuid, price: Decimal, currency: &str) -> Quote {
        Quote {
            instrument_id: id,
            price,
            currency: Currency::new(currency).unwrap(),
            source: "manual".into(),
            fetched_at: Utc::now(),
            return_12m_percent: None,
            dividend_yield_percent: None,
        }
    }

    #[test]
    fn a_cost_in_a_currency_without_a_rate_is_reported() {
        let f = fixture(); // VWCE is bought in EUR, there is no EUR rate yet
        f.store
            .set_quote(&quote(f.etf.meta.id, dec!(500), "PLN"))
            .unwrap();
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        let etf = v
            .positions
            .iter()
            .find(|p| p.instrument.meta.id == f.etf.meta.id)
            .unwrap();
        assert!(etf.value.is_some());
        assert!(etf.gain.is_none());
        assert_eq!(v.missing_rates, ["EUR"]);
    }

    #[test]
    fn view_reports_missing_data_then_values() {
        let f = fixture();
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        assert_eq!(v.positions.len(), 2);
        // BTC has a target but no price yet, which also makes the numbers incomplete
        assert_eq!(v.missing_prices, ["BTC", "VWCE"]);
        assert_eq!(v.targets_sum, dec!(100));
        assert!(v.max_deviation.is_none());

        f.store
            .set_quote(&quote(f.etf.meta.id, dec!(110), "EUR"))
            .unwrap();
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        assert_eq!(v.missing_rates, ["EUR"]);

        f.store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: dec!(4),
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        f.store
            .set_quote(&quote(f.btc.meta.id, dec!(400000), "PLN"))
            .unwrap();
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        let etf = v
            .positions
            .iter()
            .find(|p| p.instrument.symbol == "VWCE")
            .unwrap();
        assert_eq!(etf.value, Some(dec!(4400))); // 10 * 110 EUR * 4
        assert_eq!(etf.gain, Some(dec!(400))); // cost 1000 EUR = 4000 PLN
        assert_eq!(v.total_value, dec!(4400));
        assert_eq!(v.max_deviation, Some(dec!(20)));
        assert!(v.needs_rebalance);
    }

    fn money_in_portfolio(
        kind: InstrumentKind,
        currency: &str,
        quantity: Decimal,
        price: Decimal,
    ) -> (Store, Portfolio) {
        let store = Store::open_in_memory().unwrap();
        let portfolio = store
            .save(Portfolio {
                meta: Meta::new(),
                name: "Gotówka".into(),
                base_currency: Currency::new("PLN").unwrap(),
                tolerance_percent: dec!(5),
                account_type: AccountType::default(),
                plan_amount: None,
                plan_day: None,
            })
            .unwrap();
        let cash = store
            .save(Instrument {
                meta: Meta::new(),
                symbol: currency.into(),
                name: format!("Cash {currency}"),
                kind,
                currency: Currency::new(currency).unwrap(),
                quote_source: QuoteSource::Manual,
                fractional: true,
                interest_percent: Some(dec!(3.5)),
                capitalization: None,
                start_date: None,
                maturity_date: None,
            })
            .unwrap();
        let mut deposit = trade(cash.meta.id, 1, TradeSide::Buy, quantity, price);
        deposit.portfolio_id = portfolio.meta.id;
        store.save_trade(deposit).unwrap();
        (store, portfolio)
    }

    #[test]
    fn cash_is_worth_one_unit_of_its_currency_without_a_price_entry() {
        let (store, portfolio) =
            money_in_portfolio(InstrumentKind::Cash, "PLN", dec!(1000.50), dec!(1));
        let v = view(&store, portfolio.meta.id).unwrap();
        assert!(v.missing_prices.is_empty());
        assert!(v.missing_rates.is_empty());
        assert_eq!(v.total_value, dec!(1000.50));
        assert_eq!(v.positions[0].price, Some(dec!(1)));
    }

    #[test]
    fn a_bank_deposit_is_valued_at_its_principal() {
        let (store, portfolio) =
            money_in_portfolio(InstrumentKind::Deposit, "PLN", dec!(5000), dec!(1));
        let v = view(&store, portfolio.meta.id).unwrap();
        assert!(v.missing_prices.is_empty());
        assert_eq!(v.total_value, dec!(5000));
        // The manual rate stays on the instrument and does not change the valuation.
        assert_eq!(v.positions[0].instrument.interest_percent, Some(dec!(3.5)));
    }

    #[test]
    fn a_bond_without_a_price_is_valued_at_cost_not_zero() {
        // 30 bonds bought at 100 PLN each.
        let (store, portfolio) =
            money_in_portfolio(InstrumentKind::Bond, "PLN", dec!(30), dec!(100));
        let v = view(&store, portfolio.meta.id).unwrap();
        assert!(v.missing_prices.is_empty());
        assert_eq!(v.total_value, dec!(3000));
        assert_eq!(v.positions[0].price, Some(dec!(100)));
        assert_eq!(v.positions[0].gain, Some(dec!(0)));
    }

    #[test]
    fn an_entered_bond_price_wins_over_the_cost() {
        let (store, portfolio) =
            money_in_portfolio(InstrumentKind::Bond, "PLN", dec!(30), dec!(100));
        let bond_id = store.list::<Instrument>().unwrap()[0].meta.id;
        store
            .set_quote(&quote(bond_id, dec!(101.5), "PLN"))
            .unwrap();
        let v = view(&store, portfolio.meta.id).unwrap();
        assert_eq!(v.total_value, dec!(3045));
        assert_eq!(v.positions[0].gain, Some(dec!(45)));
    }

    #[test]
    fn a_sold_out_bond_is_not_valued() {
        let (store, portfolio) =
            money_in_portfolio(InstrumentKind::Bond, "PLN", dec!(30), dec!(100));
        let bond_id = store.list::<Instrument>().unwrap()[0].meta.id;
        let mut sell = trade(bond_id, 2, TradeSide::Sell, dec!(30), dec!(100));
        sell.portfolio_id = portfolio.meta.id;
        store.save_trade(sell).unwrap();
        let v = view(&store, portfolio.meta.id).unwrap();
        assert_eq!(v.total_value, dec!(0));
        assert!(v.missing_prices.is_empty());
    }

    fn plain_instrument(kind: InstrumentKind, symbol: &str, currency: &str) -> Instrument {
        Instrument {
            meta: Meta::new(),
            symbol: symbol.into(),
            name: symbol.into(),
            kind,
            currency: Currency::new(currency).unwrap(),
            quote_source: QuoteSource::Manual,
            fractional: true,
            interest_percent: None,
            capitalization: None,
            start_date: None,
            maturity_date: None,
        }
    }

    #[test]
    fn value_is_split_by_asset_kind_in_a_fixed_order() {
        let f = fixture(); // 10 VWCE (ETF, EUR) and a BTC target without units
        f.store
            .set_quote(&quote(f.etf.meta.id, dec!(110), "EUR"))
            .unwrap();
        f.store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: dec!(4),
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        // Saved cash first, bond second: the result must still come out ETF, bond, cash.
        for (kind, symbol, qty, price) in [
            (InstrumentKind::Cash, "PLN", dec!(2200), dec!(1)),
            (InstrumentKind::Bond, "EDO1136", dec!(10), dec!(100)),
        ] {
            let i = f.store.save(plain_instrument(kind, symbol, "PLN")).unwrap();
            let mut t = trade(i.meta.id, 5, TradeSide::Buy, qty, price);
            t.portfolio_id = f.portfolio.meta.id;
            f.store.save_trade(t).unwrap();
        }
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        let shares: Vec<_> = v
            .kind_shares
            .iter()
            .map(|s| (s.kind, s.value, s.percent))
            .collect();
        // ETF 4400 + bond 1000 (at cost) + cash 2200 = 7600; the empty BTC position is left out.
        assert_eq!(
            shares,
            [
                (InstrumentKind::Etf, dec!(4400), dec!(57.89)),
                (InstrumentKind::Bond, dec!(1000), dec!(13.16)),
                (InstrumentKind::Cash, dec!(2200), dec!(28.95)),
            ]
        );
        assert_eq!(v.total_value, dec!(7600));
    }

    #[test]
    fn nothing_valued_gives_no_shares() {
        let f = fixture(); // the ETF has no price yet, so nothing has a value
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        assert!(v.kind_shares.is_empty());
        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(json["kindShares"], serde_json::json!([]));
    }

    #[test]
    fn a_share_serializes_as_a_whole_object() {
        let share = KindShare {
            kind: InstrumentKind::Deposit,
            value: dec!(5000),
            percent: dec!(12.5),
        };
        // Decimals travel as strings, the kind as camelCase: the frontend reads exactly this.
        assert_eq!(
            serde_json::to_value(&share).unwrap(),
            serde_json::json!({"kind": "deposit", "value": "5000", "percent": "12.5"})
        );
    }

    fn bond_in_portfolio(
        currency: &str,
        quantity: Decimal,
        price: Decimal,
        fee: Decimal,
    ) -> (Store, Portfolio, Instrument) {
        let store = Store::open_in_memory().unwrap();
        let portfolio = store
            .save(Portfolio {
                meta: Meta::new(),
                name: "Obligacje".into(),
                base_currency: Currency::new("PLN").unwrap(),
                tolerance_percent: dec!(5),
                account_type: AccountType::default(),
                plan_amount: None,
                plan_day: None,
            })
            .unwrap();
        let bond = store
            .save(plain_instrument(InstrumentKind::Bond, "EDO1136", currency))
            .unwrap();
        let mut buy = trade(bond.meta.id, 1, TradeSide::Buy, quantity, price);
        buy.portfolio_id = portfolio.meta.id;
        buy.fee = fee;
        store.save_trade(buy).unwrap();
        (store, portfolio, bond)
    }

    #[test]
    fn a_bond_bought_with_a_fee_is_valued_at_cost_including_the_fee() {
        let (store, portfolio, _) = bond_in_portfolio("PLN", dec!(10), dec!(100), dec!(10));
        let v = view(&store, portfolio.meta.id).unwrap();
        assert_eq!(v.positions[0].price, Some(dec!(101))); // (10 x 100 + 10) / 10
        assert_eq!(v.total_value, dec!(1010));
        assert_eq!(v.positions[0].gain, Some(dec!(0)));
        // It is an estimate and says so.
        assert_eq!(v.estimated_prices, ["EDO1136"]);
    }

    #[test]
    fn an_entered_price_removes_the_estimate_flag() {
        let (store, portfolio, bond) = bond_in_portfolio("PLN", dec!(10), dec!(100), dec!(0));
        assert_eq!(
            view(&store, portfolio.meta.id).unwrap().estimated_prices,
            ["EDO1136"]
        );
        store
            .set_quote(&quote(bond.meta.id, dec!(102), "PLN"))
            .unwrap();
        assert!(
            view(&store, portfolio.meta.id)
                .unwrap()
                .estimated_prices
                .is_empty()
        );
    }

    #[test]
    fn a_foreign_currency_bond_needs_an_exchange_rate() {
        let (store, portfolio, _) = bond_in_portfolio("EUR", dec!(10), dec!(100), dec!(0));
        let v = view(&store, portfolio.meta.id).unwrap();
        assert_eq!(v.missing_rates, ["EUR"]);
        assert_eq!(v.total_value, dec!(0));
        assert!(v.kind_shares.is_empty());
        store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: dec!(4),
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        let v = view(&store, portfolio.meta.id).unwrap();
        assert_eq!(v.total_value, dec!(4000)); // 10 x 100 EUR x 4
        assert_eq!(v.kind_shares.len(), 1);
        assert_eq!(
            (v.kind_shares[0].kind, v.kind_shares[0].percent),
            (InstrumentKind::Bond, dec!(100))
        );
    }

    #[test]
    fn a_partly_sold_bond_keeps_its_average_cost() {
        let (store, portfolio, bond) = bond_in_portfolio("PLN", dec!(30), dec!(100), dec!(0));
        let mut sell = trade(bond.meta.id, 2, TradeSide::Sell, dec!(10), dec!(120));
        sell.portfolio_id = portfolio.meta.id;
        store.save_trade(sell).unwrap();
        let v = view(&store, portfolio.meta.id).unwrap();
        assert_eq!(v.positions[0].quantity, dec!(20));
        assert_eq!(v.positions[0].price, Some(dec!(100)));
        assert_eq!(v.total_value, dec!(2000));
        assert_eq!(v.positions[0].realized, dec!(200)); // 10 x (120 - 100)
    }

    #[test]
    fn a_held_but_unpriced_position_is_left_out_of_the_split() {
        let f = fixture(); // 10 VWCE (ETF, EUR); BTC is only a target
        f.store
            .set_quote(&quote(f.etf.meta.id, dec!(110), "EUR"))
            .unwrap();
        f.store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: dec!(4),
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        let mut held = trade(f.btc.meta.id, 5, TradeSide::Buy, dec!(1), dec!(250000));
        held.portfolio_id = f.portfolio.meta.id;
        f.store.save_trade(held).unwrap(); // BTC is now held but has no price
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        assert_eq!(v.missing_prices, ["BTC"]);
        let kinds: Vec<_> = v.kind_shares.iter().map(|s| (s.kind, s.percent)).collect();
        // The percentages are of the valued part only.
        assert_eq!(kinds, [(InstrumentKind::Etf, dec!(100))]);
    }

    #[test]
    fn three_equal_kinds_show_the_rounded_shares_not_a_forced_hundred() {
        let store = Store::open_in_memory().unwrap();
        let portfolio = store
            .save(Portfolio {
                meta: Meta::new(),
                name: "Trzy".into(),
                base_currency: Currency::new("PLN").unwrap(),
                tolerance_percent: dec!(5),
                account_type: AccountType::default(),
                plan_amount: None,
                plan_day: None,
            })
            .unwrap();
        for (kind, symbol) in [
            (InstrumentKind::Cash, "PLN"),
            (InstrumentKind::Deposit, "LOK"),
            (InstrumentKind::Bond, "EDO"),
        ] {
            let i = store.save(plain_instrument(kind, symbol, "PLN")).unwrap();
            let mut t = trade(i.meta.id, 1, TradeSide::Buy, dec!(1000), dec!(1));
            t.portfolio_id = portfolio.meta.id;
            store.save_trade(t).unwrap();
        }
        let v = view(&store, portfolio.meta.id).unwrap();
        let shares: Vec<_> = v.kind_shares.iter().map(|s| s.percent).collect();
        assert_eq!(shares, [dec!(33.33), dec!(33.33), dec!(33.33)]); // 99.99 in total, by design
    }

    #[test]
    fn foreign_cash_still_needs_an_exchange_rate() {
        let (store, portfolio) =
            money_in_portfolio(InstrumentKind::Cash, "EUR", dec!(100), dec!(1));
        let v = view(&store, portfolio.meta.id).unwrap();
        assert!(v.missing_prices.is_empty());
        assert_eq!(v.missing_rates, ["EUR"]);
        store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: dec!(4),
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        let v = view(&store, portfolio.meta.id).unwrap();
        assert_eq!(v.total_value, dec!(400));
    }

    #[test]
    fn an_entered_cash_price_wins_over_the_default() {
        let (store, portfolio) = money_in_portfolio(InstrumentKind::Cash, "PLN", dec!(10), dec!(1));
        let cash_id = store.list::<Instrument>().unwrap()[0].meta.id;
        store.set_quote(&quote(cash_id, dec!(2), "PLN")).unwrap();
        let v = view(&store, portfolio.meta.id).unwrap();
        assert_eq!(v.total_value, dec!(20));
    }

    #[test]
    fn rebalance_uses_converted_prices() {
        let f = fixture();
        assert!(matches!(
            rebalance(&f.store, f.portfolio.meta.id, dec!(1000), Mode::BuyOnly),
            Err(CoreError::MissingPrice(_))
        ));
        f.store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: dec!(4),
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        f.store
            .set_quote(&quote(f.etf.meta.id, dec!(100), "EUR"))
            .unwrap();
        f.store
            .set_quote(&quote(f.btc.meta.id, dec!(400000), "PLN"))
            .unwrap();
        // 4000 PLN in ETF, 0 in BTC, +1000 PLN: total 5000, BTC target 1000.
        let r = rebalance(&f.store, f.portfolio.meta.id, dec!(1000), Mode::BuyOnly).unwrap();
        let btc = r
            .positions
            .iter()
            .find(|p| p.id == f.btc.meta.id.to_string())
            .unwrap();
        assert_eq!(btc.units_to_trade, dec!(0.0025));
    }

    #[test]
    fn sales_are_taxed_on_an_ordinary_account_only() {
        let f = fixture();
        let id = f.portfolio.meta.id;
        f.store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: dec!(4),
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        // ETF bought at 100 EUR, now 150 EUR: 10 units cost 4000 PLN, worth 6000 PLN.
        f.store
            .set_quote(&quote(f.etf.meta.id, dec!(150), "EUR"))
            .unwrap();
        f.store
            .set_quote(&quote(f.btc.meta.id, dec!(400000), "PLN"))
            .unwrap();
        f.store
            .set_targets(id, &[(f.etf.meta.id, dec!(50)), (f.btc.meta.id, dec!(50))])
            .unwrap();
        // Selling 5 units (3000 PLN) realizes 5 x (600 - 400) = 1000 PLN: 19% is 190.
        let t = rebalance(&f.store, id, dec!(0), Mode::Full)
            .unwrap()
            .tax
            .unwrap();
        assert_eq!(
            (t.realized_gain, t.rate_percent, t.tax),
            (dec!(1000), dec!(19), dec!(190))
        );

        let mut ike = f.portfolio.clone();
        ike.account_type = AccountType::Ike;
        f.store.save(ike).unwrap();
        let t = rebalance(&f.store, id, dec!(0), Mode::Full)
            .unwrap()
            .tax
            .unwrap();
        assert_eq!((t.realized_gain, t.tax), (dec!(1000), dec!(0)));
    }

    #[test]
    fn store_rejects_oversell_and_breaking_deletes() {
        let f = fixture();
        let mut sell = trade(f.etf.meta.id, 2, TradeSide::Sell, dec!(11), dec!(100));
        sell.portfolio_id = f.portfolio.meta.id;
        assert!(matches!(
            f.store.save_trade(sell.clone()),
            Err(CoreError::Oversold { .. })
        ));
        sell.quantity = dec!(10);
        f.store.save_trade(sell).unwrap();
        // Deleting the original buy would leave a sell of shares never bought.
        let buy = f
            .store
            .trades_of(f.portfolio.meta.id)
            .unwrap()
            .into_iter()
            .find(|t| t.side == TradeSide::Buy)
            .unwrap();
        assert!(matches!(
            f.store.delete_trade(buy.meta.id),
            Err(CoreError::Oversold { .. })
        ));
    }

    #[test]
    fn editing_a_trade_keeps_history_valid() {
        let f = fixture();
        let pid = f.portfolio.meta.id;
        let mut sell = trade(f.etf.meta.id, 2, TradeSide::Sell, dec!(5), dec!(100));
        sell.portfolio_id = pid;
        let sell = f.store.save_trade(sell).unwrap();
        let buy = f
            .store
            .trades_of(pid)
            .unwrap()
            .into_iter()
            .find(|t| t.side == TradeSide::Buy)
            .unwrap();

        // Same id: an update, not a new record.
        let mut edited = sell.clone();
        edited.quantity = dec!(10);
        f.store.save_trade(edited).unwrap();
        assert_eq!(f.store.trades_of(pid).unwrap().len(), 2);

        // Shrinking the buy below the sell would oversell.
        let mut shrunk = buy.clone();
        shrunk.quantity = dec!(9);
        assert!(matches!(
            f.store.save_trade(shrunk),
            Err(CoreError::Oversold { .. })
        ));
        assert_eq!(
            f.store.get::<Trade>(buy.meta.id).unwrap().unwrap().quantity,
            buy.quantity
        );
    }

    #[test]
    fn set_targets_replaces_allocation() {
        let f = fixture();
        f.store
            .set_targets(f.portfolio.meta.id, &[(f.etf.meta.id, dec!(100))])
            .unwrap();
        let targets = f.store.targets_of(f.portfolio.meta.id).unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].target_percent, dec!(100));
    }

    #[test]
    fn set_targets_is_all_or_nothing() {
        let f = fixture();
        let id = f.portfolio.meta.id;
        f.store
            .set_targets(id, &[(f.etf.meta.id, dec!(60)), (f.btc.meta.id, dec!(40))])
            .unwrap();
        // The second entry is invalid: nothing may change, not even the first.
        let bad = f.store.set_targets(
            id,
            &[(f.etf.meta.id, dec!(100)), (f.btc.meta.id, dec!(150))],
        );
        assert!(matches!(bad, Err(CoreError::Validation(_))));
        let mut after: Vec<_> = f
            .store
            .targets_of(id)
            .unwrap()
            .into_iter()
            .map(|t| t.target_percent)
            .collect();
        after.sort();
        assert_eq!(after, [dec!(40), dec!(60)]);
        // The same instrument twice is refused.
        let dup = f
            .store
            .set_targets(id, &[(f.etf.meta.id, dec!(50)), (f.etf.meta.id, dec!(50))]);
        assert!(matches!(dup, Err(CoreError::Validation(_))));
    }

    #[test]
    fn import_rejects_records_a_normal_save_would_refuse() {
        let f = fixture();
        let mut data = f.store.export_data().unwrap();
        data.trades.push(Trade {
            meta: Meta::new(),
            portfolio_id: f.portfolio.meta.id,
            instrument_id: f.etf.meta.id,
            date: chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            side: TradeSide::Buy,
            quantity: MAX_AMOUNT + dec!(1),
            price: dec!(1),
            fee: dec!(0),
        });
        let mut target = Store::open_in_memory().unwrap();
        let err = target.import_data(&data, crate::store::ImportMode::Replace);
        assert!(matches!(err, Err(CoreError::Validation(_))));
        assert!(
            target.list::<Portfolio>().unwrap().is_empty(),
            "nothing imported"
        );
    }

    #[test]
    fn holdings_refuses_a_stored_trade_with_absurd_values() {
        let f = fixture();
        let mut t = Trade {
            meta: Meta::new(),
            portfolio_id: f.portfolio.meta.id,
            instrument_id: f.etf.meta.id,
            date: chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            side: TradeSide::Buy,
            quantity: MAX_AMOUNT * dec!(1000),
            price: MAX_AMOUNT * dec!(1000),
            fee: dec!(0),
        };
        assert!(matches!(
            holdings(&[t.clone()]),
            Err(CoreError::Validation(_))
        ));
        t.quantity = dec!(1);
        t.price = dec!(1);
        assert!(holdings(&[t]).is_ok());
    }

    #[test]
    fn a_broken_history_gives_an_empty_view_with_a_problem_not_an_error() {
        let f = fixture();
        // A sale without a purchase can only arrive through an import or merge, never through save_trade.
        let mut data = f.store.export_data().unwrap();
        data.trades.push(Trade {
            meta: Meta::new(),
            portfolio_id: f.portfolio.meta.id,
            instrument_id: f.etf.meta.id,
            date: chrono::NaiveDate::from_ymd_opt(2000, 1, 1).unwrap(),
            side: TradeSide::Sell,
            quantity: dec!(5),
            price: dec!(100),
            fee: dec!(0),
        });
        let mut store = f.store;
        store
            .import_data(&data, crate::store::ImportMode::Merge)
            .unwrap();

        let v = view(&store, f.portfolio.meta.id).unwrap();
        assert!(v.positions.is_empty());
        assert_eq!(v.problem.as_ref().unwrap().code, "oversold");
        // The dashboard keeps working and flags the portfolio.
        let dash = crate::dashboard::build(&store, &Currency::new("PLN").unwrap()).unwrap();
        assert!(dash.portfolios[0].has_problem);
        // An unknown portfolio is still an error.
        assert!(matches!(
            view(&store, Uuid::now_v7()),
            Err(CoreError::NotFound)
        ));
    }

    fn selling(sells: &[(Uuid, Decimal)]) -> RebalanceResult {
        let z = Decimal::ZERO;
        RebalanceResult {
            total_before: z,
            contribution: z,
            total_after: z,
            cash_left: z,
            max_deviation_before: z,
            needs_rebalance: false,
            tax: None,
            positions: sells
                .iter()
                .map(|(id, units)| rebalance::PositionResult {
                    id: id.to_string(),
                    current_value: z,
                    current_percent: z,
                    target_percent: z,
                    deviation_before: z,
                    target_value: z,
                    units_to_trade: *units,
                    trade_value: z,
                    value_after: z,
                    percent_after: z,
                    deviation_after: z,
                })
                .collect(),
        }
    }

    #[test]
    fn a_loss_on_one_sale_offsets_a_gain_on_another() {
        let f = fixture();
        let id = f.portfolio.meta.id;
        f.store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: dec!(4),
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        // ETF: 10 units bought at 400 PLN, now 600 PLN: +200 a unit.
        f.store
            .set_quote(&quote(f.etf.meta.id, dec!(150), "EUR"))
            .unwrap();
        // BTC: 1 unit bought at 500000, now 499800: -200 a unit.
        let mut buy = trade(f.btc.meta.id, 3, TradeSide::Buy, dec!(1), dec!(500000));
        buy.portfolio_id = id;
        f.store.save_trade(buy).unwrap();
        f.store
            .set_quote(&quote(f.btc.meta.id, dec!(499800), "PLN"))
            .unwrap();
        let inp = load(&f.store, id).unwrap();

        // +1000 and -200 net to +800, taxed once: 152. Taxing each sale alone would give 190.
        let t = sales_tax(
            &inp,
            &selling(&[(f.etf.meta.id, dec!(-5)), (f.btc.meta.id, dec!(-1))]),
        );
        assert_eq!((t.realized_gain, t.tax), (dec!(800), dec!(152)));
        // A loss overall is reported as such and owes nothing.
        let t = sales_tax(&inp, &selling(&[(f.btc.meta.id, dec!(-1))]));
        assert_eq!((t.realized_gain, t.tax), (dec!(-200), dec!(0)));
        // Buying realizes nothing.
        let t = sales_tax(&inp, &selling(&[(f.etf.meta.id, dec!(3))]));
        assert_eq!((t.realized_gain, t.tax), (dec!(0), dec!(0)));
    }

    #[test]
    fn tax_year_sums_fifo_sales_of_ordinary_accounts_only() {
        let f = fixture();
        // the fixture: ordinary account, ETF in EUR bought on 2026-01-01 (10 x 100 EUR)
        f.store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: dec!(4),
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        let mut sell = trade(f.etf.meta.id, 20, TradeSide::Sell, dec!(4), dec!(150.13));
        sell.portfolio_id = f.portfolio.meta.id;
        sell.fee = dec!(1);
        f.store.save_trade(sell).unwrap();
        // the same sale on an IKE is not taxed
        let mut ike = f.portfolio.clone();
        ike.meta = Meta::new();
        ike.account_type = AccountType::Ike;
        let ike = f.store.save(ike).unwrap();
        for (side, day) in [(TradeSide::Buy, 3), (TradeSide::Sell, 21)] {
            let mut t = trade(f.etf.meta.id, day, side, dec!(1), dec!(100));
            t.portfolio_id = ike.meta.id;
            f.store.save_trade(t).unwrap();
        }

        let y = tax_year(&f.store, 2026).unwrap();
        // revenue 4 x 150.13 x 4 = 2402.08, cost (4 x 100 + 1) x 4 = 1604, income 798.08 -> 798 x 19% = 151.62 -> 152
        assert_eq!(y.rows.len(), 1);
        assert_eq!(
            (y.revenue, y.cost, y.income, y.tax),
            (dec!(2402.08), dec!(1604), dec!(798.08), dec!(152))
        );
        assert!(y.foreign);
        assert_eq!(tax_year(&f.store, 2025).unwrap().rows.len(), 0);
    }

    #[test]
    fn contributions_count_the_net_of_one_year_never_below_zero() {
        let d = |m, day| NaiveDate::from_ymd_opt(2026, m, day).unwrap();
        let flows = [
            (NaiveDate::from_ymd_opt(2025, 12, 1).unwrap(), dec!(5000)),
            (d(1, 5), dec!(1000)),
            (d(3, 1), dec!(-300)),
            (d(6, 1), dec!(2000)),
        ];
        assert_eq!(contributed_in(&flows, 2026), Some(dec!(2700)));
        assert_eq!(contributed_in(&[(d(1, 1), dec!(-50))], 2026), Some(dec!(0)));
    }

    #[test]
    fn a_fully_valued_portfolio_reports_its_money_weighted_return() {
        let f = fixture();
        f.store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: dec!(4),
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
        f.store
            .set_quote(&quote(f.etf.meta.id, dec!(120), "EUR"))
            .unwrap();
        // the BTC target needs a price too, or the valuation is incomplete
        f.store
            .set_quote(&quote(f.btc.meta.id, dec!(1), "PLN"))
            .unwrap();
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        let r = v.money_return.expect("valued portfolio has a return");
        assert!(r.percent > dec!(0), "{r:?}");
        assert_eq!(v.flows.as_ref().map(Vec::len), Some(1));
        // without the rate there is no return
        let f2 = fixture();
        f2.store
            .set_quote(&quote(f2.etf.meta.id, dec!(120), "EUR"))
            .unwrap();
        assert!(
            view(&f2.store, f2.portfolio.meta.id)
                .unwrap()
                .money_return
                .is_none()
        );
    }

    fn eur_at(f: &Fixture, rate: Decimal) {
        f.store
            .set_fx_rate(&FxRate {
                currency: Currency::new("EUR").unwrap(),
                rate_pln: rate,
                source: "manual".into(),
                fetched_at: Utc::now(),
            })
            .unwrap();
    }

    #[test]
    fn rebalance_tax_takes_the_cost_of_the_oldest_lot() {
        let f = fixture();
        eur_at(&f, dec!(1));
        // lots: 10 @ 100 (fixture) and 10 @ 200; the price is 150
        let mut t = trade(f.etf.meta.id, 2, TradeSide::Buy, dec!(10), dec!(200));
        t.portfolio_id = f.portfolio.meta.id;
        f.store.save_trade(t).unwrap();
        f.store
            .set_quote(&quote(f.etf.meta.id, dec!(150), "EUR"))
            .unwrap();
        let inp = load(&f.store, f.portfolio.meta.id).unwrap();
        // FIFO: 5 x (150 - 100) = 250; the average cost (150) would say 0
        let t = sales_tax(&inp, &selling(&[(f.etf.meta.id, dec!(-5))]));
        assert_eq!((t.realized_gain, t.tax), (dec!(250), dec!(47.50)));
        // selling more than is held is priced on what is held
        let t = sales_tax(&inp, &selling(&[(f.etf.meta.id, dec!(-25))]));
        assert_eq!(t.realized_gain, dec!(0)); // 20 x 150 - (1000 + 2000)
    }

    #[test]
    fn huge_partial_lots_do_not_overflow() {
        let a = Uuid::now_v7();
        // each value is within MAX_AMOUNT, but cost x units would pass Decimal's range
        let (h, sales) = replay(&[
            trade(a, 1, TradeSide::Buy, MAX_AMOUNT, dec!(1000000)),
            trade(a, 2, TradeSide::Sell, dec!(100000000000), dec!(1)),
        ])
        .unwrap();
        assert_eq!(sales[0].cost, dec!(100000000000000000));
        assert_eq!(h[&a].quantity, dec!(900000000000));
    }

    fn sell_in_regular(f: &Fixture, quantity: Decimal, price: Decimal) {
        let mut sell = trade(f.etf.meta.id, 20, TradeSide::Sell, quantity, price);
        sell.portfolio_id = f.portfolio.meta.id;
        f.store.save_trade(sell).unwrap();
    }

    #[test]
    fn the_tax_base_is_rounded_to_whole_zloty_before_the_rate() {
        let f = fixture();
        eur_at(&f, dec!(1));
        // income 1 x 113.20 - 100 = 13.20 -> 13 x 19% = 2.47 -> 2 (unrounded 2.508 would give 3)
        sell_in_regular(&f, dec!(1), dec!(113.20));
        let y = tax_year(&f.store, 2026).unwrap();
        assert_eq!((y.income, y.tax), (dec!(13.20), dec!(2)));
    }

    #[test]
    fn a_loss_year_owes_nothing() {
        let f = fixture();
        eur_at(&f, dec!(1));
        sell_in_regular(&f, dec!(2), dec!(80));
        let y = tax_year(&f.store, 2026).unwrap();
        assert_eq!((y.income, y.tax), (dec!(-40), dec!(0)));
    }

    #[test]
    fn tax_year_reports_what_it_leaves_out() {
        // a sale in EUR without a rate
        let f = fixture();
        sell_in_regular(&f, dec!(1), dec!(150));
        let y = tax_year(&f.store, 2026).unwrap();
        assert_eq!(y.missing_rates, vec!["EUR".to_string()]);
        assert_eq!((y.revenue, y.rows.len()), (dec!(0), 0));
        // a sold and then deleted instrument: the portfolio is flagged, not quietly undercounted
        let f = fixture();
        eur_at(&f, dec!(1));
        sell_in_regular(&f, dec!(10), dec!(150));
        f.store.delete::<Instrument>(f.etf.meta.id).unwrap();
        let y = tax_year(&f.store, 2026).unwrap();
        assert_eq!(y.problems, vec![f.portfolio.name.clone()]);
        // a broken history (oversold, only possible through an import): flagged too
        let f = fixture();
        let mut data = f.store.export_data().unwrap();
        let mut bad = trade(f.etf.meta.id, 1, TradeSide::Sell, dec!(50), dec!(1));
        bad.portfolio_id = f.portfolio.meta.id;
        data.trades.push(bad);
        let mut store = f.store;
        store
            .import_data(&data, crate::store::ImportMode::Merge)
            .unwrap();
        let y = tax_year(&store, 2026).unwrap();
        assert_eq!(y.problems, vec![f.portfolio.name.clone()]);
    }

    #[test]
    fn cash_flows_count_sales_net_of_their_fee() {
        let a = Uuid::now_v7();
        let pln = Currency::new("PLN").unwrap();
        let mut buy = trade(a, 1, TradeSide::Buy, dec!(10), dec!(10));
        buy.fee = dec!(1);
        let mut sell = trade(a, 2, TradeSide::Sell, dec!(4), dec!(20));
        sell.fee = dec!(2);
        let currencies = HashMap::from([(a, pln.clone())]);
        let flows =
            cash_flows(&[sell, buy], &currencies, &FxTable::new(pln.clone()), &pln).unwrap();
        let d = |day| NaiveDate::from_ymd_opt(2026, 1, day).unwrap();
        assert_eq!(flows, vec![(d(1), dec!(101)), (d(2), dec!(-78))]);
        // an instrument with an unknown currency makes the money put in unknown
        assert_eq!(
            cash_flows(
                &[trade(a, 1, TradeSide::Buy, dec!(1), dec!(1))],
                &HashMap::new(),
                &FxTable::new(pln.clone()),
                &pln
            ),
            None
        );
    }

    #[test]
    fn the_dashboard_return_needs_every_portfolio_counted_whole() {
        let f = fixture();
        eur_at(&f, dec!(4));
        f.store
            .set_quote(&quote(f.etf.meta.id, dec!(120), "EUR"))
            .unwrap();
        f.store
            .set_quote(&quote(f.btc.meta.id, dec!(1), "PLN"))
            .unwrap();
        let pln = Currency::new("PLN").unwrap();
        let dash = crate::dashboard::build(&f.store, &pln).unwrap();
        assert!(dash.money_return.is_some());
        assert_eq!(dash.portfolios[0].base_currency, pln);

        // an instrument bought, sold out and deleted: still fully valued, but the money put in is unknown
        let gone = f
            .store
            .save(Instrument {
                meta: Meta::new(),
                ..f.btc.clone()
            })
            .unwrap();
        for side in [TradeSide::Buy, TradeSide::Sell] {
            let mut t = trade(gone.meta.id, 3, side, dec!(1), dec!(10));
            t.portfolio_id = f.portfolio.meta.id;
            f.store.save_trade(t).unwrap();
        }
        f.store.delete::<Instrument>(gone.meta.id).unwrap();
        let dash = crate::dashboard::build(&f.store, &pln).unwrap();
        assert!(dash.portfolios[0].complete);
        assert_eq!(dash.money_return, None);
        assert_eq!(dash.portfolios[0].money_return, None);
    }

    #[test]
    fn a_plan_is_due_until_a_buy_on_or_after_its_date() {
        let d = |m, day| NaiveDate::from_ymd_opt(2026, m, day).unwrap();
        let st = |last, today| plan_status(dec!(500), 10, last, today).unwrap();
        // the 10th has passed with no buy since: due, for the 10th
        assert_eq!(
            st(Some(d(4, 2)), d(5, 12)),
            PlanStatus {
                amount: dec!(500),
                next_date: d(5, 10),
                due: true
            }
        );
        // bought on the 10th: done, the next one is in June
        assert_eq!(
            st(Some(d(5, 10)), d(5, 12)),
            PlanStatus {
                amount: dec!(500),
                next_date: d(6, 10),
                due: false
            }
        );
        // before the 10th, last month's was paid: waits for this month's
        assert_eq!(
            st(Some(d(4, 11)), d(5, 3)),
            PlanStatus {
                amount: dec!(500),
                next_date: d(5, 10),
                due: false
            }
        );
        // before the 10th, last month's was missed: still due for April
        assert_eq!(
            st(Some(d(3, 20)), d(5, 3)),
            PlanStatus {
                amount: dec!(500),
                next_date: d(4, 10),
                due: true
            }
        );
        // across the new year, and no buys at all
        let jan = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
        assert_eq!(st(None, jan).next_date, d(12, 10));
        assert_eq!(
            st(Some(d(12, 10)), jan).next_date,
            NaiveDate::from_ymd_opt(2027, 1, 10).unwrap()
        );
        // on the plan day itself: due until bought that day
        assert!(st(Some(d(4, 10)), d(5, 10)).due);
        assert_eq!(st(Some(d(5, 10)), d(5, 10)).next_date, d(6, 10));
        // a day no month has is refused rather than guessed
        assert_eq!(plan_status(dec!(1), 31, None, d(2, 1)), None);
    }

    #[test]
    fn a_plan_is_validated_and_shown_on_the_view_and_dashboard() {
        let f = fixture();
        let mut p = f.portfolio.clone();
        for (amount, day) in [
            (Some(dec!(500)), Some(0)),
            (Some(MAX_AMOUNT + dec!(1)), Some(10)),
            (Some(dec!(500)), None),
            (None, Some(10)),
            (Some(dec!(500)), Some(29)),
            (Some(dec!(0)), Some(10)),
            (Some(dec!(-1)), Some(10)),
        ] {
            p.plan_amount = amount;
            p.plan_day = day;
            assert!(f.store.save(p.clone()).is_err(), "{amount:?} {day:?}");
        }
        p.plan_amount = Some(dec!(500));
        p.plan_day = Some(28);
        f.store.save(p).unwrap();
        let v = view(&f.store, f.portfolio.meta.id).unwrap();
        assert_eq!(v.plan.map(|s| s.amount), Some(dec!(500)));
        let dash = crate::dashboard::build(&f.store, &Currency::new("PLN").unwrap()).unwrap();
        assert_eq!(dash.portfolios[0].plan, v.plan);
    }

    #[test]
    fn held_bonds_are_listed_for_the_calendar_sold_ones_are_not() {
        let f = fixture();
        let bond = |symbol: &str, quantity: Decimal, sell: bool| {
            let mut i = plain_instrument(InstrumentKind::Bond, symbol, "PLN");
            i.start_date = NaiveDate::from_ymd_opt(2025, 11, 1);
            i.maturity_date = NaiveDate::from_ymd_opt(2035, 11, 1);
            let i = f.store.save(i).unwrap();
            for (side, day) in [(TradeSide::Buy, 2), (TradeSide::Sell, 9)]
                .into_iter()
                .take(1 + sell as usize)
            {
                let mut t = trade(i.meta.id, day, side, quantity, dec!(100));
                t.portfolio_id = f.portfolio.meta.id;
                f.store.save_trade(t).unwrap();
            }
            i
        };
        let held = bond("EDO1135", dec!(5), false);
        bond("COI1128", dec!(3), true);
        let dash = crate::dashboard::build(&f.store, &Currency::new("PLN").unwrap()).unwrap();
        assert_eq!(dash.bonds.len(), 1);
        assert_eq!(dash.bonds[0].symbol, held.symbol);
        assert_eq!(dash.bonds[0].maturity_date, held.maturity_date);
        assert_eq!(dash.bonds[0].start_date, held.start_date);
        assert_eq!(dash.bonds[0].quantity, dec!(5));
        assert_eq!(dash.bonds[0].portfolio_id, f.portfolio.meta.id);
        // no quote: a bond is valued at its cost, 5 x 100 zł
        assert_eq!(dash.bonds[0].value, Some(dec!(500)));
    }

    #[test]
    fn only_a_past_buy_pays_the_plan() {
        let f = fixture(); // the fixture's only trade is a buy on 2026-01-01
        let today = chrono::Local::now().date_naive();
        let mut p = f.portfolio.clone();
        p.plan_amount = Some(dec!(100));
        p.plan_day = Some(1);
        f.store.save(p).unwrap();
        let due = |store: &Store| view(store, f.portfolio.meta.id).unwrap().plan.unwrap().due;
        // a sale on the plan date is not a contribution
        let latest = plan_date(today, 0, 1).unwrap();
        let mut sell = trade(f.etf.meta.id, 1, TradeSide::Sell, dec!(1), dec!(100));
        (sell.date, sell.portfolio_id) = (latest, f.portfolio.meta.id);
        f.store.save_trade(sell).unwrap();
        assert!(due(&f.store) || latest <= NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
        // neither is a buy dated in the future
        let mut later = trade(f.etf.meta.id, 1, TradeSide::Buy, dec!(1), dec!(100));
        (later.date, later.portfolio_id) =
            (today + chrono::Duration::days(40), f.portfolio.meta.id);
        f.store.save_trade(later).unwrap();
        assert!(due(&f.store) || latest <= NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
        // a buy on the plan date pays it
        let mut buy = trade(f.etf.meta.id, 1, TradeSide::Buy, dec!(1), dec!(100));
        (buy.date, buy.portfolio_id) = (latest, f.portfolio.meta.id);
        f.store.save_trade(buy).unwrap();
        assert!(!due(&f.store));
    }
}
