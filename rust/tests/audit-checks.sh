#!/bin/sh
# Which C# checks have a Rust test of the same name (snake_case)? Usage: audit-checks.sh <repo root>
cd "$1" || exit 2
total=0; have=0
for f in tests/*.cs; do
  names=$(grep -oE 'public static void [A-Za-z0-9_]+\(\)' "$f" | sed -E 's/public static void ([A-Za-z0-9_]+)\(\)/\1/')
  n=0; h=0; missing=""
  for c in $names; do
    s=$(printf '%s' "$c" | sed -E 's/([a-z0-9])([A-Z])/\1_\2/g; s/([A-Z]+)([A-Z][a-z])/\1_\2/g' | tr 'A-Z' 'a-z')
    n=$((n+1))
    if grep -rqE "fn ${s}\(\)" rust/src 2>/dev/null; then h=$((h+1)); else missing="$missing $s"; fi
  done
  total=$((total+n)); have=$((have+h))
  printf '%-28s %3d of %3d\n' "$f" "$h" "$n"
  [ -n "$SHOW_MISSING" ] && [ -n "$missing" ] && printf '   missing:%s\n' "$missing"
done
echo "total: $have of $total"
