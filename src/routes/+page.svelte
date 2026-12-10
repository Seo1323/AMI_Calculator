<script lang="ts">
	import { t, fmtMoney, fmtNumber, errorText } from '$lib/i18n/index.svelte';
	import { settings, widgetList } from '$lib/settings.svelte';
	import { invoke, isTauri } from '$lib/tauri';
	import { quotes } from '$lib/quotes.svelte';
	import BalanceGlyph from '$lib/components/BalanceGlyph.svelte';
	import { lean } from '$lib/balance';
	import AllocationBar from '$lib/components/AllocationBar.svelte';
	import RefreshQuotes from '$lib/components/RefreshQuotes.svelte';
	import MoneyReturn from '$lib/components/MoneyReturn.svelte';
	import { limitUsage } from '$lib/returns';
	import type { Dashboard, TaxYear } from '$lib/types';

	let data = $state<Dashboard | null>(null);
	let error = $state('');

	$effect(() => {
		void quotes.version; // reload after quote refreshes
		const currency = settings.baseCurrency;
		if (!isTauri()) return;
		invoke<Dashboard>('dashboard', { currency })
			.then((d) => (data = d))
			.catch((e) => (error = errorText(e)));
	});

	// One color slot per instrument across all portfolios (sorted by symbol).
	const slots = $derived.by(() => {
		const symbols = new Map<string, string>();
		for (const p of data?.portfolios ?? []) for (const a of p.allocation) symbols.set(a.instrumentId, a.symbol);
		const ordered = [...symbols.entries()].sort((a, b) => a[1].localeCompare(b[1]));
		return new Map(ordered.map(([id], i) => [id, i]));
	});
	const colorOf = (id: string) => slots.get(id) ?? 8;
	const widgets = $derived(widgetList().filter((w) => w.visible));
	const leanOf = (p: Dashboard['portfolios'][number]) =>
		lean(p.allocation.map((a) => ({ current: Number(a.currentPercent), target: Number(a.targetPercent) })));
	const empty = $derived(data !== null && data.portfolios.length === 0);

	const thisYear = new Date().getFullYear();
	// IKE and IKZE limits: money put in this year by PLN portfolios of that kind (limits are per person).
	const limits = $derived(
		(['ike', 'ikze'] as const)
			.map((type) => {
				const tiles = (data?.portfolios ?? []).filter((p) => p.accountType === type && p.baseCurrency === 'PLN');
				return {
					type,
					has: tiles.length > 0,
					// a missing rate or a broken history leaves the amount unknown: say so instead of counting 0
					unknown: tiles.some((p) => p.contributedThisYear === null),
					used: tiles.reduce((sum, p) => sum + Number(p.contributedThisYear ?? 0), 0),
					limit: type === 'ike' ? settings.ikeLimit : settings.ikzeLimit
				};
			})
			.filter((l) => l.has)
	);

	// PIT-38: this year and the one before (the return for the past year is filed by 30 April).
	const taxYears = $derived(data?.portfolios.some((p) => p.accountType === 'regular') ? [thisYear, thisYear - 1] : []);
	let taxYearChosen = $state(thisYear);
	let tax = $state<TaxYear | null>(null);
	$effect(() => {
		void quotes.version;
		const year = taxYearChosen;
		if (!isTauri() || !taxYears.length) return;
		let stale = false; // a slower answer for a year no longer chosen must not overwrite the current one
		invoke<TaxYear>('tax_year', { year })
			.then((y) => !stale && (tax = y))
			.catch((e) => !stale && (error = errorText(e)));
		return () => (stale = true);
	});
</script>

<div class="stack">
	<header class="head">
		<h1>{t('dashboard.title')}</h1>
		<RefreshQuotes />
	</header>

	{#if !isTauri()}
		<div class="notice">{t('common.notInTauri')}</div>
	{/if}
	{#if error}<div class="notice error">{error}</div>{/if}

	{#if data}
		{#if empty}
			<section class="card">
				<h2>{t('dashboard.welcome')}</h2>
				<p class="muted">{t('dashboard.start')}</p>
			</section>
		{/if}

		{#if data.missingRates.length}
			<div class="notice warn">{t('dashboard.missingRates', { list: data.missingRates.join(', ') })}</div>
		{/if}

		<div class="grid">
			{#each widgets as w (w.id)}
				{#if w.id === 'netWorth'}
		<!-- Total value -->
		<section class="card hero wide">
			<div>
				<span class="muted">{t('dashboard.netWorth')}</span>
				<div class="hero-num">{fmtMoney(data.totalValue, data.currency)}</div>
				<span class="muted small">{t('dashboard.netWorthHint', { currency: data.currency })}</span>
			</div>
			<dl class="split">
				<div>
					<dt>{t('dashboard.gain')}</dt>
					<dd class:pos={Number(data.totalGain) > 0} class:neg={Number(data.totalGain) < 0}>{fmtMoney(data.totalGain, data.currency)}</dd>
				</div>
				{#if data.moneyReturn}
					<div class="ret"><MoneyReturn irr={data.moneyReturn} /></div>
				{/if}
				{#if data.avgInterestPercent !== null}
					<div>
						<dt>{t('portfolio.avgInterest')}</dt>
						<dd>{fmtNumber(data.avgInterestPercent)}%</dd>
					</div>
				{/if}
			</dl>
		</section>

				{:else if w.id === 'portfolios'}
			<!-- Portfolios -->
			<section class="card stack">
				<div class="section-head">
					<h2>{t('dashboard.portfoliosTitle')}</h2>
					<a href="/portfolio" class="small">
						{data.portfolios.length ? t('dashboard.allPortfolios') : t('dashboard.createPortfolio')}
					</a>
				</div>
				{#if data.portfolios.length === 0}
					<p class="muted">{t('dashboard.noPortfolios')}</p>
				{/if}
				{#each data.portfolios as p (p.id)}
					<a class="pf" href={`/portfolio/${p.id}`}>
						<div class="pf-top">
							{#if !p.hasProblem && p.complete}
								<BalanceGlyph balanced={!p.needsRebalance} deviation={leanOf(p)} size={40} />
							{/if}
							<div class="pf-id">
								<strong>{p.name}</strong>
								{#if p.hasProblem}
									<span class="status warn-text">⚠ {t('portfolio.dataProblemShort')}</span>
								{:else if !p.complete}
									<span class="muted small">{t('dashboard.incomplete')}</span>
								{:else if p.needsRebalance}
									<span class="small warn-text">{t('dashboard.needsRebalance')} · {fmtNumber(p.maxDeviation ?? 0)} {t('unit.pp')}</span>
								{:else}
									<span class="small ok-text">{t('dashboard.inTolerance')}</span>
								{/if}
							</div>
							<div class="pf-val">
								<span class="num">{p.value === null ? '—' : fmtMoney(p.value, data.currency)}</span>
								{#if p.gain !== null}
									<span class="small" class:pos={Number(p.gain) > 0} class:neg={Number(p.gain) < 0}>{fmtMoney(p.gain, data.currency)}</span>
								{/if}
							</div>
						</div>
						{#if p.allocation.length}
							<AllocationBar
								{colorOf}
								slices={p.allocation.map((a) => ({
									id: a.instrumentId,
									label: a.symbol,
									current: Number(a.currentPercent),
									target: Number(a.targetPercent)
								}))}
							/>
						{/if}
					</a>
				{/each}
			</section>
				{:else if w.id === 'limits' && limits.length}
			<section class="card stack">
				<h2>{t('limits.title', { year: thisYear })}</h2>
				{#each limits as l (l.type)}
					{@const u = limitUsage(l.used, l.limit)}
					<div class="limit">
						<div class="limit-top">
							<strong>{t(`account.${l.type}`)}</strong>
							<span class="num">{fmtMoney(l.used, 'PLN')} / {fmtMoney(l.limit, 'PLN')}</span>
						</div>
						<div class="meter" role="meter" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round(u.percent)} aria-label={t(`account.${l.type}`)}>
							<span style:width={`${u.percent}%`}></span>
						</div>
						{#if l.unknown}
							<span class="small warn-text">{t('dashboard.incomplete')}</span>
						{:else}
							<span class="muted small">{t('limits.left', { amount: fmtMoney(u.left, 'PLN') })}</span>
						{/if}
					</div>
				{/each}
				<p class="muted small">{t('limits.hint')}</p>
			</section>
				{:else if w.id === 'tax' && taxYears.length}
			<section class="card stack">
				<div class="section-head">
					<h2>{t('tax.title')}</h2>
					<select bind:value={taxYearChosen} aria-label={t('tax.year')}>
						{#each taxYears as y (y)}<option value={y}>{y}</option>{/each}
					</select>
				</div>
				{#if tax}
					{#if tax.rows.length === 0}
						<p class="muted">{t('tax.none')}</p>
					{:else}
						<dl class="split">
							<div><dt>{t('tax.revenue')}</dt><dd>{fmtMoney(tax.revenue, 'PLN')}</dd></div>
							<div><dt>{t('tax.cost')}</dt><dd>{fmtMoney(tax.cost, 'PLN')}</dd></div>
							<div>
								<dt>{Number(tax.income) < 0 ? t('tax.loss') : t('tax.income')}</dt>
								<dd class:pos={Number(tax.income) > 0} class:neg={Number(tax.income) < 0}>{fmtMoney(tax.income, 'PLN')}</dd>
							</div>
							<div><dt>{t('tax.tax')}</dt><dd>{fmtMoney(tax.tax, 'PLN')}</dd></div>
						</dl>
						{#if tax.rows.length > 1}
							<ul class="tax-rows">
								{#each tax.rows as r (r.portfolioId)}
									<li><span>{r.name}</span><span class="num" class:pos={Number(r.income) > 0} class:neg={Number(r.income) < 0}>{fmtMoney(r.income, 'PLN')}</span></li>
								{/each}
							</ul>
						{/if}
					{/if}
					{#if tax.foreign}<p class="notice warn small">{t('tax.foreign')}</p>{/if}
					{#if tax.missingRates.length}<p class="notice warn small">{t('dashboard.missingRates', { list: tax.missingRates.join(', ') })}</p>{/if}
					{#if tax.problems.length}<p class="notice warn small">{t('tax.problems', { list: tax.problems.join(', ') })}</p>{/if}
					<p class="muted small">{t('tax.hint')}</p>
				{/if}
			</section>
				{/if}
			{/each}
		</div>
	{/if}
</div>

<style>
	p {
		margin: 0;
	}
	.small {
		font-size: 0.85rem;
	}
	.head,
	.section-head {
		display: flex;
		flex-wrap: wrap;
		justify-content: space-between;
		align-items: center;
		gap: var(--space);
	}
	.hero {
		display: flex;
		flex-wrap: wrap;
		justify-content: space-between;
		align-items: end;
		gap: var(--space);
	}
	.hero-num {
		font-family: var(--font-display);
		font-size: clamp(2rem, 9vw, 2.9rem);
		font-weight: 600;
		letter-spacing: -0.03em;
		font-variant-numeric: tabular-nums;
		line-height: 1.15;
	}
	.split {
		display: flex;
		flex-wrap: wrap;
		gap: calc(var(--space) * 2);
		margin: 0;
	}
	.split dt {
		font-size: 0.8rem;
		color: var(--text-muted);
	}
	.split dd {
		margin: 0;
		font-size: 1.15rem;
		font-weight: 600;
		font-variant-numeric: tabular-nums;
	}
	.wide {
		grid-column: 1 / -1;
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: var(--space);
		align-items: start;
	}
	@media (max-width: 980px) {
		.grid {
			grid-template-columns: minmax(0, 1fr);
		}
	}
	.pf {
		display: flex;
		flex-direction: column;
		gap: 0.4rem;
		padding: calc(var(--space) * 0.8);
		border: 1px solid var(--border);
		border-radius: calc(var(--radius) * 0.8);
		color: inherit;
		text-decoration: none;
	}
	.pf:hover {
		border-color: var(--accent);
	}
	.pf-top {
		display: flex;
		align-items: center;
		gap: 0.8rem;
		font-variant-numeric: tabular-nums;
	}
	.pf-id,
	.pf-val {
		display: flex;
		flex-direction: column;
	}
	.pf-id {
		flex: 1;
		min-width: 0;
	}
	.pf-id strong {
		font-family: var(--font-display);
		font-size: 1.1rem;
		font-weight: 600;
		letter-spacing: -0.01em;
	}
	.pf-val {
		align-items: flex-end;
		font-family: var(--font-display);
		font-size: 1.1rem;
	}
	.pf-val .small {
		font-family: inherit;
		font-size: 0.85rem;
	}
	.limit {
		display: flex;
		flex-direction: column;
		gap: 0.3rem;
	}
	.limit-top,
	.tax-rows li {
		display: flex;
		justify-content: space-between;
		gap: var(--space);
		font-variant-numeric: tabular-nums;
	}
	.meter {
		height: 0.55rem;
		border-radius: 999px;
		background: var(--border);
		overflow: hidden;
	}
	.meter span {
		display: block;
		height: 100%;
		background: var(--accent);
		border-radius: inherit;
	}
	.tax-rows {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 0.25rem;
	}
	.ret {
		display: flex;
		flex-direction: column;
	}
	.ret :global(strong) {
		font-size: 1.15rem;
		font-variant-numeric: tabular-nums;
	}
	.ret :global(.muted:first-child) {
		font-size: 0.8rem;
	}
	.warn-text {
		color: var(--warning);
		font-weight: 600;
	}
	.ok-text {
		color: var(--positive);
	}
</style>
