#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
output=$(mktemp -d)
trap 'rm -rf "$output"' EXIT HUP INT TERM
cd "$root/tests/required-initializer-corpus"
"${MAGO_BIN:-$root/vendor/bin/mago}" analyze --reporting-format json --minimum-report-level note > "$output/report.json" || test "$?" -eq 1
php -r '
$issues=json_decode(file_get_contents($argv[1]),true,512,JSON_THROW_ON_ERROR)["issues"];
if(count($issues)!==1 || $issues[0]["code"]!=="missing-constructor" || !str_contains($issues[0]["message"],"PlainSetter")) { fwrite(STDERR,json_encode($issues)."\n"); exit(1); }
echo "Required setters initialize their properties\n";
' "$output/report.json"
