// CSV for spreadsheets. Pure so `node --test` can run it directly.

export type Cell = string | number | null | undefined;

/**
 * Semicolon-separated rows with a byte-order mark, which Excel and LibreOffice open correctly with Polish
 * letters. Numbers (and numeric strings from the backend) get a decimal comma when `decimalComma` is set,
 * which is what a Polish spreadsheet expects next to the semicolon.
 */
export function toCsv(rows: Cell[][], decimalComma: boolean): string {
	const cell = (c: Cell) => {
		if (c === null || c === undefined) return '';
		let s = String(c);
		const numeric = typeof c === 'number' || /^-?\d+(\.\d+)?$/.test(s);
		if (decimalComma && numeric) s = s.replace('.', ',');
		// a leading = + - @ would run as a formula in a spreadsheet: anything but a plain number stays text
		if (!numeric && /^[=+\-@\t\r]/.test(s)) s = `'${s}`;
		return /[";\n\r]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
	};
	return '﻿' + rows.map((r) => r.map(cell).join(';')).join('\r\n') + '\r\n';
}
