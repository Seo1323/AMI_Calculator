import test from 'node:test';
import assert from 'node:assert/strict';
import { realReturn, limitUsage } from '../../src/lib/returns.ts';

test('real return divides, it does not subtract', () => {
	// 10% with 5% inflation is 4.76%, not 5%
	assert.equal(realReturn(10, 5).toFixed(2), '4.76');
	assert.equal(realReturn(3, 3), 0);
	assert.ok(realReturn(2, 4) < 0);
});

test('limit usage is capped and never negative', () => {
	assert.deepEqual(limitUsage(7065, 28260), { percent: 25, left: 21195 });
	assert.deepEqual(limitUsage(30000, 28260), { percent: 100, left: 0 });
	assert.deepEqual(limitUsage(-5, 100), { percent: 0, left: 105 });
	assert.deepEqual(limitUsage(5, 0), { percent: 0, left: 0 });
});
