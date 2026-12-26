import { AVATAR_HATS, AVATAR_PROPS, BIRD_OUTFITS, wardrobeValue } from "@rakazo/contracts";
import { botEyeColor, tokensForAppearance } from "@rakazo/ui-tokens";
import { expect, it } from "vitest";
import { SHIPPED_BOT_AVATAR_SHAPE_KEYS, shippedBotAvatarShapePath } from "./bot-avatar-shapes.js";
import { illustratedAvatar } from "./illustrated-avatar.js";
import { LOGO_BODY_PATH } from "./logo-avatar-art.js";

/** A body's color, and the shades that the drawings make of it. */
const FILL = "#a0b1c2";
const SHADES = {
  "#a0b1c2": "{fill}",
  "#7a8793": "{dark}",
  "#c0ccd7": "{light}",
  "#e7ecf0": "{pale}",
};

type Wardrobe = Parameters<typeof wardrobeValue>[1];

function drawn(set: "birds" | "graphic" | "matte", worn: Partial<Wardrobe>) {
  const wardrobe: Wardrobe = { prop: "none", hat: "none", outfit: "pilot", ...worn };
  const art = illustratedAvatar(set, wardrobeValue(FILL, wardrobe), "bot")!;
  const shades = Object.entries(SHADES);
  return shades.reduce((text, [shade, name]) => text.replaceAll(shade, name), art);
}

/** How many characters all of these begin with alike. */
function alike(texts: string[]) {
  const [first = "", ...others] = texts;
  let length = 0;
  while (length < first.length && others.every((text) => text[length] === first[length])) length++;
  return length;
}

const reversed = (text: string) => [...text].reverse().join("");
const byName = <Name extends string, Value>(names: readonly Name[], of: (name: Name) => Value) =>
  Object.fromEntries(names.map((name) => [name, of(name)])) as Record<Name, Value>;

/** What a hat draws around everything else, and what is left of each picture without it. */
function mascots(set: "graphic" | "matte") {
  const hats = byName(AVATAR_HATS, (hat) => {
    const pictures = AVATAR_PROPS.map((prop) => drawn(set, { hat, prop }));
    const [before, after] = [alike(pictures), alike(pictures.map(reversed))];
    const [first = ""] = pictures;
    return [first.slice(0, before), first.slice(first.length - after)] as const;
  });
  const [before, after] = hats.none;
  const props = byName(AVATAR_PROPS, (prop) =>
    drawn(set, { prop }).slice(before.length, -after.length),
  );
  for (const hat of AVATAR_HATS)
    for (const prop of AVATAR_PROPS)
      expect(hats[hat][0] + props[prop] + hats[hat][1]).toBe(drawn(set, { hat, prop }));
  return { hats, props };
}

const page = (appearance: "light" | "dark") => {
  const { background, foreground } = tokensForAppearance(appearance);
  return { background, foreground };
};

it("matches the art the Rust backend draws avatars from", async () => {
  const art = {
    light: page("light"),
    dark: page("dark"),
    logoEye: botEyeColor,
    logo: LOGO_BODY_PATH,
    shapes: SHIPPED_BOT_AVATAR_SHAPE_KEYS.map((_, index) => shippedBotAvatarShapePath(index)),
    birds: byName(BIRD_OUTFITS, (outfit) => drawn("birds", { outfit })),
    graphic: mascots("graphic"),
    matte: mascots("matte"),
  };
  await expect(`${JSON.stringify(art, null, 2)}\n`).toMatchFileSnapshot(
    "../../../../rust/images/generated/avatars.json",
  );
});
