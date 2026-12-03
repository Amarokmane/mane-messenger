/* Web Push для веб-клиента. Без кэша и без перехвата fetch. */

self.addEventListener('push', (event) => {
  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
      // Вкладка открыта и видима — уведомление покажет сама страница.
      if (windows.some((client) => client.visibilityState === 'visible')) return;

      let payload = {};
      try {
        payload = event.data ? event.data.json() : {};
      } catch {
        payload = { body: event.data ? event.data.text() : '' };
      }

      const conversationId = typeof payload.conversation_id === 'string' ? payload.conversation_id : '';
      const messageId = typeof payload.message_id === 'string' ? payload.message_id : '';
      const title = typeof payload.title === 'string' && payload.title ? payload.title : 'Mane Messenger';
      const body = typeof payload.body === 'string' ? payload.body : '';
      const tag = typeof payload.tag === 'string' && payload.tag ? payload.tag : conversationId || 'mm-message';

      await self.registration.showNotification(title, {
        body,
        icon: '/favicon.png',
        badge: '/favicon.png',
        tag,
        data: {
          conversationId,
          messageId,
          url: conversationId ? `/?chat=${encodeURIComponent(conversationId)}` : '/',
        },
        renotify: true,
      });
    })(),
  );
});

self.addEventListener('notificationclick', (event) => {
  event.notification.close();

  const data = event.notification.data || {};
  const conversationId = typeof data.conversationId === 'string' ? data.conversationId : '';
  const url = new URL(
    typeof data.url === 'string' && data.url ? data.url : '/',
    self.registration.scope,
  ).href;

  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
      const target = windows.find((client) => typeof client.focus === 'function');

      if (target) {
        await target.focus();
        if (conversationId) {
          target.postMessage({ type: 'mm:open-chat', conversationId });
        }
        return;
      }

      if (self.clients.openWindow) {
        await self.clients.openWindow(url);
      }
    })(),
  );
});
