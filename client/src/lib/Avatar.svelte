<script lang="ts">
  let {
    initials,
    size = 36,
    muted = false,
    src = null,
  }: { initials: string; size?: number; muted?: boolean; src?: string | null } = $props();

  const font = $derived(size >= 64 ? 24 : size >= 36 ? 14 : 11);
</script>

<span
  class="avatar"
  class:muted
  style:width="{size}px"
  style:height="{size}px"
  style:font-size="{font}px"
  aria-hidden="true"
>
  {#if src}
    <img class="photo" {src} alt="" />
  {:else}
    {initials}
  {/if}
</span>

<style>
  .avatar {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    overflow: hidden;
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--muted);
    font-weight: 600;
    letter-spacing: 0;
    line-height: 1;
    user-select: none;
  }

  .avatar.muted {
    color: color-mix(in srgb, var(--muted) 72%, transparent);
  }

  .photo {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
</style>
