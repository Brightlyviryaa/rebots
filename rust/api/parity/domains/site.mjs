const provider = { provider: "google", clientId: "id", clientSecret: "fixture" };

export const steps = [
  { call: "export/accountPage", as: "ann" },
  { call: "export/accountPage", as: "ann", input: { unknown: true } },
  { call: "integrationSetup/get", as: "bob" },
  { call: "integrationSetup/save", as: "ann", input: provider },
  { call: "integrationSetup/save", as: "ann", input: {} },
];
