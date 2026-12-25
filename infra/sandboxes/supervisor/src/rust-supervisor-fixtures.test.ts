import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  BROWSER_APPLICATIONS,
  COMPUTER_CACHE_ENV,
  MAX_DESKTOP_DISPLAY,
  shellQuote,
  stopScreenTransportsCommand,
} from "@rakazo/core/node/desktop-runtime";
import { expect, it } from "vitest";
import { resolveComputerLocale } from "./computer-locale.js";
import { COMPUTER_IMAGE_CONTEXT_FILES, screenPorts } from "./computer-spec.js";
import {
  ensureScreenCommand,
  interactiveScreenCommand,
  quiesceBrowserProfilesCommand,
  resetManagedScreensCommand,
  stopBrowserCommand,
  stopExtraScreenCommand,
  terminalCommand,
} from "./supervisor-logic.js";

// The Rust supervisor (`rust/supervisor`) compiles these in, so the commands it runs in a computer
// are the ones written here. After changing the TypeScript side, run this file with `vitest -u`.
const file = (name: string) => `../../../../rust/supervisor/generated/${name}`;
const json = (value: unknown) => `${JSON.stringify(value, null, 2)}\n`;
const sha256 = (value: string) => createHash("sha256").update(value).digest("hex");
const key = (value: string) => sha256(value).slice(0, 32);

interface Input {
  index: number;
  screenId: string;
  viewToken: string;
  controlToken: string;
  terminalToken: string;
  cwd: string;
}

const COMMANDS: Record<string, (input: Input) => string> = {
  ensureScreen: (at) => ensureScreenCommand(at.index, at.screenId, at.viewToken),
  startControl: (at) => interactiveScreenCommand(true, at.controlToken, screenPorts(at.index)),
  endControl: (at) => interactiveScreenCommand(false, undefined, screenPorts(at.index)),
  endControlOf: (at) => interactiveScreenCommand(false, at.controlToken, screenPorts(at.index)),
  terminal: (at) =>
    terminalCommand(at.controlToken, at.terminalToken, at.cwd, undefined, screenPorts(at.index)),
  stopScreen: (at) => stopExtraScreenCommand(at.index, at.screenId),
  stopTransports: (at) => ["set -eu", stopScreenTransportsCommand(at.index)].join("\n"),
  stopBrowser: (at) => stopBrowserCommand(at.screenId),
  quiesceBrowsers: () => quiesceBrowserProfilesCommand(),
  resetDesktop: () => resetManagedScreensCommand(),
};

// Values that occur nowhere else in a command, so that each marks the places it goes.
const MARKED: Input = {
  index: 43_210,
  screenId: "marked-screen",
  viewToken: "marked-view-token",
  controlToken: "marked-control-token",
  terminalToken: "marked-terminal-token",
  cwd: "/marked/cwd",
};

function values(at: Input) {
  const { displayNumber, debugPort } = screenPorts(at.index);
  return {
    debug: String(debugPort),
    display: String(displayNumber),
    screen: key(at.screenId),
    control_key: key(at.controlToken),
    view_token: at.viewToken,
    control_token: at.controlToken,
    terminal_token: at.terminalToken,
    // Every place it goes is inside single quotes.
    cwd: shellQuote(at.cwd).slice(1, -1),
  };
}

function template(command: string) {
  return Object.entries(values(MARKED)).reduce(
    (text, [name, value]) => text.replaceAll(value, `@@${name}@@`),
    command,
  );
}

function filled(text: string, at: Input) {
  const own: Record<string, string> = values(at);
  return text.replace(/@@([a-z_]+)@@/g, (_, name: string) => own[name] ?? "");
}

const SCREENS: Input[] = [
  {
    index: 0,
    screenId: "bot-1",
    viewToken: "0f0e0d0c-0000-4000-8000-000000000001",
    controlToken: "fixture_Control-1",
    terminalToken: "0f0e0d0c-0000-4000-8000-000000000002",
    cwd: "/home/rakazo",
  },
  {
    index: 0,
    screenId: "bot-2",
    viewToken: "0f0e0d0c-0000-4000-8000-000000000007",
    controlToken: "fixture_Control-2",
    terminalToken: "0f0e0d0c-0000-4000-8000-000000000008",
    cwd: "/home/rakazo/notes",
  },
  {
    index: 1,
    screenId: "b\u00f6t/2 'x'",
    viewToken: "0f0e0d0c-0000-4000-8000-000000000003",
    controlToken: "-",
    terminalToken: "0f0e0d0c-0000-4000-8000-000000000004",
    cwd: '/home/rakazo/it\'s $(a) "b" @@display@@ \u017c',
  },
  {
    index: MAX_DESKTOP_DISPLAY - 1,
    screenId: "",
    viewToken: "0f0e0d0c-0000-4000-8000-000000000005",
    controlToken: "a".repeat(128),
    terminalToken: "0f0e0d0c-0000-4000-8000-000000000006",
    cwd: "/home/rakazo/a\\b\nc",
  },
];

it("gives the Rust supervisor the commands that run a computer's screens", async () => {
  // Screen 0 is the display the image starts itself, so its commands differ.
  const first: Record<string, string> = {};
  const other: Record<string, string> = {};
  for (const [name, command] of Object.entries(COMMANDS)) {
    other[name] = template(command(MARKED));
    const own = command({ ...MARKED, index: 0 });
    if (filled(other[name], { ...MARKED, index: 0 }) !== own) first[name] = template(own);
  }
  const cases = SCREENS.flatMap((at) =>
    Object.entries(COMMANDS).map(([name, command]) => {
      const text = command(at);
      const source = at.index === 0 ? (first[name] ?? other[name]) : other[name];
      expect(filled(source ?? "", at), `${name} on screen ${at.index}`).toBe(text);
      return { command: name, ...at, sha256: sha256(text) };
    }),
  );
  await expect(json({ first, other })).toMatchFileSnapshot(file("desktop-commands.json"));
  await expect(json(cases)).toMatchFileSnapshot(file("desktop-command-cases.json"));
});

it("gives the Rust supervisor the computer image's constants", async () => {
  const constants = {
    maxDisplay: MAX_DESKTOP_DISPLAY,
    browsers: [...BROWSER_APPLICATIONS],
    cacheEnv: Object.entries(COMPUTER_CACHE_ENV).map(([name, value]) => `${name}=${value}`),
    contextFiles: COMPUTER_IMAGE_CONTEXT_FILES,
  };
  await expect(json(constants)).toMatchFileSnapshot(file("computer.json"));
});

const LANGUAGES =
  "en EN en-us id id_ID iw sh cmn mo tl zh-cmn zh-Hant-TW zh_tw en-uk de-dd ru-su sgn-gr art-lojban en-abc en-12 en-419 en-abcde-abcde sr-latn-rs pt-br root und i-klingon zh-min no-bok es-ES-x fr-ca-abcde in ji hy-arevela sl-rozaj ca-valencia de-1996 de-ch-1901 xx qaa aa-saaho en-us-posix nb no".split(
    " ",
  );

// Another Node release can bring another ICU, with other names.
const namesAreFixed = process.versions.node.startsWith("24.");

it.runIf(namesAreFixed)(
  "gives the Rust supervisor Node's names for time zones and languages",
  async () => {
    // Node lists only its own spellings, so the file also keeps the older names it already knows.
    const path = fileURLToPath(new URL(file("time-zones.json"), import.meta.url));
    const known: Record<string, string> = existsSync(path)
      ? JSON.parse(readFileSync(path, "utf8"))
      : {};
    const zones: Record<string, string> = {};
    for (const name of [...Object.keys(known), ...Intl.supportedValuesOf("timeZone")]) {
      const { timezone } = resolveComputerLocale({ timezone: name });
      if (timezone) zones[name.toLowerCase()] = timezone;
    }
    const sorted = Object.fromEntries(Object.entries(zones).sort(([a], [b]) => (a < b ? -1 : 1)));
    await expect(json(sorted)).toMatchFileSnapshot(file("time-zones.json"));
    const languages = Object.fromEntries(
      LANGUAGES.map((language) => [language, resolveComputerLocale({ language }).language ?? null]),
    );
    await expect(json(languages)).toMatchFileSnapshot(file("languages.json"));
  },
);
