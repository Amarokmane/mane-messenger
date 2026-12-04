<script lang="ts">
  let {
    count,
    canCopy,
    canForward,
    onforward,
    oncopy,
    oncancel,
  }: {
    count: number;
    canCopy: boolean;
    /** M28: все выбранные сообщения разрешено пересылать. */
    canForward: boolean;
    onforward: () => void;
    oncopy: () => void;
    oncancel: () => void;
  } = $props();
</script>

<div class="bar" role="toolbar" aria-label="Выделенные сообщения">
  <span class="count">Выделено {count}</span>
  <div class="actions">
    <button
      type="button"
      class="action"
      disabled={count === 0 || !canForward}
      title={canForward ? undefined : 'Автор запретил пересылку этих сообщений'}
      onclick={onforward}
    >
      Переслать
    </button>
    <button type="button" class="action" disabled={!canCopy} onclick={oncopy}>
      Копировать
    </button>
    <button type="button" class="action ghost" onclick={oncancel}>Отмена</button>
  </div>
</div>

<style>
  .bar {
    display: flex;
    flex: none;
    align-items: center;
    gap: 12px;
    min-height: 44px;
    padding: 6px 16px;
    border-bottom: 1px solid color-mix(in srgb, var(--border) 80%, transparent);
    background: color-mix(in srgb, var(--accent) 9%, var(--surface));
    -webkit-backdrop-filter: blur(12px);
    backdrop-filter: blur(12px);
  }

  .count {
    font-size: 13px;
    font-weight: 600;
    color: var(--text);
    line-height: 1.2;
  }

  .actions {
    display: flex;
    gap: 6px;
    margin-left: auto;
  }

  .action {
    height: 32px;
    padding: 0 12px;
    border: 1px solid color-mix(in srgb, var(--border) 82%, var(--surface));
    border-radius: 9px;
    background: var(--surface);
    color: var(--text);
    font-size: 12px;
    font-weight: 500;
    transition:
      border-color var(--t) var(--ease),
      background-color var(--t) var(--ease);
  }

  @media (hover: hover) {
    .action:hover:not(:disabled) {
      border-color: color-mix(in srgb, var(--accent) 40%, var(--border));
    }
  }

  .action:disabled {
    color: var(--muted);
    opacity: 0.55;
  }

  .action.ghost {
    border-color: transparent;
    background: transparent;
    color: var(--muted);
  }

  @media (pointer: coarse) {
    .action {
      height: 40px;
    }
  }
</style>
