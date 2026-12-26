/** Chats whose bots are at work, as the domains that write into them seed them. */
import { ALLOW, ask, text } from "./blocks.mjs";
import { ago, DAY, NOW } from "./world.mjs";

const json = (value) => JSON.stringify(value);
export const said = (person, blocks, extra) => [person, [blocks].flat(), extra];
export const bot = (blocks, extra) => ["bot", [blocks].flat(), extra];
export const card = (words, extra) => ask(words, { status: "pending", ...extra });
export const choices = (actions) => json({ v: 1, kind: "choice_ask_v1", actions });
export const run = (status, extra) => ({ status, ...extra });
export const YES_NO = [
  { id: "yes", label: "Go on" },
  { id: "x", label: " No " },
];
/** A question of a run that waits for its answer. */
export const waiting = (before, block, more = {}) => ({
  messages: [...before, bot(block, { run: "run" })],
  runs: { run: run("waiting_input", more) },
});

/** What a bot does for `me`, or for `other`, when a message comes. */
export const atWork = (me, other) => {
  const working = (runs) => ({ messages: [said(me, text("Hi"))], runs });
  return {
    own: working({ run: run("running") }),
    queued: working({ run: run("queued", { trigger: "reaction" }) }),
    others: working({ run: run("running", { person: other }) }),
    routine: working({ run: run("running", { trigger: "routine" }) }),
    beside: working({ run: run("running", { trigger: "routine", routine: false }) }),
    within: working({ run: run("leased", { trigger: "routine", routine: true }) }),
    intro: working({ run: run("running", { trigger: "created" }) }),
    screen: working({ run: run("waiting_takeover") }),
    [`screen of ${other}`]: working({ run: run("waiting_takeover", { person: other }) }),
    "screen of routine": working({ run: run("waiting_takeover", { trigger: "routine" }) }),
    asking: waiting([said(me, text("Hi"))], card("Which?")),
    several: working({
      one: run("running", { trigger: "webhook" }),
      two: run("running", { person: other }),
      three: run("queued", { trigger: "messaging" }),
    }),
    [`several of ${other}`]: working({
      one: run("running", { trigger: "tickets" }),
      two: run("running", { person: other }),
    }),
  };
};

/** Names what belongs to a chat, and the chat's bot or group itself. */
const within = (world, id) => (part) => world.id(part === undefined ? id : `${id}-${part}`);

/** What a run may ask `me`, or `other`, before it goes on. */
export const asking = (me, other) => {
  const HI = said(me, text("Hi"));
  const waits = (block, more, before = [HI]) => waiting(before, block, more);
  return {
    asks: waits(card("Shall I?")),
    "asks to decline": waits(card("Shall I?")),
    "asks for more": waits(card("Shall I?")),
    [`asks ${other}`]: waits(card("Shall I?"), { person: other }),
    "asks with choices": waits(card("Shall I?", { actions: YES_NO }), {
      checkpoint: choices([
        { id: "yes", label: "Do go on" },
        { id: "x", label: "No" },
      ]),
    }),
    "declines by label": waits(card("Shall I?", { actions: YES_NO }), {
      checkpoint: choices([{ id: "other", label: "No" }]),
    }),
    "asks with other choices": waits(card("Shall I?", { actions: [{ id: "a", label: "A" }] }), {
      checkpoint: "quota",
    }),
    "asks to allow": waits(card("Send it?", { approvalEffectId: "effect", actions: ALLOW })),
    "asks for a secret": waits(card("Key?", { input: "secret" })),
    "asks twice": waits([card("First?"), text("and"), card("Second?")]),
    "asks beside others": waits([text("So"), { kind: "later", x: 1 }, "lost", card("Shall I?")]),
    "asked before": {
      messages: [HI, bot(card("Shall I?"), { run: "run" }), bot(text("Well?"), { run: "run" })],
      runs: { run: run("waiting_input") },
    },
    "asked already": waits(card("Shall I?", { status: "answered", answer: "a" })),
    "asks at first": waits(card("Who are you?"), { trigger: "created" }, []),
    "asks after work": {
      ...waits(card("Who are you?"), { trigger: "created" }, []),
      effects: [["done", "send_email", "completed"], ["runtime_checkpoint"]],
    },
    "asks after more work": {
      ...waits(card("Who are you?"), { trigger: "created" }, []),
      effects: [
        ["done", "send_email", "completed"],
        ["more", "web", "failed"],
      ],
    },
    "asks after a turn": {
      ...waits(card("Who are you?"), { trigger: "created" }, []),
      effects: [["runtime_checkpoint"]],
    },
    "asks in a routine": waits(card(" Go on?\n"), { trigger: "routine", prompt: " Check it. " }),
    "asks in a blank routine": waits(card("Go on?"), { trigger: "routine", prompt: " " }),
    "asks in a routine with choices": waits(card("Go on?", { actions: YES_NO }), {
      trigger: "webhook",
      prompt: "Check it.",
    }),
    "checks in": waits(card("Go on?"), {
      trigger: "routine",
      clientNonce: "strategic-initiative:",
      prompt: "Say hello",
    }),
    "asks in secret": { ...waits(card("Shall I?")), sealed: ["messages", "runs"] },
    "asks while another runs": {
      ...waits(card("Shall I?")),
      runs: { run: run("waiting_input"), other: run("running") },
    },
  };
};

/**
 * A domain's chats in the Space `space` of `owner`: each with a bot of its own, unless `group` names
 * bots of others. One whose rows name each other is a function of what names its parts.
 */
export const chats = ({ space, owner, all }) => {
  const named = (name) => `${space}-${name.replaceAll(" ", "-")}`;
  let place = 0;

  async function add(world, name, it) {
    const id = named(name);
    const chat = typeof it === "function" ? it(within(world, id), world) : it;
    const {
      owner: columns = {},
      group,
      member,
      side,
      messages = [],
      runs = {},
      events = [],
    } = chat;
    const thread = `${id}-chat`;
    const row = (extra) => ({
      id: world.id(thread),
      spaceId: world.id(space),
      userId: world.id(owner),
      ...extra,
    });
    if (group) {
      await world.insert("chat_groups", {
        id: world.id(id),
        spaceId: world.id(space),
        userId: world.id(owner),
        name,
        updatedAt: ago(1),
        ...columns,
      });
      for (const [at, of] of group.entries())
        await world.insert("chat_group_members", {
          id: world.id(`${id}-${at}`),
          groupId: world.id(id),
          botId: world.id(named(of)),
          createdAt: new Date(NOW - DAY + at),
        });
      await world.insert("threads", row({ groupId: world.id(id) }));
    } else {
      await world.bot(id, owner, space, columns);
      const shared = { id: world.id(member ? `${thread}-shared` : thread) };
      await world.insert("threads", row({ ...shared, botId: world.id(id) }));
      if (member)
        await world.insert(
          "threads",
          row({ memberBotId: world.id(id), memberUserId: world.id(member) }),
        );
    }
    const inIt = (of) => named(of ?? group?.[0] ?? name);
    const botOf = (of) => world.id(inIt(of));
    for (const [seq, [role, blocks, extra = {}]] of messages.entries()) {
      const { run, reply, of, ...further } = extra;
      const person = role !== "bot" && role !== "user" && world.id(role);
      await world.insert("messages", {
        id: world.id(`${id}-${seq}`),
        threadId: world.id(thread),
        seq,
        role: role === "bot" ? "bot" : "user",
        ...(role === "bot" && { botId: botOf(of) }),
        ...(person && { authorUserId: person }),
        ...(run && { runId: world.id(`${id}-${run}`) }),
        ...(reply !== undefined && { replyToMessageId: world.id(`${id}-${reply}`) }),
        blocks: json(blocks),
        createdAt: new Date(NOW - DAY + place++),
        ...further,
      });
    }
    for (const [
      name,
      { person = owner, source, retry, of, routine, prompt, parent, aside, ...extra },
    ] of Object.entries(runs)) {
      if (routine !== undefined)
        await world.insert("routines", {
          id: world.id(`${id}-routine`),
          spaceId: world.id(space),
          botId: botOf(of),
          userId: world.id(owner),
          name: "Work",
          prompt: "Work",
          crons: ["0 9 * * *"],
          inChat: routine,
          updatedAt: ago(1),
        });
      const beside = `${id}-${name}-chat`;
      if (aside)
        await world.insert("threads", row({ id: world.id(beside), helperBotId: botOf(of) }));
      await world.run(`${id}-${name}`, inIt(of), aside ? beside : thread, person, {
        spaceId: world.id(space),
        createdAt: new Date(NOW - 20_000 + place++),
        ...(source !== undefined && { sourceMessageId: world.id(`${id}-${source}`) }),
        ...(parent && { delegatedFromRunId: world.id(`${id}-${parent}`) }),
        ...(retry && { retryOfRunId: world.id(`${id}-${retry}`) }),
        ...(routine !== undefined && { routineId: world.id(`${id}-routine`) }),
        ...extra,
      });
      if (prompt !== undefined)
        await world.owner.query(`UPDATE "tasks" SET "prompt" = $2 WHERE "id" = $1`, [
          world.id(`task-${id}-${name}`),
          prompt,
        ]);
    }
    for (const [seq, [run, type, payload]] of events.entries())
      await world.insert("events", {
        id: world.id(`${id}-event-${seq}`),
        spaceId: world.id(space),
        threadId: world.id(thread),
        botId: botOf(),
        runId: world.id(`${id}-${run}`),
        seq,
        type,
        payload: json(payload),
        createdAt: new Date(NOW - DAY + place++),
      });
    for (const [kind, of = kind, status = of, more] of chat.effects ?? [])
      await world.insert("external_effects", {
        id: world.id(`${id}-effect-${kind}`),
        spaceId: world.id(space),
        runId: world.id(`${id}-run`),
        kind: of,
        status,
        idempotencyKey:
          of === "runtime_checkpoint"
            ? json([of, world.id(`${id}-run`)])
            : world.id(`${id}-${kind}`),
        request: {},
        result: { kept: 1 },
        createdAt: new Date(NOW - DAY + place++),
        updatedAt: ago(1),
        ...more,
      });
    for (const [seq, run] of chat.steering ?? [])
      await world.insert("steering_messages", {
        id: world.id(`${id}-steering-${seq}`),
        messageId: world.id(`${id}-${seq}`),
        botId: world.id(id),
        userId: world.id(owner),
        runId: world.id(`${id}-${run}`),
      });
    if (chat.pruned)
      await world.insert("pruned_message_nonces", {
        threadId: world.id(thread),
        clientNonce: chat.pruned,
        messageId: "gone",
        seq: 0,
      });
    if (chat.lesson)
      await world.insert("taught_skills", {
        id: world.id(`${id}-lesson`),
        spaceId: world.id(space),
        botId: world.id(id),
        userId: world.id(chat.lesson),
        goal: "Show it",
        status: "recording",
        updatedAt: ago(1),
      });
    if (side)
      await world.insert("messages", {
        id: world.id(`${id}-anchor`),
        threadId: world.id(thread),
        seq: 0,
        role: "bot",
        botId: world.id(id),
        blocks: json([text("Anchor")]),
        createdAt: new Date(NOW - DAY + place++),
      });
    await world.owner.query(
      `UPDATE "threads" SET "nextMessageSeq" = $2, "nextEventSeq" = $3 WHERE "id" = $1`,
      [world.id(thread), messages.length + (side ? 1 : 0), events.length],
    );
    for (const [name, columns] of Object.entries(chat.files ?? {}))
      await world.insert("artifacts", {
        id: world.id(`${id}-${name}`),
        spaceId: world.id(space),
        userId: world.id(owner),
        botId: group ? null : world.id(id),
        groupId: group ? world.id(id) : null,
        name,
        mimeType: "text/plain",
        size: 5,
        hash: "hash",
        storageKey: `${id}-${name}`,
        createdAt: new Date(NOW - DAY + place++),
        ...(typeof columns === "function" ? columns(world) : columns),
      });
    if (side)
      await world.insert("threads", {
        ...row({ id: world.id(`${id}-beside`) }),
        memberUserId: world.id(owner),
        sideChatOfMessageId: world.id(`${id}-anchor`),
      });
    const sealed = {
      messages: messages.map((_, seq) => ["message", `${id}-${seq}`, ["blocks"]]),
      runs: Object.keys(runs).map((name) => ["task", `task-${id}-${name}`, ["prompt"]]),
    };
    return (chat.sealed ?? []).flatMap((part) => sealed[part]);
  }

  return {
    named,
    /** The id of a part of a chat. */
    part: (world, name, part) => within(world, named(name))(part),
    /** Adds them, and answers which columns to seal. */
    async seed(world) {
      place = 0;
      const sealed = [];
      const entries = Object.entries(all);
      for (const [name, it] of entries.filter(([, { group }]) => !group))
        sealed.push(...(await add(world, name, it)));
      for (const [name, it] of entries.filter(([, { group }]) => group))
        sealed.push(...(await add(world, name, it)));
      return sealed;
    },
    /** A step in the chat, with what tells it apart from others as `name`. */
    step: (call, name, input, { as = owner, name: label = "", ...extra } = {}) => ({
      call,
      name: [call, name, as, label].join(" "),
      as,
      input: (world) => {
        const id = world.id(named(name));
        return { ...(all[name]?.group ? { groupId: id } : { botId: id }), ...input(world) };
      },
      ...extra,
    }),
  };
};

export const tables = ["runs", "tasks", "external_effects"];
const OF = `JOIN "threads" AS chat ON chat."id" = m."threadId" WHERE chat."spaceId" LIKE $1`;
const events = (
  seq,
) => `SELECT to_jsonb(m) - 'id' - 'payload' - 'runId' || jsonb_build_object('seq', ${seq}, 'run',
      (SELECT jsonb_build_array(run."trigger", run."status", run."userId", run."createdAt") FROM "runs" AS run
        WHERE run."id" = m."runId")) AS row FROM "events" AS m WHERE m."spaceId" LIKE $1`;
export const queries = {
  // What was drawn is told apart by what it belongs to. How many tokens the id of a file gives
  // depends on the world's tag.
  messages: `SELECT to_jsonb(m) - 'id' - 'blocks' - 'runId' - 'searchTokens' || jsonb_build_object(
      'tokens', CASE WHEN m."blocks"::text LIKE '%artifactId%' THEN sign(cardinality(m."searchTokens"))
        ELSE cardinality(m."searchTokens") END, 'run', (SELECT jsonb_build_array(run."trigger", run."status",
        run."sourceMessageId" = m."id", run."clientNonce" = 'send:' || m."id", run."userId", run."createdAt")
        FROM "runs" AS run WHERE run."id" = m."runId")) AS row FROM "messages" AS m ${OF}`,
  events: events('m."seq"'),
  steering: `SELECT to_jsonb(m) - 'id' - 'messageId' || jsonb_build_object('seq', said."seq", 'chat', said."threadId")
      AS row FROM "steering_messages" AS m JOIN "messages" AS said ON said."id" = m."messageId"
      WHERE m."botId" LIKE $1`,
  chats: `SELECT to_jsonb(m) AS row FROM "threads" AS m WHERE m."spaceId" LIKE $1`,
  reads: `SELECT to_jsonb(m) AS row FROM "thread_reads" AS m WHERE m."spaceId" LIKE $1`,
  groups: `SELECT to_jsonb(m) AS row FROM "chat_groups" AS m WHERE m."spaceId" LIKE $1`,
};
export const requests = (world) => [
  world.open("message", "blocks"),
  world.open("event", "payload"),
  world.open("task", "prompt"),
];
/** The same where several runs of a chat end at once: which of them is told first is up to the
 * database in the TypeScript API. */
export const endingTogether = {
  queries: {
    ...queries,
    events: events(`CASE WHEN m."type" <> 'run.cancelled' THEN m."seq" END`),
  },
  requests: (world) => {
    const [messages, payloads, prompts] = requests(world);
    return [messages, payloads.map((one) => JSON.stringify(one)).sort(), prompts];
  },
};
