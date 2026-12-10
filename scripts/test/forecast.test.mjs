import test from 'node:test';
import assert from 'node:assert/strict';
import { forecast } from '../../src/lib/forecast.ts';

const base = { start: 10000, monthly: 0, years: 10, returnPercent: 7, volatilityPercent: 0, goal: 0 };

test('without volatility every path is the expected compounding', () => {
	const f = forecast(base);
	const y10 = f.years[9];
	assert.equal(f.years.length, 10);
	assert.ok(Math.abs(y10.expected - 10000 * 1.07 ** 10) < 0.01, String(y10.expected));
	assert.ok(Math.abs(y10.p10 - y10.expected) < 0.01 && Math.abs(y10.p90 - y10.expected) < 0.01);
});

test('monthly contributions are counted as invested and grow', () => {
	const f = forecast({ ...base, start: 0, monthly: 100, returnPercent: 0, years: 2 });
	assert.equal(f.years[1].invested, 2400);
	assert.ok(Math.abs(f.years[1].expected - 2400) < 1e-6);
});

test('a contribution is put in at the start of the month and grows that month', () => {
	// 12.6825% a year is 1% a month: 100 x (1.01 + ... + 1.01^12) = 1280.93 (at month end it would be 1268.25)
	const f = forecast({ ...base, start: 0, monthly: 100, returnPercent: 12.6825, years: 1 });
	assert.ok(Math.abs(f.years[0].expected - 1280.93) < 0.05, String(f.years[0].expected));
});

test('volatility spreads the outcomes around the median, the same way for the same seed', () => {
	const a = forecast({ ...base, volatilityPercent: 15 });
	const b = forecast({ ...base, volatilityPercent: 15 });
	const y = a.years[9];
	assert.deepEqual(a, b);
	assert.ok(y.p10 < y.p50 && y.p50 < y.p90);
	// the median stays near the expected path (within 10%)
	assert.ok(Math.abs(y.p50 / y.expected - 1) < 0.1, `${y.p50} vs ${y.expected}`);
});

test('goal: months until the expected path reaches it and the chance at the end', () => {
	assert.equal(forecast(base).goalChance, null);
	assert.equal(forecast({ ...base, goal: 15000 }).goalMonths, 72); // 1.07^6 = 1.5007
	const f = forecast({ ...base, goal: 20000 });
	// 1.07^t = 2 -> about 10.24 years: not within 10
	assert.equal(f.goalMonths, null);
	assert.equal(f.goalChance, 0);
	const g = forecast({ ...base, goal: 15000, volatilityPercent: 15 });
	assert.ok(g.goalMonths > 60 && g.goalMonths < 80, String(g.goalMonths));
	assert.ok(g.goalChance > 0.3 && g.goalChance < 0.9, String(g.goalChance));
	assert.equal(forecast({ ...base, goal: 5000 }).goalMonths, 0);
});

test('absurd inputs are clamped, not NaN', () => {
	const f = forecast({ ...base, returnPercent: -150, years: 500, volatilityPercent: -3, paths: 1 });
	assert.equal(f.years.length, 60);
	assert.ok(f.years.every((y) => Number.isFinite(y.p50) && y.p50 >= 0));
});
