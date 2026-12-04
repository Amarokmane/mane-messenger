<script lang="ts">
  import { onMount } from 'svelte';
  import type {
    PrivacyEffect,
    PrivacyException,
    PrivacyRuleName,
    PrivacyRuleValue,
    PrivacyView,
  } from '../api-types';
  import { chats } from '../chats.svelte';
  import { transport } from '../transport';

  const RULES: {
    id: PrivacyRuleName;
    label: string;
    hint: string;
    effect: PrivacyEffect;
  }[] = [
    {
      id: 'messages',
      label: 'Кто может писать первым',
      hint: 'Новые личные переписки. Уже начатые диалоги не блокируются.',
      effect: 'allow',
    },
    {
      id: 'groups',
      label: 'Кто может добавлять в группы',
      hint: 'Приглашения в новые и существующие группы.',
      effect: 'allow',
    },
    {
      id: 'presence',
      label: 'Кто видит онлайн и последнее посещение',
      hint: 'Статус «в сети» и время последнего визита.',
      effect: 'allow',
    },
    {
      id: 'invites',
      label: 'Кто может пользоваться моими приглашениями',
      hint: 'Принятие созданных вами invite-ссылок.',
      effect: 'allow',
    },
    {
      id: 'forward',
      label: 'Пересылка моих сообщений',
      hint: 'Запрет действует на ваши сообщения: получатель не сможет их переслать.',
      effect: 'deny',
    },
  ];

  const RULE_VALUES: { value: PrivacyRuleValue; label: string }[] = [
    { value: 'all', label: 'Все' },
    { value: 'contacts', label: 'Контакты' },
    { value: 'nobody', label: 'Никто' },
  ];

  const DEFAULT_RULES = {
    messages: 'all',
    groups: 'all',
    presence: 'all',
    invites: 'all',
    forward: 'all',
  } as const;

  interface Contact {
    id: string;
    name: string;
    username: string | null;
  }

  let view = $state<PrivacyView | null>(null);
  let loading = $state(true);
  let loadError = $state('');

  let savingRule = $state<PrivacyRuleName | null>(null);
  let ruleError = $state('');

  let busyException = $state<string | null>(null);
  let exceptionError = $state('');

  const addedSubject = $state<Record<PrivacyRuleName, string>>({
    messages: '',
    groups: '',
    presence: '',
    invites: '',
    forward: '',
  });
  const addedEffect = $state<Record<PrivacyRuleName, PrivacyEffect>>({
    messages: 'allow',
    groups: 'allow',
    presence: 'allow',
    invites: 'allow',
    forward: 'deny',
  });

  const rules = $derived(view?.rules ?? DEFAULT_RULES);

  const contacts = $derived.by(() => {
    const map = new Map<string, Contact>();
    for (const conversation of chats.conversations) {
      if (
        conversation.kind !== 'direct' ||
        !conversation.peerId ||
        conversation.saved ||
        conversation.peerDeleted
      ) {
        continue;
      }
      if (!map.has(conversation.peerId)) {
        map.set(conversation.peerId, {
          id: conversation.peerId,
          name: conversation.name,
          username: conversation.username,
        });
      }
    }
    return [...map.values()].sort((a, b) =>
      a.name.localeCompare(b.name, 'ru', { sensitivity: 'base' }),
    );
  });

  function errorText(error: unknown): string {
    if (error instanceof Error && error.message) return error.message;
    return 'Не удалось сохранить настройки';
  }

  function effectLabel(effect: PrivacyEffect): string {
    return effect === 'deny' ? 'запретить' : 'разрешить';
  }

  function contactName(exception: PrivacyException): string {
    return exception.display_name || exception.username || 'Контакт';
  }

  function contactOptions(rule: PrivacyRuleName): Contact[] {
    const used = new Set(
      (view?.exceptions ?? [])
        .filter((exception) => exception.rule === rule)
        .map((exception) => exception.subject_id),
    );
    return contacts.filter((contact) => !used.has(contact.id));
  }

  function exceptionsFor(rule: PrivacyRuleName): PrivacyException[] {
    return (view?.exceptions ?? []).filter((exception) => exception.rule === rule);
  }

  function sortExceptions(list: PrivacyException[]): PrivacyException[] {
    return [...list].sort((a, b) => {
      const byName = contactName(a).localeCompare(contactName(b), 'ru', {
        sensitivity: 'base',
      });
      return byName !== 0 ? byName : a.rule.localeCompare(b.rule);
    });
  }

  async function load(): Promise<void> {
    loading = true;
    loadError = '';
    try {
      view = await transport.getPrivacy();
    } catch (error) {
      loadError = errorText(error);
    } finally {
      loading = false;
    }
  }

  async function changeRule(rule: PrivacyRuleName, value: PrivacyRuleValue): Promise<void> {
    if (!view || view.rules[rule] === value || savingRule) return;

    const previous = view.rules[rule];
    view = { ...view, rules: { ...view.rules, [rule]: value } };
    savingRule = rule;
    ruleError = '';

    try {
      const updated = await transport.updatePrivacy({ [rule]: value });
      if (view) view = { ...view, rules: updated };
    } catch (error) {
      if (view) view = { ...view, rules: { ...view.rules, [rule]: previous } };
      ruleError = errorText(error);
    } finally {
      savingRule = null;
    }
  }

  async function addException(rule: PrivacyRuleName): Promise<void> {
    if (!view || busyException) return;

    const subjectId = addedSubject[rule];
    if (!subjectId) return;
    const effect = addedEffect[rule];
    const key = `${rule}:${subjectId}`;
    const previous = view.exceptions;

    const contact = contacts.find((item) => item.id === subjectId);
    const optimistic: PrivacyException = {
      subject_id: subjectId,
      display_name: contact?.name ?? '',
      username: contact?.username ?? null,
      rule,
      effect,
    };

    view = {
      ...view,
      exceptions: sortExceptions([
        ...previous.filter(
          (exception) => !(exception.subject_id === subjectId && exception.rule === rule),
        ),
        optimistic,
      ]),
    };
    busyException = key;
    exceptionError = '';

    try {
      const saved = await transport.setPrivacyException(subjectId, rule, effect);
      if (view) {
        view = {
          ...view,
          exceptions: sortExceptions([
            ...view.exceptions.filter(
              (exception) =>
                !(exception.subject_id === subjectId && exception.rule === rule),
            ),
            saved,
          ]),
        };
      }
      addedSubject[rule] = '';
    } catch (error) {
      if (view) view = { ...view, exceptions: previous };
      exceptionError = errorText(error);
    } finally {
      busyException = null;
    }
  }

  async function removeException(exception: PrivacyException): Promise<void> {
    if (!view || busyException) return;

    const key = `${exception.rule}:${exception.subject_id}`;
    const previous = view.exceptions;
    view = {
      ...view,
      exceptions: previous.filter(
        (item) =>
          !(item.subject_id === exception.subject_id && item.rule === exception.rule),
      ),
    };
    busyException = key;
    exceptionError = '';

    try {
      await transport.deletePrivacyException(exception.subject_id, exception.rule);
    } catch (error) {
      if (view) view = { ...view, exceptions: previous };
      exceptionError = errorText(error);
    } finally {
      busyException = null;
    }
  }

  onMount(() => {
    void load();
  });
</script>

<div class="privacy">
  <p class="note">
    По умолчанию ничего не ограничено: все могут писать, добавлять в группы, видеть
    статус и пересылать сообщения. Исключения для контакта важнее общего правила.
  </p>

  {#if loading}
    <p class="status">Загружаем настройки…</p>
  {:else if loadError}
    <div class="error" role="alert">
      <span>{loadError}</span>
      <button type="button" class="text-btn" onclick={() => void load()}>Повторить</button>
    </div>
  {:else}
    <div class="rules">
      {#each RULES as rule (rule.id)}
        <section class="rule-card" aria-labelledby={`privacy-${rule.id}`}>
          <div class="rule-head">
            <div class="rule-copy">
              <h3 id={`privacy-${rule.id}`}>{rule.label}</h3>
              <p>{rule.hint}</p>
            </div>
            <select
              class="select"
              aria-label={rule.label}
              value={rules[rule.id]}
              disabled={savingRule !== null}
              onchange={(event) =>
                void changeRule(rule.id, (event.currentTarget as HTMLSelectElement).value as PrivacyRuleValue)}
            >
              {#each RULE_VALUES as option (option.value)}
                <option value={option.value}>{option.label}</option>
              {/each}
            </select>
          </div>

          <div class="exceptions-block">
            <div class="exceptions-head">
              <span>Исключения</span>
              <span class="count">{exceptionsFor(rule.id).length}</span>
            </div>

            {#if exceptionsFor(rule.id).length > 0}
              <ul class="exception-list">
                {#each exceptionsFor(rule.id) as exception (exception.subject_id)}
                  <li class="exception">
                    <span class="who">
                      <span class="who-name">{contactName(exception)}</span>
                      {#if exception.username}
                        <span class="who-nick">@{exception.username}</span>
                      {/if}
                    </span>
                    <span class="effect" class:deny={exception.effect === 'deny'}>
                      {effectLabel(exception.effect)}
                    </span>
                    <button
                      type="button"
                      class="remove"
                      aria-label={`Удалить исключение для ${contactName(exception)}`}
                      disabled={busyException !== null}
                      onclick={() => void removeException(exception)}
                    >
                      Удалить
                    </button>
                  </li>
                {/each}
              </ul>
            {:else}
              <p class="empty">Исключений нет — действует общее правило.</p>
            {/if}

            <div class="add-row">
              <select
                class="select contact-select"
                aria-label={`Контакт для правила «${rule.label}»`}
                value={addedSubject[rule.id]}
                disabled={busyException !== null || contactOptions(rule.id).length === 0}
                onchange={(event) =>
                  (addedSubject[rule.id] = (event.currentTarget as HTMLSelectElement).value)}
              >
                <option value="">
                  {contactOptions(rule.id).length === 0
                    ? 'Нет контактов без исключения'
                    : 'Выберите контакт'}
                </option>
                {#each contactOptions(rule.id) as contact (contact.id)}
                  <option value={contact.id}>
                    {contact.name}{contact.username ? ` @${contact.username}` : ''}
                  </option>
                {/each}
              </select>

              <select
                class="select effect-select"
                aria-label={`Эффект исключения для правила «${rule.label}»`}
                value={addedEffect[rule.id]}
                disabled={busyException !== null}
                onchange={(event) =>
                  (addedEffect[rule.id] = (event.currentTarget as HTMLSelectElement)
                    .value as PrivacyEffect)}
              >
                <option value="allow">разрешить</option>
                <option value="deny">запретить</option>
              </select>

              <button
                type="button"
                class="add-btn"
                disabled={!addedSubject[rule.id] || busyException !== null}
                onclick={() => void addException(rule.id)}
              >
                Добавить
              </button>
            </div>
          </div>
        </section>
      {/each}
    </div>

    {#if savingRule}
      <p class="status" role="status">Сохраняем…</p>
    {:else}
      <p class="status subtle">Изменения сохраняются автоматически</p>
    {/if}

    {#if ruleError}
      <p class="error-text" role="alert">{ruleError}</p>
    {/if}
    {#if exceptionError}
      <p class="error-text" role="alert">{exceptionError}</p>
    {/if}
  {/if}
</div>

<style>
  .privacy {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .note {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
    line-height: 1.5;
  }

  .rules {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .rule-card {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px 14px;
    border: 1px solid color-mix(in srgb, var(--border) 85%, var(--surface));
    border-radius: var(--radius);
    background: color-mix(in srgb, var(--surface) 65%, transparent);
  }

  .rule-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 14px;
  }

  .rule-copy {
    min-width: 0;
  }

  .rule-copy h3 {
    margin: 0 0 2px;
    color: var(--text);
    font-size: 13px;
    font-weight: 600;
    line-height: 1.35;
  }

  .rule-copy p {
    margin: 0;
    color: var(--muted);
    font-size: 11px;
    line-height: 1.45;
  }

  .select {
    flex: none;
    height: 30px;
    padding: 0 26px 0 9px;
    border: 1px solid color-mix(in srgb, var(--border) 88%, var(--surface));
    border-radius: 8px;
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: 12px;
    line-height: 1;
    appearance: none;
    background-image: linear-gradient(45deg, transparent 50%, var(--muted) 50%),
      linear-gradient(135deg, var(--muted) 50%, transparent 50%);
    background-position:
      calc(100% - 14px) 12px,
      calc(100% - 9px) 12px;
    background-size: 5px 5px, 5px 5px;
    background-repeat: no-repeat;
    cursor: pointer;
  }

  .select:focus-visible,
  .add-btn:focus-visible,
  .remove:focus-visible,
  .text-btn:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .select:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .exceptions-block {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-top: 10px;
    border-top: 1px solid color-mix(in srgb, var(--border) 60%, transparent);
  }

  .exceptions-head {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--muted);
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
  }

  .count {
    min-width: 17px;
    padding: 1px 5px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--border) 60%, transparent);
    color: var(--text);
    font-size: 10px;
    text-align: center;
  }

  .exception-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .exception {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 30px;
    padding: 4px 8px;
    border-radius: 8px;
    background: color-mix(in srgb, var(--bg) 55%, transparent);
  }

  .who {
    display: flex;
    flex-direction: column;
    min-width: 0;
    margin-right: auto;
    line-height: 1.25;
  }

  .who-name {
    overflow: hidden;
    color: var(--text);
    font-size: 12px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .who-nick {
    overflow: hidden;
    color: var(--muted);
    font-size: 10px;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .effect {
    flex: none;
    padding: 2px 7px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent);
    font-size: 10px;
    font-weight: 600;
  }

  .effect.deny {
    background: color-mix(in srgb, var(--danger) 16%, transparent);
    color: var(--danger);
  }

  .remove {
    flex: none;
    padding: 3px 7px;
    border: 0;
    border-radius: 7px;
    background: none;
    color: var(--muted);
    font: inherit;
    font-size: 11px;
    cursor: pointer;
    transition: color var(--t) var(--ease);
  }

  .remove:hover:not(:disabled) {
    color: var(--text);
  }

  .remove:disabled,
  .add-btn:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .empty {
    margin: 0;
    color: var(--muted);
    font-size: 11px;
  }

  .add-row {
    display: flex;
    gap: 6px;
  }

  .contact-select {
    flex: 1 1 auto;
    min-width: 0;
  }

  .effect-select {
    flex: 0 0 auto;
  }

  .add-btn {
    flex: none;
    height: 30px;
    padding: 0 12px;
    border: 1px solid color-mix(in srgb, var(--border) 88%, var(--surface));
    border-radius: 8px;
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
    transition:
      border-color var(--t) var(--ease),
      background-color var(--t) var(--ease);
  }

  .add-btn:hover:not(:disabled) {
    border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
    background: color-mix(in srgb, var(--accent) 8%, var(--surface));
  }

  .status {
    margin: 0;
    color: var(--muted);
    font-size: 11px;
  }

  .status.subtle {
    opacity: 0.75;
  }

  .error,
  .error-text {
    margin: 0;
    color: var(--danger);
    font-size: 12px;
    line-height: 1.45;
  }

  .error {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .text-btn {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }

  @media (max-width: 520px) {
    .rule-head {
      flex-direction: column;
    }

    .rule-head .select {
      width: 100%;
    }

    .add-row {
      flex-wrap: wrap;
    }

    .contact-select {
      flex-basis: 100%;
    }
  }
</style>
