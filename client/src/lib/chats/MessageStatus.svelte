<script lang="ts">
  import Icon from '../Icon.svelte';
  import type { IconName, MessageStatus } from '../types';

  let { status, reason = null }: { status: MessageStatus; reason?: string | null } = $props();

  const meta: Record<MessageStatus, { label: string; icon: IconName }> = {
    sending: { label: 'Отправляется', icon: 'clock' },
    sent: { label: 'Отправлено', icon: 'check' },
    delivered: { label: 'Доставлено', icon: 'check-check' },
    read: { label: 'Прочитано', icon: 'check-check' },
    failed: { label: 'Не доставлено', icon: 'alert' },
  };

  const REASONS: Record<string, string> = {
    recipient_deleted: 'Получатель удалён',
    recipient_disabled: 'Получатель отключён',
  };

  const info = $derived(meta[status]);
  const failedText = $derived(
    status === 'failed' && reason ? (REASONS[reason] ?? reason) : 'Не доставлено',
  );
</script>

<span
  class="status"
  class:muted={status !== 'read' && status !== 'failed'}
  class:accent={status === 'read'}
  class:danger={status === 'failed'}
  title={status === 'failed' ? `${info.label}: ${failedText}` : info.label}
  aria-label={status === 'failed' ? failedText : info.label}
  role="img"
>
  <Icon name={info.icon} size={14} />
  {#if status === 'failed'}<span class="failed-text">{failedText}</span>{/if}
</span>

<style>
  .status {
    display: inline-flex;
    flex: none;
    align-items: center;
    gap: 4px;
    font-size: 12px;
    font-weight: 500;
    line-height: 1;
  }

  .status.muted {
    color: var(--muted);
  }

  .status.accent {
    color: var(--accent);
  }

  .status.danger {
    color: var(--danger);
  }

  .failed-text {
    overflow: hidden;
    max-width: 180px;
    color: var(--danger);
    letter-spacing: 0;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
