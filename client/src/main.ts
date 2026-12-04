import { mount } from 'svelte'
import './app.css'
import App from './App.svelte'
import { theme } from './lib/theme.svelte'

theme.init()

// В приложении нет браузерного меню: у сообщений и папок есть своё.
// В полях ввода оставляем нативное меню — иначе на Android не вставить текст.
function isEditable(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null
  return Boolean(element?.closest('input, textarea, [contenteditable="true"]'))
}

document.addEventListener(
  'contextmenu',
  (event) => {
    if (!isEditable(event.target)) event.preventDefault()
  },
  { capture: true },
)

const app = mount(App, {
  target: document.getElementById('app')!,
})

export default app
