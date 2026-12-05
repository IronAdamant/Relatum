# npm and MCP Registry: first publish

The release workflow (`.github/workflows/release.yml`) publishes six npm
packages and then lists the server in the MCP Registry. npm trusted
publishing (OIDC) can only be set up on a package that already exists, so a
package's very first version has to come from the owner's machine. These
are the exact steps, done once per package.

Status for Relatum: all six packages already exist on npm (first published
2026-11-04, `0.0.0-stage` and `1.0.1`) and have trusted publishers, so
steps 1 to 3 are done. Repeat them only for a package that is new (a new
platform) or whose trusted publisher was removed. Step 5 (the MCP Registry)
needs no setup; the first listing happens on the `v1.7.0` tag.

The packages:

```text
@iron_adamant/relatum
@iron_adamant/relatum-linux-x64
@iron_adamant/relatum-linux-arm64
@iron_adamant/relatum-darwin-x64
@iron_adamant/relatum-darwin-arm64
@iron_adamant/relatum-windows-x64
```

## 1. Log in

```sh
npm login --auth-type=web
npm whoami        # the account that owns the @iron_adamant scope
```

## 2. Publish a placeholder 0.0.0 of each package

From a temp directory, never from the repository (npm would read a
`npm/<pkg>` path as a GitHub shorthand, and the real package folders hold
no binary). Each placeholder is an empty package with the real name. `script`
gives npm a terminal, so the web sign-in prompt works with stdin closed.

```sh
tmp="$(mktemp -d)"
cd "$tmp"
for pkg in relatum relatum-linux-x64 relatum-linux-arm64 relatum-darwin-x64 relatum-darwin-arm64 relatum-windows-x64; do
  mkdir "$pkg"
  cat > "$pkg/package.json" <<JSON
{
  "name": "@iron_adamant/$pkg",
  "version": "0.0.0",
  "description": "Placeholder for the first trusted publish of Relatum. Install a later version.",
  "license": "MIT",
  "repository": {
    "type": "git",
    "url": "git+https://github.com/IronAdamant/Relatum.git"
  }
}
JSON
  script -q /dev/null npm publish --access public --auth-type=web "$tmp/$pkg" < /dev/null
done
```

Each publish opens (or prints) a browser link to confirm. Check them:

```sh
for pkg in relatum relatum-linux-x64 relatum-linux-arm64 relatum-darwin-x64 relatum-darwin-arm64 relatum-windows-x64; do
  npm view "@iron_adamant/$pkg" version
done
```

## 3. Trust the release workflow

For each package, let `release.yml` in `IronAdamant/Relatum` publish it
with OIDC (`npm trust` is only in recent npm, hence `npm@latest`):

```sh
for pkg in relatum relatum-linux-x64 relatum-linux-arm64 relatum-darwin-x64 relatum-darwin-arm64 relatum-windows-x64; do
  npx -y npm@latest trust github "@iron_adamant/$pkg" --file release.yml --repository IronAdamant/Relatum --allow-publish --yes
done
```

The same setting is on each package's npm page under Settings, Trusted
publishing: GitHub Actions, organisation `IronAdamant`, repository
`Relatum`, workflow `release.yml`, no environment.

## 4. Release

Do not set the `NPM_TOKEN` repository secret. Without it the `npm` job
publishes through trusted publishing with `--provenance`. (With it, the job
publishes with that token instead, which is the other way to make a first
publish; delete the secret once trust is set up, because a stale token
overrides OIDC and npm answers E404.)

Push the tag from an up-to-date `main` whose `Cargo.toml`, `server.json`
and `npm/*/package.json` all say the version:

```sh
git tag v1.7.0
git push origin v1.7.0
```

The workflow builds the five binaries, makes the GitHub Release, publishes
the five platform packages and then `@iron_adamant/relatum`, waits until
npm serves the new version, and lists `server.json` in the MCP Registry.
A failed npm or registry step can be re-run without rebuilding:
Actions, Release, Run workflow, with the tag (`v1.7.0`); versions already
on npm are skipped.

Optionally mark the placeholders so nobody installs them:

```sh
npm deprecate "@iron_adamant/relatum@0.0.0" "placeholder; install the latest version"
```

## 5. MCP Registry

No account or secret. The `mcp-registry` job logs in with GitHub OIDC (the
`io.github.IronAdamant` namespace is proven by the workflow running in an
IronAdamant repository) and publishes `server.json`. The registry checks
that `mcpName` in the published `@iron_adamant/relatum` package equals
`server.json`'s `name` (`io.github.IronAdamant/relatum`), which
`npm/pack-check.sh` also checks in CI. Confirm the listing:

```sh
curl -s "https://registry.modelcontextprotocol.io/v0/servers?search=io.github.IronAdamant/relatum"
```
