// What people proposed for the marketplace, as administrators read it.
import { ago, DAY, NOW } from "../../world.mjs";

const REPO = "https://github.com/Acme/Tools";
const SOURCES = {
  repository: REPO,
  "with git": `${REPO}.git/`,
  folder: `${REPO}#plugins/one`,
  ref: `${REPO}@v1.2`,
  both: `${REPO}@v1.2#plugins/one`,
  tree: `${REPO}/tree/main`,
  "tree with folder": `${REPO}/tree/main/a/b`,
  "tree and more": `${REPO}/tree/main/a@v2#c`,
  "tree and ref": `${REPO}/tree/main@v2`,
  "with marks": ` ${REPO}/?# `,
  elsewhere: "https://git.example/Acme/Tools.GIT",
};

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
  let place = 0;
  const submission = (name, extra) =>
    world.insert("plugin_submissions", {
      ...{ id: world.id(name), email: `${world.id(name.replaceAll(" ", "-"))}@example.com`, name },
      ...{ description: `About ${name}`, updatedAt: ago(1) },
      createdAt: new Date(NOW - 900 * DAY + place++),
      ...extra,
    });
  await submission("claim", { claim: "acme", website: "https://acme.example", status: "approved" });
  await submission("page", { claim: "acme", status: "pending" });
  for (const [name, source] of Object.entries(SOURCES))
    await submission(name, {
      source,
      pageSubmissionId: world.id("claim"),
      category: "productivity",
    });
  await submission("twin", { source: REPO, pageSubmissionId: world.id("claim") });
  await submission("server", { endpoint: "https://mcp.example/mcp", testing: "Try it", logo: "l" });
  await submission("empty", { source: "", category: "", claim: "" });
  await submission("reviewed", {
    ...{ status: "rejected", reason: "No", reviewedAt: ago(1), source: `${REPO}#a` },
  });
  await submission("reviewed later", { status: "rejected", source: `${REPO}#b` });
  await submission("another", { status: "unconfirmed", source: REPO });
}

/** Each is shown alone, as one that cannot be read fails them all. */
const ODD = [
  ...["", " ", "nothing", "http://github.com/a/b", "https://github.com", "https://github.com/a"],
  ...["https://me@github.com/a/b", "https://:x@github.com/a/b", "https://@github.com/a/b"],
  ...["https://github.com/a/b?c", "https://github.com:443/a/b", "https://github.com:8443/a/b"],
  ...["https://github.com/a/b/c", "https://github.com/a/b//", "https://github.com//b"],
  ...["https://github.com/a/.git", "https://github.com/a/b.git.git", "https://github.com/a/b.GIT"],
  ...["https://github.com/a/...", "https://github.com/a/b%20c", "https://github.com/a/b/../c"],
  ...["https://GitHub.com/A/B", "https://www.github.com/A/B", "https://git.example/A/B/tree/main"],
  ...[
    "https://github.com/a/b/tree",
    "https://github.com/a/b/tree/",
    "https://github.com/a/b/tree/c/",
  ],
  ...["https://github.com/a/b/tree/c//d", "https://github.com/a/b/tree/c/../d"],
  ...[
    "https://github.com/a/b/tree/c/@d",
    "https://github.com/a/b/blob/c",
    "https://github.com/a/b@",
  ],
  ...["https://github.com/a/b@c/d", "https://github.com/a/b@c..d", "https://github.com/a/b@c%20d"],
  ...["https://github.com/a/b@c@d", "https://github.com/a@b/c", "https://github.com/a/b/@c"],
  ...[`https://github.com/a/b@${"c".repeat(200)}`, `https://github.com/a/b@${"c".repeat(201)}`],
  ...["https://github.com/a/b#/c", "https://github.com/a/b#c/", "https://github.com/a/b#c/../d"],
  ...["https://github.com/a/b#c%d", "https://github.com/a/b#c?d", "https://github.com/a/b#c#d"],
  ...["https://github.com/a/b#c d", "https://github.com/a/b#c\\d", "https://github.com/a/b#é"],
  ...["https://github.com/a/b#./c", "https://github.com/a/b#...", "https://github.com/é/b"],
  `https://github.com/a/b#${"c".repeat(2100)}`,
];

const call = (name, as, input, extra = {}) => ({
  call: `marketplace/${name}`,
  name: [name, as, JSON.stringify(input)].join(" "),
  as,
  ...(input && { input }),
  serverWide: true,
  ...extra,
});
export const steps = [
  ...["ann", "bob"].flatMap((as) => [call("submissions", as, {}), call("submissionCounts", as)]),
  call("submissions", "chief", {}),
  ...["pending", "approved", "rejected", "later"].map((status) =>
    call("submissions", "chief", { status }),
  ),
  call("submissionCounts", "chief"),
  ...ODD.map((source) => ({
    ...call("submissions", "chief", { status: "approved" }),
    name: `source ${source}`,
    before: (world) =>
      world.owner.query(`UPDATE "plugin_submissions" SET "source" = $2 WHERE "id" = $1`, [
        world.id("claim"),
        source,
      ]),
  })),
];
