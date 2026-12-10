<script lang="ts">
	import { t, fmtMoney, fmtNumber, fmtDay, errorText } from '$lib/i18n/index.svelte';
	import { settings, widgetList } from '$lib/settings.svelte';
	import { invoke, isTauri } from '$lib/tauri';
	import { quotes } from '$lib/quotes.svelte';
	import BalanceGlyph from '$lib/components/BalanceGlyph.svelte';
	import { lean } from '$lib/balance';
	import AllocationBar from '$lib/components/AllocationBar.svelte';
	import RefreshQuotes from '$lib/components/RefreshQuotes.svelte';
	import MoneyReturn from '$lib/components/MoneyReturn.svelte';
	import ForecastChart from '$lib/components/ForecastChart.svelte';
	import { limitUsage, realReturn } from '$lib/returns';
	import { forecast } from '$lib/forecast';
	import { bondEvents, addMonths } from '$lib/bond';
	import { today } from '$lib/types';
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

	// Monthly plans, due ones first.
	const plans = $derived(
		(data?.portfolios ?? [])
			.filter((p) => p.plan !== null)
			.map((p) => ({ ...p, plan: p.plan! }))
			.sort((a, b) => Number(b.plan.due) - Number(a.plan.due) || a.plan.nextDate.localeCompare(b.plan.nextDate))
	);
	// Plans in the dashboard currency add up to the projection's default monthly amount.
	const planMonthly = $derived(plans.filter((p) => p.baseCurrency === data?.currency).reduce((s, p) => s + Number(p.plan.amount), 0));

	const todayIso = today();
	const soonLimit = addMonths(todayIso, 1) ?? todayIso;
	const bondCalendar = $derived(bondEvents(data?.bonds ?? [], todayIso, settings.bondMonths));

	const projection = $derived(
		forecast({
			start: Number(data?.totalValue ?? 0),
			monthly: Number(settings.forecastMonthly) || 0,
			years: Number(settings.forecastYears) || 1,
			returnPercent: settings.forecastReal
				? realReturn(Number(settings.forecastReturn) || 0, Number(settings.inflationPercent) || 0)
				: Number(settings.forecastReturn) || 0,
			volatilityPercent: Number(settings.forecastVolatility) || 0,
			goal: Number(settings.forecastGoal) || 0
		})
	);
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
				{:else if w.id === 'plan' && plans.length}
			<section class="card stack">
				<h2>{t('plan.title')}</h2>
				{#each plans as p (p.id)}
					<div class="plan-row">
						<div class="plan-id">
							<strong>{p.name}</strong>
							{#if p.plan.due}
								<span class="small warn-text">{t('plan.dueShort', { date: fmtDay(p.plan.nextDate) })}</span>
							{:else}
								<span class="muted small">{t('plan.next', { date: fmtDay(p.plan.nextDate) })}</span>
							{/if}
						</div>
						<span class="num">{fmtMoney(p.plan.amount, p.baseCurrency)}</span>
						<a class="btn" class:primary={p.plan.due} href={`/portfolio/${p.id}?plan=1`}>{t('plan.calculate')}</a>
					</div>
				{/each}
			</section>
				{:else if w.id === 'bonds' && data.bonds.length}
			<section class="card stack">
				<div class="section-head">
					<h2>{t('bonds.title')}</h2>
					<select bind:value={settings.bondMonths} aria-label={t('bonds.window')}>
						{#each [3, 6, 12, 24, 60] as m (m)}<option value={m}>{t('bonds.months', { months: m })}</option>{/each}
					</select>
				</div>
				{#if bondCalendar.length === 0}
					<p class="muted">{t('bonds.none', { months: settings.bondMonths })}</p>
				{/if}
				<ul class="events">
					{#each bondCalendar as e (`${e.index}-${e.date}-${e.kind}`)}
						{@const b = data.bonds[e.index]}
						<li class:soon={e.date <= soonLimit}>
							<span class="num date">{fmtDay(e.date)}</span>
							<span class="ev">
								<strong>{e.symbol}</strong>
								<span class="small" class:warn-text={e.kind === 'maturity' && e.date <= soonLimit} class:muted={!(e.kind === 'maturity' && e.date <= soonLimit)}>
									{e.kind === 'maturity' ? t('bonds.maturity') : t('bonds.period')} · {b.portfolioName}
								</span>
							</span>
							<span class="num small">{b.value === null ? '' : fmtMoney(b.value, data.currency)}</span>
						</li>
					{/each}
				</ul>
				<p class="muted small">{t('bonds.hint')}</p>
			</section>
				{:else if w.id === 'forecast' && data.portfolios.length}
			<section class="card stack wide">
				<div class="section-head">
					<h2>{t('forecast.title')}</h2>
					<label class="check small">
						<input type="checkbox" bind:checked={settings.forecastReal} />
						{t('forecast.real')}
					</label>
				</div>
				<div class="row">
					<label class="field">
						{t('forecast.monthly', { currency: data.currency })}
						<input type="number" inputmode="decimal" min="0" step="100" bind:value={settings.forecastMonthly} />
					</label>
					<label class="field">
						{t('forecast.return')}
						<input type="number" inputmode="decimal" min="-50" max="50" step="0.5" bind:value={settings.forecastReturn} />
					</label>
					<label class="field">
						{t('forecast.volatility')}
						<input type="number" inputmode="decimal" min="0" max="80" step="1" bind:value={settings.forecastVolatility} />
					</label>
					<label class="field">
						{t('forecast.years')}
						<input type="number" inputmode="numeric" min="1" max="60" step="1" bind:value={settings.forecastYears} />
					</label>
					<label class="field">
						{t('forecast.goal', { currency: data.currency })}
						<input type="number" inputmode="decimal" min="0" step="10000" bind:value={settings.forecastGoal} />
					</label>
				</div>
				{#if planMonthly > 0 && planMonthly !== Number(settings.forecastMonthly)}
					<button class="btn ghost small fit" onclick={() => (settings.forecastMonthly = planMonthly)}>
						{t('forecast.usePlans', { amount: fmtMoney(planMonthly, data.currency) })}
					</button>
				{/if}
				<ForecastChart years={projection.years} start={Number(data.totalValue)} goal={Number(settings.forecastGoal) || 0} currency={data.currency} />
				{#if Number(settings.forecastGoal) > 0}
					<p class="small">
						{projection.goalMonths === null
							? t('forecast.goalNotReached', { years: projection.years.length })
							: t('forecast.goalIn', { years: Math.floor(projection.goalMonths / 12), months: projection.goalMonths % 12 })}
						· {t('forecast.goalChance', { percent: fmtNumber((projection.goalChance ?? 0) * 100, 0) })}
					</p>
				{/if}
				<p class="muted small">{t('forecast.hint')}</p>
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
	.plan-row,
	.events li {
		display: flex;
		align-items: center;
		gap: var(--space);
		font-variant-numeric: tabular-nums;
	}
	.plan-id,
	.ev {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
	}
	.events {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 0.5rem;
	}
	.events .date {
		min-width: 6.5rem;
	}
	.fit {
		align-self: flex-start;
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
	.warn-text {
		color: var(--warning);
		font-weight: 600;
	}
	.ok-text {
		color: var(--positive);
	}
</style>
