import { hasTauriBridge } from './ipc';

/**
 * Видимость и фокус окна. `document.hasFocus()` в WebView2 остаётся `true`,
 * когда окно скрыто в трей, поэтому Tauri присылает отдельные события
 * `window:hidden` и `window:shown`.
 */
class FocusState {
  visible = $state(true);
  focused = $state(true);

  /** Окно открыто и в фокусе — уведомлять о сообщениях не нужно. */
  get active(): boolean {
    return this.visible && this.focused;
  }

  init(): void {
    if (typeof window === 'undefined') return;

    window.addEventListener('focus', () => {
      this.focused = true;
      this.visible = true;
    });
    window.addEventListener('blur', () => {
      this.focused = false;
    });
    document.addEventListener('visibilitychange', () => {
      this.visible = !document.hidden;
      if (document.hidden) this.focused = false;
    });

    if (!hasTauriBridge()) return;

    void import('@tauri-apps/api/event')
      .then(({ listen }) => {
        void listen('window:hidden', () => {
          this.visible = false;
          this.focused = false;
        });
        void listen('window:shown', () => {
          this.visible = true;
        });
      })
      .catch(() => {});

    void import('@tauri-apps/api/window')
      .then(({ getCurrentWindow }) => {
        const win = getCurrentWindow();
        void win
          .isFocused()
          .then((value) => {
            this.focused = value;
          })
          .catch(() => {});
        void win
          .onFocusChanged(({ payload }) => {
            this.focused = payload;
            if (payload) this.visible = true;
          })
          .catch(() => {});
      })
      .catch(() => {});
  }
}

export const focusState = new FocusState();
