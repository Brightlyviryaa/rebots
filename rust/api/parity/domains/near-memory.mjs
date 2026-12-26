// The services that bots remember in on a network of one's own, where the operator allows them.
import { near, own } from "../memory-services.mjs";
import { read, tries, update } from "./memory-providers.mjs";

export { queries, requests } from "./memory-providers.mjs";

import { open } from "./memory-providers.mjs";

export const settings = { MCP_ALLOW_PRIVATE_ENDPOINT: "true" };

export async function seed() {}

const ACCOUNTS = { scope: "account" };
const at = (service, host, more) => (world) => ({
  ...(service === "serenity"
    ? { endpoint: near(world, service, host) }
    : { mode: "local", baseUrl: near(world, service, host) }),
  ...more,
});
const ACTS = ["works", "204", "302", "304", "401", "404", "429", "500", "moved", "html", "blank"];
ACTS.push("gone", "huge", "chunks", "cut", "cut off while down");
const BRAINS = [
  "session",
  "reads",
  "listless",
  "refusing",
  "limited",
  "seconds",
  "echoes",
  "stays",
];
const PLACES = [
  ...["http://192.0.2.2:9", "http://127.0.0.1:9", "http://localhost:9", "https://127.0.0.1:3954"],
  ...["http://[::1]:9", "http://127.0.0.1:22", "https://169.254.169.254", "https://printer.local"],
  ...["http://box:8000", "http://public.example", "https://192.0.2.2:9", "https://metadata"],
];

export const steps = [
  ...["supermemory", "honcho", "hindsight", "caura"].flatMap((service) => [
    ...["127.0.0.1:3954", "localhost:3954", "192.0.2.2:3954"].map((host) =>
      tries("ann", service, at(service, host), "works", ACCOUNTS, { name: `${service} ${host}` }),
    ),
    read("ann", ACCOUNTS, { name: `after ${service}` }),
    update("ann", (world) => ({ ...ACCOUNTS, settings: at(service)(world) }), {
      name: `${service} as it is`,
    }),
    ...ACTS.map((act) =>
      tries("bob", service, at(service), act, ACCOUNTS, { name: `${service} ${act}` }),
    ),
    ...PLACES.map((baseUrl) =>
      tries("bob", service, { mode: "local", baseUrl }, "works", ACCOUNTS),
    ),
    tries("bob", service, (world) => ({ mode: "local", baseUrl: own(world, service) }), "works", {
      ...ACCOUNTS,
    }),
  ]),
  tries("bob", "supermemory", at("supermemory"), "d403", ACCOUNTS),
  ...["127.0.0.1:3954", "localhost:3954", "192.0.2.2:3954"].map((host) =>
    tries("ann", "serenity", at("serenity", host), "works", ACCOUNTS, { name: `serenity ${host}` }),
  ),
  read("ann", ACCOUNTS, { name: "after serenity" }),
  ...[...ACTS, ...BRAINS].map((act) =>
    tries("bob", "serenity", at("serenity"), act, ACCOUNTS, { name: `serenity ${act}` }),
  ),
  ...PLACES.map((endpoint) => tries("bob", "serenity", { endpoint }, "works", ACCOUNTS)),
  tries(
    "bob",
    "hindsight",
    at("hindsight", undefined, { recallBanks: "a-404" }),
    "works",
    ACCOUNTS,
  ),
  { ...read("bob", ACCOUNTS, { name: "at the end" }), before: open },
];
