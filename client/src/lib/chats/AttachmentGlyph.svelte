<script lang="ts">
  import type { AttachmentGlyphName } from '../types';

  /**
   * Иконки вложений — inline SVG, штрих 1.5, как у Icon.svelte.
   * Держим локально: набор общий для карточки, пузыря и просмотрщика.
   */
  let { name, size = 20 }: { name: AttachmentGlyphName; size?: number } = $props();
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  stroke="currentColor"
  stroke-width="1.5"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
  focusable="false"
>
  {#if name === 'paperclip'}
    <path
      d="m21.44 11.05-8.49 8.49a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18.86 8.3l-8.49 8.49a2 2 0 0 1-2.83-2.83l8.49-8.48"
    />
  {:else if name === 'file'}
    <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
    <path d="M14 2v6h6" />
  {:else if name === 'image'}
    <rect x="3" y="3" width="18" height="18" rx="2" />
    <circle cx="9" cy="9" r="1.5" />
    <path d="m21 15-4.5-4.5L7 21" />
  {:else if name === 'video'}
    <path d="m22 8-6 4 6 4V8Z" />
    <rect x="2" y="6" width="14" height="12" rx="2" />
  {:else if name === 'download'}
    <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
    <path d="m7 10 5 5 5-5" />
    <path d="M12 15V3" />
  {:else if name === 'open'}
    <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
    <path d="M15 3h6v6" />
    <path d="M10 14 21 3" />
  {:else if name === 'play'}
    <path d="m10 8 6 4-6 4V8Z" />
  {/if}
</svg>
