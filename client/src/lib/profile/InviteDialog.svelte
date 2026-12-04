<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from '../Icon.svelte';
  import { errorText, toAppError } from '../ipc';
  import { transport } from '../transport';
  import type { AppErrorBody, CreatedInvite } from '../types';

  let {
    onclose,
    conversationId = null,
    heading = 'Пригласить друга',
  }: {
    onclose: () => void;
    /** Группа: ссылка многоразовая. `null` — личное одноразовое приглашение. */
    conversationId?: string | null;
    heading?: string;
  } = $props();

  const isGroup = $derived(conversationId !== null);

  let dialog = $state<HTMLDivElement | null>(null);
  let invite = $state<CreatedInvite | null>(null);
  let loading = $state(true);
  let error = $state<AppErrorBody | null>(null);
  let copied = $state(false);
  let copiedTimer: number | null = null;

  const canShare = $derived(
    typeof navigator !== 'undefined' && typeof navigator.share === 'function',
  );

  const expiresText = $derived.by(() => {
    if (!invite) return '';
    const date = new Date(invite.expires_at);
    if (Number.isNaN(date.getTime())) return 'Ссылка действует 7 дней.';
    return `Ссылка действует до ${date.toLocaleDateString('ru-RU', {
      day: 'numeric',
      month: 'long',
    })}.`;
  });

  /** Лимит приходит как `validation_failed` с текстом про invite. */
  const shownError = $derived(
    error
      ? error.code === 'validation_failed' && /invite/i.test(error.message)
        ? 'Достигнут лимит активных приглашений (10). Дождитесь, пока старые истекут.'
        : errorText(error)
      : '',
  );

  async function load(): Promise<void> {
    loading = true;
    error = null;

    try {
      invite = conversationId
        ? await transport.createGroupInvite(conversationId)
        : await transport.createInvite();
    } catch (caught) {
      error = toAppError(caught);
    } finally {
      loading = false;
    }
  }

  async function copy(): Promise<void> {
    if (!invite) return;

    try {
      await navigator.clipboard.writeText(invite.url);
      copied = true;
      if (copiedTimer !== null) window.clearTimeout(copiedTimer);
      copiedTimer = window.setTimeout(() => {
        copied = false;
        copiedTimer = null;
      }, 2000);
    } catch {
      error = { code: 'internal', message: 'Не удалось скопировать ссылку', request_id: null };
    }
  }

  async function share(): Promise<void> {
    if (!invite || !canShare) return;

    try {
      await navigator.share({
        title: 'Mane Messenger',
        text: isGroup
          ? 'Присоединяйтесь к группе в Mane Messenger'
          : 'Присоединяйтесь к Mane Messenger',
        url: invite.url,
      });
    } catch {
      // Отмена системного диалога — не ошибка.
    }
  }

  onMount(() => {
    void load();

    const node = dialog;
    if (!node) return;

    const root: HTMLElement = node;
    const previous =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const close = () => onclose();

    function onKeydown(event: KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        close();
        return;
      }

      if (event.key !== 'Tab') return;
      const items = Array.from(
        root.querySelectorAll<HTMLElement>(
          'button:not([disabled]), input, [href], [tabindex]:not([tabindex="-1"])',
        ),
      );
      if (items.length === 0) {
        event.preventDefault();
        return;
      }

      const first = items[0];
      const last = items[items.length - 1];
      const active = document.activeElement;

      if (event.shiftKey && (active === first || !root.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && (active === last || !root.contains(active))) {
        event.preventDefault();
        first.focus();
      }
    }

    document.addEventListener('keydown', onKeydown, true);
    window.setTimeout(() => {
      root.querySelector<HTMLElement>('button:not([disabled])')?.focus();
    }, 0);

    return () => {
      document.removeEventListener('keydown', onKeydown, true);
      if (copiedTimer !== null) window.clearTimeout(copiedTimer);
      previous?.focus();
    };
  });
</script>

<div class="overlay">
  <div
    bind:this={dialog}
    class="dialog"
    role="dialog"
    aria-modal="true"
    aria-labelledby="invite-title"
  >
    <h2 id="invite-title">{heading}</h2>
    <p class="dialog-text">
      {isGroup
        ? 'Ссылка действует 7 дней. Вступить может любой, у кого она есть.'
        : 'Ссылка действует 7 дней и срабатывает один раз.'}
    </p>

    {#if loading}
      <div class="link-skeleton" aria-hidden="true"></div>
    {:else if invite}
      <div class="link-row">
        <input class="link-input" type="text" readonly value={invite.url} aria-label="Ссылка" />
        <button type="button" class="action" onclick={() => void copy()}>
          <Icon name="copy" size={14} />
          {copied ? 'Скопировано' : 'Скопировать'}
        </button>
      </div>

      {#if expiresText}
        <p class="dialog-expiry num">{expiresText}</p>
      {/if}

      {#if canShare}
        <button type="button" class="action wide" onclick={() => void share()}>
          Поделиться
        </button>
      {/if}
    {:else}
      <button type="button" class="action" onclick={() => void load()}>Повторить</button>
    {/if}

    {#if shownError}
      <p class="dialog-error" role="alert">{shownError}</p>
    {/if}

    <div class="dialog-actions">
      <button type="button" class="action" onclick={onclose}>Закрыть</button>
    </div>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 200;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: color-mix(in srgb, var(--bg) 66%, transparent);
    -webkit-backdrop-filter: blur(6px);
    backdrop-filter: blur(6px);
  }

  .dialog {
    display: flex;
    flex-direction: column;
    width: 420px;
    max-width: 100%;
    padding: 20px;
    border: 1px solid var(--border);
    border-radius: var(--radius-panel);
    background: var(--surface);
    box-shadow: var(--shadow-float);
  }

  h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }

  .dialog-text {
    margin: 6px 0 0;
    color: var(--muted);
    font-size: 12px;
  }

  .dialog-expiry {
    margin: 6px 0 0;
    color: var(--muted);
    font-size: 11px;
  }

  .link-row {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 14px;
  }

  .link-input {
    flex: 1;
    min-width: 0;
    height: 34px;
    padding: 0 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-family: var(--mono);
    font-size: 12px;
  }

  .link-skeleton {
    height: 34px;
    margin-top: 14px;
    border-radius: var(--radius);
    background: var(--surface-2);
  }

  .action {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    gap: 6px;
    height: 34px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 12px;
    font-weight: 500;
    transition: border-color var(--t) var(--ease);
  }

  .action:hover:not(:disabled) {
    border-color: var(--muted);
  }

  .action.wide {
    margin-top: 8px;
  }

  .dialog-error {
    margin: 10px 0 0;
    color: var(--danger);
    font-size: 12px;
  }

  .dialog-actions {
    display: flex;
    justify-content: flex-end;
    margin-top: 16px;
  }
</style>
