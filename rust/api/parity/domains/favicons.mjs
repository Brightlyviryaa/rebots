// The icons of linked sites. Both APIs reach only the sites of `sites.mjs`.
import { asked } from "../providers.mjs";
import { SITES } from "../sites.mjs";

const HOSTS = Object.keys(SITES).filter((host) => !host.startsWith("www."));
const ask = (origin, more) => ({
  call: "links/favicon",
  as: "ann",
  input: { origin },
  name: `links/favicon ${origin}`,
  // The two draw small pictures by other means.
  drawn: /data:image\/png;base64,[A-Za-z0-9+/=]+/,
  ...more,
});

export async function seed() {}

export const tables = ["security_events"];
export const steps = [
  ask("https://plain.example", { as: undefined }),
  ...HOSTS.map((host) => ask(`https://${host}`)),
  // Asked before, so nobody is asked again.
  ask("https://plain.example/"),
  ask("https://docs.plain.example"),
  ask("https://none.example", { as: "bob" }),
  // Another scheme is another origin.
  ask("http://plain.example"),
  ask("http://moved.example"),
  ...[
    ...[
      "https://plain.example/a",
      "https://plain.example?a",
      "https://plain.example#a",
      "https://",
    ],
    ...["https://plain.example:444", "https://plain.example:443", "HTTPS://PLAIN.example"],
    ...[
      "ftp://plain.example",
      "javascript:alert(1)",
      "plain.example",
      "",
      " https://plain.example ",
    ],
    ...[
      "https://u@plain.example",
      "https://localhost",
      "https://co.uk",
      "https://service.internal",
    ],
    ...["https://127.0.0.1", "http://10.0.0.8", "http://[::1]", "http://169.254.169.254"],
    ...["https://192.0.2.7", `https://${"a".repeat(260)}.example`, "https://example.com."],
  ].map((origin) => ask(origin)),
  ask(7),
  { ...ask("https://plain.example"), name: "nothing", input: {} },
  ask("https://plain.example", {
    name: "in a paused Space",
    headers: (world) => ({ "x-rakazo-space-id": world.id("paused") }),
  }),
  {
    ...ask("https://plain.example"),
    name: "both asked the same of every site",
    crossed: true,
    save: () => {
      const times = new Map();
      for (const one of asked) times.set(one, (times.get(one) ?? 0) + 1);
      const odd = [...times].filter(([, count]) => count % 2);
      if (odd.length)
        throw new Error(odd.map(([one, count]) => `${count} times ${one}`).join("\n"));
    },
  },
];
