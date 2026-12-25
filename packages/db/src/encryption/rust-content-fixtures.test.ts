import { meetingTranscriptMessage } from "@rakazo/contracts";
import { expect, it } from "vitest";
import { historySearchText } from "../history/history-text.js";
import { querySearchTokens, searchTerms, searchTokens } from "./content-crypto.js";
import { ENCRYPTED_MODELS } from "./content-encryption.js";
import { ROW_OWNER } from "./content-keys.js";

// The Rust backend (`rust/db`) checks itself against these, so both sides seal the same columns
// and find the same messages. After changing the TypeScript side, run this file with `vitest -u`.
const file = (name: string) => `../../../../rust/db/generated/${name}`;
const json = (value: unknown) => `${JSON.stringify(value, null, 2)}\n`;

const TEXTS = [
  "Hello hello WORLD, it's 3.14!",
  "ab a abcdefghijklmnop",
  "\uFF21\uFF22\uFF23 \uFB01ne \u2460 stra\u00dfe \u0130stanbul \u039f\u0394\u039f\u03a3",
  "e\u0301te\u0301 na\u00efve \u0928\u092e\u0938\u094d\u0924\u0947",
  "\u4eca\u5929\u5929\u6c14\u5f88\u597d 5\u6708 x\u6c49y \u3005\u4eba",
  "\u{20000}\u{20001} \u{1d4d0}bcdefghi\u{1d7d8}j \u{10400}\u{10401}abcdefg\u{10402}\u{10403}",
  "a_b-c\u00a0d\u200be 🙂",
  "",
];

it("gives the Rust backend the encrypted columns and search samples", async () => {
  const models = Object.values(ENCRYPTED_MODELS).map((spec) => ({
    table: spec.table,
    owner: ROW_OWNER[spec.table],
    space: spec.space,
    search: spec.searchTokens ?? null,
    fields: Object.entries(spec.fields).map(([column, field]) => ({
      column,
      plainKeys: field.plainKeys ? [...field.plainKeys] : null,
      hidden: field.hidden ?? false,
    })),
  }));
  await expect(json(models)).toMatchFileSnapshot(file("content-models.json"));

  const key = { id: "key", spaceId: "space", version: 1, key: Buffer.alloc(32, 7) };
  const search = TEXTS.map((text) => ({
    text,
    terms: searchTerms(text),
    index: searchTokens(key, { words: text, strings: [text] }, { hanPairs: true }),
    word: querySearchTokens(key, text, "word"),
    prefix: querySearchTokens(key, text, "prefix"),
    hanPair: querySearchTokens(key, text, "han-pair"),
  }));
  await expect(json(search)).toMatchFileSnapshot(file("content-search.json"));

  const product = { title: "  A\u202e lamp\n two ", images: [] };
  const products = (...items: unknown[]) => ({ kind: "products", items });
  const blocks = [
    [],
    { kind: "text", text: "not a list" },
    [
      { kind: "text", text: "one" },
      { kind: "file", artifactId: "a", name: "report.pdf" },
      { kind: "file", name: "no artifact" },
      { kind: "steps", steps: [{ label: "Search", note: "n" }, { note: "no label" }, null] },
      { kind: "subagent", task: "do", result: "" },
      { kind: "subagent", task: "do", result: "done" },
      { kind: "handoff", text: "over" },
      { kind: "secret_request", text: "not searched" },
      products(
        { ...product, variant: " blue ", price: "$5", inStock: false, store: "Shop" },
        { ...product, price: " ", inStock: true, rating: 4.5, reviews: 10 },
      ),
      null,
      "text",
    ],
    [{ kind: "text", text: meetingTranscriptMessage("A: 1 < 2 & 3 > 2") }],
    [{ kind: "text", text: meetingTranscriptMessage("x").replace("x", "<b>") }],
    [products()],
    [products({ ...product, more: 1 })],
    [products({ title: "no images" })],
    [products({ ...product, rating: 6 })],
    [products({ ...product, reviews: 1.5 })],
    [products({ ...product, title: "   " })],
    [products({ ...product, images: ["https://example.com/a.png"], href: "https://example.com" })],
    [{ ...products(product), extra: true }],
  ];
  const texts = blocks.map((value) => ({ blocks: value, text: historySearchText(value as never) }));
  await expect(json(texts)).toMatchFileSnapshot(file("history-text.json"));
});
