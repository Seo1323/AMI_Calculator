// Mirrors of the Rust models (ami-core). Decimal amounts are strings.
import type { Meta } from '$lib/db';

export type InstrumentKind = 'stock' | 'etf' | 'bond' | 'crypto' | 'cash' | 'deposit' | 'other';
export type QuoteSource = 'yahoo' | 'coinGecko' | 'manual';
export type TradeSide = 'buy' | 'sell';
export type Capitalization = 'monthly' | 'quarterly' | 'annual';
export const CAPITALIZATIONS: Capitalization[] = ['monthly', 'quarterly', 'annual'];

export const INSTRUMENT_KINDS: InstrumentKind[] = ['etf', 'stock', 'bond', 'crypto', 'cash', 'deposit', 'other'];
export const QUOTE_SOURCES: QuoteSource[] = ['yahoo', 'coinGecko', 'manual'];
export const CURRENCIES = ['PLN', 'EUR', 'USD', 'GBP', 'CHF'];

export interface Instrument extends Meta {
	symbol: string;
	name: string;
	kind: InstrumentKind;
	currency: string;
	quoteSource: QuoteSource;
	fractional: boolean;
	/** Annual rate in percent, entered by hand (bonds, cash). */
	interestPercent: string | null;
	/** Interest capitalization of a bond or deposit; null: none. */
	capitalization: Capitalization | null;
	/** Bond/deposit start, YYYY-MM-DD; maturity is start plus the term. */
	startDate: string | null;
	/** Bond/deposit maturity, YYYY-MM-DD. */
	maturityDate: string | null;
}

export type AccountType = 'regular' | 'ike' | 'ikze';

export interface Portfolio extends Meta {
	name: string;
	baseCurrency: string;
	tolerancePercent: string;
	accountType: AccountType;
	/** Monthly contribution plan: amount in the base currency and day of the month (1-28). */
	planAmount?: string | null;
	planDay?: number | null;
}

export interface PlanStatus {
	amount: string;
	nextDate: string;
	due: boolean;
}

/** A bond held in some portfolio (dashboard calendar). */
export interface HeldBond {
	portfolioId: string;
	portfolioName: string;
	symbol: string;
	name: string;
	quantity: string;
	value: string | null;
	interestPercent: string | null;
	startDate: string | null;
	maturityDate: string | null;
}

export interface Trade extends Meta {
	portfolioId: string;
	instrumentId: string;
	date: string;
	side: TradeSide;
	quantity: string;
	price: string;
	fee: string;
}

export interface FxRate {
	currency: string;
	ratePln: string;
	source: string;
	fetchedAt: string;
}

export interface PositionView {
	instrument: Instrument;
	quantity: string;
	avgCost: string | null;
	price: string | null;
	priceAt: string | null;
	priceSource: string | null;
	value: string | null;
	gain: string | null;
	realized: string;
	targetPercent: string;
	currentPercent: string | null;
}

/** Share of one asset kind in a portfolio's value (value in the base currency, percent of the total). */
export interface KindShare {
	kind: InstrumentKind;
	value: string;
	percent: string;
}

export interface PortfolioView {
	portfolio: Portfolio;
	positions: PositionView[];
	totalValue: string;
	totalGain: string;
	avgInterestPercent: string | null;
	targetsSum: string;
	missingPrices: string[];
	missingRates: string[];
	maxDeviation: string | null;
	needsRebalance: boolean;
	kindShares: KindShare[];
	/** Symbols valued at their purchase cost because no price was entered (an estimate). */
	estimatedPrices: string[];
	/** Money-weighted return (XIRR); null while a price or rate is missing. */
	moneyReturn: Irr | null;
	/** Net money put in this calendar year (IKE/IKZE limit); null when a rate is missing. */
	contributedThisYear: string | null;
	plan: PlanStatus | null;
	/** Set when the trade history is broken: the view is empty, but the trades can still be edited. */
	problem: { code: string; message: string } | null;
}

/** Money-weighted return, percent: per year when `annualized`, otherwise over the period so far. */
export interface Irr {
	percent: string;
	annualized: boolean;
}

/** PIT-38 estimate for one year (amounts in PLN). */
export interface TaxYear {
	year: number;
	rows: { portfolioId: string; name: string; sales: number; revenue: string; cost: string; income: string }[];
	revenue: string;
	cost: string;
	income: string;
	tax: string;
	foreign: boolean;
	missingRates: string[];
	problems: string[];
}

/** Accepts "1 234,56" as well as "1234.56". */
export function toDecimal(input: string | number): string {
	const s = String(input).replace(/[\s ]/g, '').replace(',', '.');
	return s === '' ? '0' : s;
}

export function today(): string {
	const d = new Date();
	return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

// ---------- Dashboard ----------

export interface AllocationSlice {
	instrumentId: string;
	symbol: string;
	currentPercent: string;
	targetPercent: string;
}

export interface PortfolioTile {
	id: string;
	name: string;
	value: string | null;
	gain: string | null;
	maxDeviation: string | null;
	needsRebalance: boolean;
	complete: boolean;
	hasProblem: boolean;
	moneyReturn: Irr | null;
	accountType: AccountType;
	/** In the portfolio's own currency (`baseCurrency`). */
	contributedThisYear: string | null;
	baseCurrency: string;
	plan: PlanStatus | null;
	allocation: AllocationSlice[];
}

export interface Dashboard {
	currency: string;
	totalValue: string;
	totalGain: string;
	avgInterestPercent: string | null;
	moneyReturn: Irr | null;
	missingRates: string[];
	portfolios: PortfolioTile[];
	bonds: HeldBond[];
}

export interface History {
	values: { day: string; value: string }[];
	invested: { day: string; value: string }[];
}
