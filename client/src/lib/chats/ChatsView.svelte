<script lang="ts">
  import { chats } from '../chats.svelte';
  import { layout } from '../layout.svelte';
  import ChatList from './ChatList.svelte';
  import ChatView from './ChatView.svelte';
  import DeleteDialog from './DeleteDialog.svelte';
  import SearchPanel from './SearchPanel.svelte';

  function onKeydown(event: KeyboardEvent): void {
    if ((event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey) {
      if (event.key.toLowerCase() === 'k') {
        event.preventDefault();
        chats.openSearch();
      }
    }
  }
</script>

<svelte:window onkeydown={onKeydown} />

<div class="chats">
  {#if layout.isMobile}
    {#if chats.mobileOpen}
      <div class="chat-pane">
        <ChatView />
      </div>
    {:else}
      <ChatList />
    {/if}
  {:else}
    <div class="chat-pane">
      <ChatView />
    </div>
  {/if}
</div>

{#if chats.searchOpen}
  <SearchPanel />
{/if}

<DeleteDialog />

<style>
  .chats {
    display: flex;
    flex: 1;
    min-width: 0;
    min-height: 0;
  }

  .chat-pane {
    display: flex;
    flex: 1;
    min-width: 0;
    min-height: 0;
  }
</style>
