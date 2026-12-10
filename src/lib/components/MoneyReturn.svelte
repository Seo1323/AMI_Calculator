<script lang="ts">
	import { t, fmtNumber } from '$lib/i18n/index.svelte';
	import { settings } from '$lib/settings.svelte';
	import { realReturn } from '$lib/returns';
	import type { Irr } from '$lib/types';

	let { irr }: { irr: Irr } = $props();
	const nominal = $derived(Number(irr.percent));
	// Inflation is a yearly figure, so the real return is only shown next to a yearly rate.
	const real = $derived(irr.annualized ? realReturn(nominal, settings.inflationPercent) : null);
</script>

<span class="muted label" title={t('return.hint')}>{irr.annualized ? t('return.annual') : t('return.period')}</span>
<strong class:pos={nominal > 0} class:neg={nominal < 0}>{fmtNumber(irr.percent)}%</strong>
{#if real !== null}
	<span class="muted small" title={t('return.realHint', { inflation: fmtNumber(settings.inflationPercent) })}>
		{t('return.real', { value: fmtNumber(real) })}
	</span>
{/if}

<style>
	.label,
	.small {
		font-size: 0.8rem;
	}
</style>
