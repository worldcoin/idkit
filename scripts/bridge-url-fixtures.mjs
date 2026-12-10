// Accepted by the published 4.6.0 SDK, including its serialized polling URL.
export const bridgeUrlCases = [
  ["HTTPS://bridge.example/", "app_test", "https://bridge.example"],
  ["https://bridge.example./", "app_test", "https://bridge.example."],
  ["https://bücher.example", "app_test", "https://xn--bcher-kva.example"],
  ["https://192.168.1.2", "app_test", "https://192.168.1.2"],
  ["http://127.1:3000", "app_staging_test", "http://127.0.0.1:3000"],
];

export const opaqueRequestId = "id with spaces🌍";
export const serializedPollingPath = "/response/id%20with%20spaces%F0%9F%8C%8D";
