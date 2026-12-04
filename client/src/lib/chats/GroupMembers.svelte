<script lang="ts">
  import { auth } from '../auth.svelte';
  import { prepareAvatar } from '../avatar-image';
  import { chats } from '../chats.svelte';
  import { toAppError } from '../ipc';
  import Avatar from '../Avatar.svelte';
  import Icon from '../Icon.svelte';
  import InviteDialog from '../profile/InviteDialog.svelte';
  import type { Conversation, GroupMember, GroupRole } from '../types';
  import { onDestroy } from 'svelte';

  let { conversation }: { conversation: Conversation } = $props();

  let addOpen = $state(false);
  let addQuery = $state('');
  let busyId = $state<string | null>(null);
  let error = $state('');
  let renameOpen = $state(false);
  let renameTitle = $state('');
  let renameBusy = $state(false);
  let inviteOpen = $state(false);

  let avatarInput = $state<HTMLInputElement | null>(null);
  let avatarPreview = $state<string | null>(null);
  let avatarBytes = $state<Uint8Array | null>(null);
  let avatarType = $state('');
  let avatarBusy = $state(false);
  let avatarPreparing = $state(false);
  let avatarError = $state('');

  const ROLE_LABEL: Record<GroupRole, string> = {
    owner: 'Владелец',
    admin: 'Админ',
    member: 'Участник',
  };

  function initialsOf(name: string): string {
    return name
      .trim()
      .split(/\s+/)
      .slice(0, 2)
      .map((part) => Array.from(part)[0]?.toUpperCase() ?? '')
      .join('');
  }

  const myId = $derived(auth.user?.id ?? '');
  const canManage = $derived(conversation.role === 'owner' || conversation.role === 'admin');

  /** Кандидаты на добавление: известные собеседники, которых ещё нет в группе. */
  const candidates = $derived.by(() => {
    const taken = new Set(chats.members.map((member) => member.id));
    taken.add(myId);
    const seen = new Set<string>();
    const items: Conversation[] = [];

    for (const item of chats.conversations) {
      if (item.kind !== 'direct' || !item.peerId) continue;
      if (taken.has(item.peerId) || seen.has(item.peerId)) continue;
      seen.add(item.peerId);
      items.push(item);
    }

    const query = addQuery.trim().toLowerCase();
    const filtered = query
      ? items.filter(
          (item) =>
            item.name.toLowerCase().includes(query) ||
            (item.username ?? '').toLowerCase().includes(query),
        )
      : items;

    return filtered.sort((a, b) => a.name.localeCompare(b.name, 'ru'));
  });

  function canRemove(member: GroupMember): boolean {
    if (member.id === myId) return false;
    if (conversation.role === 'owner') return member.role !== 'owner';
    if (conversation.role === 'admin') return member.role === 'member';
    return false;
  }

  async function add(userId: string): Promise<void> {
    if (busyId) return;
    busyId = userId;
    error = '';

    try {
      await chats.addMember(userId);
      if (candidates.length === 0) addOpen = false;
    } catch (err) {
      error = toAppError(err).message;
    } finally {
      busyId = null;
    }
  }

  async function remove(member: GroupMember): Promise<void> {
    if (busyId) return;
    busyId = member.id;
    error = '';

    try {
      await chats.removeMember(member.id);
    } catch (err) {
      error = toAppError(err).message;
    } finally {
      busyId = null;
    }
  }

  async function leave(): Promise<void> {
    if (busyId) return;
    busyId = myId;
    error = '';

    try {
      await chats.leaveGroup();
    } catch (err) {
      const failure = toAppError(err);
      error =
        failure.code === 'owner_cannot_leave'
          ? 'Владелец не может выйти из группы, пока в ней есть другие участники.'
          : failure.message;
    } finally {
      busyId = null;
    }
  }

  function startRename(): void {
    renameTitle = conversation.title ?? conversation.name;
    renameOpen = true;
    error = '';
  }

  async function rename(): Promise<void> {
    const title = renameTitle.trim();
    if (!renameBusy && title.length >= 1 && title.length <= 64) {
      renameBusy = true;
      error = '';

      try {
        await chats.renameGroup(title);
        renameOpen = false;
      } catch (err) {
        error = toAppError(err).message;
      } finally {
        renameBusy = false;
      }
    }
  }

  function pickAvatar(): void {
    if (avatarBusy || avatarPreparing) return;
    avatarError = '';
    avatarInput?.click();
  }

  function clearAvatarPreview(): void {
    if (avatarPreview) URL.revokeObjectURL(avatarPreview);
    avatarPreview = null;
    avatarBytes = null;
    avatarType = '';
  }

  async function onAvatarChange(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0] ?? null;
    input.value = '';
    if (!file || avatarPreparing) return;

    avatarError = '';
    avatarPreparing = true;

    try {
      const prepared = await prepareAvatar(file);
      if ('error' in prepared) {
        avatarError = prepared.error;
        return;
      }

      clearAvatarPreview();
      avatarBytes = new Uint8Array(await prepared.blob.arrayBuffer());
      avatarType = prepared.type;
      avatarPreview = URL.createObjectURL(prepared.blob);
    } finally {
      avatarPreparing = false;
    }
  }

  async function saveAvatar(): Promise<void> {
    if (!avatarBytes || !avatarType || avatarBusy) return;

    avatarBusy = true;
    avatarError = '';

    try {
      await chats.setGroupAvatar(avatarBytes, avatarType);
      clearAvatarPreview();
    } catch (err) {
      avatarError = toAppError(err).message;
    } finally {
      avatarBusy = false;
    }
  }

  async function removeAvatar(): Promise<void> {
    if (avatarBusy) return;

    avatarBusy = true;
    avatarError = '';

    try {
      await chats.removeGroupAvatar();
      clearAvatarPreview();
    } catch (err) {
      avatarError = toAppError(err).message;
    } finally {
      avatarBusy = false;
    }
  }

  onDestroy(clearAvatarPreview);
</script>

<aside class="group-panel" aria-label="Участники группы">
  <div class="panel-head">
    <span class="section-label">Участники</span>
    <button
      type="button"
      class="panel-close"
      title="Закрыть"
      aria-label="Закрыть панель участников"
      onclick={() => chats.closeMembers()}
    >
      <Icon name="close" size={16} />
    </button>
  </div>

  <div class="avatar-block">
    <Avatar initials={conversation.initials} size={64} src={avatarPreview ?? conversation.avatarUrl} />
    {#if canManage}
      <div class="avatar-actions">
        {#if avatarPreview}
          <button type="button" class="mini" disabled={avatarBusy} onclick={() => void saveAvatar()}>
            Сохранить
          </button>
          <button
            type="button"
            class="mini"
            disabled={avatarBusy}
            onclick={clearAvatarPreview}
          >
            Отмена
          </button>
        {:else}
          <button
            type="button"
            class="mini"
            disabled={avatarBusy || avatarPreparing}
            onclick={pickAvatar}
          >
            Сменить
          </button>
          {#if conversation.avatarUrl}
            <button
              type="button"
              class="mini danger"
              disabled={avatarBusy}
              onclick={() => void removeAvatar()}
            >
              Удалить
            </button>
          {/if}
        {/if}
        <input
          bind:this={avatarInput}
          class="file-input"
          type="file"
          accept="image/png,image/jpeg,image/webp"
          aria-hidden="true"
          tabindex="-1"
          onchange={(event) => void onAvatarChange(event)}
        />
      </div>
      {#if avatarPreparing}
        <span class="avatar-note">Готовим изображение…</span>
      {/if}
      {#if avatarError}
        <p class="panel-error">{avatarError}</p>
      {/if}
    {/if}
  </div>

  <div class="group-title">
    <h2>{conversation.name}</h2>
    <span class="members-count num">
      {conversation.membersCount}
      {conversation.membersCount === 1 ? 'участник' : 'участников'}
    </span>
    {#if canManage}
      {#if renameOpen}
        <form
          class="rename"
          onsubmit={(event) => {
            event.preventDefault();
            void rename();
          }}
        >
          <input
            bind:value={renameTitle}
            maxlength="64"
            aria-label="Новое название группы"
          />
          <button type="submit" class="mini" disabled={renameBusy}>OK</button>
          <button
            type="button"
            class="mini"
            disabled={renameBusy}
            onclick={() => (renameOpen = false)}
          >
            Отмена
          </button>
        </form>
      {:else}
        <button type="button" class="link-btn" onclick={startRename}>
          Переименовать
        </button>
      {/if}
    {/if}
  </div>

  <div class="mute-block">
    <button
      type="button"
      class="action"
      aria-pressed={conversation.muted}
      onclick={() => void chats.toggleMute(conversation.id)}
    >
      {conversation.muted ? 'Включить звук' : 'Без звука'}
    </button>
  </div>

  {#if error}
    <p class="panel-error" role="alert">{error}</p>
  {/if}

  {#if canManage}
    <div class="add-block">
      <button
        type="button"
        class="action"
        aria-expanded={addOpen}
        onclick={() => {
          addOpen = !addOpen;
          addQuery = '';
        }}
      >
        <Icon name="plus" size={14} />
        Добавить участника
      </button>

      <button type="button" class="action" onclick={() => (inviteOpen = true)}>
        <Icon name="plus" size={14} />
        Пригласить в группу
      </button>

      {#if addOpen}
        <input
          bind:value={addQuery}
          class="search"
          placeholder="Поиск по известным контактам"
          aria-label="Поиск участника"
        />
        {#if candidates.length === 0}
          <p class="hint">Нет известных контактов, которых ещё нет в группе.</p>
        {:else}
          <ul class="candidates">
            {#each candidates as item (item.id)}
              <li>
                <button
                  type="button"
                  class="candidate"
                  disabled={busyId !== null}
                  onclick={() => void add(item.peerId ?? '')}
                >
                  <Avatar initials={item.initials} size={26} src={item.avatarUrl} />
                  <span class="candidate-name">{item.name}</span>
                  <Icon name="plus" size={14} />
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      {/if}
    </div>
  {/if}

  {#if chats.membersLoading && chats.members.length === 0}
    <p class="hint">Загрузка…</p>
  {:else}
    <ul class="members scroll-area">
      {#each chats.members as member (member.id)}
        <li class="member">
          <Avatar initials={initialsOf(member.name)} size={30} src={member.avatarUrl} />
          <span class="member-who">
            <span class="member-name">
              {member.name}
              {#if member.id === myId}<span class="you">вы</span>{/if}
            </span>
            <span class="member-role">{ROLE_LABEL[member.role]}</span>
          </span>
          {#if canRemove(member)}
            <button
              type="button"
              class="remove"
              title="Удалить из группы"
              aria-label="Удалить {member.name} из группы"
              disabled={busyId !== null}
              onclick={() => void remove(member)}
            >
              <Icon name="close" size={14} />
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}

  <div class="panel-actions">
    <button
      type="button"
      class="action danger"
      disabled={busyId !== null}
      onclick={() => void leave()}
    >
      Выйти из группы
    </button>
  </div>
</aside>

{#if inviteOpen}
  <InviteDialog
    conversationId={conversation.id}
    heading="Пригласить в группу"
    onclose={() => (inviteOpen = false)}
  />
{/if}

<style>
  .group-panel {
    position: absolute;
    top: 0;
    right: 0;
    bottom: 0;
    z-index: 30;
    display: flex;
    flex-direction: column;
    width: 320px;
    max-width: 100%;
    padding: 16px 20px 20px;
    border-left: 1px solid var(--border);
    background: color-mix(in srgb, var(--surface) 92%, transparent);
    -webkit-backdrop-filter: blur(16px) saturate(1.15);
    backdrop-filter: blur(16px) saturate(1.15);
    box-shadow: var(--shadow-float);
    overflow-y: auto;
  }

  .panel-head {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
  }

  .section-label {
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
    letter-spacing: 0.02em;
  }

  .panel-close {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--muted);
    transition: color var(--t) var(--ease);
  }

  .panel-close:hover {
    color: var(--text);
  }

  .avatar-block {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px 14px;
    padding: 16px 0 4px;
  }

  .avatar-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .avatar-note {
    flex-basis: 100%;
    color: var(--muted);
    font-size: 12px;
  }

  .file-input {
    display: none;
  }

  .group-title {
    display: flex;
    flex: none;
    flex-direction: column;
    gap: 4px;
    padding: 16px 0 12px;
    border-bottom: 1px solid var(--border);
  }

  .group-title h2 {
    margin: 0;
    font-size: 19px;
    font-weight: 600;
    letter-spacing: -0.01em;
    line-height: 1.3;
    overflow-wrap: anywhere;
  }

  .mute-block {
    display: flex;
    flex: none;
    padding: 10px 0;
    border-bottom: 1px solid var(--border);
  }

  .members-count {
    color: var(--muted);
    font-size: 12px;
  }

  .link-btn {
    align-self: flex-start;
    margin-top: 2px;
    color: var(--accent);
    font-size: 12px;
  }

  .rename {
    display: flex;
    gap: 6px;
    margin-top: 4px;
  }

  .rename input {
    flex: 1;
    min-width: 0;
    height: 30px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 13px;
  }

  .mini {
    height: 30px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 12px;
  }

  .mini.danger {
    color: var(--danger);
  }

  .panel-error {
    margin: 10px 0 0;
    color: var(--danger);
    font-size: 12px;
    line-height: 1.45;
  }

  .add-block {
    display: flex;
    flex: none;
    flex-direction: column;
    gap: 8px;
    padding: 12px 0;
    border-bottom: 1px solid var(--border);
  }

  .action {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    height: 32px;
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
    transition: border-color var(--t) var(--ease);
  }

  .action:hover:not(:disabled) {
    border-color: var(--muted);
  }

  .action.danger {
    border-color: color-mix(in srgb, var(--danger) 45%, transparent);
    color: var(--danger);
  }

  .action:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .search {
    height: 32px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
    color: var(--text);
    font-size: 13px;
  }

  .candidates {
    display: flex;
    flex-direction: column;
    max-height: 180px;
    margin: 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
  }

  .candidate {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    height: 40px;
    padding: 0 6px;
    border-radius: 8px;
    color: var(--text);
    text-align: left;
  }

  .candidate:hover:not(:disabled) {
    background: color-mix(in srgb, var(--text) 6%, var(--surface));
  }

  .candidate-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    font-size: 13px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .hint {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.45;
  }

  .members {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-height: 0;
    margin: 0;
    padding: 10px 0;
    overflow-y: auto;
    list-style: none;
  }

  .member {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 46px;
    padding: 4px 4px;
  }

  .member-who {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
  }

  .member-name {
    display: flex;
    align-items: center;
    gap: 6px;
    overflow: hidden;
    font-size: 13px;
    font-weight: 500;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .you {
    padding: 0 5px;
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--muted);
    font-size: 10px;
    font-weight: 500;
  }

  .member-role {
    color: var(--muted);
    font-size: 11px;
  }

  .remove {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 26px;
    height: 26px;
    border-radius: var(--radius);
    color: var(--muted);
  }

  .remove:hover:not(:disabled) {
    background: color-mix(in srgb, var(--danger) 12%, transparent);
    color: var(--danger);
  }

  .panel-actions {
    display: flex;
    flex: none;
    flex-direction: column;
    gap: 8px;
    padding-top: 12px;
    border-top: 1px solid var(--border);
  }

  @supports not ((backdrop-filter: blur(1px)) or (-webkit-backdrop-filter: blur(1px))) {
    .group-panel {
      background: var(--surface);
    }
  }
</style>
