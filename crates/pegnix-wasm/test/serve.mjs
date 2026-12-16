// Serves this crate for tests in a browser:
//
//     node test/serve.mjs [port]
//
// and then http://localhost:8017/test/index.html

import { createReadStream, existsSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, sep } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const types = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".wasm": "application/wasm" };
const port = Number(process.argv[2] ?? 8017);

createServer((request, response) => {
  const path = join(root, decodeURIComponent(new URL(request.url, "http://localhost").pathname));
  const type = types[extname(path)];
  if (!path.startsWith(root.endsWith(sep) ? root : root + sep) || !type || !existsSync(path) || !statSync(path).isFile()) {
    response.writeHead(404).end("not found");
    return;
  }
  response.writeHead(200, { "content-type": type });
  createReadStream(path).pipe(response);
}).listen(port, "127.0.0.1", () => console.log(`http://localhost:${port}/test/index.html`));
