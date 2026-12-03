<script lang="ts">
  import { auth } from '../auth.svelte';
  import Login from '../auth/Login.svelte';
  import Register from '../auth/Register.svelte';
  import ResetPassword from '../auth/ResetPassword.svelte';
  import { layout } from '../layout.svelte';
  import { route, type AdminSection } from '../route.svelte';
  import AdminAudit from './AdminAudit.svelte';
  import AdminFiles from './AdminFiles.svelte';
  import AdminIcon, { type AdminIconName } from './AdminIcon.svelte';
  import AdminSessions from './AdminSessions.svelte';
  import AdminStats from './AdminStats.svelte';
  import AdminUsers from './AdminUsers.svelte';
  import './admin.css';

  interface SectionMeta {
    title: string;
    sub: string;
    icon: AdminIconName;
  }

  const sections: { id: AdminSection; label: string }[] = [
    { id: 'users', label: 'Пользователи' },
    { id: 'sessions', label: 'Сессии' },
    { id: 'files', label: 'Файлы' },
    { id: 'stats', label: 'Статистика' },
    { id: 'audit', label: 'Журнал' },
  ];

  const meta: Record<AdminSection, SectionMeta> = {
    users: { title: 'Пользователи', sub: 'Аккаунты и доступ', icon: 'users' },
    sessions: { title: 'Сессии', sub: 'Активные входы', icon: 'sessions' },
    files: { title: 'Файлы', sub: 'Блобы и незавершённые загрузки', icon: 'files' },
    stats: { title: 'Статистика', sub: 'Состояние сервера', icon: 'stats' },
    audit: { title: 'Журнал', sub: 'Действия администраторов', icon: 'audit' },
  };

  const section = $derived(route.adminSection);
  const current = $derived(meta[section]);
  const isAdmin = $derived(auth.state === 'authenticated' && auth.user?.role === 'admin');

  function go(next: AdminSection): void {
    route.navigate(`/admin/${next}`);
  }

  function goChats(): void {
    layout.setTab('chats');
    route.navigate('/');
  }
</script>

{#if auth.state === 'checking'}
  <div class="admin-centered" aria-label="Проверка сессии">
    <div class="admin-skeleton" style:width="320px">
      <div class="admin-skeleton-row" style:height="18px" style:width="140px"></div>
      <div class="admin-skeleton-row" style:height="14px" style:width="220px"></div>
    </div>
  </div>
{:else if auth.state === 'guest'}
  {#if auth.view === 'login'}
    <Login />
  {:else if auth.view === 'register'}
    <Register />
  {:else}
    <ResetPassword />
  {/if}
{:else if !isAdmin}
  <div class="admin-centered">
    <div class="admin-centered-inner">
      <h1 class="admin-title">Нет доступа</h1>
      <p class="admin-state-text">Раздел доступен только администратору.</p>
      <button type="button" class="admin-btn" onclick={goChats}>
        <AdminIcon name="chat" size={16} />
        Вернуться в чаты
      </button>
    </div>
  </div>
{:else}
  <div class="admin-shell">
    {#if !layout.isMobile}
      <nav class="admin-rail" aria-label="Разделы админ-панели">
        {#each sections as item (item.id)}
          <button
            type="button"
            class="admin-rail-item"
            class:active={section === item.id}
            aria-current={section === item.id ? 'page' : undefined}
            onclick={() => go(item.id)}
          >
            <span class="bar" aria-hidden="true"></span>
            <AdminIcon name={meta[item.id].icon} size={20} />
            <span class="label">{item.label}</span>
          </button>
        {/each}
      </nav>
    {/if}

    <div class="admin-body">
      <header class="admin-head">
        <div class="admin-head-text">
          <h1 class="admin-title">{current.title}</h1>
          <p class="admin-sub">{current.sub}</p>
        </div>
        <div class="admin-head-actions">
          <button type="button" class="admin-btn-ghost" onclick={goChats}>
            <AdminIcon name="chat" size={16} />
            В чаты
          </button>
        </div>
      </header>

      <main class="admin-content scroll-area">
        {#if section === 'users'}
          <AdminUsers />
        {:else if section === 'sessions'}
          <AdminSessions />
        {:else if section === 'files'}
          <AdminFiles />
        {:else if section === 'stats'}
          <AdminStats />
        {:else}
          <AdminAudit />
        {/if}
      </main>
    </div>

    {#if layout.isMobile}
      <nav class="admin-bottom-nav" aria-label="Разделы админ-панели">
        {#each sections as item (item.id)}
          <button
            type="button"
            class="admin-bottom-tab"
            class:active={section === item.id}
            aria-current={section === item.id ? 'page' : undefined}
            onclick={() => go(item.id)}
          >
            <AdminIcon name={meta[item.id].icon} size={22} />
            <span class="admin-bottom-label">{item.label}</span>
          </button>
        {/each}
      </nav>
    {/if}
  </div>
{/if}
