<script lang="ts">
  import { chats } from '../chats.svelte';
  import { layout } from '../layout.svelte';
  import ChatList from './ChatList.svelte';
  import ChatView from './ChatView.svelte';
  import DeleteDialog from './DeleteDialog.svelte';
</script>

<div class="chats">
  {#if layout.compact}
    {#if chats.mobileOpen}
      <ChatView />
    {:else}
      <ChatList />
    {/if}
  {:else}
    <ChatList />
    <ChatView />
  {/if}
</div>

<DeleteDialog />

<style>
  .chats {
    display: flex;
    flex: 1;
    min-width: 0;
    min-height: 0;
  }
</style>
