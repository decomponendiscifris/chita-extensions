// The Chita SDK for AssemblyScript: what the host gives an extension (log, ask, the
// result) and what it needs from one (alloc, where a call's argument goes).

@external("chita", "log") declare function hostLog(ptr: usize, len: usize): void;
@external("chita", "ask") declare function hostAsk(ptr: usize, len: usize): i32;
@external("chita", "take") declare function hostTake(ptr: usize, cap: i32): i32;
@external("chita", "result") declare function hostResult(ptr: usize, len: usize): void;

// The manifest's translations, which `chita ext build` writes into strings.ts each time.
import { STRINGS } from "./strings";

function send(text: string, f: (ptr: usize, len: usize) => void): void {
  const bytes = String.UTF8.encode(text);
  f(changetype<usize>(bytes), bytes.byteLength);
}

/** Logs a line (Settings › Extensions shows the last ones). */
export function log(text: string): void { send(text, hostLog); }

/** Gives a call's result back to Chita. */
export function result(text: string): void { send(text, hostResult); }

/** Asks Chita for something, as JSON ({"ReadFile":{"path":…}}, {"ListFolder":{"path":…}},
 *  {"RunTool":{"tool":…,"args":[…]}}, {"Connect":{"url":…,"reason":…}} to a site of the
 *  manifest's "network"); the answer as JSON ({"File":…}, {"Folder":…}, {"Tool":…},
 *  {"Response":{"status":…,"text":…}} or {"Refused":{"reason":…}}). */
export function ask(json: string): string {
  const bytes = String.UTF8.encode(json);
  const len = hostAsk(changetype<usize>(bytes), bytes.byteLength);
  if (len < 0) return "{\"Refused\":{\"reason\":\"no answer\"}}";
  const out = new ArrayBuffer(len);
  hostTake(changetype<usize>(out), len);
  return String.UTF8.decode(out);
}

let argument: ArrayBuffer = new ArrayBuffer(0);

/** Where the host puts a call's argument. */
export function alloc(len: i32): usize {
  argument = new ArrayBuffer(len);
  return changetype<usize>(argument);
}

/** The argument of a call, as text. Keeps the language it names for `tr`. */
export function text(ptr: usize, len: usize): string {
  const argument = String.UTF8.decodeUnsafe(ptr, len);
  language = "";
  const key = argument.indexOf("\"language\":");
  if (key >= 0) {
    at = key + 11;
    skip(argument);
    if (argument.charCodeAt(at) == 34) language = readString(argument);
  }
  return argument;
}

// MARK: Text in the user's language

// An extension writes its text in English and keeps the translations in its manifest
// ("strings": language → English → translation); Chita says in each call's argument which
// language it shows, and `tr` gives the translation for it ("pt" for "pt-BR" when there's
// no "pt-BR"), or the English.

let language = "";
let table: Map<string, Map<string, string>> | null = null;

/** The language of the call being answered ("it", "pt-BR"; empty: English). */
export function callLanguage(): string { return language; }

/** `english` in the user's language. */
export function tr(english: string): string {
  if (language.length == 0) return english;
  let t = table;
  if (t == null) {
    t = load(STRINGS);
    table = t;
  }
  if (t.has(language)) {
    const own = t.get(language);
    if (own.has(english)) return own.get(english);
  }
  const dash = language.indexOf("-");
  if (dash > 0) {
    const base = language.substring(0, dash);
    if (t.has(base)) {
      const shared = t.get(base);
      if (shared.has(english)) return shared.get(english);
    }
  }
  return english;
}

/** `tr`, then each {name} filled from `values` (name, value, name, value…):
 *  trWith("{count} files", ["count", n.toString()]). */
export function trWith(english: string, values: string[]): string {
  return fill(tr(english), values);
}

/** `tr` for English said differently depending on what it's about ("Open" for a list of
 *  issues and of pull requests): its key in "strings" is "context|english"
 *  (trIn("issues", "Open")), shown as `english` where there's no translation. */
export function trIn(context: string, english: string): string {
  const key = context + "|" + english;
  const found = tr(key);
  return found == key ? english : found;
}

/** `trIn`, then each {name} filled from `values`. */
export function trInWith(context: string, english: string, values: string[]): string {
  return fill(trIn(context, english), values);
}

/** `text` with each {name} replaced by its value; a value is never read for braces. */
export function fill(text: string, values: string[]): string {
  let out = "";
  let i = 0;
  while (i < text.length) {
    const open = text.indexOf("{", i);
    if (open < 0) break;
    const close = text.indexOf("}", open + 1);
    if (close < 0) break;
    out += text.substring(i, open);
    const name = text.substring(open + 1, close);
    let found = false;
    for (let j = 0; j + 1 < values.length; j += 2) {
      if (values[j] == name) {
        out += values[j + 1];
        found = true;
        break;
      }
    }
    if (!found) out += text.substring(open, close + 1);
    i = close + 1;
  }
  return out + text.substring(i);
}

// A reader for the translations' JSON (objects of objects of strings) and the
// argument's language: just enough JSON, no library.
let at = 0;

function skip(s: string): void {
  while (at < s.length) {
    const c = s.charCodeAt(at);
    if (c != 32 && c != 9 && c != 10 && c != 13) break;
    at++;
  }
}

/** The JSON string starting at `at` (its opening quote), unescaped; `at` after it. */
function readString(s: string): string {
  at++;
  let out = "";
  let start = at;
  while (at < s.length) {
    const c = s.charCodeAt(at);
    if (c == 34) {
      out += s.substring(start, at);
      at++;
      return out;
    }
    if (c == 92) {
      out += s.substring(start, at);
      const e = s.charCodeAt(at + 1);
      if (e == 110) out += "\n";
      else if (e == 116) out += "\t";
      else if (e == 114) out += "\r";
      else if (e == 98) out += "\b";
      else if (e == 102) out += "\f";
      else if (e == 117) {
        out += String.fromCharCode(<i32>parseInt(s.substr(at + 2, 4), 16));
        at += 4;
      } else out += String.fromCharCode(e);
      at += 2;
      start = at;
      continue;
    }
    at++;
  }
  return out;
}

/** An object of objects of strings: {"it": {"Hello": "Ciao"}}. */
function load(s: string): Map<string, Map<string, string>> {
  const t = new Map<string, Map<string, string>>();
  at = 0;
  skip(s);
  if (s.charCodeAt(at) != 123) return t;
  at++;
  while (true) {
    skip(s);
    if (s.charCodeAt(at) != 34) break;
    const name = readString(s);
    skip(s);
    at++; // :
    skip(s);
    if (s.charCodeAt(at) != 123) break;
    at++;
    const strings = new Map<string, string>();
    while (true) {
      skip(s);
      if (s.charCodeAt(at) != 34) break;
      const english = readString(s);
      skip(s);
      at++; // :
      skip(s);
      if (s.charCodeAt(at) != 34) break;
      strings.set(english, readString(s));
      skip(s);
      if (s.charCodeAt(at) == 44) at++;
    }
    at++; // }
    t.set(name, strings);
    skip(s);
    if (s.charCodeAt(at) == 44) at++;
  }
  return t;
}

/** A string as a JSON string literal. */
export function quote(s: string): string {
  return "\"" + s.replaceAll("\\", "\\\\").replaceAll("\"", "\\\"").replaceAll("\n", "\\n") + "\"";
}

/** AssemblyScript's own abort (a failed assertion, an out-of-bounds access): logged, then a trap. */
export function abort(message: usize, file: usize, line: u32, column: u32): void {
  log("the extension aborted at line " + line.toString());
  unreachable();
}
