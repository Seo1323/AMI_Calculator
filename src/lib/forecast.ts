// Portfolio projection: steady monthly contributions, yearly return and volatility, Monte Carlo spread.
// Pure and dependency-free so `node --test` can run it directly. Amounts are plain numbers: this is an
// illustration, not bookkeeping.

export interface ForecastInput {
	start: number;
	monthly: number;
	years: number;
	/** Expected yearly return, percent (the median path grows at this rate). */
	returnPercent: number;
	/** Yearly volatility (standard deviation of log returns), percent. */
	volatilityPercent: number;
	/** Target amount; 0 or less: none. */
	goal: number;
	paths?: number;
	seed?: number;
}

export interface ForecastYear {
	year: number;
	invested: number;
	/** Without any volatility: the path at exactly the expected return. */
	expected: number;
	p10: number;
	p50: number;
	p90: number;
}

export interface Forecast {
	years: ForecastYear[];
	/** Share of simulated paths at or above the goal at the end, 0-1; null without a goal. */
	goalChance: number | null;
	/** Months until the expected path reaches the goal; null if it does not within the horizon. */
	goalMonths: number | null;
}

/** Small seeded generator (mulberry32), so the same inputs always draw the same picture. */
function rng(seed: number): () => number {
	let a = seed >>> 0;
	return () => {
		a = (a + 0x6d2b79f5) >>> 0;
		let t = a;
		t = Math.imul(t ^ (t >>> 15), t | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
	};
}

function normal(rand: () => number): number {
	// Box-Muller; 1 - u keeps the logarithm away from 0
	return Math.sqrt(-2 * Math.log(1 - rand())) * Math.cos(2 * Math.PI * rand());
}

const quantile = (sorted: number[], q: number) => sorted[Math.min(sorted.length - 1, Math.max(0, Math.round(q * (sorted.length - 1))))];

export function forecast(inp: ForecastInput): Forecast {
	const years = Math.max(1, Math.min(60, Math.round(inp.years)));
	const months = years * 12;
	const paths = Math.max(10, Math.min(5000, Math.round(inp.paths ?? 1000)));
	// a return of -100% or less would take the logarithm of 0 or below
	const mu = Math.log(1 + Math.max(-99, inp.returnPercent) / 100) / 12;
	const sigma = Math.max(0, inp.volatilityPercent) / 100 / Math.sqrt(12);
	const start = Math.max(0, inp.start);
	const monthly = Math.max(0, inp.monthly);
	const rand = rng(inp.seed ?? 1);

	// each path: contribution at the start of the month, then the month's growth
	const ends: number[][] = Array.from({ length: years }, () => new Array(paths));
	for (let p = 0; p < paths; p++) {
		let v = start;
		for (let m = 1; m <= months; m++) {
			v = (v + monthly) * Math.exp(mu + sigma * normal(rand));
			if (m % 12 === 0) ends[m / 12 - 1][p] = v;
		}
	}

	let expected = start;
	let goalMonths: number | null = inp.goal > 0 && start >= inp.goal ? 0 : null;
	const out: ForecastYear[] = [];
	for (let m = 1; m <= months; m++) {
		expected = (expected + monthly) * Math.exp(mu);
		if (goalMonths === null && inp.goal > 0 && expected >= inp.goal) goalMonths = m;
		if (m % 12 === 0) {
			const y = m / 12;
			const sorted = ends[y - 1].sort((a, b) => a - b);
			out.push({
				year: y,
				invested: start + monthly * m,
				expected,
				p10: quantile(sorted, 0.1),
				p50: quantile(sorted, 0.5),
				p90: quantile(sorted, 0.9)
			});
		}
	}
	const last = ends[years - 1];
	return {
		years: out,
		goalChance: inp.goal > 0 ? last.filter((v) => v >= inp.goal).length / last.length : null,
		goalMonths
	};
}
