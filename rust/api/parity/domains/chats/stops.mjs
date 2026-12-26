// Work that members stop: with the button, on a helper's card, as a run of a routine, and by saying so.
import { ALLOW, ask, text } from "../../blocks.mjs";
import {
  asking,
  atWork,
  bot,
  tables as byOwner,
  chats,
  endingTogether,
  run,
  said,
} from "../../chats.mjs";
import { queries as byComputer, computer, lease } from "../../computers.mjs";
import { ago, DAY, NOW } from "../../world.mjs";
import { choice, connect, key } from "../models/models.mjs";

export const { requests } = endingTogether;
export const tables = [...byOwner, "routines"];
export const queries = {
  ...endingTogether.queries,
  ...byComputer,
  attempts: `SELECT to_jsonb(attempt) AS row FROM "attempts" AS attempt WHERE attempt."runId" LIKE $1`,
};

const SPACE = "stops";
const HI = said("sue", text("Hi"));
const SAM = { as: "sam" };
const HANDED = { native: false };
const helperCard = (extra = {}) => ({
  kind: "subagent",
  agentId: "helper",
  name: "Scout",
  task: "Look around",
  status: "running",
  ...extra,
});
const HELPER = { trigger: "helper", source: 1, parent: "run", aside: true };
/** A helper that `run` started, whose card is message 1. */
const helped = (more = {}, blocks = [helperCard()], chat = {}) => ({
  messages: [HI, bot([blocks].flat(), { run: "run" })],
  runs: { run: run("completed", { source: 0 }), helper: run("running", { ...HELPER, ...more }) },
  ...chat,
});
const HELPERS = {
  "helper works": helped(),
  "helper waits": helped({ status: "queued" }),
  "helper asks": helped({ status: "waiting_input" }),
  "helper is far": helped(
    {},
    helperCard({ progress: "Half", activity: [{ label: "x", count: 1 }] }),
  ),
  "helper is done": helped(
    { status: "completed" },
    helperCard({ status: "completed", result: "A" }),
  ),
  "helper failed quietly": helped({ status: "failed" }),
  "helper answered": helped({ botOutcomeReturnedAt: ago(0.1) }),
  "helper of sam": helped({ person: "sam" }),
  "helper among words": helped({}, [
    text("I sent"),
    helperCard(),
    helperCard({ name: "B" }),
    "odd",
  ]),
  "helper with a plain card": helped({}, text("I sent one")),
  "helper in secret": helped({}, [helperCard()], { sealed: ["messages", "runs"] }),
  "helper beside work": {
    ...helped(),
    runs: { run: run("running", { source: 0 }), helper: run("running", HELPER) },
  },
  "two helpers": {
    messages: [HI, bot(helperCard()), bot(helperCard({ name: "Second" }))],
    runs: {
      run: run("running", { source: 0 }),
      helper: run("running", HELPER),
      second: run("leased", { ...HELPER, source: 2 }),
    },
  },
  "helpers of one card": {
    messages: [HI, bot(helperCard())],
    runs: {
      run: run("completed", { source: 0 }),
      helper: run("running", HELPER),
      second: run("queued", HELPER),
    },
  },
};
const progress = [
  ["run", "thread.progress", { delta: "Writing" }],
  ["run", "thread.meta", { activity: { thinking: true } }],
  ["run", "thread.meta", { activity: { thinking: false } }],
  ["run", "thread.meta", { activity: { thinking: true, tool: "web" } }],
  ["run", "thread.meta", { title: "Work" }],
  ["other", "thread.progress", { delta: "Done" }],
];
const OWN = { owner: { conversationMode: "private" }, member: "sue" };
const works = (more = {}, chat = {}) => ({
  messages: [HI],
  runs: { run: run("running", more) },
  ...chat,
});
const ROUTINE = { trigger: "routine", routine: true };
const STATES = {
  ...atWork("sue", "sam"),
  ...asking("sue", "sam"),
  ...HELPERS,
  rests: { messages: [HI] },
  empty: {},
  "has finished": works({ status: "completed" }),
  "runs a routine": works(ROUTINE),
  "runs a routine and more": {
    messages: [HI],
    runs: { run: run("running", ROUTINE), other: run("queued") },
  },
  "tells how it goes": {
    messages: [HI],
    runs: { run: run("running"), other: run("completed") },
    events: progress,
  },
  "was told more": {
    messages: [HI, said("sue", text("And")), said("sam", text("Then"))],
    runs: { run: run("running") },
    steering: [
      [1, "run"],
      [2, "run"],
    ],
  },
  "is held": works({ leaseOwner: "worker", leaseExpiresAt: ago(-1), checkpoint: "far" }),
  "works in secret": works({}, { sealed: ["messages", "runs"] }),
  "has a computer off": works(),
  "has a computer on": works(),
  "shows a lesson": works({}, { lesson: "sue" }),
};
/** Each in a chat of its own for every way to stop it. */
const copies = (states, ways) =>
  Object.fromEntries(
    Object.entries(states).flatMap(([state, chat]) =>
      ways.map((way) => [
        `${state} ${way}`,
        {
          ...chat,
          runs: Object.fromEntries(
            Object.entries(chat.runs ?? {}).map(([name, { clientNonce, ...run }]) => [
              name,
              { ...run, ...(clientNonce && { clientNonce: clientNonce + way }) },
            ]),
          ),
        },
      ]),
    ),
  );
const WAYS = ["by the button", "for sam", "by a word", "by a word of sam"];

const GROUP = ["ada", "bo", "cy"];
const inGroup = (runs = {}, messages = [], more = {}) => ({
  group: GROUP,
  messages: [HI, bot(text("I am Ada"), { of: "ada" }), ...messages],
  runs,
  ...more,
});
const GROUPS = {
  "all rest": inGroup(),
  "ada works": inGroup({ run: run("running", { of: "ada" }) }),
  "all work": inGroup({
    run: run("running", { of: "ada" }),
    other: run("queued", { of: "bo", person: "sam" }),
    third: run("waiting_input", { of: "cy", trigger: "created" }),
  }),
  "bo runs a routine": inGroup({ run: run("running", { of: "bo", ...ROUTINE }) }),
  "ada has a helper": inGroup(
    { run: run("running", { ...HELPER, of: "ada", source: 2, parent: undefined }) },
    [bot(helperCard(), { of: "ada" })],
  ),
  "one who left works": inGroup({ run: run("running", { of: "dee" }) }),
  "all were told more": inGroup({ run: run("running", { of: "ada" }) }, [
    said("sue", text("And")),
    said("sam", text("Then")),
  ]),
};
const CHATS = {
  // The bots of the groups.
  ...Object.fromEntries(["ada", "bo", "cy", "dee"].map((name) => [name, {}])),
  ...copies(STATES, WAYS),
  ...copies(HELPERS, ["by its card", "by its card for sam"]),
  ...copies(GROUPS, WAYS),
  "own work": works({}, OWN),
  "own work by a word": works({}, OWN),
  "sams own work": works({ person: "sam" }, { ...OWN, member: "sam" }),
  "archived work": works({}, { owner: { archivedAt: ago(1) } }),
  hidden: works({}, { owner: { access: "selected" } }),
  side: { side: true, runs: { run: run("running") } },
  "archived group": {
    ...inGroup({ run: run("running", { of: "ada" }) }),
    owner: { archivedAt: ago(1) },
  },
  "without a model": works({ person: "sid" }),
  "works by a longer word": works(),
  "works by other words": works(),
  "works by a file": works({}, { files: { "notes.txt": {} } }),
  "group with a computer on": inGroup({ run: run("running", { of: "ada" }) }),
  routines: { messages: [HI] },
  "private routines": { ...OWN, messages: [HI] },
  "routines of sam": { ...OWN, member: "sam", messages: [HI] },
};
const { named, part, seed: add, step } = chats({ space: SPACE, owner: "sue", all: CHATS });

/** Runs of routines by name: the chat, and what of it differs. */
const RUNS = {
  daily: ["routines", {}],
  asking: ["routines", { status: "waiting_input" }],
  over: ["routines", { status: "completed" }],
  sams: ["routines", { person: "sam" }],
  unnamed: ["routines", { routine: { name: "" } }],
  own: ["private routines", { routine: { memberUserId: "sue" } }],
  "of sam": ["routines of sam", { person: "sam", routine: { memberUserId: "sam" } }],
};

export async function seed(world) {
  for (const person of ["sue", "sam", "sid", "zoe"]) await world.person(person);
  await world.organization("stops-org", { sue: "owner", sam: "member", sid: "member" });
  await world.organization("zoes-org", { zoe: "owner" });
  await world.space(SPACE, "stops-org", ["sue", "sam", "sid"], { isDefault: true });
  await world.space("zoes", "zoes-org", ["zoe"], { isDefault: true });
  for (const person of ["sue", "sam", "sid"]) await world.session(person, person, "stops-org");
  await world.session("zoe", "zoe", "zoes-org");
  for (const person of ["sue", "sam"]) {
    await connect(world, person, ["openai", key()], 0);
    await choice(world, person, { provider: "openai", modelId: "gpt-6-luna", credentialId: 0 });
  }
  const sealed = await add(world);

  for (const way of WAYS) {
    for (const [name, columns] of [
      ["has a computer off", {}],
      ["has a computer on", { providerRef: "ref", state: "running" }],
    ]) {
      const bot = named(`${name} ${way}`);
      await computer(world, SPACE, "sue", bot, columns);
      await lease(world, bot, bot, `${bot}-run`);
    }
    const held = named(`is held ${way}`);
    for (const [fence, status, finishedAt] of [
      [1, "failed", ago(1)],
      [2, "running", null],
    ])
      await world.insert("attempts", {
        id: world.id(`${held}-attempt-${fence}`),
        runId: world.id(`${held}-run`),
        fence,
        status,
        startedAt: ago(1),
        finishedAt,
      });
    // What the bot was told in another chat stays.
    const told = named(`was told more ${way}`);
    await world.insert("steering_messages", {
      id: world.id(`${told}-elsewhere`),
      messageId: part(world, "rests by the button", 0),
      botId: world.id(told),
      userId: world.id("sue"),
    });
    // And so does what somebody was told who left the group.
    const group = `all were told more ${way}`;
    for (const [at, name] of ["ada", "bo", "dee"].entries())
      await world.insert("steering_messages", {
        id: part(world, group, `told-${name}`),
        messageId: part(world, group, 2 + (at % 2)),
        botId: world.id(named(name)),
        userId: world.id("sue"),
      });
  }
  await computer(world, SPACE, "sue", named("ada"), { providerRef: "ref", state: "running" });
  await lease(world, named("ada"), named("ada"), `${named("group with a computer on")}-run`);

  // What a helper asked for in its own chat.
  for (const way of [...WAYS, "by its card", "by its card for sam"]) {
    const helper = named(`helper asks ${way}`);
    const blocks = [
      ask("Send it?", { status: "pending", approvalEffectId: "effect", actions: ALLOW }),
      ask("Send it?", { status: "answered", answer: "allow", approvalEffectId: "other" }),
      ask("Which?", { status: "pending" }),
      text("Well"),
    ];
    for (const [seq, extra] of [{}, { runId: null }, { role: "user", botId: null }].entries())
      await world.insert("messages", {
        id: world.id(`${helper}-aside-${seq}`),
        threadId: world.id(`${helper}-helper-chat`),
        seq,
        role: "bot",
        botId: world.id(helper),
        runId: world.id(`${helper}-helper`),
        blocks: JSON.stringify(seq === 1 ? blocks.slice(2) : blocks),
        createdAt: new Date(NOW - DAY / 2 + seq),
        ...extra,
      });
    await world.owner.query(`UPDATE "threads" SET "nextMessageSeq" = 3 WHERE "id" = $1`, [
      world.id(`${helper}-helper-chat`),
    ]);
  }

  let place = 0;
  for (const [name, [chat, { person = "sue", routine = {}, ...more }]] of Object.entries(RUNS)) {
    const { memberUserId, ...columns } = routine;
    const id = `stops-routine-${name.replaceAll(" ", "-")}`;
    await world.insert("routines", {
      id: world.id(id),
      spaceId: world.id(SPACE),
      botId: world.id(named(chat)),
      userId: world.id(person),
      name: `The ${name}`,
      prompt: "Work",
      crons: ["0 9 * * *"],
      updatedAt: ago(1),
      ...(memberUserId && { memberUserId: world.id(memberUserId) }),
      ...columns,
    });
    place += 1;
    await world.run(`${id}-run`, named(chat), `${named(chat)}-chat`, person, {
      spaceId: world.id(SPACE),
      trigger: "routine",
      status: "running",
      routineId: world.id(id),
      createdAt: new Date(NOW - 5_000 + place),
      ...more,
    });
  }
  world.seal(sealed);
}

let count = 0;
const nothing = () => ({});
const stop = (name, extra) => step("threads/stop", name, nothing, extra);
const say = (name, words, extra = {}) => {
  count += 1;
  const given = typeof words === "string" ? { text: words } : words;
  const input = (world) =>
    typeof given === "function" ? given((id) => part(world, name, id)) : given;
  return step("threads/send", name, input, { ...extra, name: `${count}` });
};
const onCard = (name, at, extra = {}) =>
  step(
    "threads/stopHelper",
    name,
    (world) => ({ messageId: typeof at === "function" ? at(world) : part(world, name, at) }),
    { name: String(at), ...extra },
  );
const PASSED = /^has a computer on/;
const handed = (name) => (PASSED.test(name) ? HANDED : {});
const inEveryWay = (states) =>
  Object.keys(states).flatMap((state) => [
    stop(`${state} by the button`, handed(state)),
    stop(`${state} for sam`, { ...handed(state), ...SAM }),
    say(`${state} by a word`, "stop", handed(state)),
    say(`${state} by a word of sam`, "Stop!", { ...handed(state), ...SAM }),
  ]);
const stopRun = (name, { as = "sue", ...given } = {}) => ({
  call: "routines/stopRun",
  name: `routines/stopRun ${name} ${as} ${Object.values(given)}`,
  as,
  input: (world) => {
    const id = world.id(`stops-routine-${name.replaceAll(" ", "-")}`);
    return {
      botId: world.id(named(RUNS[name][0])),
      routineId: id,
      runId: `${id}-run`,
      ...Object.fromEntries(Object.entries(given).map(([key, of]) => [key, world.id(of)])),
    };
  },
});

export const steps = [
  ...inEveryWay(STATES),
  ...inEveryWay(GROUPS),
  // Once more finds nothing.
  stop("own by the button"),
  stop("all work by the button"),
  stop("own work", SAM),
  stop("own work"),
  say("own work by a word", "stop"),
  stop("sams own work"),
  stop("sams own work", SAM),
  stop("archived work"),
  stop("archived group"),
  stop("hidden", SAM),
  stop("hidden"),
  stop("rests by the button", { as: "zoe" }),
  step("threads/stop", "side", (world) => ({ sideThreadId: part(world, "side", "beside") })),
  stop("side"),
  { call: "threads/stop", name: "threads/stop nothing", as: "sue", input: nothing },
  { call: "threads/stop", name: "threads/stop unknown", as: "sue", input: () => ({ botId: "x" }) },
  say("without a model", "stop", { as: "sid" }),
  say("without a model", "stop", { as: "sid" }),
  say("works by a longer word", "please stop"),
  say("works by other words", "go on"),
  say("works by a file", (id) => ({ text: "stop", artifactIds: [id("notes.txt")] })),
  stop("group with a computer on", HANDED),

  ...Object.keys(HELPERS).flatMap((state) => [
    onCard(`${state} by its card`, 1),
    onCard(`${state} by its card for sam`, 1, SAM),
  ]),
  onCard("two helpers by its card", 2),
  onCard("helper works by its card", 1),
  onCard("helper works by its card", 0),
  onCard("helper works by its card", () => "nothing"),
  onCard("helper beside work by its card", (world) => part(world, "two helpers for sam", 1)),
  onCard("ada has a helper by the button", 2),

  ...Object.keys(RUNS).flatMap((name) => [stopRun(name, SAM), stopRun(name)]),
  stopRun("daily"),
  stopRun("daily", { runId: "stops-routine-sams-run" }),
  stopRun("daily", { routineId: "stops-routine-sams" }),
  stopRun("daily", { botId: named("rests by the button") }),
  stopRun("daily", { botId: named("hidden"), ...SAM }),
  stopRun("daily", { as: "zoe" }),
];
