// Copies of pictures with marks drawn on them. What the pictures show is compared by
// `rust/images/parity/markup.mjs`.
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { ago } from "../../world.mjs";

const adapters = new URL("../../../../../packages/adapters/package.json", import.meta.url);
const sharp = createRequire(adapters)("sharp");

const id = (world, name) => world.id(`marked-${name}`);
const key = (world, name) => {
  const hash = createHash("sha256").update(id(world, name)).digest("hex");
  const part = (from, length) => hash.slice(from, from + length);
  return `${part(0, 8)}-${part(8, 4)}-4${part(12, 3)}-a${part(15, 3)}-${part(18, 12)}`;
};

/** A plain picture with one other half, so every format keeps what it shows. */
const picture = (width, height, channels = 3) => {
  const half = { create: { width: Math.ceil(width / 2), height, channels: 3, background: "#26a" } };
  const whole = { create: { width, height, channels, background: "#eee8" } };
  return sharp(whole).composite([{ input: half, left: 0, top: 0 }]);
};
const moving = () => {
  const frames = Buffer.alloc(8 * 16 * 3, 200).fill(20, 8 * 8 * 3);
  return sharp(frames, { raw: { width: 8, height: 16, channels: 3, pageHeight: 8 } });
};

export async function seed(world) {
  for (const [name, person, extra] of [
    ["main", "ann", {}],
    ["second", "ann", {}],
    ["hidden", "bob", { access: "selected" }],
    ["own", "ann", { conversationMode: "private" }],
  ]) {
    await world.bot(`marked-${name}`, person, "home", extra);
    await world.thread(`marked-chat-${name}`, `marked-${name}`, { userId: world.id(person) });
  }
  await world.insert("threads", {
    id: id(world, "chat-own-ann"),
    spaceId: world.id("home"),
    memberBotId: id(world, "own"),
    memberUserId: world.id("ann"),
    userId: world.id("ann"),
  });
  for (const [name, bots] of [
    ["group", ["main", "second"]],
    ["empty", []],
  ]) {
    const row = { id: id(world, name), spaceId: world.id("home"), userId: world.id("ann") };
    await world.insert("chat_groups", { ...row, name: `The ${name}`, updatedAt: ago(1) });
    await world.insert("threads", { ...row, id: id(world, `chat-${name}`), groupId: row.id });
    for (const [index, member] of bots.entries())
      await world.insert("chat_group_members", {
        id: id(world, `${name}-${member}`),
        groupId: row.id,
        botId: id(world, member),
        createdAt: ago(2 - index),
      });
  }

  const folder = join(world.data, "artifacts", world.id("home"));
  mkdirSync(folder, { recursive: true });
  let minute = 0;
  const file = async (name, bytes, mimeType, extra = {}) => {
    minute += 1;
    await world.insert("artifacts", {
      id: id(world, name),
      spaceId: world.id("home"),
      userId: world.id("ann"),
      botId: id(world, "main"),
      name: `${name}.${mimeType.slice(6)}`,
      mimeType,
      size: bytes?.length ?? 5,
      hash: createHash("sha256").update(id(world, name)).digest("hex"),
      storageKey: key(world, name),
      createdAt: new Date(ago(1).getTime() + minute * 60_000),
      ...extra,
    });
    if (bytes) writeFileSync(join(folder, key(world, name)), bytes);
  };
  const png = await picture(300, 200).png().toBuffer();
  await file("png", png, "image/png");
  await file("clear", await picture(64, 200, 4).png().toBuffer(), "image/png");
  await file("jpeg", await picture(320, 180).jpeg().toBuffer(), "image/jpeg");
  await file("webp", await picture(200, 201).webp().toBuffer(), "image/webp");
  await file("gif", await picture(100, 100).gif().toBuffer(), "image/gif");
  const turned = picture(320, 180).withMetadata({ orientation: 6 });
  await file("turned", await turned.jpeg().toBuffer(), "image/jpeg");
  await file("moving", await moving().gif().toBuffer(), "image/gif");
  await file("moving webp", await moving().webp().toBuffer(), "image/webp");
  // What the file says it is does not matter, only what it holds.
  await file("misnamed", await picture(90, 60).jpeg().toBuffer(), "image/png");
  await file("cut off", png.subarray(0, 40), "image/png");
  await file("words", Buffer.from("no picture"), "image/png");
  await file("gone", null, "image/png");
  await file("drawing", Buffer.from("<svg/>"), "image/svg+xml");
  await file("shot", png, "image/png;profile=step-screenshot");
  await file("notes", Buffer.from("Hello"), "text/plain", { name: "notes.png" });
  for (const [name, called] of [
    ["called-a", "photo"],
    ["called-b", ".png"],
    ["called-c", "a.b.c"],
    ["called-d", "ends."],
    ["called-e", "two..png"],
    ["called-f", `${"ü".repeat(251)}.png`],
    ["called-g", `${"a".repeat(242)}😀😀.png`],
    ["called-h", "line\n.break\n"],
    ["called-i", "Übersicht – 1.PNG"],
    ["called-j", " .png"],
  ])
    await file(name, png, "image/png", { name: called });
  await file("grouped", png, "image/png", { groupId: id(world, "group") });
  await file("hidden-file", png, "image/png", { botId: id(world, "hidden") });
  const own = { botId: id(world, "own") };
  await file("own-ann", png, "image/png", { ...own, memberUserId: world.id("ann") });
  await file("own-bob", png, "image/png", { ...own, memberUserId: world.id("bob") });
  await file("own-shared", png, "image/png", own);
}

const PIN = { kind: "pin", at: [0.5, 0.5] };
const ALL = [
  {
    kind: "stroke",
    points: [
      [0.1, 0.1],
      [0.1, 0.1],
    ],
  },
  {
    kind: "stroke",
    points: [
      [0, 1],
      [0.5, 0.25],
      [1, 1],
    ],
  },
  { kind: "box", from: [0.9, 0.8], to: [0.2, 0.3] },
  { kind: "pin", at: [0, 0] },
  PIN,
];

let nonces = 0;
const markUp = (file, more = {}) => {
  const { bot = "main", group, marks = [PIN], given = {}, ...rest } = more;
  nonces += 1;
  const clientNonce = `marked-${nonces}`;
  return {
    call: "artifacts/markUp",
    as: "ann",
    name: `mark up ${file}`,
    // The two write the same picture into other bytes.
    drawn: /(?<="(?:size|hash)":)(?:\d+|"[0-9a-f]{64}")/g,
    input: (world) => ({
      ...(group ? { groupId: id(world, group) } : { botId: id(world, bot) }),
      artifactId: id(world, file),
      marks,
      clientNonce,
      ...(typeof given === "function" ? given(world) : given),
    }),
    ...rest,
  };
};
const mode = (conversationMode) => (world) =>
  world.owner.query(`UPDATE "bots" SET "conversationMode" = $2 WHERE "id" = $1`, [
    id(world, "own"),
    conversationMode,
  ]);

export const steps = [
  ...["png", "clear", "jpeg", "webp", "gif", "turned"].map((file) => markUp(file, { marks: ALL })),
  ...["moving", "moving webp", "misnamed", "cut off", "words", "gone"].map((file) => markUp(file)),
  ...["drawing", "shot", "notes", "missing", "grouped", "hidden-file", "own-ann"].map((file) =>
    markUp(file),
  ),
  ...[..."abcdefghij"].map((letter) => markUp(`called-${letter}`)),

  markUp("png", { name: "once", given: { clientNonce: "marked-once" } }),
  markUp("png", { name: "once more", given: { clientNonce: "marked-once" }, marks: ALL }),
  markUp("notes", { name: "another file once more", given: { clientNonce: "marked-once" } }),
  markUp("png", { name: "for someone else", as: "bob", given: { clientNonce: "marked-once" } }),
  markUp("grouped", {
    name: "once for a group",
    group: "group",
    given: { clientNonce: "marked-once" },
  }),
  markUp("png", { name: "a file of its bot in a group", group: "group" }),
  markUp("grouped", {
    name: "in the group's chat",
    group: "group",
    given: (world) => ({ expectedThreadId: id(world, "chat-group") }),
  }),
  markUp("grouped", { name: "in an empty group", group: "empty" }),
  markUp("grouped", { name: "in a missing group", group: "missing" }),
  markUp("png", { name: "in a missing chat", bot: "missing" }),
  markUp("png", { name: "for another bot", bot: "second" }),
  markUp("hidden-file", { name: "for a hidden bot", bot: "hidden" }),
  markUp("png", { name: "in another chat", given: { expectedThreadId: "else" } }),
  markUp("png", {
    name: "in the chat shown",
    given: (world) => ({ expectedThreadId: id(world, "chat-main") }),
  }),

  markUp("own-ann", {
    name: "an own picture",
    bot: "own",
    given: (world) => ({ expectedThreadId: id(world, "chat-own-ann") }),
  }),
  markUp("own-bob", { name: "another's own picture", bot: "own" }),
  markUp("own-shared", { name: "what was shared before", bot: "own" }),
  markUp("own-ann", {
    name: "an own picture in what is now shared",
    bot: "own",
    before: mode("shared"),
  }),
  markUp("own-shared", { name: "a shared picture again", bot: "own" }),
  markUp("own-ann", { name: "in an own chat again", bot: "own", before: mode("private") }),

  markUp("png", { name: "no marks", marks: [] }),
  markUp("png", { name: "too many marks", marks: Array(21).fill(PIN) }),
  markUp("png", { name: "a mark outside", marks: [{ kind: "pin", at: [1.5, 0] }] }),
  markUp("png", { name: "an unknown mark", marks: [{ kind: "text", at: [0, 0] }] }),
  markUp("png", { name: "one point", marks: [{ kind: "stroke", points: [[0, 0]] }] }),
  markUp("png", { name: "half a point", marks: [{ kind: "pin", at: [0.5] }] }),
  markUp("png", { name: "no points", marks: [{ kind: "stroke", points: [] }] }),
  markUp("png", { name: "without a nonce", given: { clientNonce: undefined } }),
  markUp("png", { name: "an empty nonce", given: { clientNonce: "" } }),
  markUp("png", { name: "for both", given: (world) => ({ groupId: id(world, "group") }) }),
  markUp("png", { name: "signed out", as: undefined }),
  {
    call: "artifacts/create",
    as: "ann",
    name: "a file with the name of a copy",
    input: (world) => ({
      botId: id(world, "main"),
      name: "png-marked.png",
      mimeType: "image/png",
      contentBase64: "AAAA",
    }),
  },
];

/** Every file but for how many bytes a copy takes. */
export const queries = {
  files: `SELECT to_jsonb(file) - '{size,hash,storageKey}'::text[] AS row FROM "artifacts" AS file
    WHERE file."spaceId" LIKE $1 ORDER BY file."createdAt", file."id"`,
};
