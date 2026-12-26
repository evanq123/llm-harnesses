# Upgrade a portable installation on macOS

Only follow this procedure when `LLM_HARNESS_HOME` points into a release tree. Native installs already separate programs and data. Work on the same machine, architecture and user account. Keep the old release and its data until the new copy passes every check. Allow space for both copies plus fresh installations.

## Permanent layout

Use `$HOME/Library/Application Support/llm-harnesses/isolated` as the portable home. Keep the launcher and a stable executable directory (for example `~/.local/bin`) outside all releases. Copy verified new wrappers there under distinct names or point a stable symlink at the new binaries. Keep a record of the previous binary target. Never make the portable home or its data a link into a release.

| Inside the home | Contents |
| --- | --- |
| `config/` | `config.toml`, model overrides, optional `local-ca.pem` and full `ca-bundle.pem` |
| `data/homes/` | Agent profiles, settings, model selections, session databases and transcripts |
| `data/installations/` | Versioned tools, current and previous receipts, Python environments and `acp-*` adapters |
| `data/assets/`, `data/backups/` | Router assets and prior configuration copies |
| `cache/catalogs/` | Cached models for each endpoint |

### 1. Inventory the actual source

Finish active agent work and close clients using this home normally. Save the launcher configuration privately. Record a known session ID and selected model for comparison. Run these commands in the launcher environment, replacing `OLD` with its actual **home** if the launcher sets it internally. If the new release's data points back to an older release, choose the original complete home as the source. Resolve split directories individually before copying.

```sh
umask 077
OLD="${LLM_HARNESS_HOME:?set this to the original portable home}"
NEW="$HOME/Library/Application Support/llm-harnesses/isolated"
export OLD NEW
ls -ld "$OLD" "$OLD/config" "$OLD/data" "$OLD/cache"
du -sh "$OLD"/config "$OLD"/data "$OLD"/cache
llm-harnesses list
```

Inspect the following locally. Do not share credential values, configuration contents or transcripts. The commands print names and link targets only.

```sh
find "$OLD"/config "$OLD"/data "$OLD"/cache -type l -exec ls -ld {} +
find "$OLD/data" \( -name pyvenv.cfg -o -name receipt.json -o -name state.json -o -name '*.pth' \) -print
find "$OLD"/config "$OLD"/data -type f \( -name '*.toml' -o -name '*.json' -o -name '*.yaml' -o -name '*.yml' -o -name '*.pth' -o -path '*/bin/*' \) -exec grep -IlF -- "$OLD" {} +
```

Also check for absolute references to the **release directory** itself in wrapper scripts, plugin paths, interpreter shebangs and launcher environment settings. Review endpoint `catalog_file`, `auth.path`, cloud `key_file`, `LLM_GATEWAY_KEY_FILE`, `LLM_HARNESSES_ROOT`, `LLM_CATALOG_FILE`, `ORCA_MODEL_CATALOG_FILE` and `OPENCLAUDE_PLUGINS`. Keep independent credential files in stable private storage, with directories mode 0700 and files 0600. Preserve existing keychain references. A relative config path normally resolves from `config/`, with a legacy-root lookup when enabled.

### 2. Copy once, leave the source intact

Use a new destination. These commands refuse a symlinked or nested destination and materialize the three source directories independently. On macOS, `ditto` preserves nested symlinks and file metadata. If an inner directory points outside the tree, inspect it before using the copy.

```sh
(
  set -eu
  python3 - <<'PY'
import os, pathlib
old, new = (pathlib.Path(os.environ[k]).expanduser() for k in ("OLD", "NEW"))
if not old.is_absolute() or not new.is_absolute() or new.is_symlink() or new.exists():
    raise SystemExit("Use absolute paths and a fresh destination")
for source in [old, old / "config", old / "data", old / "cache"]:
    if source.resolve() in [new.resolve(), *new.resolve().parents]:
        raise SystemExit("Destination overlaps source")
if not (old / "data").is_dir():
    raise SystemExit("Missing portable data directory")
PY
  mkdir -p "$(dirname "$NEW")"
  mkdir -m 700 "$NEW"
  for part in config data cache; do
    [ -d "$OLD/$part" ] || continue
    source_dir=$(cd "$OLD/$part" && pwd -P)
    ditto "$source_dir" "$NEW/$part"
    chmod 700 "$NEW/$part"
  done
)
```

If a copy fails, keep the original active and restart with a fresh destination. Copy any separate user-managed files identified in the inventory deliberately. Keep archives containing credentials as private as the originals.

### 3. Repair the copy before launch

- Repeat the inventory with the new directories, still searching for the old path. Replace internal absolute symlinks in the copy with relative links to the copied targets. Check relative links for escapes and broken targets. Preserve trusted independent external links. Verify that writes to any home, installation, cache or config cannot reach the source.
- Edit only identified path fields in the copied settings. Preserve session databases, history, model choices and user files byte-for-byte. Never do a global text replacement. OpenCodex regenerates its model catalog and MCP router command on a normal standalone wrapper launch. Use the stable standalone executable for this check. Refresh any generated OpenCode plugin URLs using the new wrapper.
- Inspect `state.json` and both referenced receipts. Their binary paths should be relative to their version directories. Reuse relocatable native tools and relative npm links. Rebuild broken npm shims, damaged installations or ACP adapters in the destination. Preserve the full original install tree as rollback.
- Rebuild relocated Python environments at the final path. Virtual environments, editable installs and uv tool shims often embed the original interpreter path. A same-version install can skip a broken environment while the old tree still exists. Move just the copied installation aside first. Retain any Hermes per-installation `state/` data and check the saved version before restoring compatible state. Install commands may select newer upstream versions.

For example, run the following **only for previously installed components needing a rebuild**. Use the verified new wrappers on PATH. Keep the private rebuild backup outside the active installations directory.

```sh
export LLM_HARNESS_HOME="$NEW"
(
  set -eu
  backup="$NEW/data/backups/before-relocation"
  mkdir -p "$NEW/data/backups"
  mkdir -m 700 "$backup"
  for component in hermes vibe acp-openclaude acp-opencodex; do
    src="$NEW/data/installations/$component"
    [ -d "$src" ] || continue
    mv "$src" "$backup/$component"
    case "$component" in
      acp-openclaude) openclaude acp-install ;;
      acp-opencodex) opencodex acp-install ;;
      *) llm-harnesses install "$component" ;;
    esac
  done
)
```

### 4. Verify, cut over, or roll back

Temporarily rename the old **release directory** to a sibling after checking that no other active installation uses it. Leave all contents intact. In a clean shell set the new absolute home, remove obsolete release-specific paths and run:

```sh
export LLM_HARNESS_HOME="$NEW"
unset NODE_EXTRA_CA_CERTS SSL_CERT_FILE REQUESTS_CA_BUNDLE
llm-harnesses list
llm-harnesses catalog --refresh
```

Confirm that listed homes and active binaries resolve outside the old release. Check a new request in gateway logs because a failed refresh can return cached data. Compare picker IDs and saved choices with the originals. Resume the recorded session, complete an ACP prompt and run a previously installed Python agent. Verify public downloads, private gateway trust and private file modes. Only then persist the new home in Finder and shell launchers. For subsequent upgrades replace only the wrapper binaries.

**Rollback** — Close clients using the copy, restore the old release name, revert launcher paths and select the original home and binaries. Retain the new copy separately if it contains new sessions. Do not merge live databases. The per-tool `rollback` command changes versions inside a home and cannot undo a home migration.

## Smoke checks

From a source checkout on macOS or Linux use Python 3.10+ with a public CA store, OpenSSL 3, Rust and Node 22+. The script uses a temporary HOME and loopback HTTPS. It never points wrappers at the user's profile. Only the disposable source is moved. The default exercise uses small Node and Python stand-ins under real wrappers.

```sh
cargo build --workspace
python3 scripts/smoke-portable.py
# Opt into public npm metadata requests and exercise installed tools:
python3 scripts/smoke-portable.py --public \
  --node /path/to/first/bin/node --next-node /path/to/second/bin/node \
  --installations "$NEW/data/installations"
```

The extended check needs OpenClaude, OpenCodex, both cached ACP adapters, Qwen, DeepSeek, Vibe and Hermes from this release. Supply two compatible Node installations, with the second satisfying DeepSeek's declared engine range. Use a trusted installation directory independent of the disposable home. The test uses installed entry points with fresh profiles. It removes the first simulated NVM directory, repeats three ACP handshakes, tests DeepSeek patch forwarding and sends HTTPS turns to the loopback gateway. It does not exercise Finder itself.

Finally open Orca from Finder with the same portable home and no version-specific NVM PATH export. Verify both ACP adapters and Qwen, switch NVM versions, remove the obsolete PATH entry, then reopen and repeat. Retain the old release for rollback until your real sessions and credentials have passed these checks.
