// Messages that reach other members' phones. Run by name, as both APIs then reach only the
// services that providers.mjs stands in for.
import { createHash } from "node:crypto";
import { asked } from "../../providers.mjs";
import { ago, DAY, NOW } from "../../world.mjs";
import { choice, connect, key } from "../models/models.mjs";
import { stored } from "../vault.mjs";

/** With ids as long as this, not all of the text fits. */
const MUCH = `much to say ${"and more ".repeat(8)}`.trim();
const PIXEL =
  "iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAIAAAACUFjqAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAFElEQVQYlWNYWfcPD2IYla7DEiwAv83Wdft+g2kAAAAASUVORK5CYII=";
const phone = (word, more = {}) => ({ word, ...more });
const ANDROID = { presentation: "android_sender" };
const TAKEN = [phone("taken")];
const both = (word) => [phone(word, ANDROID), phone("unnamed")];
/** Chats of sue's, each in a Space with people of its own and the phones that these have. */
const CHATS = {
  "one phone": { people: { ada: { phones: TAKEN } } },
  "phones that draw": { people: { ada: { phones: [phone("taken", ANDROID)] } } },
  "loud phones": {
    people: { ada: { phones: both("taken"), columns: { notificationSounds: true } } },
  },
  "many people": {
    people: Object.fromEntries(
      Array.from({ length: 12 }, (_, at) => [`p${at}`, { phones: at === 3 ? [] : TAKEN }]),
    ),
  },
  "held back": {
    people: {
      muted: { phones: TAKEN, read: { muted: true } },
      snoozed: { phones: TAKEN, read: { snoozedUntil: ago(-1) } },
      awake: { phones: TAKEN, read: { snoozedUntil: ago(1) } },
      heard: { phones: TAKEN, read: { muted: false, unread: true } },
    },
  },
  "a silent bot": {
    bot: { notifyOnFinish: false },
    people: { ada: { phones: TAKEN }, wants: { phones: TAKEN, read: { muted: false } } },
  },
  "signed out": {
    people: {
      ada: { phones: [phone("taken", { session: { expiresAt: ago(1) } }), phone("listed")] },
      bo: { phones: [phone("taken", { session: null })] },
    },
  },
  "a broken token": { people: { ada: { phones: [phone("taken", { ciphertext: "v2:odd" })] } } },
  "a group": {
    group: true,
    people: { ada: { phones: both("taken") }, bo: { phones: TAKEN } },
  },
  "a photo": {
    bot: { color: `data:image/png;base64,${PIXEL}` },
    people: { ada: { phones: both("taken") } },
  },
  "no picture": {
    bot: { color: "data:image/png;base64,AAAA", name: "" },
    people: { ada: { phones: both("taken") } },
  },
  "another kind": {
    bot: { avatarSet: "rakazo", color: "#1CC3B0" },
    people: { ada: { phones: both("taken") } },
  },
  "a long name": {
    bot: { name: `${"Very \u{1f600}".repeat(18)} end`, color: "data:image/png;base64,AAAA" },
    people: { ada: { phones: both("taken") } },
  },
  [MUCH]: {
    bot: { name: "\u{20000}".repeat(100) },
    people: { ada: { phones: both("taken") } },
  },
  "some for few": {
    people: { ada: { phones: TAKEN }, bo: { phones: TAKEN }, cy: { phones: TAKEN } },
  },
};
const ENDS = ["listed", "unnamed", "null", "odd", "gone", "late", "later", "latest", "down"];
ENDS.push("cut", "blank", "html", "huge", "refused", "unknown", "errors", "worded", "plain");
ENDS.push("missing");
for (const word of ENDS) {
  CHATS[`ends ${word}`] = { people: { ada: { phones: [phone(word)] } } };
  CHATS[`beside ${word}`] = {
    people: { ada: { phones: [phone(word), phone("taken", ANDROID), phone("errors")] } },
  };
}
const SLOW = /late|down|cut/;

const at = (name) => `phones-${name.replaceAll(" ", "-")}`;

async function chat(world, name, { bot = {}, group, people }) {
  const id = at(name);
  const everyone = Object.keys(people).map((person) => `${id}-${person}`);
  for (const [person, { columns }] of Object.entries(people))
    await world.person(`${id}-${person}`, columns);
  await world.organization(
    `${id}-org`,
    Object.fromEntries([["sue", "owner"], ...everyone.map((person) => [person, "member"])]),
  );
  await world.space(id, `${id}-org`, ["sue", ...everyone], { isDefault: true });
  await world.bot(`${id}-bot`, "sue", id, bot);
  const thread = { spaceId: world.id(id), userId: world.id("sue") };
  await world.insert("threads", {
    id: world.id(`${id}-own`),
    ...thread,
    botId: world.id(`${id}-bot`),
  });
  if (group) {
    await world.bot(`${id}-second`, "sue", id);
    const rest = { spaceId: world.id(id), userId: world.id("sue"), updatedAt: ago(1) };
    await world.insert("chat_groups", { id: world.id(id), name: "The \u202egroup", ...rest });
    for (const [index, bot] of ["bot", "second"].entries())
      await world.insert("chat_group_members", {
        id: world.id(`${id}-seat-${index}`),
        groupId: world.id(id),
        botId: world.id(`${id}-${bot}`),
        createdAt: new Date(NOW - DAY + index),
      });
    await world.insert("threads", {
      id: world.id(`${id}-group`),
      ...thread,
      groupId: world.id(id),
    });
  }
  for (const [person, { phones, read }] of Object.entries(people)) {
    const user = world.id(`${id}-${person}`);
    if (read)
      await world.insert("thread_reads", {
        threadId: world.id(`${id}-own`),
        spaceId: world.id(id),
        userId: user,
        ...read,
      });
    for (const [index, { word, session = {}, ciphertext, presentation }] of phones.entries()) {
      const token = `ExponentPushToken[${user}-${index}-${word}]`;
      const from = `${id}-${person}-${index}`;
      if (session) await world.session(from, `${id}-${person}`, `${id}-org`, session);
      await world.insert("push_registrations", {
        userId: user,
        tokenDigest: createHash("sha256").update(token).digest("hex"),
        sessionId: world.id(`session-${from}`),
        ciphertext: ciphertext ?? stored(token, `push-token:${user}`),
        presentation,
        updatedAt: ago(1),
      });
    }
  }
}

export async function seed(world) {
  await world.person("sue", { name: "Sue \u202eof Ann" });
  await world.organization("phones-org", { sue: "owner" });
  await world.space("phones", "phones-org", ["sue"], { isDefault: true });
  await world.session("sue", "sue", "phones-org");
  await connect(world, "sue", ["openai", key({}), {}], 0);
  await choice(world, "sue", { provider: "openai", modelId: "gpt-6-luna", credentialId: 0 });
  for (const [name, it] of Object.entries(CHATS)) await chat(world, name, it);

  // What else waits for a person counts on the icon, wherever their inbox shows it.
  const reader = `${at("one phone")}-ada`;
  const unread = async (space, member, count, columns = {}) => {
    for (let index = 0; index < count; index++) {
      const id = `${space}-waits-${member}-${index}`;
      await world.bot(id, "sue", space, columns);
      await world.insert("threads", {
        id: world.id(`${id}-chat`),
        ...{ spaceId: world.id(space), userId: world.id("sue"), botId: world.id(id) },
      });
      await world.insert("thread_reads", {
        ...{ threadId: world.id(`${id}-chat`), spaceId: world.id(space) },
        ...{ userId: world.id(member), unread: true },
      });
    }
  };
  await unread(at("one phone"), reader, 3);
  const elsewhere = async (name, role, owner = "sue") => {
    const people = { ...(owner && { [owner]: "owner" }), [reader]: role };
    await world.organization(`${name}-org`, people);
    await world.space(name, `${name}-org`, ["sue", reader], { isDefault: true });
    await unread(name, reader, 2);
  };
  await elsewhere("phones-guest", "guest");
  await elsewhere("phones-second", "member");
}

let count = 0;
const send = (name, given, extra = {}) => {
  count += 1;
  const id = at(name);
  const goesOn = SLOW.test(name) ? 3_600 : 500;
  return {
    call: "threads/send",
    name: `send ${name} ${count}`,
    as: "sue",
    headers: (world) => ({ "x-rakazo-space-id": world.id(id) }),
    input: (world) => ({
      ...(CHATS[name].group ? { groupId: world.id(id) } : { botId: world.id(`${id}-bot`) }),
      ...(typeof given === "function" ? given(world) : given),
    }),
    ...{ goesOn, unorderedLog: true, ...extra },
  };
};
const named = (person) => (world) => ({
  text: "See **this**",
  mentions: [{ kind: "person", id: world.id(`${at("some for few")}-${person}`) }],
});
const inbox = (value) => ({
  before: (world) =>
    world.owner.query(`UPDATE "user" SET "unifiedInbox" = $2 WHERE "id" = $1`, [
      world.id(`${at("one phone")}-ada`),
      value,
    ]),
});

export const steps = [
  ...Object.keys(CHATS).map((name) => send(name, { text: "Hello **there**, all" })),
  send("one phone", { text: "One inbox" }, inbox(true)),
  send("one phone", { text: "Own inbox" }, inbox(false)),
  send("one phone", { text: `${"\u{1f600}\u0001".repeat(300)}` }),
  send(MUCH, { text: "\u0001".repeat(300) }),
  send("a long name", { text: `${"\u{1f600}\u0001".repeat(300)}` }),
  send("phones that draw", { text: '\u0001"\\'.repeat(300) }),
  send("a group", { text: "@Second only" }),
  send("some for few", named("bo")),
  send("some for few", named("cy")),
  // The phone that had lost the app gets nothing more.
  send("ends gone", { text: "Again" }),
];

export const tables = ["push_registrations"];
export const queries = {
  jobs: `SELECT job.payload::jsonb - '{tokenDigest,__rakazoLog}'::text[] || jsonb_build_object('attempts', job.max_attempts,
      'key', job.key, 'queue', job.job_queue_id, 'minutes', round(extract(epoch FROM job.run_at - job.created_at) / 60),
      'known', EXISTS (SELECT 1 FROM "push_registrations" AS phone
        WHERE phone."userId" = job.payload->>'userId' AND phone."tokenDigest" = job.payload->>'tokenDigest'))
      AS row FROM graphile_worker._private_jobs AS job JOIN graphile_worker._private_tasks AS task ON task.id = job.task_id
      WHERE task.identifier = 'push.receipt' AND job.payload->>'userId' LIKE $1`,
};

/** A picture by its kind and width, as the two draw it with other means. */
function shown(avatar) {
  const bytes = Buffer.from(avatar, "base64");
  return bytes[0] === 0x89 ? `png ${bytes.readUInt32BE(16)}` : bytes.subarray(0, 3).toString("hex");
}
/** A push without how much of a long text it holds, which is halved until there is room beside the
 * picture: the two draw pictures of about, not exactly, the same size. */
const steady = (push) =>
  push.includes('\\"avatar\\"')
    ? push.replace(/(?<=\\"(?:notificationBody|body)\\":\\").*?…(?=\\")/, "<what fits>")
    : push;
/** What Expo was sent for one of the two. */
export const requests = (world) =>
  asked
    .filter((text) => text.includes(world.tag))
    .map(steady)
    .map((text) =>
      text
        .replace(/(?<=\\"avatar\\":\\")[^\\]*/g, shown)
        .replace(/(?<=\\"deliveryId\\":\\")[0-9a-f-]{36}/g, "<uuid>")
        // Messages have random ids.
        .replace(/(?<=\\"messageId\\":\\")\w+/g, "<message>"),
    )
    .sort();
