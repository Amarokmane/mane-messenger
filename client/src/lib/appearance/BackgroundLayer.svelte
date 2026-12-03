<script lang="ts">
  import { appearance } from '../appearance.svelte';

  const background = $derived(appearance.background);
  const url = $derived(appearance.backgroundUrl);
  const visible = $derived(background.kind !== 'none' && url !== null);
</script>

{#if visible}
  <div class="layer" aria-hidden="true">
    <div
      class="image"
      class:fit-cover={background.fit === 'cover'}
      class:fit-contain={background.fit === 'contain'}
      class:fit-tile={background.fit === 'tile'}
      style:background-image={url ? `url("${url}")` : undefined}
      style:filter={`blur(${background.blur}px)`}
      style:opacity={background.opacity / 100}
    ></div>
    <div class="dim" style:opacity={background.dim / 100}></div>
  </div>
{/if}

<style>
  .layer {
    position: fixed;
    inset: 0;
    z-index: -1;
    overflow: hidden;
    pointer-events: none;
  }

  .image {
    position: absolute;
    background-position: center;
    background-repeat: no-repeat;
    transform: translateZ(0);
  }

  /* Запас по краям, чтобы размытие не открывало пустую рамку. */
  .fit-cover {
    inset: -32px;
    background-size: cover;
  }

  .fit-contain {
    inset: 0;
    background-size: contain;
  }

  .fit-tile {
    inset: 0;
    background-size: auto;
    background-repeat: repeat;
  }

  .dim {
    position: absolute;
    inset: 0;
    background: #000;
  }
</style>
