<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from './Icon.svelte';
  import { auth } from './auth.svelte';
  import { errorText, toAppError } from './ipc';
  import { layout } from './layout.svelte';
  import { transport } from './transport';

  let serverUrl = $state('');
  let connected = $state(false);
  let loading = $state(true);
  let applying = $state(false);
  let loadError = $state('');
  let cacheSize = $state('12,4 МБ');
  let copied = $state(false);
  let note = $state('');
  let noteDanger = $state(false);

  async function loadSettings(): Promise<void> {
    loading = true;
    loadError = '';

    try {
      const settings = await transport.settingsGet();
      serverUrl = settings.server_url;
      connected = settings.connected;
    } catch (error) {
      loadError = errorText(toAppError(error));
    } finally {
      loading = false;
    }
  }

  async function applyServer(): Promise<void> {
    if (applying) return;

    applying = true;
    note = '';
    noteDanger = false;

    try {
      const settings = await transport.settingsSetServerUrl(serverUrl);
      serverUrl = settings.server_url;
      connected = settings.connected;

      if (settings.session_cleared) {
        layout.closeDevMenu();
        await auth.restore();
        return;
      }

      note = 'Адрес сохранён';
    } catch (error) {
      note = errorText(toAppError(error));
      noteDanger = true;
    } finally {
      applying = false;
    }
  }

  async function copyAddress(): Promise<void> {
    try {
      await navigator.clipboard.writeText(serverUrl);
      copied = true;
      note = 'Адрес скопирован';
      noteDanger = false;
      window.setTimeout(() => {
        copied = false;
      }, 2000);
    } catch {
      copied = false;
      note = 'Не удалось скопировать адрес';
      noteDanger = true;
    }
  }

  function resetCache(): void {
    cacheSize = '0 Б';
    note = 'Кэш очищен (мок)';
    noteDanger = false;
  }

  async function logout(): Promise<void> {
    layout.closeDevMenu();
    await auth.logout();
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') layout.closeDevMenu();
  }

  onMount(() => {
    void loadSettings();
  });
</script>

<svelte:window onkeydown={onKeydown} />

<div class="overlay">
  <div class="panel" role="dialog" aria-modal="true" aria-labelledby="dev-title">
    <header class="head">
      <div class="titles">
        <span class="dev-badge">Только для разработки</span>
        <h2 id="dev-title">Mane Messenger · dev</h2>
      </div>
      <button
        type="button"
        class="close"
        title="Закрыть"
        aria-label="Закрыть меню разработчика"
        onclick={() => layout.closeDevMenu()}
      >
        <Icon name="close" size={16} />
      </button>
    </header>

    <dl class="facts">
      <div class="fact fact-address">
        <dt>Адрес сервера</dt>
        <dd class="address">
          <input
            class="input mono"
            type="text"
            bind:value={serverUrl}
            disabled={loading || applying}
            spellcheck="false"
            aria-label="Адрес сервера"
          />
        </dd>
      </div>
      <div class="fact">
        <dt>Соединение</dt>
        <dd class="status" class:offline={!connected && !loading}>
          <span class="dot" aria-hidden="true"></span>
          {loading ? 'Проверка…' : connected ? 'Подключено' : 'Нет соединения'}
        </dd>
      </div>
      <div class="fact">
        <dt>Размер кэша</dt>
        <dd class="num">{cacheSize}</dd>
      </div>
    </dl>

    <div class="actions">
      <button
        type="button"
        class="btn primary"
        disabled={loading || applying || !serverUrl.trim()}
        onclick={applyServer}
      >
        {applying ? 'Сохранение…' : 'Применить'}
      </button>
      <button type="button" class="btn" disabled={!serverUrl} onclick={copyAddress}>
        {copied ? 'Скопировано' : 'Копировать адрес'}
      </button>
      <button type="button" class="btn" onclick={resetCache}>Сбросить кэш</button>
      <button type="button" class="btn danger" onclick={logout}>Выход из аккаунта</button>
    </div>

    {#if loadError}
      <p class="note danger" role="alert">{loadError}</p>
    {:else if note}
      <p class="note" class:danger={noteDanger} role="status">{note}</p>
    {/if}
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 300;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: color-mix(in srgb, var(--bg) 72%, transparent);
  }

  .panel {
    width: 460px;
    max-width: 100%;
    max-height: 100%;
    overflow-y: auto;
    padding: 20px;
    border: 1px solid var(--border);
    border-radius: var(--radius-card);
    background: var(--surface);
  }

  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
  }

  .titles {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }

  .dev-badge {
    align-self: flex-start;
    padding: 2px 8px;
    border: 1px solid color-mix(in srgb, var(--warning) 45%, transparent);
    border-radius: var(--radius);
    color: var(--warning);
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    line-height: 1.3;
    text-transform: uppercase;
  }

  h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.3;
  }

  .close {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--muted);
    transition: color var(--t) var(--ease);
  }

  .close:hover {
    color: var(--text);
  }

  .facts {
    margin: 16px 0 0;
    border-top: 1px solid var(--border);
  }

  .fact {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 16px;
    min-height: 40px;
    padding: 8px 0;
    border-bottom: 1px solid var(--border);
  }

  dt {
    color: var(--muted);
    font-size: 13px;
  }

  dd {
    margin: 0;
    color: var(--text);
    font-size: 13px;
    text-align: right;
    overflow-wrap: anywhere;
  }

  .fact-address {
    align-items: center;
  }

  .address {
    flex: 1;
    min-width: 0;
    text-align: left;
  }

  .input {
    width: 100%;
    height: 32px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface-2);
    color: var(--text);
    outline: none;
    transition: border-color var(--t) var(--ease);
  }

  .input:focus-visible {
    border-color: var(--accent);
    outline: none;
  }

  .input:disabled {
    opacity: 0.6;
  }

  .mono {
    font-family: var(--mono);
    font-size: 12px;
  }

  .status {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .status.offline .dot {
    background: var(--danger);
  }

  .dot {
    width: 8px;
    height: 8px;
    border-radius: 999px;
    background: var(--success);
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-top: 16px;
  }

  .btn {
    height: 32px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
    transition: border-color var(--t) var(--ease);
  }

  .btn:hover {
    border-color: var(--muted);
  }

  .btn:disabled {
    opacity: 0.5;
  }

  .btn.primary {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--bg);
  }

  .btn.primary:hover {
    border-color: var(--accent);
  }

  .btn.danger {
    border-color: color-mix(in srgb, var(--danger) 45%, transparent);
    color: var(--danger);
  }

  .note {
    margin: 12px 0 0;
    color: var(--muted);
    font-size: 12px;
  }

  .note.danger {
    color: var(--danger);
  }

  @media (max-width: 720px) {
    .overlay {
      padding: 16px;
    }

    .panel {
      width: 100%;
      max-width: none;
      padding: 16px;
    }

    .close {
      width: 44px;
      height: 44px;
    }

    .btn {
      min-height: 44px;
    }

    .actions {
      flex-wrap: wrap;
    }
  }
</style>
