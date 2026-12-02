<script lang="ts">
  let {
    checked = $bindable(false),
    label,
    disabled = false,
    onchange,
  }: {
    checked?: boolean;
    label: string;
    disabled?: boolean;
    /** Вызывается после переключения; для настроек с побочным эффектом. */
    onchange?: (checked: boolean) => void;
  } = $props();

  function toggle(): void {
    checked = !checked;
    onchange?.(checked);
  }
</script>

<button
  type="button"
  role="switch"
  class="toggle"
  class:on={checked}
  aria-checked={checked}
  aria-label={label}
  {disabled}
  onclick={toggle}
>
  <span class="knob" aria-hidden="true"></span>
</button>

<style>
  .toggle {
    position: relative;
    flex: none;
    width: 36px;
    height: 20px;
    border: 1px solid var(--border);
    border-radius: 999px;
    background: var(--surface-2);
    transition:
      background-color var(--t) var(--ease),
      border-color var(--t) var(--ease),
      opacity var(--t) var(--ease);
  }

  .toggle.on {
    border-color: var(--accent);
    background: var(--accent);
  }

  .toggle:disabled {
    opacity: 0.45;
  }

  .knob {
    position: absolute;
    top: 1px;
    left: 1px;
    width: 16px;
    height: 16px;
    border-radius: 999px;
    background: var(--muted);
    transition:
      transform var(--t) var(--ease),
      background-color var(--t) var(--ease);
  }

  .toggle.on .knob {
    background: var(--bg);
    transform: translateX(16px);
  }

  @media (max-width: 720px) {
    .toggle {
      width: 44px;
      height: 44px;
      border: 0;
      background: transparent;
    }

    .toggle::before {
      position: absolute;
      top: 12px;
      right: 4px;
      bottom: 12px;
      left: 4px;
      border: 1px solid var(--border);
      border-radius: 999px;
      background: var(--surface-2);
      content: '';
      transition:
        background-color var(--t) var(--ease),
        border-color var(--t) var(--ease);
    }

    .toggle.on::before {
      border-color: var(--accent);
      background: var(--accent);
    }

    .toggle.on {
      background: transparent;
    }

    .knob {
      top: 14px;
      left: 6px;
    }

    .toggle.on .knob {
      transform: translateX(16px);
    }
  }
</style>
