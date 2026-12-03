<script lang="ts">
  import { onMount } from 'svelte';
  import Toggle from '../Toggle.svelte';
  import { push } from '../push.svelte';

  let notice = $state<string | null>(null);
  let testing = $state(false);

  onMount(() => {
    void push.load();
  });

  const notConfigured = $derived(push.loaded && push.config !== null && !push.config.enabled);
  const warning = $derived(push.state === 'error' || push.state === 'blocked' || push.error !== null);

  async function toggle(value: boolean): Promise<void> {
    notice = null;
    if (value) await push.enable();
    else await push.disable();
  }

  async function sendTest(): Promise<void> {
    if (testing) return;
    testing = true;
    notice = null;

    const ok = await push.test();
    if (ok) notice = 'Уведомление отправлено';
    testing = false;
  }
</script>

<div class="rows">
  <div class="row">
    <span class="label">Push на этом устройстве</span>
    <Toggle
      checked={push.state === 'on'}
      label="Push на этом устройстве"
      disabled={!push.supported ||
        push.busy ||
        push.state === 'subscribing' ||
        push.state === 'blocked' ||
        notConfigured}
      onchange={(value) => void toggle(value)}
    />
  </div>

  <p class="hint" class:warn={warning}>{push.statusText}</p>

  {#if push.state === 'on'}
    <div class="row">
      <span class="label">Проверка</span>
      <button type="button" class="test-btn" disabled={testing} onclick={() => void sendTest()}>
        {testing ? 'Отправляем…' : 'Проверить уведомление'}
      </button>
    </div>
  {/if}

  {#if notice}
    <p class="hint">{notice}</p>
  {/if}

  <p class="hint">Работает при закрытой вкладке и в установленном приложении</p>
</div>

<style>
  .rows {
    display: flex;
    flex-direction: column;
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

  .label {
    font-size: 14px;
    font-weight: 400;
    line-height: 1.3;
  }

  .hint {
    margin: 0 0 8px;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.4;
  }

  .hint:last-child {
    margin-bottom: 0;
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
</style>
