<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import Toggle from '../Toggle.svelte';
  import { auth } from '../auth.svelte';
  import { hasTauriBridge } from '../ipc';
  import { layout } from '../layout.svelte';
  import { notifications } from '../notifications.svelte';
  import { updates } from '../updates.svelte';

  const permissionLabel = (state: string): string =>
    state === 'granted'
      ? 'разрешено'
      : state === 'denied'
        ? 'запрещено'
        : state === 'unsupported'
          ? 'недоступно'
          : 'не запрошено';
  import { theme } from '../theme.svelte';
  import type { ThemeMode } from '../types';

  /** Автозапуск существует только в десктопном приложении. */
  const isDesktop = hasTauriBridge();

  const themeModes: { id: ThemeMode; label: string }[] = [
    { id: 'system', label: 'Системная' },
    { id: 'dark', label: 'Тёмная' },
    { id: 'light', label: 'Светлая' },
  ];

  const updateStatus = $derived(
    updates.state === 'checking'
      ? 'Проверяем…'
      : updates.state === 'current'
        ? 'У вас последняя версия'
        : updates.state === 'available'
          ? `Доступна ${updates.availableVersion ?? ''}`
          : updates.state === 'downloading'
            ? updates.progress >= 100
              ? 'Устанавливаем… приложение перезапустится само'
              : `Скачиваем ${updates.progress}%`
            : updates.state === 'ready'
              ? updates.error
                ? `Ошибка перезапуска: ${updates.error}. Нажмите «Перезапустить».`
                : 'Установлено — перезапускаем приложение…'
              : updates.state === 'error'
                ? `Ошибка: ${updates.error ?? 'неизвестно'}`
                : 'Не проверялось',
  );

  let autostart = $state(false);
  let autostartBusy = $state(false);
  let autostartError = $state<string | null>(null);

  const errorText = (error: unknown): string =>
    error instanceof Error ? error.message : String(error);

  async function loadAutostart(): Promise<void> {
    try {
      const { isEnabled } = await import('@tauri-apps/plugin-autostart');
      autostart = await isEnabled();
      autostartError = null;
    } catch (error) {
      autostartError = errorText(error);
    }
  }

  async function setAutostart(value: boolean): Promise<void> {
    autostartBusy = true;
    autostartError = null;
    try {
      const { enable, disable, isEnabled } = await import('@tauri-apps/plugin-autostart');
      if (value) await enable();
      else await disable();
      autostart = await isEnabled();
    } catch (error) {
      autostartError = errorText(error);
      try {
        const { isEnabled } = await import('@tauri-apps/plugin-autostart');
        autostart = await isEnabled();
      } catch {
        autostart = false;
      }
    } finally {
      autostartBusy = false;
    }
  }

  onMount(() => {
    if (isDesktop) void loadAutostart();
  });

  let versionClicks = 0;
  let clickTimer: number | undefined;

  function onVersionClick(): void {
    versionClicks += 1;
    if (clickTimer) window.clearTimeout(clickTimer);
    clickTimer = window.setTimeout(() => {
      versionClicks = 0;
    }, 2000);

    if (versionClicks >= 5) {
      versionClicks = 0;
      layout.openDevMenu();
    }
  }

  onDestroy(() => {
    if (clickTimer) window.clearTimeout(clickTimer);
  });
</script>

<section class="page scroll-area" aria-label="Настройки">
  <div class="column">
    <header class="page-head">
      <h1>Настройки</h1>
      <p>Параметры Mane Messenger на этом компьютере</p>
    </header>

    <section class="section">
      <h2 class="section-label">Внешний вид</h2>
      <div class="rows">
        <div class="row">
          <span class="label">Тема</span>
          <div class="segmented" role="group" aria-label="Тема оформления">
            {#each themeModes as mode (mode.id)}
              <button
                type="button"
                class="segment"
                class:active={theme.mode === mode.id}
                aria-pressed={theme.mode === mode.id}
                onclick={() => theme.setMode(mode.id)}
              >
                {mode.label}
              </button>
            {/each}
          </div>
        </div>
      </div>
    </section>

    {#if isDesktop}
      <section class="section">
        <h2 class="section-label">Запуск</h2>
        <div class="rows">
          <div class="row">
            <span class="label">Запускать при входе в Windows</span>
            <Toggle
              checked={autostart}
              label="Запускать при входе в Windows"
              disabled={autostartBusy}
              onchange={(value) => void setAutostart(value)}
            />
          </div>
          {#if autostartError}
            <p class="hint warn">Автозапуск недоступен: {autostartError}</p>
          {/if}
        </div>
      </section>
    {/if}

    <section class="section">
      <h2 class="section-label">Уведомления</h2>
      <div class="rows">
        <div class="row">
          <span class="label">Показывать уведомления</span>
          <Toggle
            checked={notifications.enabled}
            label="Показывать уведомления"
            disabled={notifications.permission === 'unsupported'}
            onchange={(value) => void notifications.setEnabled(value)}
          />
        </div>
        {#if notifications.enabled && notifications.permission === 'denied'}
          <p class="hint warn">
            Разрешите уведомления в настройках системы или браузера
          </p>
        {:else if notifications.permission === 'unsupported'}
          <p class="hint">Уведомления недоступны в этом окружении</p>
        {/if}
        <p class="hint">Уведомления приходят, пока приложение запущено или вкладка открыта</p>
        <div class="row">
          <span class="label">Разрешение: {permissionLabel(notifications.permission)}</span>
          <button
            type="button"
            class="test-btn"
            disabled={!notifications.enabled}
            onclick={() => notifications.test()}
          >
            Проверить
          </button>
        </div>
        <div class="row">
          <span class="label" class:dim={!notifications.enabled}>Звук уведомлений</span>
          <Toggle
            checked={notifications.sound}
            label="Звук уведомлений"
            disabled={!notifications.enabled}
            onchange={(value) => notifications.setSound(value)}
          />
        </div>
      </div>
    </section>

    <section class="section">
      <h2 class="section-label">Аккаунт</h2>
      <div class="rows">
        <div class="row">
          <div class="text">
            <span class="label" title={auth.user?.display_name}>{auth.user?.display_name}</span>
            <span class="sub" title={auth.user?.email}>{auth.user?.email}</span>
          </div>
          <button type="button" class="logout" onclick={() => void auth.logout()}>
            Выйти из аккаунта
          </button>
        </div>
      </div>
    </section>

    <section class="section">
      <h2 class="section-label">Обновления</h2>
      <div class="rows">
        <div class="row">
          <span class="label">Версия</span>
          <span class="value num">{updates.version} · {updates.build}</span>
        </div>

        {#if isDesktop}
          <div class="row">
            <span class="label">Проверять обновления автоматически</span>
            <Toggle
              checked={updates.autoCheck}
              label="Проверять обновления автоматически"
              onchange={(value) => updates.setAutoCheck(value)}
            />
          </div>
          <div class="row">
            <span class="label">Обновления</span>
            <div class="update-side">
              <span
                class="update-status"
                class:error={updates.state === 'error' ||
                  (updates.state === 'ready' && updates.error !== null)}
              >
                {updateStatus}
              </span>
              {#if updates.state === 'available'}
                <button
                  type="button"
                  class="test-btn primary"
                  onclick={() => void updates.install()}
                >
                  Обновить
                </button>
              {:else if updates.state === 'ready'}
                <button
                  type="button"
                  class="test-btn primary"
                  onclick={() => void updates.relaunch()}
                >
                  Перезапустить
                </button>
              {:else if updates.state !== 'downloading'}
                <button
                  type="button"
                  class="test-btn"
                  disabled={updates.state === 'checking'}
                  onclick={() => void updates.check()}
                >
                  Проверить обновления
                </button>
              {/if}
            </div>
          </div>
          {#if updates.state === 'downloading'}
            <div
              class="progress"
              role="progressbar"
              aria-label="Скачивание обновления"
              aria-valuemin="0"
              aria-valuemax="100"
              aria-valuenow={updates.progress}
            >
              <span class="progress-fill" style:width="{updates.progress}%"></span>
            </div>
          {/if}
          {#if updates.state === 'available' && updates.notes}
            <p class="hint notes">{updates.notes}</p>
          {/if}
        {:else}
          <div class="row">
            <span class="label">Обновления</span>
            <span class="value">Обновления доступны в приложении</span>
          </div>
        {/if}
      </div>
    </section>

    <section class="section">
      <h2 class="section-label">О приложении</h2>
      <div class="rows">
        <button type="button" class="row version-row" tabindex="-1" onclick={onVersionClick}>
          <span class="label">Версия</span>
          <span class="value num">{__APP_VERSION__}</span>
        </button>
        <div class="row">
          <span class="label">Сборка</span>
          <span class="value num">{__APP_BUILD__}</span>
        </div>
        <div class="row">
          <span class="label">Соединение</span>
          <span class="value status">
            <span class="dot" aria-hidden="true"></span>
            Подключено
          </span>
        </div>
      </div>
    </section>
  </div>
</section>

<style>
  .page {
    flex: 1;
    min-width: 0;
    overflow-y: auto;
    background: var(--bg);
  }

  .column {
    max-width: 720px;
    margin: 0 auto;
    padding: 24px 32px 32px;
  }

  .page-head {
    margin-bottom: 20px;
  }

  .page-head h1 {
    margin: 0;
    font-size: 20px;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.3;
  }

  .page-head p {
    margin: 2px 0 0;
    color: var(--muted);
    font-size: 13px;
  }

  .section {
    padding: 16px 0 8px;
    border-top: 1px solid var(--border);
  }

  .section:first-of-type {
    border-top: 0;
    padding-top: 0;
  }

  .section-label {
    margin: 0 0 4px;
  }

  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    width: 100%;
    min-height: var(--row-settings);
    padding: 6px 0;
  }

  .version-row {
    color: var(--text);
    text-align: left;
    cursor: default;
  }

  .label {
    font-size: 14px;
    font-weight: 400;
    line-height: 1.3;
  }

  .text {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .sub {
    color: var(--muted);
    font-size: 13px;
    line-height: 1.3;
  }

  .hint {
    margin: 0 0 8px;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.4;
  }

  .hint.warn {
    color: var(--danger);
  }

  .test-btn {
    flex: none;
    height: 28px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }

  .test-btn:hover:not(:disabled) {
    background: var(--surface-2);
  }

  .test-btn:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .test-btn.primary {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--bg);
    font-weight: 500;
  }

  .test-btn.primary:hover:not(:disabled) {
    opacity: 0.88;
  }

  .update-side {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: flex-end;
    gap: 12px;
    min-width: 0;
  }

  .update-status {
    color: var(--muted);
    font-size: 13px;
    line-height: 1.3;
    text-align: right;
  }

  .update-status.error {
    color: var(--danger);
  }

  .progress {
    height: 4px;
    margin: 0 0 8px;
    overflow: hidden;
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .progress-fill {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width var(--t) var(--ease);
  }

  .notes {
    margin-top: 0;
    white-space: pre-line;
  }

  .logout {
    flex: none;
    color: var(--danger);
    font-size: 14px;
    font-weight: 500;
    transition: opacity var(--t) var(--ease);
  }

  .logout:hover {
    opacity: 0.75;
  }

  .label.dim {
    color: var(--muted);
  }

  .value {
    flex: none;
    color: var(--muted);
    font-size: 13px;
    text-align: right;
  }

  .segmented {
    display: inline-flex;
    flex: none;
    height: 32px;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .segment {
    height: 30px;
    padding: 0 10px;
    color: var(--muted);
    font-size: 13px;
    font-weight: 500;
    line-height: 1;
    transition:
      background-color var(--t) var(--ease),
      color var(--t) var(--ease);
  }

  .segment:hover {
    color: var(--text);
  }

  .segment.active {
    background: var(--accent);
    color: var(--bg);
  }

  .status {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .dot {
    width: 8px;
    height: 8px;
    border-radius: 999px;
    background: var(--success);
  }

  @media (max-width: 899px) {
    .column {
      padding: 20px;
    }
  }

  @media (max-width: 720px) {
    .column {
      padding: 16px 16px 24px;
    }

    .page-head {
      margin-bottom: 16px;
    }

    .row {
      flex-wrap: wrap;
      gap: 8px 12px;
      min-height: 44px;
      padding: 8px 0;
    }

    .row > .label {
      flex: 1 1 auto;
      min-width: 0;
      overflow-wrap: anywhere;
    }

    .row > .segmented {
      flex: 1 1 100%;
      width: 100%;
      height: auto;
    }

    .segment {
      flex: 1;
      height: auto;
      min-height: 44px;
      padding: 0 6px;
    }

    .text {
      flex: 1 1 100%;
    }

    .sub {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }

    .logout {
      min-height: 44px;
    }

    .update-side {
      flex: 1 1 100%;
      flex-wrap: wrap;
      justify-content: space-between;
    }

    .update-status {
      text-align: left;
    }

    .value {
      max-width: 100%;
      overflow-wrap: anywhere;
      text-align: left;
    }
  }
</style>
