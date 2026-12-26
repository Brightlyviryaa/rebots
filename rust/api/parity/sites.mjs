// The sites that messages of `domains/favicons.mjs` link to, by what is odd about them.
const PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAIAAAACUFjqAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAFElEQVQYlWNYWfcPD2IYla7DEiwAv83Wdft+g2kAAAAASUVORK5CYII=",
  "base64",
);
/** An ICO of one red bitmap, two pixels wide and high. */
const ICO = Buffer.concat([
  Buffer.from([0, 0, 1, 0, 1, 0, 2, 2, 0, 0, 1, 0, 32, 0, 64, 0, 0, 0, 22, 0, 0, 0]),
  Buffer.from([40, 0, 0, 0, 2, 0, 0, 0, 4, 0, 0, 0, 1, 0, 32]),
  Buffer.alloc(25),
  Buffer.from([1, 2, 3, 4].flatMap(() => [0, 0, 255, 255])),
  Buffer.alloc(8),
]);
const page = (...marks) => [200, `<!doctype html><head>${marks.join("")}</head>`];
const link = (href, more = "") => `<link rel="icon" href="${href}" ${more}>`;
const to = (location, status = 302) => [status, "", { location }];
const NOTHING = [404, "no"];
const slow = (answer, wait) => [answer[0], answer[1], { ...answer[2], wait: String(wait) }];
const icon = [200, PNG, { "content-type": "image/png" }];

/** What each answers by path. Any other path is not found. */
export const SITES = {
  "plain.example": { "/": page(link("/a.png")), "/a.png": icon },
  "unnamed.example": { "/": page(), "/favicon.ico": [200, ICO] },
  "missing.example": { "/": NOTHING, "/favicon.ico": [200, ICO] },
  "none.example": {},
  "broken.example": { "/": [500, "x"], "/favicon.ico": [500, "x"] },
  "silent.example": { "/": [204, ""], "/favicon.ico": [200, ""] },
  "moved.example": { "/": to("https://www.moved.example/home?a=1#b", 301) },
  "www.moved.example": { "/home?a=1": page(link("icons/b.png")), "/icons/b.png": icon },
  "fallback.example": { "/": to("//www.fallback.example/") },
  "www.fallback.example": { "/": page(), "/favicon.ico": [200, ICO] },
  "circles.example": { "/": to("/again"), "/again": to("/"), "/favicon.ico": to("/i"), "/i": icon },
  "hops.example": {
    "/": to("/1"),
    "/1": to("/2"),
    "/2": to("/3"),
    "/3": page(link("/a?")),
    "/a?": icon,
  },
  "lost.example": { "/": [302, ""], "/favicon.ico": to("http://["), "/i": icon },
  "inward.example": { "/": to("http://localhost/"), "/favicon.ico": to("http://10.0.0.1/a.png") },
  "near.example": {
    "/": page(
      link("http://169.254.169.254/a.png"),
      link("http://[::1]/"),
      link("http://a.internal/"),
    ),
  },
  "ports.example": { "/": page(link("https://ports.example:8443/a.png")), "/favicon.ico": icon },
  "signed.example": { "/": page(link("https://u:p@signed.example/a.png")), "/a.png": icon },
  "many.example": {
    "/": page(link("/1"), link("/2"), link("/3"), link("/4")),
    ...{ "/3": [200, "<svg/>"], "/4": icon, "/favicon.ico": icon },
  },
  "phones.example": {
    "/": page(
      `<link rel="apple-touch-icon" href="/p.png">`,
      link("/a.svg"),
      link("/b", 'type="image/svg+xml"'),
    ),
    ...{ "/p.png": icon, "/a.svg": icon, "/b": icon },
  },
  "based.example": { "/": page(`<base href="/deep/">`, link("a.png")), "/deep/a.png": icon },
  "long.example": {
    "/": [200, `${link("/a.png")}${"x".repeat(400_000)}${link("/b.png")}`],
    "/b.png": icon,
    "/favicon.ico": [200, ICO],
  },
  "large.example": {
    "/": page(link("/a.png"), link("/b.png")),
    "/a.png": [200, Buffer.concat([PNG, Buffer.alloc(300_000)])],
    "/b.png": [200, Buffer.concat([PNG, Buffer.alloc(300_000)]), { chunked: true }],
    "/favicon.ico": [200, Buffer.concat([PNG, Buffer.alloc(200_000)])],
  },
  "cut.example": {
    "/": [200, link("/a.png"), { "content-length": "4000" }],
    "/favicon.ico": [200, ICO],
  },
  "dot.example": { "/": page(link("/dot.png")), "/dot.png": [200, "GIF89a"], "/favicon.ico": icon },
  "marked.example": { "/": [200, `\ufeff${link("/\u00e9.png")}`], "/%C3%A9.png": icon },
  "slow.example": { "/": slow(page(link("/a.png")), 3_000), "/favicon.ico": icon },
  "slowest.example": {
    "/": slow(page(link("/1"), link("/2"), link("/3")), 2_000),
    ...{ "/1": slow(icon, 3_000), "/2": slow(icon, 3_000), "/3": icon },
  },
};

export const visit = (host, path) => SITES[host][path] ?? NOTHING;
