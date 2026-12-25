// What every request goes through, whichever procedure it calls.
const list = { call: "pins/list" };

export const steps = [
  { ...list, name: "nobody" },
  { ...list, name: "nobody, with a body", input: { includeCollections: 3 } },
  { ...list, as: "ann" },
  {
    ...list,
    name: "a signature that is not ours",
    headers: (world) => ({
      cookie: `better-auth.session_token=${world.id("ann")}.${"A".repeat(43)}=`,
    }),
  },
  {
    ...list,
    name: "bearer",
    headers: (world) => ({ authorization: `Bearer ${world.token("ann")}` }),
  },
  {
    ...list,
    name: "encoded bearer",
    headers: (world) => ({ authorization: `bearer ${encodeURIComponent(world.token("ann"))}` }),
  },
  {
    ...list,
    name: "bad bearer beside a cookie",
    as: "ann",
    native: false,
    headers: { authorization: "Bearer nothing.much" },
  },
  { ...list, name: "expired", as: "expired", native: false },
  { ...list, name: "due for an extension", as: "old", native: false },
  {
    ...list,
    name: "not to be remembered",
    headers: (world) => {
      const [, signature] = world.token("ann").split(/\.(?=[^.]+$)/);
      return {
        cookie: `${world.cookie("brief")}; better-auth.dont_remember=true.${signature}`,
      };
    },
    native: false,
  },
  { ...list, name: "deactivated", as: "gone", native: false },
  { ...list, name: "a messaging user", as: "phone", native: false },
  { ...list, name: "no organization yet", as: "unpinned", native: false },
  { ...list, name: "an organization they left", as: "elsewhere", native: false },
  {
    ...list,
    name: "session data left by an older release",
    native: false,
    headers: (world) => ({ cookie: `better-auth.session_data=x; ${world.cookie("ann")}` }),
  },
  ...["home", "away", "private", "paused", "missing", ""].map((space) => ({
    ...list,
    name: `in the Space ${space}`,
    as: "ann",
    headers: (world) => ({ "x-rakazo-space-id": space && world.id(space) }),
  })),
  {
    ...list,
    name: "malformed in a paused Space",
    as: "ann",
    body: "{",
    headers: (world) => ({ "x-rakazo-space-id": world.id("paused") }),
  },
  ...["ann", "bob"].map((person) => ({
    ...list,
    name: `expecting ${person}`,
    as: "ann",
    headers: (world) => ({ "x-rakazo-expected-user-id": world.id(person) }),
  })),
  ...[
    "",
    "{",
    "null",
    "[]",
    "3",
    '{"json":null}',
    '{"json":{"includeCollections":"x","other":1}}',
  ].map((body) => ({ ...list, name: `body ${body}`, as: "ann", body })),
  ...["text/plain", "application/json; charset=utf-8", "application/x-www-form-urlencoded"].map(
    (type) => ({
      ...list,
      name: `as ${type}`,
      as: "ann",
      body: '{"json":{"includeCollections":3}}',
      headers: { "content-type": type },
    }),
  ),
  {
    ...list,
    name: "a form",
    as: "ann",
    body: "x",
    headers: { "content-type": "multipart/form-data; boundary=x" },
  },
  {
    ...list,
    name: "a file",
    as: "ann",
    body: "{}",
    headers: { "content-disposition": "attachment" },
  },
  { ...list, name: "chunked", as: "ann", chunked: true, input: { includeCollections: true } },
  {
    ...list,
    name: "too long by its own account",
    as: "ann",
    headers: { "content-length": "99999999", expect: "100-continue" },
  },
  {
    ...list,
    name: "an old client",
    as: "ann",
    headers: { "x-rakazo-client-build": "web/20250101000000" },
  },
  {
    ...list,
    name: "a current client",
    as: "ann",
    headers: {
      "x-rakazo-client-build": "web/20260101000000",
      "user-agent": "Mozilla/5.0 (X11; CrOS x86_64) Chrome/140",
    },
  },
  {
    ...list,
    name: "a phone",
    as: "ann",
    headers: {
      "x-rakazo-client-build": "mobile/20260101000000",
      "x-rakazo-mobile-app": "ios/1.2.3",
      "x-rakazo-client-surface": "watch",
    },
  },
  {
    ...list,
    name: "the desktop app",
    as: "ann",
    headers: { "user-agent": "Mozilla/5.0 (Windows NT 10.0) Rakazo/1.4.0-beta.2 Electron/40.1" },
  },
  ...[
    "https://evil.example",
    "http://localhost:5173",
    "https://extra.example",
    "rakazo://",
    "null",
  ].flatMap((origin) => [
    { ...list, name: `cookie from ${origin}`, as: "ann", headers: { origin } },
    { ...list, name: `nobody from ${origin}`, headers: { origin } },
    {
      ...list,
      name: `bearer from ${origin}`,
      headers: (world) => ({ origin, authorization: `Bearer ${world.token("ann")}` }),
    },
  ]),
  {
    ...list,
    name: "asked first",
    method: "OPTIONS",
    native: false,
    headers: { origin: "http://localhost:5173", "access-control-request-method": "POST" },
  },
  { ...list, name: "read", method: "GET", as: "ann", native: false },
  { url: "/rpc/pins/list/", as: "ann", native: false },
  { url: "/rpc/pins/list?x=1", as: "ann" },
  { url: "/rpc/none", as: "ann", native: false },
  { url: "/health", method: "GET", native: false },
  { url: "/nowhere", method: "GET", native: false },
  { call: "health", native: false },
  { call: "notifications/subscribe", as: "ann", input: { topics: [] }, native: false },
];
