#!/bin/sh
# Install a wheel or a source distribution alone and play a story of our own with it.
set -eu
package=$(realpath "$1")
source=$(realpath "$(dirname "$0")/../tests/fixtures/search.inf")
command -v inform6 >/dev/null || { sudo apt-get update -q; sudo apt-get install -y --no-install-recommends inform6-compiler; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
python3 -m venv "$work/venv"
"$work/venv/bin/pip" install --quiet "$package"
cd "$work"
inform6 -w -~S -v3 "$source" story.z3
echo e | venv/bin/dezorkify run story.z3 | grep -q "^Done.$"
venv/bin/python - <<'PYTHON'
import dezorkify as dz

start = dz.Program.open("story.z3").start()
assert start.text(0) == "A garden.\n>"
turns = start.states.run(["e", "w", "jump"])
assert turns.texts() == ["Done.\n>", "Nothing happens.\n>", "Nothing happens.\n>"]
assert (turns.stop == dz.Stop.LINE).all()
PYTHON
echo "$(basename "$package") plays"
