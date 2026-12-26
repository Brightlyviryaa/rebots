// The files that bots' pictures are read from.
import { createHash } from "node:crypto";
import { ago } from "../../world.mjs";

const RED =
  "iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAIAAAACUFjqAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAFElEQVQYlWNYWfcPD2IYla7DEiwAv83Wdft+g2kAAAAASUVORK5CYII=";
const PHOTO = `data:image/png;base64,${RED}`;
const version = (color) => createHash("sha256").update(color).digest("hex").slice(0, 32);
const BOTS = {
  photo: { color: PHOTO },
  drawn: { color: "#A97EFE" },
  bird: { color: "#FF781C", avatarSet: "birds" },
  "not a picture": { color: "data:image/jpeg;base64,AAAA" },
  "a picture of text": { color: `data:text/html;base64,${RED}` },
  "without padding": { color: PHOTO.replace(/=+$/, "") },
  archived: { color: PHOTO, archivedAt: ago(1) },
  chosen: { color: PHOTO, access: "selected" },
  "chosen for bob": { color: PHOTO, access: "selected" },
};
const idOf = (name) => name.replaceAll(" ", "-");

export async function seed(world) {
  for (const [name, columns] of Object.entries(BOTS))
    await world.bot(idOf(name), "ann", "home", columns);
  await world.insert("bot_members", {
    botId: world.id("chosen-for-bob"),
    spaceId: world.id("home"),
    userId: world.id("bob"),
  });
  await world.bot("put-off", "ann", "paused", { color: PHOTO });
  await world.bot("theirs", "cat", "away", { color: PHOTO });
  await world.bot("alone", "cat", "private", { color: PHOTO });
}

const read = (as, bot, given = {}) => {
  const { space = "home", at = version(BOTS[bot]?.color ?? PHOTO), headers, ...extra } = given;
  const address = (world) => `/api/v1/bot-avatars/${world.id(space)}/${world.id(idOf(bot))}/${at}`;
  return {
    method: "GET",
    name: `${as ?? "nobody"} ${bot} ${space} ${at.length > 9 ? "" : at} ${JSON.stringify(headers)}`,
    ...{ as, address, headers },
    // The two draw small pictures by other means.
    drawn: at === "small" ? /^\ufffd+(PNG)?[\s\S]*$/ : undefined,
    ...extra,
  };
};
const SMALL = { at: "small" };
const PASSED_ON = { native: false };
const tag = `"${version(PHOTO)}"`;
const given = (path, extra) => ({
  method: "GET",
  as: "ann",
  name: `at ${path}`,
  address: (world) => `/api/v1/bot-avatars/${path.replaceAll("$", world.id(""))}`,
  ...extra,
});

export const steps = [
  ...Object.keys(BOTS).flatMap((bot) => [
    ...["ann", "bob"].flatMap((as) => [read(as, bot), read(as, bot, SMALL)]),
  ]),
  ...["cat", undefined].flatMap((as) => [read(as, "photo"), read(as, "photo", SMALL)]),
  ...["unpinned", "old", "brief"].map((as) => read(as, "photo")),
  ...["gone", "phone", "expired"].map((as) => read(as, "photo", PASSED_ON)),
  read("elsewhere", "photo"),
  read("ann", "put off", { space: "paused" }),
  read("ann", "put off", { space: "paused", ...SMALL }),
  read("ann", "theirs", { space: "away" }),
  read("ann", "alone", { space: "private" }),
  read("cat", "alone", { space: "private" }),
  read("ann", "photo", { space: "paused" }),
  read("ann", "missing"),
  read("ann", "photo", { at: "0".repeat(32) }),
  read("ann", "photo", { at: "Small" }),
  read("ann", "photo", { at: version(PHOTO).toUpperCase() }),
  ...[tag, `W/${tag}`, "*", `"other", ${tag}`, '"other"', version(PHOTO), ""].map((list) =>
    read("ann", "photo", { headers: { "if-none-match": list } }),
  ),
  read("ann", "photo", { ...SMALL, headers: { "if-none-match": "*" } }),
  read("bob", "chosen", { headers: { "if-none-match": tag } }),
  ...["https://evil.example", "https://extra.example", "rakazo://"].map((origin) =>
    read("ann", "photo", { headers: { origin, "sec-fetch-site": "cross-site" } }),
  ),
  read("ann", "photo", { headers: { "x-rakazo-expected-user-id": "another" } }),
  read("ann", "photo", { headers: { "x-rakazo-space-id": "another" } }),
  read("ann", "photo", { headers: { "x-rakazo-client-build": "web/20250101000000" } }),
  read(undefined, "photo", {
    headers: (world) => ({ authorization: `Bearer ${world.token("ann")}` }),
    name: "bearer",
  }),
  read("ann", "photo", { method: "HEAD", name: "head", ...PASSED_ON }),
  read("ann", "photo", { method: "POST", name: "post", ...PASSED_ON }),
  given("$home/$photo", PASSED_ON),
  given("$home/$photo/", PASSED_ON),
  given("$home//small", PASSED_ON),
  given("$home/$photo/small/", PASSED_ON),
  given("$home/$photo/small/more", PASSED_ON),
  given("$home/$photo/small?x=1", { drawn: /^\ufffd+(PNG)?[\s\S]*$/ }),
  given("%24home/$photo/small"),
  given("$home/$phot%6f/sm%61ll", { drawn: /^\ufffd+(PNG)?[\s\S]*$/ }),
  given("$home/$photo%2Fsmall/small"),
  given("$home/%zz/small"),
];
