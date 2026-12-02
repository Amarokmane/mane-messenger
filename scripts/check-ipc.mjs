#!/usr/bin/env node
// Проверка соответствия IPC-вызовов UI и Tauri-команд Rust.
//
// Собирает invoke('<cmd>', { ... }) из client/src и #[tauri::command]
// из client/src-tauri/src, приводит параметры Rust к camelCase (как Tauri)
// и сравнивает ключи. Ошибки: неизвестная команда, лишний аргумент,
// отсутствующий обязательный аргумент.
//
// Код возврата: 1 при любом расхождении, 0 если всё совпало.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const UI_DIR = path.join(ROOT, 'client', 'src');
const RUST_DIR = path.join(ROOT, 'client', 'src-tauri', 'src');
const UI_EXTS = new Set(['.ts', '.tsx', '.js', '.jsx', '.mjs', '.svelte', '.vue']);
const INJECTED = /(?:^|::)(State|AppHandle|Window|WebviewWindow)\s*(?:<|$)/;

function walk(dir, exts) {
  const out = [];
  if (!fs.existsSync(dir)) return out;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === 'node_modules' || entry.name === 'target') continue;
      out.push(...walk(full, exts));
    } else if (exts.has(path.extname(entry.name))) {
      out.push(full);
    }
  }
  return out;
}

const rel = (file) => path.relative(ROOT, file).split(path.sep).join('/');
const lineAt = (text, index) => text.slice(0, index).split('\n').length;

/** Заменяет комментарии пробелами, сохраняя длину и переводы строк. */
function stripComments(text) {
  let out = '';
  let i = 0;
  const n = text.length;
  let quote = null;
  while (i < n) {
    const ch = text[i];
    const next = text[i + 1];
    if (quote) {
      out += ch;
      if (ch === '\\') {
        out += next ?? '';
        i += 2;
        continue;
      }
      if (ch === quote) quote = null;
      i += 1;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      quote = ch;
      out += ch;
      i += 1;
      continue;
    }
    if (ch === '/' && next === '/') {
      while (i < n && text[i] !== '\n') {
        out += ' ';
        i += 1;
      }
      continue;
    }
    if (ch === '/' && next === '*') {
      out += '  ';
      i += 2;
      while (i < n && !(text[i] === '*' && text[i + 1] === '/')) {
        out += text[i] === '\n' ? '\n' : ' ';
        i += 1;
      }
      if (i < n) {
        out += '  ';
        i += 2;
      }
      continue;
    }
    out += ch;
    i += 1;
  }
  return out;
}

/** Пропускает строковый литерал/шаблон, начиная с кавычки. Возвращает индекс после. */
function skipString(text, i) {
  const quote = text[i];
  i += 1;
  while (i < text.length) {
    if (text[i] === '\\') {
      i += 2;
      continue;
    }
    if (text[i] === quote) return i + 1;
    i += 1;
  }
  return i;
}

/** Находит индекс закрывающей скобки, парной к открывающей в start. */
function matchParen(text, start, open = '(', close = ')', singleQuote = true) {
  let depth = 0;
  let i = start;
  while (i < text.length) {
    const ch = text[i];
    if (ch === '"' || ch === '`' || (singleQuote && ch === "'")) {
      i = skipString(text, i);
      continue;
    }
    if (ch === open) depth += 1;
    else if (ch === close) {
      depth -= 1;
      if (depth === 0) return i;
    }
    i += 1;
  }
  return -1;
}

/** Находит индекс '>' парного к '<' в start, с учётом вложенности. */
function matchAngle(text, start) {
  let depth = 0;
  let i = start;
  while (i < text.length) {
    const ch = text[i];
    if (ch === '"' || ch === "'" || ch === '`') {
      i = skipString(text, i);
      continue;
    }
    if (ch === '<') depth += 1;
    else if (ch === '>' && text[i - 1] !== '=') {
      depth -= 1;
      if (depth === 0) return i;
    }
    i += 1;
  }
  return -1;
}

/** Режет строку по запятым верхнего уровня (учитывая скобки и строки). */
function splitTopLevel(text, sep = ',', singleQuote = true) {
  const parts = [];
  let depth = 0;
  let start = 0;
  let i = 0;
  while (i < text.length) {
    const ch = text[i];
    if (ch === '"' || ch === '`' || (singleQuote && ch === "'")) {
      i = skipString(text, i);
      continue;
    }
    if (ch === '(' || ch === '[' || ch === '{' || ch === '<') depth += 1;
    else if (ch === ')' || ch === ']' || ch === '}' || ch === '>') {
      if (ch !== '>' || text[i - 1] !== '=') depth -= 1;
    } else if (ch === sep && depth === 0) {
      parts.push(text.slice(start, i));
      start = i + 1;
    }
    i += 1;
  }
  parts.push(text.slice(start));
  return parts;
}

/** Ключи объектного литерала. Возвращает { keys, dynamic }. */
function objectKeys(expr) {
  const keys = [];
  let dynamic = false;
  const trimmed = expr.trim();
  if (!trimmed.startsWith('{')) return { keys, dynamic: true };
  const end = matchParen(trimmed, 0, '{', '}');
  if (end < 0) return { keys, dynamic: true };
  const body = trimmed.slice(1, end);
  for (const raw of splitTopLevel(body)) {
    const entry = raw.trim();
    if (!entry) continue;
    if (entry.startsWith('...')) {
      dynamic = true;
      continue;
    }
    const colon = splitTopLevel(entry, ':')[0];
    let key = colon.trim();
    if (key === entry.trim()) key = entry.trim(); // shorthand { email }
    if (/^['"][^'"]+['"]$/.test(key)) key = key.slice(1, -1);
    if (!/^[A-Za-z_$][\w$]*$/.test(key)) {
      dynamic = true;
      continue;
    }
    keys.push(key);
  }
  return { keys, dynamic };
}

function collectInvokes() {
  const calls = [];
  for (const file of walk(UI_DIR, UI_EXTS)) {
    const raw = fs.readFileSync(file, 'utf8');
    const text = stripComments(raw);
    const re = /\binvoke\b/g;
    let m;
    while ((m = re.exec(text))) {
      const before = m.index > 0 ? text[m.index - 1] : '';
      if (/[\w$.]/.test(before)) continue; // объявление или api.invoke
      let i = m.index + 'invoke'.length;
      while (i < text.length && /\s/.test(text[i])) i += 1;
      if (text[i] === '<') {
        const gt = matchAngle(text, i);
        if (gt < 0) continue;
        i = gt + 1;
        while (i < text.length && /\s/.test(text[i])) i += 1;
      }
      if (text[i] !== '(') continue;
      const close = matchParen(text, i);
      if (close < 0) continue;
      const inner = text.slice(i + 1, close);
      const args = splitTopLevel(inner);
      const first = (args[0] ?? '').trim();
      const literal = /^(['"])([\w:-]+)\1$/.exec(first);
      if (!literal) continue; // динамическое имя команды — не проверяем
      let keys = [];
      let dynamic = false;
      if (args.length > 1) {
        const parsed = objectKeys(args.slice(1).join(','));
        keys = parsed.keys;
        dynamic = parsed.dynamic;
      }
      calls.push({
        command: literal[2],
        keys,
        dynamic,
        file,
        line: lineAt(text, m.index),
      });
    }
  }
  return calls;
}

function collectCommands() {
  const commands = new Map();
  for (const file of walk(RUST_DIR, new Set(['.rs']))) {
    const text = fs.readFileSync(file, 'utf8');
    const re = /#\[tauri::command[^\]]*\][\s\S]*?\bfn\s+([A-Za-z0-9_]+)\s*\(/g;
    let m;
    while ((m = re.exec(text))) {
      const name = m[1];
      const open = text.indexOf('(', m.index + m[0].length - 1);
      const close = matchParen(text, open, '(', ')', false);
      if (close < 0) continue;
      const paramsText = text.slice(open + 1, close);
      const params = [];
      for (const raw of splitTopLevel(paramsText, ',', false)) {
        const param = raw.trim();
        if (!param) continue;
        const pm = /^(?:mut\s+)?([A-Za-z0-9_]+)\s*:\s*([\s\S]+)$/.exec(param);
        if (!pm) continue;
        const [, rustName, type] = pm;
        if (INJECTED.test(type.trim())) continue;
        params.push({
          rustName,
          name: rustName.replace(/_([a-z0-9])/g, (_, c) => c.toUpperCase()),
          optional: /^(?:std::option::)?Option\s*</.test(type.trim()),
        });
      }
      commands.set(name, { name, params, file, line: lineAt(text, m.index) });
    }
  }
  return commands;
}

function levenshtein(a, b) {
  const prev = Array.from({ length: b.length + 1 }, (_, i) => i);
  for (let i = 1; i <= a.length; i += 1) {
    let diag = prev[0];
    prev[0] = i;
    for (let j = 1; j <= b.length; j += 1) {
      const tmp = prev[j];
      prev[j] = Math.min(prev[j] + 1, prev[j - 1] + 1, diag + (a[i - 1] === b[j - 1] ? 0 : 1));
      diag = tmp;
    }
  }
  return prev[b.length];
}

function suggest(name, commands) {
  const tokens = name.split('_').filter(Boolean);
  const df = new Map();
  const cmdTokens = new Map();
  for (const candidate of commands.keys()) {
    const set = new Set(candidate.split('_').filter(Boolean));
    cmdTokens.set(candidate, set);
    for (const token of set) df.set(token, (df.get(token) ?? 0) + 1);
  }
  let best = null;
  let bestScore = 0;
  for (const [candidate, set] of cmdTokens) {
    if (candidate === name) continue;
    let score = 0;
    for (const token of tokens) if (set.has(token)) score += token.length / (df.get(token) ?? 1);
    if (score > bestScore) {
      best = candidate;
      bestScore = score;
    }
  }
  if (best) return best;

  let bestDistance = Infinity;
  for (const candidate of commands.keys()) {
    const distance = levenshtein(name, candidate);
    if (distance < bestDistance) {
      bestDistance = distance;
      best = candidate;
    }
  }
  return best && bestDistance <= Math.max(3, Math.floor(name.length / 2)) ? best : null;
}

function pad(value, width) {
  return value + ' '.repeat(Math.max(0, width - value.length));
}

function main() {
  const calls = collectInvokes();
  const commands = collectCommands();
  const problems = [];

  for (const call of calls) {
    const location = `${rel(call.file)}:${call.line}`;
    const command = commands.get(call.command);
    if (!command) {
      const hint = suggest(call.command, commands);
      problems.push({
        type: 'UNKNOWN',
        command: call.command,
        location,
        detail: hint ? `нет такой команды; возможно, имелось в виду '${hint}'` : 'нет такой команды',
      });
      continue;
    }
    if (call.dynamic) continue;
    const valid = new Set(command.params.map((p) => p.name));
    for (const key of call.keys) {
      if (!valid.has(key)) {
        problems.push({
          type: 'EXTRA',
          command: call.command,
          location,
          detail: `лишний аргумент '${key}' (команда ждёт: ${[...valid].join(', ') || '—'})`,
        });
      }
    }
    for (const param of command.params) {
      if (!param.optional && !call.keys.includes(param.name)) {
        problems.push({
          type: 'MISSING',
          command: call.command,
          location,
          detail: `нет обязательного аргумента '${param.name}' (Rust: ${param.rustName})`,
        });
      }
    }
  }

  console.log(`IPC: ${calls.length} вызовов invoke, ${commands.size} Tauri-команд, ${problems.length} проблем`);
  if (problems.length === 0) {
    console.log('OK: все вызовы совпадают с сигнатурами.');
    return 0;
  }

  const rows = problems.map((p) => [p.type, p.command, p.location, p.detail]);
  const header = ['ПРОБЛЕМА', 'КОМАНДА', 'МЕСТО', 'ДЕТАЛИ'];
  const widths = header.map((h, i) => Math.max(h.length, ...rows.map((r) => r[i].length)));
  const line = (cols) => cols.map((c, i) => pad(c, widths[i])).join('  ').trimEnd();
  console.log('');
  console.log(line(header));
  console.log(widths.map((w) => '-'.repeat(w)).join('  '));
  for (const row of rows) console.log(line(row));
  console.log('');
  console.log(`Найдено расхождений: ${problems.length}`);
  return 1;
}

process.exitCode = main();
