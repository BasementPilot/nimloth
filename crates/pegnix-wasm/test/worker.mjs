// The tests in a worker of a browser, for index.html.

import { run } from "./suite.mjs";

onmessage = async ({ data }) => {
  const lines = [];
  const failed = await run(data, (line) => lines.push(line));
  postMessage(failed === 0 ? "passed" : `FAILED\n${lines.join("\n")}`);
};
