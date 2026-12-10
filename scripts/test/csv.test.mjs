import test from 'node:test';
import assert from 'node:assert/strict';
import { toCsv } from '../../src/lib/csv.ts';

test('semicolons, a byte-order mark and CRLF line ends', () => {
	assert.equal(toCsv([['a', 'b'], [1, null]], false), '﻿a;b\r\n1;\r\n');
});

test('decimal comma for numbers and numeric strings only', () => {
	assert.equal(toCsv([[1.5, '-2.25', 'v1.2', '2026-12-10']], true), '﻿1,5;-2,25;v1.2;2026-12-10\r\n');
	assert.equal(toCsv([[1.5]], false), '﻿1.5\r\n');
});

test('separators, quotes and line breaks are quoted', () => {
	assert.equal(toCsv([['a;b', 'say "hi"', 'x\ny']], false), '﻿"a;b";"say ""hi""";"x\ny"\r\n');
});

test('text that a spreadsheet would run as a formula stays text', () => {
	assert.equal(toCsv([['=HYPERLINK("x")', '@SUM', '-5', '+48 123']], false), '﻿"\'=HYPERLINK(""x"")";\'@SUM;-5;\'+48 123\r\n');
});

test('a minus and a digit is not enough to count as a number', () => {
	assert.equal(toCsv([['-1+1|cmd!A0', '-2+3', '-0.5']], true), "﻿'-1+1|cmd!A0;'-2+3;-0,5\r\n");
});
