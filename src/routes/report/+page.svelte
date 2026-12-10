<script lang="ts">
	// Printable summary of the portfolios (print or save as PDF) and CSV exports of positions, trades and
	// the yearly tax estimate. Read-only: nothing here changes data.
	import { save } from '@tauri-apps/plugin-dialog';
	import { writeTextFile } from '@tauri-apps/plugin-fs';
	import { t, fmtMoney, fmtNumber, fmtDay, numberLocale, errorText, type MessageKey } from '$lib/i18n/index.svelte';
	import { settings } from '$lib/settings.svelte';
	import { invoke, isTauri } from '$lib/tauri';
	import { db } from '$lib/db';
	import { toCsv, type Cell } from '$lib/csv';
	import { today, type Dashboard, type Instrument, type PortfolioView, type TaxYear, type Trade } from '$lib/types';

	let dash = $state<Dashboard | null>(null);
	let views = $state<PortfolioView[]>([]);
	let trades = $state<Trade[]>([]);
	let symbols = $state<Record<string, string>>({});
	let tax = $state<TaxYear | null>(null);
	let error = $state('');
	let saved = $state('');

	const thisYear = new Date().getFullYear();
	let year = $state(thisYear);
	let only = $state(''); // one portfolio id, or '' for all
	let withTrades = $state(true);

	$effect(() => {
		const currency = settings.baseCurrency;
		if (!isTauri()) return;
		let stale = false; // a slower load for an earlier currency must not overwrite this one
		(async () => {
			const d = await invoke<Dashboard>('dashboard', { currency });
			const ids = d.portfolios.map((p) => p.id);
			const [vs, ts, instruments] = await Promise.all([
				Promise.all(ids.map((id) => invoke<PortfolioView>('portfolio_view', { id }))),
				Promise.all(ids.map((id) => invoke<Trade[]>('portfolio_trades', { id }))),
				db.list<Instrument>('instrument')
			]);
			if (stale) return;
			error = '';
			dash = d;
			views = vs;
			trades = ts.flat().sort((a, b) => a.date.localeCompare(b.date) || a.createdAt.localeCompare(b.createdAt));
			symbols = Object.fromEntries(instruments.map((i) => [i.id, i.symbol]));
		})().catch((e) => !stale && (error = errorText(e)));
		return () => (stale = true);
	});

	$effect(() => {
		const y = year;
		if (!isTauri()) return;
		let stale = false;
		invoke<TaxYear>('tax_year', { year: y })
			.then((r) => !stale && (tax = r))
			.catch((e) => !stale && (error = errorText(e)));
		return () => (stale = true);
	});

	const shown = $derived(views.filter((v) => !only || v.portfolio.id === only));
	const names = $derived(Object.fromEntries(views.map((v) => [v.portfolio.id, v.portfolio.name])));
	const shownTrades = $derived(trades.filter((tr) => !only || tr.portfolioId === only));
	const regularShown = $derived(shown.some((v) => v.portfolio.accountType === 'regular'));
	// The tax estimate covers all ordinary accounts; with one portfolio chosen, only its own row.
	const taxRows = $derived(tax ? tax.rows.filter((r) => !only || r.portfolioId === only) : []);
	const taxTotals = $derived(
		!tax ? null : !only ? tax : taxRows.length ? { revenue: taxRows[0].revenue, cost: taxRows[0].cost, income: taxRows[0].income } : null
	);
	// Android's WebView has no print dialog.
	const canPrint = typeof window !== 'undefined' && !('AmiSync' in window);

	const decimalComma = () => new Intl.NumberFormat(numberLocale()).format(1.5).includes(',');

	async function saveCsv(name: string, rows: Cell[][]) {
		error = '';
		saved = '';
		try {
			if (!isTauri()) throw { code: 'notInTauri' };
			let path = await save({ defaultPath: `${name}-${today()}.csv`, filters: [{ name: 'CSV', extensions: ['csv'] }] });
			if (!path) return;
			// the desktop dialog does not add the extension by itself (an Android content:// URI has none to add)
			if (!path.startsWith('content:') && !path.toLowerCase().endsWith('.csv')) path += '.csv';
			await writeTextFile(path, toCsv(rows, decimalComma()));
			saved = t('report.saved', { path });
		} catch (e) {
			error = errorText(e);
		}
	}

	const positionsCsv = () =>
		saveCsv('ami-pozycje', [
			[t('report.portfolio'), t('report.instrument'), t('report.name'), t('pf.quantity'), t('pf.avgCost'), t('pf.price'), t('report.priceCurrency'), t('pf.value'), t('report.valueCurrency'), t('pf.gain'), t('pf.share'), t('pf.target')],
			...shown.flatMap((v) =>
				v.positions.map((p) => [v.portfolio.name, p.instrument.symbol, p.instrument.name, p.quantity, p.avgCost, p.price, p.instrument.currency, p.value, v.portfolio.baseCurrency, p.gain, p.currentPercent, p.targetPercent] as Cell[])
			)
		]);

	const tradesCsv = () =>
		saveCsv('ami-transakcje', [
			[t('report.date'), t('report.portfolio'), t('report.instrument'), t('report.side'), t('pf.quantity'), t('pf.price'), t('report.fee')],
			...shownTrades.map((tr) => [tr.date, names[tr.portfolioId], symbols[tr.instrumentId] ?? '?', t(tr.side === 'buy' ? 'report.buy' : 'report.sell'), tr.quantity, tr.price, tr.fee] as Cell[])
		]);

	const taxCsv = () =>
		tax &&
		saveCsv(`ami-pit38-${tax.year}`, [
			[t('report.portfolio'), t('report.sales'), t('tax.revenue'), t('tax.cost'), t('tax.income')],
			...taxRows.map((r) => [r.name, r.sales, r.revenue, r.cost, r.income] as Cell[]),
			// the tax is owed on all ordinary accounts together, so it is only given for all of them
			...(only ? [] : [[t('report.total'), null, tax.revenue, tax.cost, tax.income], [t('tax.tax'), null, null, null, tax.tax]])
		]);
</script>

<div class="stack report">
	<header class="head no-print">
		<h1>{t('report.title')}</h1>
	</header>

	{#if !isTauri()}<div class="notice no-print">{t('common.notInTauri')}</div>{/if}
	{#if error}<div class="notice error no-print" role="alert">{error}</div>{/if}
	{#if saved}<div class="notice no-print" role="status">{saved}</div>{/if}

	<section class="card stack no-print">
		<div class="row">
			<label class="field">
				{t('report.scope')}
				<select bind:value={only}>
					<option value="">{t('report.all')}</option>
					{#each views as v (v.portfolio.id)}<option value={v.portfolio.id}>{v.portfolio.name}</option>{/each}
				</select>
			</label>
			<label class="field">
				{t('tax.year')}
				<select bind:value={year}>
					{#each [thisYear, thisYear - 1, thisYear - 2] as y (y)}<option value={y}>{y}</option>{/each}
				</select>
			</label>
			<label class="check">
				<input type="checkbox" bind:checked={withTrades} />
				{t('report.withTrades')}
			</label>
		</div>
		<div class="row">
			{#if canPrint}<button class="btn primary" onclick={() => window.print()}>{t('report.print')}</button>{/if}
			<button class="btn" onclick={positionsCsv} disabled={!shown.length}>{t('report.csvPositions')}</button>
			<button class="btn" onclick={tradesCsv} disabled={!shownTrades.length}>{t('report.csvTrades')}</button>
			<button class="btn" onclick={taxCsv} disabled={!taxRows.length}>{t('report.csvTax', { year })}</button>
		</div>
		<p class="muted small">{t('report.hint')}</p>
	</section>

	{#if dash}
		<article class="sheet stack">
			<header>
				<h2>{only ? names[only] : t('report.allTitle')}</h2>
				<p class="muted small">{t('report.asOf', { date: fmtDay(today()) })}</p>
			</header>

			<section class="stack">
				<h3 id="r-summary">{t('report.summary')}</h3>
				<div class="table-wrap">
					<table aria-labelledby="r-summary">
						<thead>
							<tr>
								<th>{t('report.portfolio')}</th>
								<th>{t('account.type')}</th>
								<th class="num">{t('pf.value')}</th>
								<th class="num">{t('pf.gain')}</th>
								<th class="num">{t('report.return')}</th>
								<th class="num">{t('limits.used', { year: thisYear })}</th>
							</tr>
						</thead>
						<tbody>
							{#each shown as v (v.portfolio.id)}
								<tr>
									<td>{v.portfolio.name}</td>
									<td>{t(`account.${v.portfolio.accountType}` as MessageKey)}</td>
									<td class="num">{fmtMoney(v.totalValue, v.portfolio.baseCurrency)}</td>
									<td class="num">{fmtMoney(v.totalGain, v.portfolio.baseCurrency)}</td>
									<td class="num">
										{v.moneyReturn ? `${fmtNumber(v.moneyReturn.percent)}%${v.moneyReturn.annualized ? ` ${t('report.perYear')}` : ''}` : '—'}
									</td>
									<td class="num">{v.contributedThisYear === null ? '—' : fmtMoney(v.contributedThisYear, v.portfolio.baseCurrency)}</td>
								</tr>
							{/each}
						</tbody>
						{#if !only && views.length > 1}
							<tfoot>
								<tr>
									<th scope="row" colspan="2">{t('report.total')}</th>
									<td class="num">{fmtMoney(dash.totalValue, dash.currency)}</td>
									<td class="num">{fmtMoney(dash.totalGain, dash.currency)}</td>
									<td class="num">
										{dash.moneyReturn ? `${fmtNumber(dash.moneyReturn.percent)}%${dash.moneyReturn.annualized ? ` ${t('report.perYear')}` : ''}` : '—'}
									</td>
									<td></td>
								</tr>
							</tfoot>
						{/if}
					</table>
				</div>
			</section>

			{#each shown as v (v.portfolio.id)}
				{#if v.positions.length}
					<section class="stack">
						<h3 id={`r-pos-${v.portfolio.id}`}>{t('report.positionsOf', { name: v.portfolio.name })}</h3>
						<div class="table-wrap">
							<table aria-labelledby={`r-pos-${v.portfolio.id}`}>
								<thead>
									<tr>
										<th>{t('report.instrument')}</th>
										<th class="num">{t('pf.quantity')}</th>
										<th class="num">{t('pf.avgCost')}</th>
										<th class="num">{t('pf.price')}</th>
										<th class="num">{t('pf.value')}</th>
										<th class="num">{t('pf.gain')}</th>
										<th class="num">{t('pf.share')}</th>
										<th class="num">{t('pf.target')}</th>
									</tr>
								</thead>
								<tbody>
									{#each v.positions as p (p.instrument.id)}
										<tr>
											<td>{p.instrument.symbol}</td>
											<td class="num">{fmtNumber(p.quantity, 8)}</td>
											<td class="num">{p.avgCost === null ? '—' : fmtMoney(p.avgCost, p.instrument.currency)}</td>
											<td class="num">{p.price === null ? '—' : fmtMoney(p.price, p.instrument.currency)}</td>
											<td class="num">{p.value === null ? '—' : fmtMoney(p.value, v.portfolio.baseCurrency)}</td>
											<td class="num">{p.gain === null ? '—' : fmtMoney(p.gain, v.portfolio.baseCurrency)}</td>
											<td class="num">{p.currentPercent === null ? '—' : `${fmtNumber(p.currentPercent)}%`}</td>
											<td class="num">{fmtNumber(p.targetPercent)}%</td>
										</tr>
									{/each}
								</tbody>
							</table>
						</div>
					</section>
				{/if}
			{/each}

			{#if regularShown && tax}
				<section class="stack">
					<h3>{t('report.taxTitle', { year: tax.year })}</h3>
					{#if !taxTotals || (!only && tax.rows.length === 0)}
						<p class="muted">{t('tax.none')}</p>
					{:else}
						<dl class="split">
							<div><dt>{t('tax.revenue')}</dt><dd>{fmtMoney(taxTotals.revenue, 'PLN')}</dd></div>
							<div><dt>{t('tax.cost')}</dt><dd>{fmtMoney(taxTotals.cost, 'PLN')}</dd></div>
							<div><dt>{Number(taxTotals.income) < 0 ? t('tax.loss') : t('tax.income')}</dt><dd>{fmtMoney(taxTotals.income, 'PLN')}</dd></div>
							{#if !only}<div><dt>{t('tax.tax')}</dt><dd>{fmtMoney(tax.tax, 'PLN')}</dd></div>{/if}
						</dl>
						{#if tax.foreign}<p class="small">{t('tax.foreign')}</p>{/if}
					{/if}
					<p class="muted small">{t('tax.hint')}</p>
				</section>
			{/if}

			{#if withTrades && shownTrades.length}
				<section class="stack">
					<h3 id="r-trades">{t('report.trades')}</h3>
					<div class="table-wrap">
						<table aria-labelledby="r-trades">
							<thead>
								<tr>
									<th>{t('report.date')}</th>
									{#if !only}<th>{t('report.portfolio')}</th>{/if}
									<th>{t('report.instrument')}</th>
									<th>{t('report.side')}</th>
									<th class="num">{t('pf.quantity')}</th>
									<th class="num">{t('pf.price')}</th>
									<th class="num">{t('report.fee')}</th>
								</tr>
							</thead>
							<tbody>
								{#each shownTrades as tr (tr.id)}
									<tr>
										<td>{fmtDay(tr.date)}</td>
										{#if !only}<td>{names[tr.portfolioId]}</td>{/if}
										<td>{symbols[tr.instrumentId] ?? '?'}</td>
										<td>{t(tr.side === 'buy' ? 'report.buy' : 'report.sell')}</td>
										<td class="num">{fmtNumber(tr.quantity, 8)}</td>
										<td class="num">{fmtNumber(tr.price, 6)}</td>
										<td class="num">{fmtNumber(tr.fee, 2)}</td>
									</tr>
								{/each}
							</tbody>
						</table>
					</div>
				</section>
			{/if}

			<p class="muted small">{t('report.disclaimer')}</p>
		</article>
	{/if}
</div>

<style>
	h3 {
		margin: 0;
		font-size: 1.05rem;
	}
	.sheet header h2 {
		margin: 0;
	}
	.sheet header p {
		margin: 0.2rem 0 0;
	}
	.small {
		font-size: 0.85rem;
	}
	.split {
		display: flex;
		flex-wrap: wrap;
		gap: calc(var(--space) * 2);
		margin: 0;
		font-variant-numeric: tabular-nums;
	}
	.split dt {
		font-size: 0.8rem;
		color: var(--text-muted);
	}
	.split dd {
		margin: 0;
		font-weight: 600;
	}
	tfoot th {
		border-top: 2px solid var(--border);
	}
</style>
