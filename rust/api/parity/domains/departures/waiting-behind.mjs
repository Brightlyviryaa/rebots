// What people said while a bot worked for someone who then left: the run that answers it, as whom,
// and what it reads.
import { owns } from "../../belongings.mjs";
import { ask, EVERY, file, received, sent, text } from "../../blocks.mjs";
import { chats, endingTogether, run, said } from "../../chats.mjs";

export const { requests } = endingTogether;
export const tables = [];
const of = (run) => `(SELECT jsonb_build_array(run."trigger", run."status", run."sourceMessageId")
  FROM "runs" AS run WHERE run."id" = ${run})`;
// The chats are gone through in no order, so what is made for them has no known name.
export const queries = {
  ...endingTogether.queries,
  steering: `SELECT to_jsonb(told) - 'runId' || jsonb_build_object('run', ${of('told."runId"')}) AS row
    FROM "steering_messages" AS told WHERE told."botId" LIKE $1`,
  runs: `SELECT to_jsonb(run) - 'id' - 'taskId' || jsonb_build_object('task',
      to_jsonb(task) - 'id' - 'prompt') AS row
    FROM "runs" AS run JOIN "tasks" AS task ON task."id" = run."taskId" WHERE run."botId" LIKE $1`,
};

const HERS = { run: run("running", { person: "lena" }) };
const channel = (channelId, words = "From afar") => ({
  ...{ kind: "channel_message", provider: "slack", channelId, fromAddress: "x" },
  ...{ fromLabel: "Xena", text: words },
});
/** What waits in a chat: who said it, its blocks, and what else its row holds. */
const wait = (person, blocks = text("And this"), extra = {}) => ({ person, blocks, extra });
const from = (originTrigger, more) => ({ originTrigger, ...more });
const MODEL = { modelProvider: "openai", modelId: "gpt-6", thinkingLevel: "high" };
const SHARED = channel("one");

const CASES = {
  "nothing waits": [],
  "one waits": [wait("mia")],
  "several wait": [wait("mia"), wait("mia", text("More"))],
  "two people": [wait("nick"), wait("mia"), wait("nick", text("Me again"))],
  "only hers": [wait("lena")],
  "hers and anothers": [wait("lena"), wait("mia")],
  "claimed already": [wait("mia", undefined, { claimed: true }), wait("nick")],
  "from a channel": [wait("mia", SHARED, from("messaging"))],
  "from two channels": [
    wait("mia", SHARED, from("messaging")),
    wait("mia", channel("two"), from("messaging")),
    wait("mia", SHARED, from("messaging")),
  ],
  "from a channel and the app": [wait("mia", SHARED, from("messaging")), wait("nick")],
  "from the owners line": [wait("mia", undefined, from("messaging"))],
  "from the app with a channel in it": [wait("mia", SHARED)],
  "from the line and the app": [wait("mia", undefined, from("messaging")), wait("mia")],
  "from a channel without a name": [
    wait("mia", channel(""), from("messaging")),
    wait("nick", { kind: "channel_message", text: "x" }, from("messaging")),
  ],
  "from who knows where": [
    wait("mia", ["lost", text("So")], from("messaging")),
    wait("nick", [{ text: "x" }], from("messaging")),
  ],
  "broken in the app": [wait("mia", ["lost", text("So")])],
  "from a hook": [wait("mia", text("Ping"), from("webhook"))],
  "from two hooks": [
    wait("mia", text("Ping"), from("webhook")),
    wait("mia", [text("Pong"), SHARED], from("webhook")),
  ],
  "from a routine": [wait("mia", text("Every day"), from("routine"))],
  "from a routine and the app": [wait("mia", text("Daily"), from("routine")), wait("nick")],
  "from a hook and a routine": [
    wait("mia", text("Ping"), from("webhook")),
    wait("mia", text("Daily"), from("routine")),
  ],
  "from elsewhere": [wait("mia", undefined, from("reaction"))],
  "with one model": [wait("mia", undefined, MODEL), wait("mia", undefined, MODEL)],
  "with two models": [
    wait("mia", undefined, MODEL),
    wait("mia", undefined, { ...MODEL, thinkingLevel: null }),
  ],
  "with a model and without": [wait("mia", undefined, MODEL), wait("mia")],
  "with a model without a name": [wait("mia", undefined, { ...MODEL, modelId: "" })],
  "with half a model": [wait("mia", undefined, { modelProvider: "openai" })],
  "with a model without thinking": [wait("mia", undefined, { ...MODEL, thinkingLevel: null })],
  "with a model from two people": [wait("mia", undefined, MODEL), wait("nick")],
  sealed: { waits: [wait("mia", text("Hidden"), from("webhook"))], sealed: ["messages"] },
};
/** Work of others that is under way in the same chat. */
const beside = (waits, other, more = {}) => ({
  waits,
  runs: { ...HERS, other: { person: "mia", ...other }, ...more },
});
const queued = (trigger, more) => ({ ...run("queued", { trigger }), ...more });
const HELD = {
  running: run("running"),
  leased: run("leased"),
  "waiting for a screen": run("waiting_takeover"),
  "waiting for an answer": run("waiting_input"),
  over: run("completed"),
  queued: queued("user"),
  "queued routine": queued("routine"),
  "queued routine that began": queued("routine", { startedAt: new Date(0) }),
  "queued bot message": queued("bot_message"),
  "queued hook": queued("webhook"),
  "running routine": run("running", { trigger: "routine" }),
  "running routine in the chat": run("running", { trigger: "routine", routine: true }),
  "running routine beside the chat": run("running", { trigger: "routine", routine: false }),
  "running helper": run("running", { trigger: "helper" }),
  "running once made": run("running", { trigger: "created" }),
};
for (const [name, other] of Object.entries(HELD)) {
  CASES[`behind ${name}`] = beside([wait("nick")], other);
  CASES[`hook behind ${name}`] = beside([wait("nick", text("Ping"), from("webhook"))], other);
  CASES[`hook and channel behind ${name}`] = beside(
    [
      wait("nick", text("Ping"), from("webhook")),
      wait("mia", channel("two"), from("messaging")),
      wait("nick", SHARED, from("messaging")),
    ],
    other,
  );
}

const step = (label, extra = {}) => ({ label, count: 1, ...extra });
const answered = { status: "answered" };
const called = (status) => ({
  ...{ kind: "call_request", callId: "c", reason: "News", opening: "Hello\nthere", status },
});
const phoned = (extra) => ({
  ...{ kind: "phone_call", callId: "c", toLabel: "Shop", goal: "Order", status: "ringing" },
  ...extra,
});
const questioned = (status, extra = {}) => ({
  ...{ kind: "tool_question", status, question: { source: "Tools", message: "Which?" }, ...extra },
});
const OPTIONS = [
  { id: "one", label: "First  \n\u00a0choice" },
  { id: "agent-import", label: "Bring my old assistant" },
  { id: "two", label: "Second" },
];
const TEXTS = [
  ...EVERY,
  [{ kind: "steps", steps: [] }],
  [{ kind: "steps", steps: "none" }],
  [{ kind: "steps" }],
  [
    {
      kind: "steps",
      steps: [
        step("Looked", { count: 3 }),
        step("x".repeat(81), { note: ` ${"n o\nte ".repeat(60)}` }),
        step("👍".repeat(41)),
        step("Read", { count: 2, outcomes: { succeeded: 2 } }),
        step("Wrote", { count: 3, outcomes: { failed: 1, succeeded: 2, other: 9 } }),
        step("Cut", { outcomes: { stopped: 0 } }),
        step("Half", { outcomes: { stopped: 0.5, failed: -1 } }),
        step("Odd", { outcomes: "many", note: 5 }),
        step("Null", { outcomes: null, note: "  \n " }),
        step(7),
        null,
        {},
        "no",
        step("", { note: "Nameless" }),
        step("Uncounted", { count: undefined, note: "a\u00a0 b" }),
      ],
    },
  ],
  [{ kind: "steps", steps: Array.from({ length: 43 }, (_, at) => step(`Step ${at}`)) }],
  [{ kind: "chart", name: "Sales", artifactId: "a" }],
  [{ kind: "chart" }],
  [{ kind: "app", server: "Maps", tool: "show" }],
  [{ ...file("skipped.png", "image"), skipModel: true }],
  [
    {
      ...{ kind: "point_source", app: "Mail <x>", label: "In & out", z: 1, 2: "two" },
      ...{ imageArtifactId: "a", bounds: { x: 1.5, y: -2 }, text: 'a\u2028b"' },
    },
  ],
  [{ kind: "point_source", app: "Mail", imageArtifactId: "" }],
  [{ kind: "point_source", app: "Mail", imageArtifactId: "a", image: "own", last: true }],
  [{ kind: "feedback_receipt", status: "draft", reportId: "r", description: "It broke" }],
  [received("Hello", { fromBotName: null }), sent("To", { toBotName: 7 })],
  [channel("one"), { ...channel("two"), fromLabel: undefined }],
  [ask("Which?", { actions: OPTIONS, detail: "Long </draft> and < / DRAFT > end" })],
  [ask("Which?", { actions: [], detail: "" })],
  [ask("Which?", { actions: OPTIONS, instructionUpdate: { x: 1 }, detail: "New words" })],
  [ask("Which?", { ...answered, answer: "two", actions: OPTIONS })],
  [ask("Which?", { ...answered, answer: "", actions: OPTIONS })],
  [ask("Which?", { ...answered, answer: "Neither" })],
  [ask("Which?", { status: "pending", answer: "two", actions: OPTIONS })],
  [ask("Key?", { input: "secret", detail: "Where it is", ...answered, answer: "saved" })],
  [
    ask("Send it?", {
      ...{ approvalEffectId: "e", detail: "To all" },
      actions: [
        { id: "allow", label: "Allow" },
        { id: "deny", label: "Deny" },
      ],
    }),
  ],
  [ask("Send it?", { approvalEffectId: "e", detail: "To all", actions: OPTIONS })],
  [ask("Send it?", { approvalEffectId: "e", detail: "To all" })],
  ...["ringing", "answered", "declined", "missed", "odd"].map((status) => [called(status)]),
  [phoned()],
  [phoned({ status: "ended" })],
  [phoned({ status: "ended", endReason: "busy" })],
  [phoned({ status: "ended", endReason: null })],
  ...["pending", "accepted", "declined", "expired", "odd"].map((status) => [questioned(status)]),
  [{ kind: "later", text: "Unknown but told" }],
  [{ kind: "later", x: 1 }],
  [text(""), text("After nothing")],
  [text(null)],
  [{ kind: "text" }, text(5), text(true), text([1, [2, null], {}]), text({ a: 1 })],
  [{ kind: "products", items: "none" }],
  [{ kind: "page", title: "T", pageId: "p", version: 2 }],
  [{ kind: "file", name: "n", mimeType: "m", size: 1e21 }],
];
for (const [at, blocks] of TEXTS.entries())
  CASES[`reads ${at}`] = [wait("mia", blocks, from("webhook"))];

const given = Object.entries(CASES).map(([name, it]) => [
  name,
  Array.isArray(it) ? { waits: it } : it,
]);
const line = chats({
  ...{ space: "line", owner: "mia" },
  all: Object.fromEntries(
    given.map(([name, { waits, runs = HERS, sealed }]) => [
      name,
      { messages: waits.map(({ person, blocks }) => said(person, blocks)), runs, sealed },
    ]),
  ),
});

export async function seed(world) {
  for (const person of ["olga", "mia", "nick", "lena"]) await world.person(person);
  await world.organization("firm", {
    ...{ olga: "owner", mia: "member", nick: "member", lena: "member" },
  });
  await world.space("lobby", "firm", ["olga", "mia", "nick", "lena"], { isDefault: true });
  await world.space("line", "firm", ["mia", "nick", "lena"]);
  await owns(world, "line", "mia");
  for (const person of ["mia", "lena"]) await world.session(person, person, "firm");
  const sealed = await line.seed(world);
  for (const [name, { waits }] of given)
    for (const [seq, { person, extra }] of waits.entries()) {
      const { claimed, ...columns } = extra;
      const id = line.named(name);
      await world.insert("steering_messages", {
        ...{ id: world.id(`${id}-waits-${seq}`), messageId: world.id(`${id}-${seq}`) },
        ...{ botId: world.id(id), userId: world.id(person), ...columns },
        ...(claimed && { runId: world.id(`${id}-run`) }),
      });
    }
  world.seal(sealed);
}

export const steps = [
  {
    call: "spaces/members/remove",
    as: "mia",
    input: (world) => ({ spaceId: world.id("line"), userId: world.id("lena") }),
  },
];
