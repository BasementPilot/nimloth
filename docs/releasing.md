# Releasing

Publishing is done by the maintainer. A version on crates.io can never be replaced or deleted, only withdrawn from new use
(`cargo yank`).

## Prepare

1. In `Cargo.toml`, set the version of the workspace and of all internal dependencies; also in
   `crates/nimloth-wasm/package.json` and `editors/vscode/package.json`. Run `cargo check` so that `Cargo.lock` follows.
2. In `CHANGELOG.md`, move what is under "Unreleased" to a section with the version and the date, and update the links.
   If XPath expressions take another number of steps than in the last published version, the section has a table of it: for each kind
   of expression a small example, the steps before and now, and the reason. Hosts set their limits by these numbers.
   That section becomes the text of the release on GitHub.
3. Run everything that [AGENTS.md](../AGENTS.md) lists under "Workflow", commit, push, and wait until CI is green.
4. Run the workflow "Release" by hand on GitHub (Actions, Release, Run workflow). Without a tag it only builds the
   programs, for a look at them.

## Publish

1. Sign in with a token of [crates.io](https://crates.io/settings/tokens) that may publish new crates and updates. The email
   address of the account there must be verified.

   ```
   cargo login
   ```

2. See what would be published, then publish. Cargo finds the order itself:

   ```
   cargo publish --workspace --dry-run
   cargo publish --workspace
   ```

   crates.io limits how many **new** names one account can publish in a short time. Nimloth has ten crates; none
   has been new since 0.2.0. If it stops with "429 Too Many Requests", wait as long as the message says, then publish the missing ones one by one
   in this order, leaving out those that are there:

   ```
   cargo publish -p nimloth-xdm
   cargo publish -p nimloth-xml
   cargo publish -p nimloth-functions
   cargo publish -p nimloth-xpath
   cargo publish -p nimloth-xsd
   cargo publish -p nimloth-xslt
   cargo publish -p nimloth-xquery
   cargo publish -p nimloth-schematron
   cargo publish -p nimloth
   cargo publish -p nimloth-cli
   ```

3. Tag the published commit, with the version instead of `X.Y.Z`:

   ```
   git tag -a vX.Y.Z -m "Nimloth X.Y.Z"
   git push origin vX.Y.Z
   ```

   The workflow "Release" builds the programs and the package for JavaScript and makes a **draft** on GitHub. Look at it and
   publish it there.

4. Publish the package for JavaScript, from the tagged commit. `npm` builds the module itself (see
   [its README](../crates/nimloth-wasm/README.md)), and asks to confirm in the browser or for a one-time password:

   ```
   npm login
   npm whoami
   cd crates/nimloth-wasm
   npm publish --dry-run
   npm publish
   ```

   "404 Not Found" while publishing usually means that the login is missing or has ended: `npm whoami` tells.

   npm shows the email address of the account in the public data of every version: use one that may be public. If npm
   puts the version under "Staged Packages" of the account, it has to be approved there.

   A version on npm can never be used again either, also not after `npm unpublish`.

## Afterwards

- `cargo install nimloth-cli` and `nimloth xpath "1 + 2"` in an empty directory
- `npm install nimloth` in another one
- The documentation on <https://docs.rs/nimloth>
- Delete the token if it is not needed any more
