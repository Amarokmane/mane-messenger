<script lang="ts">
  /**
   * Тонкая полоса передачи, 2px. `value` — 0…1, `null` — размер ещё неизвестен
   * (неопределённая полоса). Лежит поверх превью или под карточкой.
   */
  let {
    value = null,
    label = 'Загрузка файла',
  }: { value?: number | null; label?: string } = $props();

  const percent = $derived(value == null ? null : Math.round(value * 100));
</script>

<span
  class="track"
  class:indeterminate={value == null}
  role="progressbar"
  aria-label={label}
  aria-valuemin={0}
  aria-valuemax={100}
  aria-valuenow={percent ?? undefined}
>
  <span class="fill" style:transform={value == null ? undefined : `scaleX(${value})`}></span>
</span>

<style>
  .track {
    position: relative;
    display: block;
    overflow: hidden;
    width: 100%;
    height: 2px;
    border-radius: 1px;
    background: color-mix(in srgb, var(--accent) 22%, transparent);
  }

  .fill {
    position: absolute;
    inset: 0;
    background: var(--accent);
    transform-origin: left center;
    transition: transform 120ms linear;
  }

  .indeterminate .fill {
    width: 30%;
    transform: none;
  }

  @media (prefers-reduced-motion: reduce) {
    .fill {
      transition: none;
    }
  }
</style>
