// Apps connected through a provider, where none is set up.
import { ofOrganization, within } from "../../integrations.mjs";
import { ago, DAY, NOW } from "../../world.mjs";

let place = 0;
const connection = (world, name, extra = {}) =>
  world.insert("connections", {
    ...{ id: world.id(name), connectorId: "composio", provider: "gmail", displayName: name },
    ...{ spaceId: world.id("home"), userId: world.id("ann"), status: "connected" },
    createdAt: new Date(NOW - DAY + (place++ % 100)),
    updatedAt: ago(1),
    ...extra,
  });

export async function seed(world) {
  place = 0;
  await world.space("second", "org", ["ann", "bob"]);
  await connection(world, "own");
  await connection(world, "own too", { status: "error" });
  await connection(world, "pending", { status: "pending", provider: "slack" });
  await connection(world, "odd", { status: "later", connectorId: "gone" });
  await connection(world, "of bob", { userId: world.id("bob") });
  await connection(world, "in second", { spaceId: world.id("second") });
  await connection(world, "shared", ofOrganization(world));
  await connection(world, "shared too", ofOrganization(world));
  await connection(world, "revoked", { ...ofOrganization(world), status: "revoked" });
  await connection(world, "foreign", ofOrganization(world, "other"));
}

const call = (name, as, input, extra = {}) => ({
  call: `connections/${name}`,
  name: [name, as, extra.name ?? JSON.stringify(input)].join(" "),
  as,
  ...(input && { input }),
  ...Object.fromEntries(Object.entries(extra).filter(([key]) => key !== "name")),
});
const list = (as, extra) => call("list", as, undefined, { unordered: true, ...extra });
const rename = (as, id, displayName, extra) =>
  call("rename", as, (world) => ({ connectionId: world.id(id), displayName }), {
    name: `${id} ${displayName}`,
    ...extra,
  });
const drop = (world) =>
  world.owner.query(`DELETE FROM "connections" WHERE "organizationId" = $1 AND "id" <> $2`, [
    world.id("org"),
    world.id("shared"),
  ]);

export const steps = [
  call("catalog", "ann", {}),
  call("catalog", "ann", { query: "mail" }),
  call("catalog", "ann", { connectorId: "composio" }),
  call("tools", "ann", { connectorId: "composio", provider: "gmail" }),
  call("tools", "bob", { connectorId: "", provider: "" }),
  // Nobody can say whether the shared ones still work, as no provider is set up.
  // The one that cannot be read is named by its place, and the list has no order.
  list("ann", { drawn: /(?<=issues":"|issues\\":\\")\d+/g }),
  list("cat"),
  rename("ann", "own", "  My\n mail "),
  rename("ann", "own", ""),
  rename("ann", "own", "x".repeat(200)),
  rename("ann", "own", "\u202eMail"),
  rename("ann", "pending", "Slack"),
  rename("ann", "odd", "Odd"),
  rename("ann", "of bob", "Mine"),
  rename("ann", "in second", "Here"),
  rename("ann", "in second", "There", { headers: within("second") }),
  rename("ann", "missing", "Missing"),
  rename("ann", "foreign", "Foreign"),
  rename("bob", "shared", "Bob's"),
  rename("ann", "shared", "SHARED TOO"),
  rename("ann", "shared", "Renamed"),
  rename("ann", "shared too", "shared"),
  rename("ann", "revoked", "Renamed"),
  list("ann", {
    name: "own",
    before: async (world) => {
      await drop(world);
      await world.owner.query(`DELETE FROM "connections" WHERE "id" = ANY($1)`, [
        ["shared", "odd"].map((name) => world.id(name)),
      ]);
    },
  }),
  list("bob"),
  list("ann", { headers: within("second"), name: "second" }),
];
export const tables = ["connections", "audit_events", "security_events"];
