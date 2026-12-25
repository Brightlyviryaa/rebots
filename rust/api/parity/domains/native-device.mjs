import { createHash } from "node:crypto";
import { text } from "../blocks.mjs";
import { workspace } from "../workspace.mjs";
import { ago, NOW } from "../world.mjs";
import { within } from "./models/models.mjs";

const { createSealedBoxKey } = await workspace("@rakazo/core/node/sealed-box");

const uuid = (last) => `11111111-1111-4111-8111-11111111111${last}`;
const MAC = `mac-v1:${uuid(1)}`;
const PHONE = uuid(2);
const digest = (key) =>
  `${key === MAC ? "mac-v1:" : ""}${createHash("sha256").update(key).digest("hex")}`;
const soon = (seconds) => new Date(NOW + seconds * 1000);
const HOUR = 3600;
const named = (name) => `native-${name}`;

const desktop = (as = "ann", space = "native") => ({
  as,
  headers: (world) => ({ ...within(space).headers(world), "sec-rakazo-native-device": "1" }),
});
const mobile = {
  headers: (world) => ({
    ...within("native").headers(world),
    authorization: `Bearer ${world.token("ann")}`,
    origin: "rakazo://",
  }),
};

const CALENDAR = { source: "device", accountId: "a", calendarId: "c" };
const LIST = { accountId: "a", listId: "l" };
const AT = "2026-01-02T03:04:05Z";
const reads = (action, input = {}) => ({ action, input });
const calendars = reads("list_calendars", { source: "device" });
const event = (extra) => ({
  id: "e",
  calendar: CALENDAR,
  title: "Lunch",
  start: AT,
  end: "2026-01-02",
  allDay: false,
  ...extra,
});
const calendar = (extra) => ({
  ...CALENDAR,
  name: "Work",
  accountName: "Me",
  writable: true,
  ...extra,
});
const mail = (extra) => ({
  messageId: "m",
  mailbox: "inbox",
  account: "me",
  from: "Bob",
  subject: "Hi",
  receivedAt: AT,
  to: [],
  cc: [],
  text: "Hello",
  ...extra,
});
const said = (id) => ({ id: "1", chat: { id, name: "Bob" }, from: "me", text: "Hi", service: "x" });
const note = { id: "n", title: "Note", folder: "All", modifiedAt: AT, extra: 1 };
const reminders = (count) => ({
  lists: Array.from({ length: count }, () => ({
    ...LIST,
    name: "Home",
    accountName: "Me",
    writable: false,
  })),
});
const window = { from: AT, to: "2026-01-03T03:04:05Z" };
const timing = { allDay: true, start: "2026-01-02", end: "2026-01-03", timeZone: "UTC" };

/** What was asked, and each thing a device may say to it. */
const ASKED = [
  [calendars, [{ calendars: [calendar()] }, { calendars: [calendar({ source: "connected" })] }]],
  [
    reads("list_calendars", { source: "device", accountId: "a" }),
    [{ calendars: [calendar({ accountId: "b" })] }, { calendars: [], truncated: true }, undefined],
  ],
  [
    reads("list_calendar_events", { calendar: CALENDAR, window }),
    [
      { events: [event()] },
      { events: [event(), event({ calendar: { ...CALENDAR, calendarId: "d" } })] },
      { events: [event({ start: "soon" })] },
    ],
  ],
  [
    reads("create_calendar_event", { calendar: CALENDAR, event: { title: "Lunch", timing } }),
    [
      { id: "e", calendar: CALENDAR },
      { id: "e", calendar: { ...CALENDAR, accountId: "b" } },
      { id: "", calendar: CALENDAR },
    ],
  ],
  [
    reads("list_reminders"),
    [reminders(2), { ...reminders(1), reminders: [] }, { lists: [], truncated: false }],
  ],
  [
    reads("list_reminders", { list: LIST }),
    [
      { ...reminders(1), reminders: [{ id: "r", title: "Milk\u0000", due: "2026-01-02" }] },
      reminders(2),
      { lists: [{ ...reminders(1).lists[0], listId: "k" }] },
    ],
  ],
  [
    reads("create_reminder", { list: LIST, title: "Milk" }),
    [
      { id: "r", list: LIST },
      { id: "r", list: { ...LIST, listId: "k" } },
    ],
  ],
  [
    reads("complete_reminder", { list: LIST, reminderId: "r" }),
    [
      { id: "r", list: LIST },
      { id: "s", list: LIST },
    ],
  ],
  [reads("search_notes", { query: "x" }), [{ notes: [note] }, { notes: "none" }]],
  [
    reads("read_note", { noteId: "n" }),
    [
      { ...note, text: "Words" },
      { ...note, id: "o", text: "" },
    ],
  ],
  [reads("create_note", { title: "T", text: "" }), [note, {}]],
  [
    reads("search_contacts", { query: "x" }),
    [{ contacts: [{ name: "B", emails: [], phones: [] }] }],
  ],
  [reads("search_mac_mail", { query: "x" }), [{ messages: [mail()] }]],
  [
    reads("read_mac_mail", { messageId: "m" }),
    [mail(), mail({ mailbox: "sent" }), mail({ messageId: "n" })],
  ],
  [
    reads("read_mac_mail", { messageId: "m", copyId: "c", mailbox: "sent", account: "me" }),
    [
      mail({ copyId: "c", mailbox: "sent" }),
      mail({ copyId: "d", mailbox: "sent" }),
      mail({ copyId: "c", mailbox: "sent", account: "you" }),
    ],
  ],
  [
    reads("draft_mac_mail", { to: ["a@e.example"], subject: "S", text: "T" }),
    [{ subject: "S" }, { subject: 1 }],
  ],
  [
    reads("get_current_location"),
    [{ latitude: 1.5, longitude: -2, capturedAt: AT }, { latitude: 91 }],
  ],
  [reads("read_mac_messages"), [{ messages: [said("a"), said("b")] }]],
  [
    reads("read_mac_messages", { chat: "a" }),
    [{ messages: [said("a")] }, { messages: [said("b")] }],
  ],
  [reads("send_mac_message", { chat: "a", text: "Hi" }), [{ chat: "a" }, { chat: "b" }]],
];
const ANSWERS = [
  ...ASKED.flatMap(([operation, answers]) =>
    answers.map((data) => [operation, { status: "ok", data }]),
  ),
  ...["denied", "uncertain", "expired"].flatMap((status) =>
    [calendars, ASKED[3][0]].map((operation) => [operation, { status, detail: "Why" }]),
  ),
  [calendars, { status: "never" }],
];
/** Where a person is is sealed to the id of the request, which is a key of the run that waits. */
const boxes = new Map();
const answerId = (world, index) => {
  const id = world.id(named(`answer-${index}`));
  if (ANSWERS[index][0].action !== "get_current_location") return id;
  if (!boxes.has(id)) boxes.set(id, createSealedBoxKey());
  return boxes.get(id).publicKey;
};

/** Runs a device may or may not answer for, and what is told apart in each. */
const RUNS = {
  mac: {},
  phone: { key: PHONE },
  sealed: { sealed: true },
  late: { request: { expiresAt: soon(HOUR) } },
  near: { request: { expiresAt: soon(200) } },
  begun: { request: { status: "claimed", expiresAt: soon(105), result: { attemptId: uuid(5) } } },
  "begun-long-ago": {
    request: { status: "claimed", expiresAt: soon(95), result: { attemptId: uuid(5) } },
  },
  "begun-plain": { request: { status: "claimed" } },
  finished: { request: { status: "finished", result: { status: "denied" } } },
  expired: { request: { expiresAt: ago(1) } },
  odd: { request: { operation: { action: "dance" } } },
  empty: { request: { operation: null } },
  completed: { run: { status: "completed" } },
  waiting: { run: { status: "waiting_input" } },
  unheld: { run: { leaseOwner: null } },
  lapsed: { run: { leaseExpiresAt: ago(1) } },
  "follow-up": { run: { trigger: "follow_up" } },
  "follow-up-phone": { key: PHONE, run: { trigger: "follow_up" } },
  message: { run: { trigger: "bot_message" } },
  delegated: { run: { delegatedFromRunId: "someone" } },
  authorless: { source: { authorUserId: null } },
  "by-bot": { source: { role: "bot" } },
  "other-session": { source: { nativeCalendarSessionId: "other" } },
  "other-key": { source: { nativeCalendarDeviceDigest: digest(PHONE) } },
  "asked-elsewhere": { request: { deviceDigest: digest(PHONE) } },
  "asked-before": { request: { sessionId: "other" } },
  archived: { bot: { archivedAt: ago(1) } },
  steered: { steer: {} },
  "steered-away": { steer: { nativeCalendarDeviceDigest: digest(PHONE) } },
  "steered-session": { steer: { nativeCalendarSessionId: "other" } },
  "steered-nowhere": { steer: { nativeCalendarSessionId: null } },
  "steered-begun": {
    steer: { nativeCalendarSessionId: null },
    request: { status: "claimed", operation: ASKED[3][0] },
  },
  "steered-begun-read": {
    steer: { nativeCalendarSessionId: null },
    request: { status: "claimed" },
  },
  helper: { thread: "helperBotId" },
  member: { thread: "memberBotId" },
  "member-phone": { key: PHONE, thread: "memberBotId" },
  group: { thread: "groupId" },
  shared: { space: "home" },
  "in-company": { space: "native-mine" },
};

export async function seed(world) {
  await world.organization("native", { ann: "owner" });
  await world.space("native", "native", ["ann"], { isDefault: true });
  await world.space("native-mine", "org", ["ann"]);
  const session = world.id("session-ann");
  for (const space of ["native", "native-mine"]) {
    const scope = JSON.stringify([world.id(space), world.id("ann"), session]);
    world.marks.push(createHash("sha256").update(scope).digest("hex"));
  }
  const chat = async (name, settings = {}) => {
    const { key = MAC, space = "native", source = {}, run = {}, steer } = settings;
    const at = { spaceId: world.id(space) };
    await world.bot(named(name), "ann", space, settings.bot);
    if (settings.thread === "groupId")
      await world.insert("chat_groups", {
        id: world.id(named(`${name}-group`)),
        ...at,
        userId: world.id("ann"),
        name: "Group",
        updatedAt: ago(1),
      });
    const holder = settings.thread ?? "botId";
    await world.insert("threads", {
      id: world.id(named(`${name}-chat`)),
      ...at,
      userId: world.id("ann"),
      [holder]: world.id(named(holder === "groupId" ? `${name}-group` : name)),
      ...(holder === "memberBotId" && { memberUserId: world.id("ann") }),
    });
    const said = {
      role: "user",
      blocks: JSON.stringify([text("Look")]),
      threadId: world.id(named(`${name}-chat`)),
      authorUserId: world.id("ann"),
      nativeCalendarSessionId: session,
      nativeCalendarDeviceDigest: digest(key),
    };
    await world.insert("messages", {
      id: world.id(named(`${name}-0`)),
      seq: 0,
      ...said,
      ...source,
    });
    await world.run(named(`${name}-run`), named(name), named(`${name}-chat`), "ann", {
      ...at,
      status: "running",
      leaseOwner: "worker",
      leaseExpiresAt: soon(HOUR),
      sourceMessageId: world.id(named(`${name}-0`)),
      ...run,
    });
    if (!steer) return;
    await world.insert("messages", { id: world.id(named(`${name}-1`)), seq: 1, ...said, ...steer });
    await world.insert("steering_messages", {
      id: world.id(named(`${name}-steer`)),
      messageId: world.id(named(`${name}-1`)),
      botId: world.id(named(name)),
      userId: world.id("ann"),
      runId: world.id(named(`${name}-run`)),
    });
  };
  const ask = (id, name, settings = {}) =>
    world.insert("native_calendar_requests", {
      id,
      runId: world.id(named(`${name}-run`)),
      spaceId: world.id(settings.space ?? "native"),
      userId: world.id("ann"),
      sessionId: session,
      deviceDigest: digest(settings.key ?? MAC),
      status: "pending",
      operation: JSON.stringify(calendars),
      expiresAt: soon(HOUR),
      ...settings.request,
    });
  await chat("many");
  for (const [index, [operation]] of ANSWERS.entries())
    await ask(answerId(world, index), "many", {
      request: { status: "claimed", operation: JSON.stringify(operation) },
    });
  for (const [name, settings] of Object.entries(RUNS)) {
    await chat(name, settings);
    await ask(world.id(named(`${name}-ask`)), name, settings);
  }
  await world.seal([["nativeCalendarRequest", named("sealed-ask"), ["operation"]]]);
}

const call = (what, who, input) => ({ call: `threads/nativeCalendar${what}`, ...who, input });
const about = (name, deviceKey, extra) => (world) => ({
  id: world.id(named(`${name}-ask`)),
  runId: world.id(named(`${name}-run`)),
  threadId: world.id(named(`${name}-chat`)),
  deviceKey,
  ...extra,
});
const DONE = { status: "ok", data: { calendars: [calendar()] } };

const life = ([name, { key = MAC, space }]) => {
  const who = key === MAC ? desktop("ann", space) : mobile;
  const first = name.startsWith("begun-") ? {} : { attemptId: uuid(5) };
  return [
    call("Pending", who, (world) => ({ botId: world.id(named(name)), deviceKey: key })),
    call("Claim", who, about(name, key, first)),
    call("Claim", who, about(name, key, first)),
    call("Claim", who, about(name, key, { attemptId: uuid(6) })),
    call("Result", who, about(name, key, { attemptId: uuid(6), response: DONE })),
    call("Result", who, about(name, key, { ...first, response: DONE })),
    call("Result", who, about(name, key, { response: DONE })),
  ];
};

export const steps = [
  // The key says which app it is of, and only that app may use it.
  ...[
    [mobile, MAC],
    [desktop(), PHONE],
    [{ ...desktop(), headers: within("native").headers }, MAC],
    [{ ...mobile, headers: (world) => ({ ...mobile.headers(world), origin: "https://x" }) }, PHONE],
    [desktop("unpinned"), MAC],
    [{ ...desktop("bob"), headers: { "sec-rakazo-native-device": "1" } }, MAC],
  ].flatMap(([who, key]) => [
    { ...call("Pending", who, (world) => ({ botId: world.id(named("mac")), deviceKey: key })) },
    call("Claim", who, about("mac", key, {})),
    call("Result", who, about("mac", key, { response: DONE })),
  ]),
  call("Claim", desktop(), about("mac", "short", {})),
  call("Claim", desktop(), (world) => ({
    ...about("mac", MAC, {})(world),
    runId: world.id(named("late-run")),
  })),
  call("Claim", desktop(), (world) => ({
    ...about("mac", MAC, {})(world),
    threadId: world.id(named("late-chat")),
  })),
  call("Claim", desktop(), about("late", MAC, {})),
  call("Claim", desktop(), about("late", MAC, {})),
  ...Object.entries(RUNS).flatMap(life),
  ...ANSWERS.map(([, response], index) =>
    call("Result", desktop(), (world) => ({
      ...about("many", MAC, { response })(world),
      id: answerId(world, index),
    })),
  ),
  {
    ...call("Pending", desktop(), (world) => ({
      botId: world.id(named("many")),
      deviceKey: MAC,
    })),
    before: open,
  },
];

/** What the run that waits reads of where the person is. */
async function open(world) {
  world.opened = [];
  for (const [id, key] of boxes) {
    if (!id.startsWith(world.tag)) continue;
    const sql = `SELECT "result" FROM "native_calendar_requests" WHERE "id" = $1`;
    const { rows } = await world.owner.query(sql, [key.publicKey]);
    const [{ result }] = rows;
    const sealed = result?.$sealed ? "sealed" : result;
    world.opened.push(typeof sealed === "string" ? (key.open(sealed) ?? sealed) : sealed);
  }
}

export const requests = (world) => world.opened;
export const queries = {
  requests: `SELECT to_jsonb(request) || jsonb_build_object('id',
      CASE WHEN "id" LIKE $1 THEN "id" ELSE 'box' END) AS row
    FROM "native_calendar_requests" AS request WHERE "spaceId" LIKE $1`,
};
