// The question a new bot's chat opens with: when it is asked, chosen and put away.
import { ask, text } from "../../blocks.mjs";
import * as shared from "../../chats.mjs";
import { ago } from "../../world.mjs";

const { bot, chats, run, said } = shared;
const choice = (answerId, id = "day") => ({
  kind: "choice",
  question: "What first?",
  options: [
    { id, letter: "A", label: "Day" },
    { id: "inbox", letter: "B", label: "Inbox" },
  ],
  ...(answerId !== undefined && { answerId }),
});
const plain = (blocks) => bot(blocks, { botId: null });
const created = (status) => ({ runs: { run: run(status, { trigger: "created" }) } });

const ALL = {
  empty: {},
  greeted: { messages: [plain(text("Hello"))] },
  wrote: { messages: [said("ann", text("Hi"))] },
  asked: { messages: [plain(ask("Who are you?", { status: "answered", answer: "a" }))] },
  answered: { messages: [plain(choice("day"))] },
  open: { messages: [plain(choice())] },
  "open in secret": { messages: [plain([text("Well"), choice()])], sealed: ["messages"] },
  blank: { messages: [plain(choice(""))] },
  several: { messages: [plain(choice("inbox")), plain(choice()), plain(choice())] },
  both: {
    messages: [plain([choice("inbox"), text("or"), "lost", choice(), { kind: "later", x: 1 }])],
  },
  "of others": { messages: [said("bob", choice()), plain(choice())] },
  introducing: created("running"),
  introduced: created("completed"),
  waited: created("waiting_input"),
  "failed to introduce": created("failed"),
  "stopped introducing": created("cancelled"),
  working: { runs: { run: run("running") } },
  private: { owner: { conversationMode: "private" }, member: "bob", messages: [plain(choice())] },
  hidden: { owner: { access: "selected" }, messages: [plain(choice())] },
  archived: { owner: { archivedAt: ago(1) }, messages: [plain(choice())] },
  chatless: {},
  group: { group: ["open", "both"], messages: [plain(choice())] },
};
const home = chats({ space: "home", owner: "ann", all: ALL });

export async function seed(world) {
  const sealed = await home.seed(world);
  await world.owner.query(`DELETE FROM "threads" WHERE "id" = $1`, [
    home.part(world, "chatless", "chat"),
  ]);
  await world.owner.query(`UPDATE "bots" SET "createdAt" = $2 WHERE "id" = ANY($1)`, [
    [home.part(world, "archived"), home.part(world, "open"), home.part(world, "both")],
    ago(300),
  ]);
  await world.seal(sealed);
}

const ask1 = (name, extra) => home.step("onboarding/promptFocus", name, () => ({}), extra);
const start = (name, extra) => home.step("onboarding/start", name, () => ({}), extra);
const dismiss = (name, extra) => home.step("onboarding/dismissFocus", name, () => ({}), extra);
const choose = (name, optionId, extra) =>
  home.step("onboarding/choose", name, () => ({ optionId }), { name: optionId, ...extra });
const provided = async (world) =>
  world.owner.query(
    `INSERT INTO "integration_provider_configs" ("id", "ciphertext", "updatedAt")
      VALUES ('composio', 'x', now()) ON CONFLICT DO NOTHING`,
  );
const unprovided = (world) => world.owner.query(`DELETE FROM "integration_provider_configs"`);
const SINGLE = Object.keys(ALL).filter((name) => name !== "group");
const missing = (call, input = {}) => ({
  call,
  name: `${call} missing`,
  as: "ann",
  input: { botId: "missing", ...input },
});

export const steps = [
  ...["open", "both", "archived", "empty", "hidden", "chatless"].map((name) => start(name)),
  ...["open", "both", "hidden"].map((name) => start(name, { as: "bob" })),
  start("open", { as: "cat" }),
  ...SINGLE.filter((name) => name !== "both").map((name) => ask1(name)),
  ask1("empty", { name: "again" }),
  ask1("private", { as: "bob" }),
  ask1("hidden", { as: "bob" }),
  choose("open", "nothing"),
  choose("hidden", "nothing", { as: "bob" }),
  choose("hidden", "day", { as: "bob" }),
  ...["open", "open in secret", "blank", "several", "both", "of others", "empty"].map(
    (name, index) => choose(name, ["day", "inbox", "research", "everything"][index % 4]),
  ),
  choose("open", "day", { name: "again" }),
  choose("both", "day", { name: "again" }),
  ask1("both"),
  ...["several", "archived", "introducing", "private", "wrote", "chatless", "greeted"].map((name) =>
    dismiss(name),
  ),
  dismiss("several", { name: "again" }),
  dismiss("private", { as: "bob" }),
  dismiss("hidden", { as: "bob" }),
  // A choice of what a provider's apps are for is the TypeScript API's to answer.
  choose("hidden", "day", { native: false, serverWide: true, before: provided }),
  choose("greeted", "day", { serverWide: true, before: unprovided }),
  ...["start", "promptFocus", "dismissFocus"].map((name) => missing(`onboarding/${name}`)),
  missing("onboarding/choose", { optionId: "day" }),
  missing("onboarding/choose", { optionId: "nothing" }),
  missing("onboarding/choose"),
];
export const { tables, queries, requests } = shared;
