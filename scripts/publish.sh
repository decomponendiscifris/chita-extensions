#!/usr/bin/env bash
# Publishes one extension from `main`, if its version isn't out yet: builds it, packs and
# signs it with the store's key, creates the release `<id>-<version>` with the package,
# lists it in the catalog (SITE/catalog.json) with its icon, README, changelog and
# screenshots copied to SITE/<id>/, and makes SITE/revoked.json when missing.
#
# A language extension (`languages/<id>`) goes in SITE/languages.json instead, which Chita
# reads to download code colors when a file needs them; nothing of it goes on the site.
#
# A beta (a version with a pre-release, `1.4.0-beta.1`) is released as a pre-release and goes
# in SITE/betas.json, for those who ask Chita for the extension's betas, with its assets under
# SITE/beta/<id>/ (the release's stay as they are). The release it leads to takes it off.
#
#   scripts/publish.sh extensions/<id> SITE
#   scripts/publish.sh languages/<id> SITE
#
# Environment: STORE_KEY_FILE (the key; CI writes the secret to a file only this user
# reads), GH_TOKEN (to create the release).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
dir="${1:?an extension folder}"
site="${2:?the pages checkout}"
dir="${dir%/}"
key="${STORE_KEY_FILE:?the store key file}"
chita="$("$root/scripts/tool.sh")"
repo="decomponendiscifris/chita-extensions"
pages="https://decomponendiscifris.github.io/chita-extensions"

field() { python3 -c 'import json,sys; v=json.load(open(sys.argv[1])); print(v.get(sys.argv[2],""))' "$dir/extension.json" "$1"; }
id="$(field id)"
version="$(field version)"
name="$(field name)"
tag="$id-$version"
language="$(python3 -c 'import json,sys; print(1 if json.load(open(sys.argv[1])).get("contributes",{}).get("languages") else 0)' "$dir/extension.json")"
listing="$site/catalog.json"
[ "$language" = 1 ] && listing="$site/languages.json"
beta=0
case "$version" in *-*) beta=1; listing="$site/betas.json" ;; esac

out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
url="https://github.com/$repo/releases/download/$tag/$tag.chitaext"
package="$out/$tag.chitaext"

# Already listed with this version: nothing to do. Released but not listed (a run that
# stopped between the two): list what was released, never a new build.
listed="$(python3 -c '
import json, sys
try:
    c = json.load(open(sys.argv[1]))
except Exception:
    sys.exit(0)
print(next((e["version"] for e in c.get("extensions", c.get("packs", [])) if e["id"] == sys.argv[2]), ""))
' "$listing" "$id")"
if gh release view "$tag" --repo "$repo" >/dev/null 2>&1; then
  if [ "$listed" = "$version" ]; then
    echo "$tag is published already"
    exit 0
  fi
  echo "$tag is released but not listed: listing it"
  gh release download "$tag" --repo "$repo" --dir "$out" --pattern "$tag.chitaext"
else
  # What the catalog would refuse stops it here, before anything is released.
  [ "$language" = 1 ] || "$root/scripts/store-assets.sh" "$dir"
  if [ -f "$dir/package.json" ] && [ ! -d "$dir/node_modules" ]; then
    (cd "$dir" && npm ci --no-audit --no-fund)
  fi
  "$chita" ext build "$dir" --out "$out/dist"
  "$chita" ext pack "$out/dist" --key "$key" --out "$package"
  notes="$out/notes.md"
  if [ -f "$dir/CHANGELOG.md" ]; then
    # The changelog's section for this version, up to the next heading.
    awk -v v="$version" '
      /^## / { on = index($0, v) > 0; if (on) next }
      on { print }
    ' "$dir/CHANGELOG.md" > "$notes"
  fi
  [ -s "$notes" ] || echo "$name $version." > "$notes"
  kind=()
  [ "$beta" = 1 ] && kind=(--prerelease)
  gh release create "$tag" "$package" --repo "$repo" --title "$name $version" ${kind[@]+"${kind[@]}"} --notes-file "$notes"
fi
"$chita" ext check "$package"

if [ "$language" = 1 ]; then
  # Listed in languages.json next to the catalog (the tool sees it's a language extension).
  "$chita" ext catalog --list "$site/catalog.json" --key "$key" "$package" --url "$url"
  echo "published $tag"
  exit 0
fi

# Who contributed, from the folder's history (names; GitHub's noreply addresses carry the
# login, taken when there).
contributors="$(git -C "$root" log --format='%an%x1f%ae' -- "$dir" | python3 -c '
import re, sys
seen = []
for line in sys.stdin.read().splitlines():
    name, _, mail = line.partition("\x1f")
    m = re.match(r"^(?:\d+\+)?([A-Za-z0-9-]+)@users\.noreply\.github\.com$", mail)
    who = m.group(1) if m else name.strip()
    if who and who not in seen:
        seen.append(who)
print(",".join(seen))
')"
# A beta's assets beside the release's, never over them.
assets="$site/$id"
assets_url="$pages"
if [ "$beta" = 1 ]; then
  assets="$site/beta/$id"
  assets_url="$pages/beta"
fi
mkdir -p "$assets"
for asset in icon.png README.md CHANGELOG.md; do
  if [ -f "$dir/$asset" ]; then cp "$dir/$asset" "$assets/$asset"; else rm -f "$assets/$asset"; fi
done
rm -rf "$assets/screenshots"
[ -d "$dir/screenshots" ] && cp -R "$dir/screenshots" "$assets/screenshots"
# The tool lists a beta in betas.json next to the catalog, and a release in the catalog,
# dropping the betas it reaches.
"$chita" ext catalog --list "$site/catalog.json" --key "$key" "$package" --url "$url" \
  --repository "https://github.com/$repo/tree/main/$dir" \
  --site "$assets_url" --source "$dir" --contributors "$contributors"
[ -f "$site/revoked.json" ] || "$chita" ext revoke --list "$site/revoked.json" --key "$key"
echo "published $tag"
