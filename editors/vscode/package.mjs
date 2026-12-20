// Makes the file that VS Code installs: node package.mjs [folder]. It is a ZIP archive with two descriptions.
import fs from "node:fs";
import path from "node:path";
import { crc32, deflateRawSync } from "node:zlib";

const here = import.meta.dirname;
const info = JSON.parse(fs.readFileSync(path.join(here, "package.json"), "utf8"));
const escaped = (text) => text.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);

const manifest = `<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011">
  <Metadata>
    <Identity Language="en-US" Id="${info.name}" Version="${info.version}" Publisher="${info.publisher}"/>
    <DisplayName>${escaped(info.displayName)}</DisplayName>
    <Description xml:space="preserve">${escaped(info.description)}</Description>
    <Categories>${escaped(info.categories.join(","))}</Categories>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="${escaped(info.engines.vscode)}"/>
    </Properties>
  </Metadata>
  <Installation><InstallationTarget Id="Microsoft.VisualStudio.Code"/></Installation>
  <Dependencies/>
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true"/>
  </Assets>
</PackageManifest>
`;
const types = `<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="json" ContentType="application/json"/><Default Extension="js" ContentType="application/javascript"/><Default Extension="md" ContentType="text/markdown"/><Default Extension="txt" ContentType="text/plain"/><Default Extension="vsixmanifest" ContentType="text/xml"/></Types>
`;

const root = path.join(here, "..", "..");
const entries = [
  ["extension.vsixmanifest", Buffer.from(manifest)],
  ["[Content_Types].xml", Buffer.from(types)],
  ...["package.json", "extension.js", "xquery.json", "README.md"].map((name) => [
    `extension/${name}`, fs.readFileSync(path.join(here, name)),
  ]),
  ...["LICENSE-MIT", "LICENSE-APACHE"].map((name) => [`extension/${name}.txt`, fs.readFileSync(path.join(root, name))]),
];

const parts = [];
const directory = [];
let offset = 0;
for (const [name, content] of entries) {
  const data = deflateRawSync(content);
  // What both headers have: version, flags, method, time, date (1980-01-01), checksum, sizes, lengths.
  const common = Buffer.alloc(26);
  common.writeUInt16LE(20, 0);
  common.writeUInt16LE(0x800, 2);
  common.writeUInt16LE(8, 4);
  common.writeUInt16LE(0x21, 8);
  common.writeUInt32LE(crc32(content), 10);
  common.writeUInt32LE(data.length, 14);
  common.writeUInt32LE(content.length, 18);
  common.writeUInt16LE(Buffer.byteLength(name), 22);
  const rest = Buffer.alloc(14);
  rest.writeUInt32LE(offset, 10);
  directory.push(Buffer.from("PK\x01\x02\x14\x00", "latin1"), common, rest, Buffer.from(name));
  const local = [Buffer.from("PK\x03\x04", "latin1"), common, Buffer.from(name), data];
  parts.push(...local);
  offset += local.reduce((sum, part) => sum + part.length, 0);
}
const list = Buffer.concat(directory);
const end = Buffer.alloc(22);
end.write("PK\x05\x06", "latin1");
end.writeUInt16LE(entries.length, 8);
end.writeUInt16LE(entries.length, 10);
end.writeUInt32LE(list.length, 12);
end.writeUInt32LE(offset, 16);

const file = path.join(process.argv[2] ?? ".", `${info.name}-${info.version}.vsix`);
fs.writeFileSync(file, Buffer.concat([...parts, list, end]));
console.log(file);
