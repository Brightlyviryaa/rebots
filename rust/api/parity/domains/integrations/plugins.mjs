// Plugins from repositories: the lists of them, a preview, installing one and its parts, and what
// administrators decide on those that people proposed. GitHub is the fake one behind the proxy.
import { commit, requests as ofGitHub, serverAt } from "../../github.mjs";
import {
  allows,
  install,
  ofOrganization,
  policy,
  restricted,
  server,
} from "../../integrations.mjs";
import { requests as ofServers, open } from "../../tool-servers.mjs";
import { ago, DAY, NOW } from "../../world.mjs";

const at = (name, more = "") => `https://github.com/acme/${name}${more}`;
const LISTED = "https://rakazo.com/mcp/";
/** Proposed tool servers, by what they do. */
const SERVERS = [
  ...["json", "events", "odd", "card", "closed", "card-html", "card-list", "card-moved", "empty"],
  ...["silent", "failing", "down", "versions", "refused", "html", "nameless", "failed", "listed"],
  ...["moved", "large", "late", "slow"],
];
const PROPOSED = [
  ...["both", "many", "nothing", "inside", "telling", "folders#pack", "partial", "bare"],
  ...["busy", "gone", "broken"],
];

const plain = (name) => name.replace(/[^a-z]+/g, "-");

export async function seed(world) {
  // Everyone's are listed together, and earlier runs left theirs.
  await world.owner.query(`DELETE FROM "plugin_submissions" WHERE "id" NOT LIKE $1`, [
    `_${world.tag.slice(1)}%`,
  ]);
  await world.person("chief");
  await world.insert("member", {
    ...{ id: world.id("org-chief"), organizationId: world.id("org"), userId: world.id("chief") },
    ...{ role: "member", createdAt: new Date() },
  });
  await world.session("chief", "chief", "org");
  await world.space("second", "org", ["ann", "bob"]);
  let place = 0;
  // Their ids are in addresses.
  const submission = (name, extra) =>
    world.insert("plugin_submissions", {
      ...{ id: world.id(plain(name)), email: `${world.id("author")}@example.com`, name },
      ...{
        description: `About ${name}`,
        updatedAt: ago(1),
        createdAt: new Date(NOW - DAY + place++),
      },
      ...extra,
    });
  for (const kind of SERVERS)
    await submission(`server ${kind}`, { endpoint: serverAt(world.tag, kind) });
  await submission("shared server", { endpoint: serverAt("shared", "json") });
  await submission("inner", { endpoint: "https://10.0.0.1/mcp" });
  for (const name of PROPOSED) await submission(`of ${name}`, { source: at(name) });
  await submission("claim", { claim: "acme", pageSubmissionId: world.id("server-json") });
  await submission("spam", { source: at("both") });
  await submission("nameless", { source: at("both"), endpoint: "" });
  const approved = (id, name, extra) =>
    submission(id, {
      ...{ name, status: "approved", reviewedAt: new Date(NOW - DAY + place), ...extra },
    });
  await approved("listed", "Listed One!", {
    ...{ endpoint: serverAt("shared", "json"), website: "https://one.example", category: "ops" },
    ...{ pinnedSource: `${LISTED}${world.id("listed")}@${commit("a")}`, hasConnector: true },
  });
  await approved("us", "Both of us", {
    ...{ source: at("both"), pinnedSource: at("both", `@${commit("both")}`), skillCount: 2 },
  });
  await approved("older", "Older both", { pinnedSource: at("both", `@${commit("a")}`) });
  await approved("things", "Pay things", {
    pinnedSource: at("skills", `@${commit("skills")}#a`),
    logo: "l",
  });
  await approved("loose", "Not pinned", { source: at("connector") });

  await install(world, "allowed", { kind: "api" });
  // One from before parts could be chosen, one that cannot be read again, and one of no commit.
  const old = { kind: "plugin", source: at("old"), version: commit("old") };
  await install(world, "old", {
    ...old,
    digest: "sha256:old",
    config: { skills: [], mcpServers: [] },
  });
  await install(world, "odd config", { ...old, source: at("a"), digest: "x", config: "[]" });
  await install(world, "of no commit", { kind: "plugin", source: at("b") });
  await install(world, "shared plugin", {
    ...{ ...ofOrganization(world), kind: "plugin", source: at("c"), version: "x", digest: "x" },
    config: { parts: ["connector", "skills"] },
  });
  await server(world, "of shared", {
    ...{ ...ofOrganization(world), installId: world.id("shared plugin") },
  });
}

const preview = (name, source, extra) => ({
  ...{ call: "capabilities/pluginPreview", as: "ann", name: `preview ${name}` },
  ...{ input: typeof source === "function" ? (world) => ({ source: source(world) }) : { source } },
  ...{ goesOn: 250, unorderedLog: true, ...extra },
});
/** Remembers what was shown, as an install has to confirm it. */
const seen = (name, source = at(name), extra) =>
  preview(name, source, {
    save: (world, { digest }) => {
      world.digests = { ...world.digests, [name]: digest };
    },
    ...extra,
  });
const adds = (name, input, extra) => ({
  ...{ call: "capabilities/install", as: "ann", name: `install ${name}`, goesOn: 250 },
  unorderedLog: true,
  input: (world) => {
    const pluginDigest = world.digests?.[name.split(" ")[0]];
    const given = typeof input === "function" ? input(world) : input;
    const source = at(name.split(" ")[0]);
    return { kind: "plugin", name: ` The ${name} `, source, config: {}, pluginDigest, ...given };
  },
  save: (world, answer) => {
    world.installs = { ...world.installs, [name]: answer.id };
  },
  ...extra,
});
const refuses = (name, input, extra) => adds(name, input, { save: undefined, ...extra });
const parts = (name, wanted, extra) => ({
  ...{ call: "capabilities/pluginParts", as: "ann", goesOn: 250, unorderedLog: true },
  name: `parts ${name} ${wanted}`,
  input: (world) => ({ id: world.installs?.[name] ?? world.id(name), parts: wanted }),
  ...extra,
});
const catalog = (query, extra) => ({
  ...{ call: "marketplace/catalog", as: "ann", name: `browse ${query}`, input: { query } },
  ...{ serverWide: true, ...extra },
});
const decides = (name, input, extra) => ({
  ...{ call: "marketplace/review", as: "chief", name: `review ${name} ${JSON.stringify(input)}` },
  ...{ goesOn: 250, unorderedLog: true },
  input: (world) => ({ id: world.id(plain(name)), decision: "approve", ...input }),
  ...extra,
});
const organization = { organization: true };
const BOTH = ["connector", "skills"];

export const steps = [
  catalog(""),
  catalog("  STRIPE "),
  catalog("things pay"),
  catalog("find"),
  catalog("x".repeat(200)),
  catalog("x".repeat(201)),
  catalog(undefined, { input: {} }),
  catalog("", { as: undefined, name: "browse as nobody" }),

  ...["both", "alike", "skills", "connector", "twice", "signs-in", "many"].map((name) =>
    seen(name),
  ),
  seen("partial"),
  catalog("", { name: "browse without a partial one" }),
  seen("folders", at("folders", "#pack")),
  ...["nothing", "bare", "broken", "inside", "telling", "down", "busy", "gone", "html", "none"].map(
    (name) => preview(name, at(name)),
  ),
  preview("at a commit", ` ${at("both")}@${commit("both")} `),
  preview("at a branch", at("both", "@main")),
  preview("at another commit", at("both", `@${commit("other")}`)),
  preview("no folder", at("folders", "#none")),
  preview("the repository of a folder", at("folders")),
  preview("a tree", at("folders", "/tree/main/pack")),
  preview("a pack", "rakazo://skills/find-skills"),
  preview("no pack", "rakazo://skills/none"),
  preview("a pack at another commit", `rakazo://skills/find-skills@${commit("a")}`),
  preview("no address", "nothing"),
  preview("another host", "https://git.example/a/b"),
  preview("nothing at all", ""),
  preview("too long an address", `https://github.com/a/${"b".repeat(2048)}`),
  preview("a listed server", (world) => `${LISTED}${world.id("listed")}`),
  preview("as nobody", at("both"), { as: undefined }),
  preview("as bob", at("skills"), { as: "bob" }),
  preview("in a paused Space", at("skills"), { headers: { "x-rakazo-space-id": "none" } }),
  // What cannot be used leaves the list until it can be.
  preview("a listed one that fails", `https://github.com/cursor/plugins#local`),
  catalog("", { name: "browse without what failed" }),

  refuses("both without a digest", { pluginDigest: undefined }),
  refuses("both with a credential", { credential: "x" }),
  refuses("both with a blank credential", { credential: " " }),
  refuses("both changed", { pluginDigest: `sha256:${"0".repeat(64)}` }),
  refuses("skills as a connector", { pluginParts: ["connector"] }),
  refuses("connector as skills", { pluginParts: ["skills"] }),
  refuses("both as nobody", {}, { as: undefined }),
  refuses("both for bob's organization", organization, { as: "bob" }),
  refuses("inside", { pluginDigest: `sha256:${"0".repeat(64)}` }),
  refuses("gone", { pluginDigest: `sha256:${"0".repeat(64)}` }),
  refuses("both without plugins", {}, { before: allows(true, false, true) }),
  refuses("both without servers", {}, { before: allows(false, true, true) }),
  adds("both skills", { pluginParts: ["skills", "skills"] }),
  parts("both skills", BOTH),
  parts("both skills", BOTH, { before: allows(true, true, true), name: "parts allowed again" }),
  refuses("both again", {}),
  refuses("alike", {}, { name: "install one with a name that is taken" }),
  adds("alike", {}, { as: "bob" }),
  adds("connector", {}),
  refuses("twice", {}, { as: "bob", before: restricted(["capability", "allowed"]) }),
  adds("skills", {}, { as: "bob", name: "install skills where tools are limited" }),
  adds("twice", {}, { name: "install one as an owner where tools are limited" }),
  adds("signs-in", {}, { before: policy() }),
  adds("both for everyone", organization, { before: open }),
  refuses("both for everyone again", organization),
  refuses("connector for everyone", organization),
  adds("partial", {}),
  adds("folders", (world) => ({
    ...{ source: at("folders", "#pack"), pluginDigest: world.digests?.folders },
  })),
  adds("a pack", { source: "rakazo://skills/find-skills" }, { save: undefined }),
  {
    ...{ call: "capabilities/list", as: "ann", unordered: true, name: "list what was installed" },
    drawn: /(?<="createdAt":")[^"]+/g,
  },

  parts("both skills", ["connector"]),
  parts("both skills", ["connector"], { name: "parts as they are" }),
  parts("both skills", BOTH, { name: "parts and the skills again" }),
  parts("both skills", ["skills"]),
  parts("both skills", BOTH, { as: "bob" }),
  parts("both skills", BOTH, { before: allows(true, false, true), name: "parts that are refused" }),
  parts("both skills", [], { name: "parts removed" }),
  parts("both skills", BOTH, { before: allows(true, true, true), name: "parts of what is gone" }),
  parts("connector", BOTH),
  parts("connector", ["skills"], { name: "parts it does not have" }),
  parts("both for everyone", ["skills"], { as: "bob", name: "parts as a member" }),
  parts("both for everyone", ["skills"]),
  parts("both for everyone", BOTH, { name: "parts of everyone's again" }),
  parts("shared plugin", ["skills"]),
  parts("old", ["connector"]),
  parts("old", ["skills"], { name: "parts of an old one" }),
  parts("odd config", ["skills"]),
  parts("of no commit", ["skills"]),
  parts("allowed", ["skills"]),
  parts("nowhere", ["skills"]),
  parts("alike", ["skills"], { as: "ann", name: "parts of bob's" }),
  { ...parts("old", ["other"]), name: "unknown parts" },

  decides("server json", {}, { as: "ann" }),
  decides("server json", {}, { as: undefined, name: "review as nobody" }),
  decides("nowhere", {}),
  decides("shared server", {}),
  ...[...SERVERS].filter((kind) => kind !== "slow").map((kind) => decides(`server ${kind}`, {})),
  decides("server json", {}, { name: "review it twice" }),
  decides(
    "server slow",
    {},
    {
      name: "review one that changes meanwhile",
      each: (world) => {
        const change = () =>
          world.owner.query(
            `UPDATE "plugin_submissions" SET "updatedAt" = "updatedAt" + interval '1 ms' WHERE "id" = $1`,
            [world.id("server-slow")],
          );
        setTimeout(change, 500);
      },
    },
  ),
  decides("inner", {}),
  ...PROPOSED.map((name) => decides(`of ${name}`, {})),
  decides("claim", {}),
  decides("nameless", {}),
  decides("spam", { decision: "reject" }),
  decides("spam", { decision: "reject", reason: " " }),
  decides("spam", { decision: "reject", reason: " Not \u0000 this ", notify: false }),
  decides("spam", { decision: "reject", reason: "Again" }),
  catalog("", { name: "browse what was approved" }),
  { call: "marketplace/submissionCounts", as: "chief", serverWide: true, before: open },
];

export const tables = [
  ...["capability_installs", "capability_install_spaces", "agent_skills", "agent_skill_spaces"],
  ...["mcp_server_spaces", "secrets", "audit_events", "security_events"],
];
export const queries = {
  // The commit of a listed server is over all that the list says of it, with its world's address.
  submissions: `SELECT to_jsonb(sent) || jsonb_build_object('pinnedSource',
      CASE WHEN "endpoint" LIKE '%' || split_part("id", '-', 1) || '%'
        THEN regexp_replace("pinnedSource", '@[0-9a-f]{40}$', '@') ELSE "pinnedSource" END) AS row
    FROM "plugin_submissions" AS sent WHERE "id" LIKE $1`,
  // The slug is over the install's id and the place of the server in its plugin.
  servers: `SELECT to_jsonb(server) || jsonb_build_object('slug', regexp_replace("slug", '[0-9a-f]{12}$',
      (SELECT string_agg(place::text, ',') FROM generate_series(0, 9) AS place WHERE right(server."slug", 12)
        = left(encode(sha256(convert_to(server."installId" || ':' || place, 'UTF8')), 'hex'), 12)))) AS row
    FROM "mcp_servers" AS server WHERE COALESCE("userId", "organizationId") LIKE $1`,
  shared: `SELECT to_jsonb(placed) AS row FROM "organization_mcp_server_spaces" AS placed
    JOIN "mcp_servers" AS server ON server."id" = placed."serverId" WHERE server."organizationId" LIKE $1`,
};
export const requests = (world) => [
  ofGitHub(world),
  JSON.parse(JSON.stringify(ofServers(world)).replace(/(?<=both-)[0-9a-f]{12}/g, "<hash>")),
];
