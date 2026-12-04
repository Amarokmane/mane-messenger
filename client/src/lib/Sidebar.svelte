<script lang="ts">
  import ChatList from './chats/ChatList.svelte';
  import RailNav from './RailNav.svelte';
  import { layout } from './layout.svelte';
</script>

<div
  class="sidebar"
  class:collapsed={layout.sidebarCollapsed}
  class:narrow={layout.narrow}
>
  <RailNav vertical={layout.sidebarCollapsed} />
  <ChatList />
</div>

<style>
  .sidebar {
    display: flex;
    flex: none;
    flex-direction: column;
    width: var(--list);
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    border-right: 1px solid var(--border);
    background: var(--surface);
    transition: width 180ms var(--ease);
  }

  .sidebar.narrow {
    width: var(--list-narrow);
  }

  .sidebar.collapsed,
  .sidebar.narrow.collapsed {
    width: var(--rail);
  }

  @media (prefers-reduced-motion: reduce) {
    .sidebar {
      transition: none;
    }
  }
</style>
