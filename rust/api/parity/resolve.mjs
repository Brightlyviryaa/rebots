// Loaded into the TypeScript API before anything else: every name leads to one address, which the
// fake proxy never looks at. The Rust API does the same by RAKAZO_TEST_RESOLVES_TO.
import dns from "node:dns";
import { syncBuiltinESMExports } from "node:module";
import { isIP } from "node:net";

// biome-ignore lint/suspicious/noUndeclaredEnvVars: no task of the repository runs this.
const address = process.env.RAKAZO_TEST_RESOLVES_TO;
if (address) {
  const { lookup } = dns;
  const isOwn = (host) => host === "localhost" || isIP(host) !== 0;
  dns.lookup = (host, options, done) => {
    const [given, answer] = typeof options === "function" ? [{}, options] : [options, done];
    if (isOwn(host)) return lookup(host, given, answer);
    const found = { address, family: 4 };
    if (typeof given === "object" && given?.all) answer(null, [found]);
    else answer(null, found.address, found.family);
  };
  dns.promises.lookup = async (host, options) => {
    const found = {
      address: isOwn(host) ? host.replace("localhost", "127.0.0.1") : address,
      family: 4,
    };
    return options?.all ? [found] : found;
  };
  syncBuiltinESMExports();
}
