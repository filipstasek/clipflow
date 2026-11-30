# ClipFlow — notes for Claude

## Commits

- Author and commit as `filipstasek <116496249+filipstasek@users.noreply.github.com>` (GitHub noreply address, so commits link to the account without exposing a private e-mail).
- If `git config user.email` shows anything else, set it for the repo before committing:
  `git config user.name "filipstasek"` and `git config user.email "116496249+filipstasek@users.noreply.github.com"`.
- Push to `main`.

## Checks before pushing

- `cargo test -p clipflow-core`
- `cd ui && npm ci && npm run check && npm run build` (keep `package-lock.json` in sync with `package.json`)
- `cd integrations/resolve && HOME=$(mktemp -d) luajit test/run.lua`
- `node integrations/premiere/test/run.js`
