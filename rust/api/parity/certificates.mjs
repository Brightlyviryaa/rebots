import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const run = (...args) => execFileSync("openssl", args, { stdio: "ignore" });
const KEY = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"];
const DAYS = ["-days", "2"];

/** Makes an authority in a folder of its own, and names the file that says whom to trust. */
export function authority(folder, name = "Parity") {
  const ca = join(folder, "ca.pem");
  const signs = ["-addext", "keyUsage=critical,keyCertSign"];
  const out = ["-keyout", join(folder, "ca.key"), "-out", ca];
  run("req", "-x509", ...KEY, ...out, ...DAYS, "-subj", `/CN=${name}`, ...signs);
  return ca;
}

/** Has the authority of a folder sign a certificate for these names. */
export function certificate(folder, names) {
  const file = (name) => join(folder, name);
  run("req", ...KEY, "-keyout", file("key.pem"), "-out", file("request.pem"), "-subj", "/CN=fake");
  writeFileSync(file("names"), `subjectAltName=${names.join(",")}`);
  const by = ["-CA", file("ca.pem"), "-CAkey", file("ca.key"), "-CAcreateserial"];
  const asked = ["-in", file("request.pem"), "-extfile", file("names")];
  run("x509", "-req", ...asked, ...by, ...DAYS, "-out", file("cert.pem"));
  return { key: readFileSync(file("key.pem")), cert: readFileSync(file("cert.pem")) };
}
