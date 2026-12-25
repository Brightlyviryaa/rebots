import { expect, it } from "vitest";
import { boundLogEvent } from "./bounded-event.js";
import { REDACTION_PATTERNS, redactBindings, redactSensitiveText } from "./redaction.js";
import type { LogEvent } from "./types.js";

// The Rust services (`rust/core`) compile the patterns in and check themselves against the cases,
// so both sides redact alike. After changing the TypeScript side, run this file with `vitest -u`.
const file = (name: string) => `../../../rust/core/generated/${name}`;
const json = (value: unknown) => `${JSON.stringify(value, null, 2)}\n`;

const TEXTS = [
  "request failed with nothing to hide",
  "password=hunter2-fixture next",
  "PGPASSWORD='two words' DB_TOKEN = fixture-value",
  '{"id":"r1","access_token":"fixture value","code":401}',
  '{\\"id\\":\\"r1\\",\\"token\\":\\"fixture\\",\\"code\\":401}',
  "{'id': 'r1', 'secret': 'a phrase', 'code': 401}",
  '{"token":["one","two"],"x":1}',
  '{"token":{"a":"one"}} after',
  "--client-secret fixture-value --verbose",
  "Authorization: Negotiate fixture-value\nnext line",
  "Proxy-Authorization: Digest username=\"a\", response='b', nonce=c\n",
  "Cookie: sid=fixture; csrftoken=fixture; Path=/",
  "bearer  fixture.value~x== tail",
  "token=one,secret=two&password=three",
  "app.jwt.secret.key => fixture",
  "src/token.ts: not found",
  "CredentialsProviderError: could not load",
  "/etc/passwd: permission denied",
  "postgres://user:p@ss/w@rd@db.example:5432/app",
  "http://localhost:3000, http://example.com:80/a@b",
  "https://app.example.com/en/p/q3-plan-fixture0token?x=1",
  "next=https%3A%2F%2Fapp.example.com%2Fp%2Ffixture0token&x=1",
  "/api/v1/pages/shared/fixture0token/",
  "Some.One+tag@example.com wrote to żółć@example.org",
  "a@example.comb@example.com",
  "key_sk-or-v1-fixture0value and ck_orders_amount_positive and ak_Fixture1",
  "eyJhbGciOi.eyJzdWIi.fixture-signature eyJ-sk-fixture0value",
  "C:\\Users\\Some One\\AppData and D:/Users/other/x",
  "/Users/some one/Library and /home/someone/.config",
  'Headers.append: "fixture\nvalue" is an invalid header value.',
  'Headers.append: \\"fixture',
  "[Redacted] and [user] stay, \uFDD0 does not",
  "token: 😀😀 secret-😀 😀@example.com",
  "\u00a0token\u2003=\ufefffixture\u3000next",
  "",
];

it("gives the Rust services this package's redaction and line limits", async () => {
  const patterns = Object.fromEntries(
    Object.entries(REDACTION_PATTERNS).map(([name, { source, flags }]) => [
      name,
      { source, flags: flags.replace("g", "") },
    ]),
  );
  await expect(json(patterns)).toMatchFileSnapshot(file("redaction-patterns.json"));

  const bindings = {
    "http.status": 200,
    requestedMaxTokens: 2048,
    fixedTokens: -1,
    effective_max_tokens: 0.5,
    Prompt: "x",
    "raw-headers": ["a"],
    myApiKey: 1,
    list: [{ token: "a", id: "token=b" }],
    nested: { body: null, ok: true },
  };
  await expect(
    json({
      texts: TEXTS.map((text) => [text, redactSensitiveText(text)]),
      bindings: [bindings, redactBindings(bindings)],
    }),
  ).toMatchFileSnapshot(file("redaction-cases.json"));

  // Long strings are described, not stored: [repeated text, times].
  const line = (extra: Record<string, unknown>): LogEvent => ({
    timestamp: "2026-01-01T00:00:00.000Z",
    level: "error",
    message: "m",
    "service.name": "s",
    ...extra,
  });
  const events = {
    small: line({ a: 1 }),
    longString: line({ a: "é".repeat(20_000) }),
    manyFields: line(
      Object.fromEntries(Array.from({ length: 300 }, (_, i) => [`field${i}`, `${i}-`.repeat(500)])),
    ),
    oversized: line({
      nested: { a: Array.from({ length: 20 }, () => "x".repeat(16_000)) },
      "run.id": "run",
      error: { name: "Error", message: "why", stack: "s" },
    }),
    escaping: line(
      Object.fromEntries(Array.from({ length: 80 }, (_, i) => [`k${i}`, "\u0001".repeat(3_000)])),
    ),
  };
  const digest = async (value: unknown) =>
    Buffer.from(
      await crypto.subtle.digest("SHA-256", new TextEncoder().encode(JSON.stringify(value))),
    ).toString("hex");
  const bounded: Record<string, string> = {};
  for (const [name, event] of Object.entries(events)) {
    bounded[name] = await digest(boundLogEvent(event));
  }
  await expect(json(bounded)).toMatchFileSnapshot(file("bounded-events.json"));
});
