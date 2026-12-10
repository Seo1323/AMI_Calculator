// Return and limit arithmetic for display. Pure so `node --test` can run it directly.

/** Return after inflation, percent: (1 + r) / (1 + i) - 1, not the rough r - i. */
export function realReturn(nominalPercent: number, inflationPercent: number): number {
	return ((1 + nominalPercent / 100) / (1 + inflationPercent / 100) - 1) * 100;
}

/** Share of a yearly limit used (0-100, capped) and what is left (never below 0). */
export function limitUsage(used: number, limit: number): { percent: number; left: number } {
	if (!(limit > 0)) return { percent: 0, left: 0 };
	return { percent: Math.min(100, Math.max(0, (used / limit) * 100)), left: Math.max(0, limit - used) };
}
