import { ago } from "../world.mjs";

const template = (name) => ({
  name,
  summary: "Does things",
  description: "",
  instructions: "Do things.",
  skills: [],
  routines: [{ name: "Daily", prompt: "Look", crons: ["0 9 * * *"] }],
  apps: [],
});

export async function seed(world) {
  await world.person("chief");
  await world.session("chief", "chief", "org");
  await world.insert("member", {
    id: world.id("org-chief"),
    organizationId: world.id("org"),
    userId: world.id("chief"),
    role: "member",
    createdAt: new Date(),
  });
  const bot = (name, person, extra) => world.bot(`shared-${name}`, person, "home", extra);
  await bot("listed", "ann", {});
  await bot("archived", "ann", { archivedAt: new Date() });
  await bot("moved", "ann", {});
  await bot("bob", "bob", {});
  const share = (name, of, extra = {}) =>
    world.insert("bot_template_shares", {
      id: world.id(`share-${name}`),
      templateId: `shared-${world.id(of)}`,
      botId: world.id(`shared-${of}`),
      userId: world.id("ann"),
      template: template(name),
      createdAt: ago(3),
      updatedAt: ago(3),
      ...extra,
    });
  await share("listed", "listed", { status: "approved", version: 4, reviewedAt: ago(2) });
  await share("next", "listed", { createdAt: ago(1) });
  await share("turned", "bob", { status: "rejected", reason: "No", reviewedAt: ago(1) });
  await share("first", "archived", { createdAt: ago(2) });
  await share("moved", "moved", { userId: world.id("bob") });
  await share("odd", "moved", {
    template: { name: 5 },
    // Oldest in both answers, which hold both worlds: the TypeScript API is asked first.
    createdAt: ago(world.tag.startsWith("t") ? 4 : 5),
  });
  await share("up", "archived", { status: "approved", reviewedAt: ago(1) });
}

const shares = (as, status) => ({
  call: "bots/templateShares",
  as,
  name: `templateShares ${as} ${status}`,
  input: { status },
});
const review = (as, name, decision, reason) => ({
  call: "bots/reviewTemplateShare",
  as,
  name: `reviewTemplateShare ${as} ${name} ${decision}`,
  input: (world) => ({ id: world.id(`share-${name}`), decision, reason }),
});
const unshare = (as, bot) => ({
  call: "bots/unshareTemplate",
  as,
  name: `unshareTemplate ${as} ${bot}`,
  input: (world) => ({ botId: world.id(`shared-${bot}`) }),
});

export const steps = [
  shares("ann", "pending"),
  ...["approved", "rejected", "pending"].map((status) => ({
    ...shares("chief", status),
    serverWide: true,
    unordered: true,
  })),
  review("ann", "next", "approve"),
  review("chief", "next", "approve", "because"),
  review("chief", "next", "approve"),
  review("chief", "next", "approve"),
  review("chief", "next", "reject", " Changed my mind "),
  review("chief", "next", "reject", "Again"),
  review("chief", "first", "approve"),
  review("chief", "up", "approve"),
  review("chief", "moved", "approve"),
  review("chief", "moved", "reject", "Not yours"),
  review("chief", "odd", "reject", "Unreadable"),
  review("chief", "none", "approve"),
  unshare("bob", "listed"),
  unshare("ann", "listed"),
  unshare("ann", "listed"),
  unshare("ann", "archived"),
  unshare("ann", "none"),
  unshare("cat", "listed"),
  unshare("bob", "bob"),
];

export const queries = {
  bot_template_shares: `SELECT to_jsonb(s) - 'createdAt' AS row FROM "bot_template_shares" s
    WHERE "userId" LIKE $1`,
};
