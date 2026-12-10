<script lang="ts">
	import { onMount } from 'svelte';
	import { save, open } from '@tauri-apps/plugin-dialog';
	import { ask } from '$lib/confirm';
	import { readTextFile, writeTextFile } from '@tauri-apps/plugin-fs';
	import { t, fmtDate, errorText } from '$lib/i18n/index.svelte';
	import {
		settings,
		ACCENTS,
		FONT_FAMILIES,
		SHADOWS,
		DARK_STYLES,
		CONTENT_WIDTHS,
		resetSettings,
		replaceSettings,
		flushSettings,
		widgetList,
		setWidgetList
	} from '$lib/settings.svelte';
	import { UI_SCALE_MIN, UI_SCALE_MAX, UI_SCALE_PRESETS } from '$lib/uiScale';
	import { PERF_MODES } from '$lib/perf';
	import { perf } from '$lib/perf.svelte';
	import { invoke, isTauri, type DataLocation, type ImportMode, type ImportReport, type UpdateInfo } from '$lib/tauri';
	import { sync, connect, disconnect, syncNow, setPassphrase, changePassphrase, openPage } from '$lib/sync.svelte';

	const CURRENCIES = ['PLN', 'EUR', 'USD', 'GBP', 'CHF'];
	let version = $state('');
	let location: DataLocation | null = $state(null);
	let importMode: ImportMode = $state('replace');
	let messages: string[] = $state([]);
	let error = $state('');
	// Value shown while a size slider is dragged. Applied on release: applying it live rescales the
	// slider under the pointer, so the thumb runs away and the value jumps.
	let drag: { uiScale?: number; fontScale?: number } = $state({});
	const dragged = (key: 'uiScale' | 'fontScale') => ({
		value: settings[key],
		oninput: (e: Event) => (drag[key] = +(e.currentTarget as HTMLInputElement).value),
		onchange: (e: Event) => {
			settings[key] = +(e.currentTarget as HTMLInputElement).value;
			drag[key] = undefined;
		}
	});

	onMount(async () => {
		if (!isTauri()) return;
		version = await invoke<string>('app_version');
		location = await invoke<DataLocation>('data_location');
	});

	const filters = [{ name: 'AMI Calculator', extensions: ['ami'] }];

	const widgets = $derived(widgetList());
	function moveWidget(i: number, dir: -1 | 1) {
		const list = widgetList();
		const j = i + dir;
		if (j < 0 || j >= list.length) return;
		[list[i], list[j]] = [list[j], list[i]];
		setWidgetList(list);
	}
	function toggleWidget(i: number) {
		const list = widgetList();
		list[i].visible = !list[i].visible;
		setWidgetList(list);
	}

	async function doExport() {
		messages = [];
		error = '';
		try {
			if (!isTauri()) throw { code: 'notInTauri' };
			const date = new Date().toISOString().slice(0, 10);
			const path = await save({ defaultPath: `ami-calculator-${date}.ami`, filters });
			if (!path) return;
			await flushSettings();
			await writeTextFile(path, await invoke<string>('export_json'));
			messages = [t('settings.exported', { path })];
		} catch (e) {
			error = errorText(e);
		}
	}

	let update: UpdateInfo | null = $state(null);
	let checking = $state(false);
	let updateError: unknown = $state(null);
	async function checkUpdate() {
		checking = true;
		updateError = null;
		update = null;
		try {
			if (!isTauri()) throw { code: 'notInTauri' };
			// No release published at all counts as "nothing newer".
			update = (await invoke<UpdateInfo | null>('update_check')) ?? { current: version, latest: version, newer: false, url: '' };
		} catch (e) {
			updateError = e;
		} finally {
			checking = false;
		}
	}
	async function openUpdate() {
		try {
			if (update) await openPage(update.url);
		} catch (e) {
			updateError = e;
		}
	}

	let newPassphrase = $state('');
	let keyChanged = $state(false);
	async function changeKey() {
		keyChanged = false;
		if (await changePassphrase(newPassphrase)) {
			newPassphrase = '';
			keyChanged = true;
		}
	}

	async function pickSyncFile(create: boolean) {
		try {
			await connect(create);
		} catch (e) {
			sync.error = e;
		}
	}

	async function doImport() {
		messages = [];
		error = '';
		try {
			if (!isTauri()) throw { code: 'notInTauri' };
			const path = await open({ multiple: false, directory: false, filters });
			if (!path) return;
			if (importMode === 'replace' && !(await ask(t('settings.importConfirm')))) return;
			const contents = await readTextFile(path);
			const report = await invoke<ImportReport>('import_json', { contents, mode: importMode });
			if (report.settings) replaceSettings(report.settings);
			messages = [
				t('settings.imported', { date: fmtDate(report.exportedAt), ...report.stats }),
				t('settings.backupSaved', { path: report.backup })
			];
		} catch (e) {
			error = errorText(e);
		}
	}
</script>

<div class="stack">
	<h1>{t('settings.title')}</h1>

	<section class="card stack">
		<h2>{t('settings.appearance')}</h2>

		<div class="field">
			<span>{t('settings.theme')}</span>
			<div class="segmented" role="radiogroup" aria-label={t('settings.theme')}>
				{#each ['system', 'light', 'dark'] as const as th (th)}
					<button
						role="radio"
						aria-checked={settings.theme === th}
						class:on={settings.theme === th}
						onclick={() => (settings.theme = th)}>{t(`settings.theme.${th}`)}</button
					>
				{/each}
			</div>
		</div>

		<div class="field">
			<span>{t('settings.accent')}</span>
			<div class="swatches">
				{#each ACCENTS as c (c)}
					<button
						class="swatch"
						class:on={settings.accent === c}
						style:background={c}
						aria-label={c}
						onclick={() => (settings.accent = c)}
					></button>
				{/each}
				<input type="color" bind:value={settings.accent} aria-label={t('settings.accent')} />
			</div>
		</div>

		<div class="field">
			<span>{t('settings.density')}</span>
			<div class="segmented" role="radiogroup" aria-label={t('settings.density')}>
				{#each ['compact', 'comfortable', 'spacious'] as const as d (d)}
					<button
						role="radio"
						aria-checked={settings.density === d}
						class:on={settings.density === d}
						onclick={() => (settings.density = d)}>{t(`settings.density.${d}`)}</button
					>
				{/each}
			</div>
		</div>

		<div class="field">
			<span>{t('settings.uiScale')} ({Math.round((drag.uiScale ?? settings.uiScale) * 100)}%)</span>
			<input
				type="range"
				min={UI_SCALE_MIN}
				max={UI_SCALE_MAX}
				step="0.05"
				{...dragged('uiScale')}
				aria-label={t('settings.uiScale')}
			/>
			<div class="segmented" role="group" aria-label={t('settings.uiScale')}>
				{#each UI_SCALE_PRESETS as p (p)}
					<button class:on={settings.uiScale === p} onclick={() => (settings.uiScale = p)}>{Math.round(p * 100)}%</button>
				{/each}
			</div>
			<span class="muted small">{t('settings.uiScaleHint')}</span>
		</div>

		<label class="field">
			{t('settings.fontScale')} ({Math.round((drag.fontScale ?? settings.fontScale) * 100)}%)
			<input type="range" min="0.8" max="1.4" step="0.05" {...dragged('fontScale')} />
		</label>

		<label class="field">
			{t('settings.radius')} ({settings.radius}px)
			<input type="range" min="0" max="20" step="1" bind:value={settings.radius} />
		</label>

		<label class="field">
			{t('settings.font')}
			<select bind:value={settings.fontFamily}>
				{#each FONT_FAMILIES as f (f)}<option value={f}>{t(`settings.font.${f}`)}</option>{/each}
			</select>
		</label>

		<label class="field">
			{t('settings.shadows')}
			<select bind:value={settings.shadows}>
				{#each SHADOWS as s (s)}<option value={s}>{t(`settings.shadows.${s}`)}</option>{/each}
			</select>
		</label>

		<label class="field">
			{t('settings.darkStyle')}
			<select bind:value={settings.darkStyle}>
				{#each DARK_STYLES as d (d)}<option value={d}>{t(`settings.darkStyle.${d}`)}</option>{/each}
			</select>
		</label>

		<label class="field">
			{t('settings.contentWidth')}
			<select bind:value={settings.contentWidth}>
				{#each CONTENT_WIDTHS as w (w)}<option value={w}>{t(`settings.contentWidth.${w}`)}</option>{/each}
			</select>
		</label>

		<label class="check">
			<input type="checkbox" bind:checked={settings.navTop} />
			{t('settings.navTop')}
		</label>

		<label class="check">
			<input type="checkbox" bind:checked={settings.glow} />
			{t('settings.glow')}
		</label>

		<label class="check">
			<input type="checkbox" bind:checked={settings.colorblind} />
			{t('settings.colorblind')}
		</label>

		<label class="check">
			<input type="checkbox" bind:checked={settings.showCents} />
			{t('settings.showCents')}
		</label>

		<label class="check">
			<input type="checkbox" bind:checked={settings.reduceMotion} />
			{t('settings.reduceMotion')}
		</label>

		<label class="field">
			{t('settings.perf')}
			<select bind:value={settings.perfMode}>
				{#each PERF_MODES as m (m)}<option value={m}>{t(`settings.perf.${m}`)}</option>{/each}
			</select>
			<span class="muted small">{t('settings.perfHint')}</span>
			{#if settings.perfMode === 'auto' && perf.slowSeen}
				<span class="small">{t('settings.perfDetected')}</span>
			{/if}
		</label>
	</section>

	<section class="card stack">
		<h2>{t('settings.regional')}</h2>
		<div class="row">
			<label class="field">
				{t('settings.language')}
				<select bind:value={settings.locale}>
					<option value="pl">Polski</option>
					<option value="en">English</option>
					<option value="de">Deutsch</option>
					<option value="es">Español</option>
					<option value="fr">Français</option>
					<option value="uk">Українська</option>
				</select>
			</label>
			<label class="field">
				{t('settings.numberLocale')}
				<select bind:value={settings.numberLocale}>
					<option value="auto">{t('settings.numberLocale.auto')}</option>
					<option value="pl-PL">1 234,56 · pl-PL</option>
					<option value="en-US">1,234.56 · en-US</option>
					<option value="en-GB">1,234.56 · en-GB</option>
					<option value="de-DE">1.234,56 · de-DE</option>
					<option value="fr-FR">1 234,56 · fr-FR</option>
					<option value="es-ES">1234,56 · es-ES</option>
					<option value="uk-UA">1 234,56 · uk-UA</option>
				</select>
			</label>
			<label class="field">
				{t('settings.baseCurrency')}
				<select bind:value={settings.baseCurrency}>
					{#each CURRENCIES as c (c)}
						<option value={c}>{c}</option>
					{/each}
				</select>
			</label>
		</div>
	</section>

	<section class="card stack">
		<h2>{t('settings.quotes')}</h2>
		<p class="muted">{t('settings.quotesHint')}</p>
		<label class="check">
			<input type="checkbox" bind:checked={settings.autoRefreshQuotes} />
			{t('settings.autoRefresh')}
		</label>
		<label class="field">
			{t('settings.refreshMinutes')}
			<select bind:value={settings.refreshMinutes} disabled={!settings.autoRefreshQuotes}>
				{#each [5, 15, 30, 60, 180] as m (m)}<option value={m}>{m}</option>{/each}
			</select>
		</label>
	</section>

	<section class="card stack">
		<h2>{t('settings.behavior')}</h2>
		<label class="field">
			{t('settings.startPage')}
			<select bind:value={settings.startPage}>
				<option value="/">{t('nav.dashboard')}</option>
				<option value="/portfolio">{t('nav.portfolio')}</option>
				<option value="/rebalance">{t('nav.rebalance')}</option>
			</select>
		</label>
	</section>

	<section class="card stack">
		<h2>{t('settings.finance')}</h2>
		<p class="muted">{t('settings.finance.hint')}</p>
		<div class="row">
			<label class="field">
				{t('settings.inflation')}
				<input type="number" inputmode="decimal" min="0" max="100" step="0.1" bind:value={settings.inflationPercent} />
			</label>
			<label class="field">
				{t('settings.ikeLimit')}
				<input type="number" inputmode="numeric" min="0" step="1" bind:value={settings.ikeLimit} />
			</label>
			<label class="field">
				{t('settings.ikzeLimit')}
				<input type="number" inputmode="numeric" min="0" step="1" bind:value={settings.ikzeLimit} />
			</label>
		</div>
	</section>

	<section class="card stack">
		<h2>{t('settings.dashboard')}</h2>
		<p class="muted">{t('settings.dashboard.hint')}</p>
		<ul class="widgets">
			{#each widgets as w, i (w.id)}
				<li>
					<label class="check">
						<input type="checkbox" checked={w.visible} onchange={() => toggleWidget(i)} />
						{t(`widget.${w.id}`)}
					</label>
					<span class="moves">
						<button class="btn ghost" disabled={i === 0} aria-label={t('settings.moveUp')} onclick={() => moveWidget(i, -1)}>↑</button>
						<button class="btn ghost" disabled={i === widgets.length - 1} aria-label={t('settings.moveDown')} onclick={() => moveWidget(i, 1)}>↓</button>
					</span>
				</li>
			{/each}
		</ul>
	</section>

	<section class="card stack">
		<h2>{t('settings.privacy')}</h2>
		<label class="check">
			<input type="checkbox" bind:checked={settings.hideAmounts} />
			{t('settings.hideAmounts')}
		</label>
	</section>

	<section class="card stack shortcuts">
		<h2>{t('settings.shortcuts')}</h2>
		<dl class="keys">
			<dt><kbd>Alt</kbd> + <kbd>1</kbd>…<kbd>4</kbd></dt>
			<dd>{t('shortcut.sections')}</dd>
			<dt><kbd>Alt</kbd> + <kbd>H</kbd></dt>
			<dd>{t('shortcut.hide')}</dd>
			<dt><kbd>Alt</kbd> + <kbd>B</kbd></dt>
			<dd>{t('shortcut.sidebar')}</dd>
		</dl>
	</section>

	<section class="card stack">
		<h2>{t('sync.title')}</h2>
		<p class="muted">{t('sync.hint')}</p>
		<p class="muted">{t('sync.privacy')}</p>
		<label class="field">
			{t('sync.passphrase')}
			<input
				type="password"
				autocomplete="new-password"
				value={sync.passphrase}
				oninput={(e) => setPassphrase(e.currentTarget.value)}
			/>
		</label>
		{#if sync.target}
			<p>{t('sync.file', { name: sync.label })}</p>
			<p class="muted">
				{#if sync.busy}
					{t('sync.busy')}
				{:else if sync.lastAt && sync.lastStats}
					{t('sync.last', { time: fmtDate(sync.lastAt), ...sync.lastStats })}
				{:else}
					{t('sync.never')}
				{/if}
			</p>
			<div class="row">
				<button class="btn primary" disabled={sync.busy} onclick={syncNow}>{t('sync.now')}</button>
				<button class="btn" onclick={disconnect}>{t('sync.disconnect')}</button>
			</div>
			{#if sync.sealed}
				<div class="row">
					<label class="field">
						{t('sync.newPassphrase')}
						<input type="password" autocomplete="new-password" bind:value={newPassphrase} />
					</label>
					<button class="btn" disabled={!newPassphrase || sync.busy} onclick={changeKey}>
						{t('sync.changePassphrase')}
					</button>
				</div>
				{#if keyChanged}<div class="notice">{t('sync.passphraseChanged')}</div>{/if}
			{/if}
		{:else}
			<div class="row">
				<button class="btn primary" onclick={() => pickSyncFile(true)}>{t('sync.create')}</button>
				<button class="btn" onclick={() => pickSyncFile(false)}>{t('sync.join')}</button>
			</div>
		{/if}
		{#if sync.error}<div class="notice error">{errorText(sync.error)}</div>{/if}
	</section>

	<section class="card stack">
		<h2>{t('settings.data')}</h2>
		<p class="muted">{t('settings.data.hint')}</p>
		<div class="row">
			<button class="btn primary" onclick={doExport}>{t('settings.export')}</button>
			<label class="field">
				{t('settings.importMode')}
				<select bind:value={importMode}>
					<option value="replace">{t('settings.importMode.replace')}</option>
					<option value="merge">{t('settings.importMode.merge')}</option>
				</select>
			</label>
			<button class="btn" onclick={doImport}>{t('settings.import')}</button>
		</div>
		{#each messages as m (m)}<div class="notice">{m}</div>{/each}
		{#if error}<div class="notice error">{error}</div>{/if}
		{#if location}
			<dl class="location">
				<dt>{t('settings.location.db')}</dt>
				<dd><code>{location.database}</code></dd>
				<dt>{t('settings.location.backups')}</dt>
				<dd><code>{location.backups}</code></dd>
			</dl>
		{/if}
	</section>

	<section class="card stack">
		<h2>{t('settings.about')}</h2>
		<p class="muted">{t('app.name')} · {t('settings.version', { version: version || '—' })}</p>
		<div class="row">
			<button class="btn" disabled={checking} onclick={checkUpdate}>
				{checking ? t('update.checking') : t('update.check')}
			</button>
			<button class="btn" onclick={resetSettings}>{t('common.reset')}</button>
		</div>
		{#if update?.newer}
			<div class="notice">{t('update.available', { version: update.latest })}</div>
			<div><button class="btn primary" onclick={openUpdate}>{t('update.download')}</button></div>
		{:else if update}
			<p class="muted">{t('update.upToDate', { version: update.current })}</p>
		{/if}
		{#if updateError}<div class="notice error">{errorText(updateError)}</div>{/if}
	</section>
</div>

<style>
	p {
		margin: 0;
	}
	.field {
		display: flex;
		flex-direction: column;
		gap: 0.35rem;
		font-size: 0.85rem;
		color: var(--text-muted);
		max-width: 28rem;
	}
	.check {
		display: flex;
		gap: 0.5rem;
		align-items: center;
	}
	.segmented {
		display: inline-flex;
		flex-wrap: wrap;
		border: 1px solid var(--border);
		border-radius: calc(var(--radius) * 0.7);
		overflow: hidden;
		width: fit-content;
		max-width: 100%;
		/* 1px gaps show the border colour, so wrapped rows read as a grid */
		gap: 1px;
		background: var(--border);
	}
	.segmented button {
		flex: 1 1 auto;
		border: none;
		background: var(--surface-2);
		padding: calc(var(--space) * 0.4) calc(var(--space) * 0.9);
		cursor: pointer;
		color: var(--text);
	}
	.segmented button.on {
		background: var(--accent);
		color: white;
	}
	.swatches {
		display: flex;
		flex-wrap: wrap;
		gap: 0.5rem;
		align-items: center;
	}
	.swatch {
		width: 28px;
		height: 28px;
		border-radius: 50%;
		border: 2px solid transparent;
		cursor: pointer;
	}
	.swatch.on {
		border-color: var(--text);
		box-shadow: 0 0 0 2px var(--surface) inset;
	}
	input[type='color'] {
		width: 36px;
		height: 30px;
		border: none;
		background: none;
		padding: 0;
		cursor: pointer;
	}
	input[type='range'] {
		max-width: 20rem;
	}
	.widgets {
		list-style: none;
		margin: 0;
		padding: 0;
		max-width: 28rem;
	}
	.widgets li {
		display: flex;
		justify-content: space-between;
		align-items: center;
		border-bottom: 1px solid var(--border);
		padding: 0.2rem 0;
	}
	.keys {
		display: grid;
		grid-template-columns: max-content 1fr;
		gap: 0.4rem 1rem;
		margin: 0;
		align-items: center;
	}
	.keys dd {
		margin: 0;
	}
	kbd {
		font: inherit;
		font-size: 0.8rem;
		padding: 0.1rem 0.4rem;
		border: 1px solid var(--border);
		border-bottom-width: 2px;
		border-radius: 4px;
		background: var(--surface-2);
	}
	/* No keyboard on a phone: the shortcuts card would only be noise. */
	@media (hover: none) and (pointer: coarse) {
		.shortcuts {
			display: none;
		}
	}
	.location {
		margin: 0;
		font-size: 0.85rem;
	}
	.location dt {
		color: var(--text-muted);
	}
	.location dd {
		margin: 0 0 0.5rem;
		overflow-wrap: anywhere;
	}
</style>
