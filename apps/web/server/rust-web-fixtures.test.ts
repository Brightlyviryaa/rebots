import { wuyingScreenPolicy } from "@rakazo/adapters/wuying-screen-policy";
import {
  appContentSecurityPolicy,
  CSP_REPORTING_ENDPOINTS,
  contentSecurityPolicyFor,
  HTML_VIEWER_PATH,
  parseContentSecuritySources,
} from "@rakazo/contracts/content-security-policy";
import { expect, it } from "vitest";
import { API_ROUTES } from "./api-proxy.js";
import { injectNovncStorageShim } from "./novnc-html.js";

// The Rust web server (`rust/web`) compiles these files in, so what the two servers send cannot
// drift apart. After changing the TypeScript side, run this file with `vitest -u`.
const file = (name: string) => `../../../rust/web/generated/${name}`;
const json = (value: unknown) => `${JSON.stringify(value, null, 2)}\n`;

it("gives the Rust web server this server's screen markup, policies and routes", async () => {
  const head = (html: string, viewOnly: boolean) =>
    injectNovncStorageShim(html, { viewOnly }).slice("<head>".length);
  const view = head("<head>", true);
  const control = head("<head>", false);
  const stock = '<script src="app/ui.js"></script></head>';
  const clipboard = head(`<head>${stock}`, false).slice(
    control.length + stock.length - "</head>".length,
    -"</head>".length,
  );
  await expect(view).toMatchFileSnapshot(file("novnc-shim.view.html"));
  await expect(control).toMatchFileSnapshot(file("novnc-shim.control.html"));
  await expect(clipboard).toMatchFileSnapshot(file("novnc-clipboard.html"));

  await expect(
    json({
      app: appContentSecurityPolicy(),
      extended: appContentSecurityPolicy({
        scriptSrc: parseContentSecuritySources(
          "S",
          "https://CDN.example.com, https://*.example.com:8443",
        ),
        connectSrc: parseContentSecuritySources("S", "https://a.example https://a.example"),
        crisp: true,
      }),
      viewer: contentSecurityPolicyFor(HTML_VIEWER_PATH),
      reporting: CSP_REPORTING_ENDPOINTS,
      ...wuyingScreenPolicy,
    }),
  ).toMatchFileSnapshot(file("policies.json"));

  const sockets = Object.entries(API_ROUTES).flatMap(([route, upgrades]) =>
    upgrades ? (/^\^\(\?:(.+)\)\(\?:/.exec(route)?.[1]?.split("|") ?? []) : [],
  );
  const prefixes = Object.keys(API_ROUTES).filter((route) => !API_ROUTES[route]);
  await expect(json({ prefixes: prefixes.sort(), sockets: sockets.sort() })).toMatchFileSnapshot(
    file("routes.json"),
  );
});
