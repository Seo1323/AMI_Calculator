<script lang="ts">
	// Projection chart: the 10-90% band of simulated outcomes, the median, the money put in (dashed) and the
	// goal. The legend repeats the final numbers, so nothing depends on reading the plot by eye.
	import { t, fmtMoney } from '$lib/i18n/index.svelte';
	import type { ForecastYear } from '$lib/forecast';

	interface Props {
		years: ForecastYear[];
		start: number;
		goal: number;
		currency: string;
	}
	let { years, start, goal, currency }: Props = $props();

	const W = 560;
	const H = 220;
	const PAD = 8;
	const pts = $derived([{ year: 0, invested: start, expected: start, p10: start, p50: start, p90: start }, ...years]);
	const yMax = $derived(Math.max(...pts.map((p) => p.p90), goal > 0 ? goal : 0, 1) * 1.05);
	const n = $derived(pts.length - 1 || 1);
	const sx = (i: number) => PAD + (i / n) * (W - 2 * PAD);
	const sy = (v: number) => H - PAD - (v / yMax) * (H - 2 * PAD);
	const path = (key: 'p50' | 'invested') => pts.map((p, i) => `${i ? 'L' : 'M'}${sx(i)},${sy(p[key])}`).join('');
	const band = $derived(
		pts.map((p, i) => `${i ? 'L' : 'M'}${sx(i)},${sy(p.p90)}`).join('') +
			[...pts].reverse().map((p, i) => `L${sx(pts.length - 1 - i)},${sy(p.p10)}`).join('') +
			'Z'
	);
	const end = $derived(pts[pts.length - 1]);
</script>

<div class="fc">
	<svg viewBox="0 0 {W} {H}" preserveAspectRatio="none" role="img" aria-label={t('forecast.caption')}>
		<path d={band} fill="var(--series-1)" opacity="0.15" />
		<path d={path('invested')} fill="none" stroke="var(--series-2)" stroke-width="2" stroke-dasharray="6 4" vector-effect="non-scaling-stroke" />
		<path d={path('p50')} fill="none" stroke="var(--series-1)" stroke-width="2.5" stroke-linejoin="round" vector-effect="non-scaling-stroke" />
		{#if goal > 0}
			<line x1={PAD} x2={W - PAD} y1={sy(goal)} y2={sy(goal)} stroke="var(--text-muted)" stroke-width="1" stroke-dasharray="2 4" vector-effect="non-scaling-stroke" />
		{/if}
	</svg>
	<div class="axis small muted">
		<span>{t('forecast.now')}</span>
		<span>{t('forecast.inYears', { years: end.year })}</span>
	</div>
	<ul class="legend">
		<li><span class="sw solid"></span>{t('forecast.median')}: <strong>{fmtMoney(end.p50, currency)}</strong></li>
		<li><span class="sw band"></span>{t('forecast.range')}: <strong>{fmtMoney(end.p10, currency)} – {fmtMoney(end.p90, currency)}</strong></li>
		<li><span class="sw dashed"></span>{t('forecast.invested')}: <strong>{fmtMoney(end.invested, currency)}</strong></li>
	</ul>
</div>

<style>
	/* fixed height: stretched to the card width the chart would grow taller than the screen */
	.fc svg {
		width: 100%;
		height: clamp(160px, 28vh, 260px);
		display: block;
	}
	.axis {
		display: flex;
		justify-content: space-between;
	}
	.small {
		font-size: 0.85rem;
	}
	.legend {
		display: flex;
		flex-wrap: wrap;
		gap: 0.25rem 1.25rem;
		list-style: none;
		padding: 0;
		margin: 0.5rem 0 0;
		font-variant-numeric: tabular-nums;
	}
	.sw {
		display: inline-block;
		width: 1.5rem;
		height: 0;
		border-top: 3px solid var(--series-1);
		margin-right: 0.4rem;
		vertical-align: middle;
	}
	.sw.dashed {
		border-top: 3px dashed var(--series-2);
	}
	.sw.band {
		height: 0.7rem;
		border: none;
		background: var(--series-1);
		opacity: 0.25;
	}
</style>
