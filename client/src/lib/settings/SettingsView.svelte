<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import Toggle from '../Toggle.svelte';
  import { auth } from '../auth.svelte';
  import { connection } from '../connection.svelte';
  import { hasTauriBridge } from '../ipc';
  import { layout } from '../layout.svelte';
  import { notifications } from '../notifications.svelte';
  import { updates } from '../updates.svelte';
  import AppearanceSettings from '../appearance/AppearanceSettings.svelte';
  import PushSettings from '../notifications/PushSettings.svelte';
  import PrivacySettings from './PrivacySettings.svelte';

  /** Автозапуск существует только в десктопном приложении. */
  const isDesktop = hasTauriBridge();
  const isAndroid =
    typeof navigator !== 'undefined' && /Android/i.test(navigator.userAgent);

  /** Секции аккордеона: одновременно раскрыта максимум одна. */
  type SectionId =
    | 'appearance'
    | 'notifications'
    | 'account'
    | 'privacy'
    | 'updates'
    | 'about';

  const SECTION_KEY = 'mane.settings.section';
  const SECTION_IDS: readonly SectionId[] = [
    'appearance',
    'notifications',
    'account',
    'privacy',
    'updates',
    'about',
  ];

  function isSectionId(value: unknown): value is SectionId {
    return typeof value === 'string' && (SECTION_IDS as readonly string[]).includes(value);
  }

  /** По умолчанию все секции свёрнуты; валидный сохранённый раздел раскрываем. */
  function readSection(): SectionId | null {
    try {
      const value = localStorage.getItem(SECTION_KEY);
      return isSectionId(value) ? value : null;
    } catch {
      return null;
    }
  }

  let openSection = $state<SectionId | null>(readSection());

  function toggleSection(id: SectionId): void {
    openSection = openSection === id ? null : id;
    try {
      if (openSection) localStorage.setItem(SECTION_KEY, openSection);
      else localStorage.removeItem(SECTION_KEY);
    } catch {
      // localStorage может быть недоступен — аккордеон продолжает работать.
    }
  }

  const updateStatus = $derived(
    updates.state === 'checking'
      ? 'Проверяем…'
      : updates.state === 'current'
        ? 'У вас последняя версия'
        : updates.state === 'available'
          ? `Доступна ${updates.availableVersion ?? ''}`
          : updates.state === 'downloading'
            ? updates.progress >= 100
              ? updates.android
                ? 'Запускаем установщик…'
                : 'Устанавливаем… приложение перезапустится само'
              : `Скачиваем ${updates.progress}%`
            : updates.state === 'ready'
              ? updates.android
                ? 'Установщик открыт. Если установка отменена — нажмите «Установить».'
                : updates.error
                  ? `Ошибка перезапуска: ${updates.error}. Нажмите «Перезапустить».`
                  : 'Установлено — перезапускаем приложение…'
              : updates.state === 'error'
                ? `Ошибка: ${updates.error ?? 'неизвестно'}`
                : 'Не проверялось',
  );

  const connectionStatus = $derived(
    connection.connecting
      ? 'Синхронизация…'
      : connection.state === 'offline'
        ? 'Нет соединения'
        : connection.state === 'reconnecting'
          ? 'Переподключение…'
          : 'Подключено',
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
    if (isDesktop && !isAndroid) void loadAutostart();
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
      <h2 class="section-head">
        <button
          type="button"
          class="section-label section-toggle"
          aria-expanded={openSection === 'appearance'}
          aria-controls="settings-appearance"
          onclick={() => toggleSection('appearance')}
        >
          <span>Внешний вид</span>
          <svg class="chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M4 6l4 4 4-4" />
          </svg>
        </button>
      </h2>
      <div
        id="settings-appearance"
        class="section-body"
        hidden={openSection !== 'appearance'}
      >
        <AppearanceSettings />
      </div>
    </section>

    <section class="section">
      <h2 class="section-head">
        <button
          type="button"
          class="section-label section-toggle"
          aria-expanded={openSection === 'notifications'}
          aria-controls="settings-notifications"
          onclick={() => toggleSection('notifications')}
        >
          <span>Уведомления</span>
          <svg class="chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M4 6l4 4 4-4" />
          </svg>
        </button>
      </h2>
      <div
        id="settings-notifications"
        class="section-body"
        hidden={openSection !== 'notifications'}
      >
        {#if isDesktop}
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
            <p class="hint">
              Уведомления показывает система — звук и баннеры настраиваются в
              параметрах {isAndroid ? 'Android' : 'Windows'}
            </p>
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
        {:else}
          <PushSettings />
        {/if}
      </div>
    </section>

    <section class="section">
      <h2 class="section-head">
        <button
          type="button"
          class="section-label section-toggle"
          aria-expanded={openSection === 'account'}
          aria-controls="settings-account"
          onclick={() => toggleSection('account')}
        >
          <span>Аккаунт</span>
          <svg class="chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M4 6l4 4 4-4" />
          </svg>
        </button>
      </h2>
      <div id="settings-account" class="section-body" hidden={openSection !== 'account'}>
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
      </div>
    </section>

    <section class="section">
      <h2 class="section-head">
        <button
          type="button"
          class="section-label section-toggle"
          aria-expanded={openSection === 'privacy'}
          aria-controls="settings-privacy"
          onclick={() => toggleSection('privacy')}
        >
          <span>Конфиденциальность</span>
          <svg class="chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M4 6l4 4 4-4" />
          </svg>
        </button>
      </h2>
      <div id="settings-privacy" class="section-body" hidden={openSection !== 'privacy'}>
        <PrivacySettings />
      </div>
    </section>

    <section class="section">
      <h2 class="section-head">
        <button
          type="button"
          class="section-label section-toggle"
          aria-expanded={openSection === 'updates'}
          aria-controls="settings-updates"
          onclick={() => toggleSection('updates')}
        >
          <span>Обновления</span>
          <svg class="chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M4 6l4 4 4-4" />
          </svg>
        </button>
      </h2>
      <div id="settings-updates" class="section-body" hidden={openSection !== 'updates'}>
        <div class="rows">
          {#if isDesktop}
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
                    onclick={() =>
                      void (updates.android ? updates.install() : updates.relaunch())}
                  >
                    {updates.android ? 'Установить' : 'Перезапустить'}
                  </button>
                {:else if updates.canInstall}
                  <button
                    type="button"
                    class="test-btn primary"
                    onclick={() => void updates.install()}
                  >
                    Повторить установку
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
            {#if updates.android}
              <div class="row">
                <span class="label">Бета-канал</span>
                <div class="update-side">
                  <Toggle
                    checked={updates.channel === 'beta'}
                    label="Бета-канал"
                    onchange={(value) => {
                      updates.setChannel(value ? 'beta' : 'stable');
                      void updates.check();
                    }}
                  />
                </div>
              </div>
              <p class="hint">Prerelease-сборки GitHub. Автоустановки нет.</p>
            {/if}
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
      </div>
    </section>

    <section class="section">
      <h2 class="section-head">
        <button
          type="button"
          class="section-label section-toggle"
          aria-expanded={openSection === 'about'}
          aria-controls="settings-about"
          onclick={() => toggleSection('about')}
        >
          <span>О приложении</span>
          <svg class="chevron" viewBox="0 0 16 16" aria-hidden="true">
            <path d="M4 6l4 4 4-4" />
          </svg>
        </button>
      </h2>
      <div id="settings-about" class="section-body" hidden={openSection !== 'about'}>
        <div class="rows">
          {#if isDesktop && !isAndroid}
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
          {/if}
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
              <span
                class="dot"
                class:warn={connection.warning}
                class:offline={connection.state === 'offline'}
                aria-hidden="true"
              ></span>
              {connectionStatus}
            </span>
          </div>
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
    padding: 16px 18px;
    border: 1px solid color-mix(in srgb, var(--border) 80%, var(--surface));
    border-radius: var(--radius-card);
    background: var(--surface);
  }

  .section + .section {
    margin-top: 10px;
  }

  .section-label {
    margin: 0;
  }

  .section-head {
    margin: 0;
  }

  .section-toggle {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    width: 100%;
    padding: 2px 0;
    border: 0;
    border-radius: var(--radius);
    background: none;
    color: var(--muted);
    font: inherit;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    line-height: 1.2;
    text-align: left;
    text-transform: uppercase;
    cursor: pointer;
    transition: color var(--t) var(--ease);
  }

  .section-toggle:hover {
    color: var(--text);
  }

  .section-toggle:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 3px;
  }

  .chevron {
    flex: none;
    width: 14px;
    height: 14px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.6;
    stroke-linecap: round;
    stroke-linejoin: round;
    transition: transform var(--t) var(--ease);
  }

  .section-toggle[aria-expanded='true'] .chevron {
    transform: rotate(180deg);
  }

  .section-body {
    margin-top: 12px;
    padding-top: 12px;
    border-top: 1px solid
      color-mix(in srgb, var(--border) 80%, var(--surface));
  }

  .section-body[hidden] {
    display: none;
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

  .dot.warn {
    background: var(--warning);
  }

  .dot.offline {
    background: var(--danger);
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
