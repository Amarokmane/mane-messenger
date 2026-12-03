<script lang="ts">
  let {
    count,
    canCopy,
    onforward,
    oncopy,
    oncancel,
  }: {
    count: number;
    canCopy: boolean;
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
      disabled={count === 0}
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
    border-bottom: 1px solid var(--border);
    background: var(--surface-2);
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
    height: 30px;
    padding: 0 10px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface);
    color: var(--text);
    font-size: 12px;
    font-weight: 500;
    transition: border-color var(--t) var(--ease);
  }

  .action:hover:not(:disabled) {
    border-color: var(--muted);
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
</style>
